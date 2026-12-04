//! File content on the chunk store (docs/design/chunk-store.md, step 2).
//!
//! File data goes into `<store>/packs/` through `chunk_store`: FastCDC chunks
//! with tagged object IDs (a hash tag + a 32-byte digest), a manifest tree,
//! zstd. The metadata keeps a file's content key as an `ObjectKey` (the same
//! 33 bytes as an `ObjectId`).
//!
//! The format marker (`FORMAT`) also records the write hash of the store, as
//! a line `hash blake3-256`. BLAKE3-256 and the chunk profile 4/8/32 KiB are
//! the only hash and profile: a store that records another one is refused
//! when its header is parsed (`header::parse`).
//! The metadata nodes are in the same chunk store (`metadata::store_io`,
//! step 3).

use std::path::Path;
use std::sync::Arc;

use slicefs_traits::key::ObjectKey;
use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, Options};

/// Shared handle of the content store.
pub type Content = Arc<ChunkStore>;

/// The store header (`FORMAT`, its first line and the header of a new
/// store) is owned by `crate::header`.
pub use crate::header::{marker, FORMAT, FORMAT_FILE};
use crate::header::{self, Header, Want};

/// Refuse a path that is not an existing store (no `segments/` directory).
/// The commands that write an existing store (gc)
/// call it before the header check, so that they make nothing on
/// such a path. `seed` and `mount` make new stores and do not call it.
pub fn require_store(store: &Path) -> Result<(), String> {
    if store.join("segments").is_dir() {
        return Ok(());
    }
    Err(format!("failed to load segments: store not found at {}: no segments/ directory", store.display()))
}

/// `--boundary-salt` of `seed`: the per-store key of the boundary hash of
/// the metadata trees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaltOpt {
    /// 32 new random bytes ([`random_salt`]).
    Random,
    /// This salt.
    Value([u8; 32]),
}

impl std::fmt::Display for SaltOpt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaltOpt::Random => f.write_str("random"),
            SaltOpt::Value(v) => f.write_str(&header::salt_hex(v)),
        }
    }
}

/// Parse `--boundary-salt`: `random`, or exactly 64 lowercase hex digits.
pub fn parse_boundary_salt(s: &str) -> Result<SaltOpt, String> {
    if s == "random" {
        return Ok(SaltOpt::Random);
    }
    header::parse_salt_hex(s).map(SaltOpt::Value).ok_or_else(|| format!("invalid boundary salt {s:?}; use random or 64 lowercase hex digits"))
}

/// `N` random bytes from `/dev/urandom`. A short read or any error is an
/// error: there is no fallback to a weaker source.
pub fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .map_err(|e| std::io::Error::other(format!("cannot read {N} random bytes from /dev/urandom: {e}")))?;
    Ok(bytes)
}

/// 32 random bytes from `/dev/urandom` ([`random_bytes`]).
pub fn random_salt() -> std::io::Result<[u8; 32]> {
    random_bytes::<32>()
}

/// Check `want` (`--boundary-salt`) against the parsed header `h` of
/// `store` (`None`: no header yet, so any salt is allowed). The salt of a
/// store is fixed when the store is made: `random` is never the salt of an
/// existing store, and a value must equal the recorded salt. Never a
/// rewrite.
fn check_salt(store: &Path, h: Option<&Header>, want: SaltOpt) -> std::io::Result<()> {
    let Some(h) = h else { return Ok(()) };
    let have = h.boundary_salt();
    match want {
        SaltOpt::Value(v) if have == Some(v) => Ok(()),
        _ => Err(std::io::Error::other(header::msg_salt_differs(store, have.is_some(), &want.to_string()))),
    }
}

/// The refusal of a `seed` option on an existing store: another salt
/// ([`check_salt`], M18), against the header of `store` (no header: nothing
/// to differ from). Writes nothing.
pub fn check_seed_options(store: &Path, salt: Option<SaltOpt>) -> std::io::Result<()> {
    let existing = header::read(store)?.map(|text| header::parse(store, &text)).transpose()?;
    match salt {
        Some(want) => check_salt(store, existing.as_ref(), want),
        None => Ok(()),
    }
}

/// The header check of a command that writes (`Want::Write`), with `salt`,
/// the boundary salt of `--boundary-salt` (`None`: keep the recorded one, no
/// salt for a new store). A store that this build may not write (or that
/// records another hash or chunk profile) is refused, and is never
/// rewritten. A new store records the salt in its first header write. On an
/// existing store any salt option is checked first and refused unless it is
/// the recorded value ([`check_salt`], M18); nothing is written before that
/// check.
pub fn check_write_with_salt(store: &Path, salt: Option<SaltOpt>) -> std::io::Result<()> {
    // The salt first: an existing header refuses another salt before any
    // write; a new store gets random bytes now, so a failed read of the
    // random source makes nothing.
    let new_salt = match salt {
        None => None,
        Some(want) => {
            let existing = header::read(store)?.map(|text| header::parse(store, &text)).transpose()?;
            check_salt(store, existing.as_ref(), want)?;
            Some(match want {
                SaltOpt::Random => random_salt()?,
                SaltOpt::Value(v) => v,
            })
        }
    };
    let opened = header::check_with(store, Want::Write, new_salt)?;
    // A header that a parallel create installed after the read above.
    if let Some(v) = new_salt {
        check_salt(store, opened.header.as_ref(), SaltOpt::Value(v))?;
    }
    Ok(())
}

/// The temp files of a GC (`<store>/gc-tmp`: the sorted keys of the mark
/// walk, and the exact mark of a full GC; a writable open removes what a
/// crash left).
pub const GC_TMP_DIR: &str = "gc-tmp";

/// The folder of the sorted temp files of the `.idx` entries of the pack
/// that a writer fills now (#207). A writable open removes it.
pub const IDX_TMP_DIR: &str = "idx-tmp";

/// The available and total bytes of the file system that holds `path`
/// (`statvfs`); `None` on an error or a file system that reports no blocks
/// (some do on macOS). The temp space check of the sorters of the chunk
/// store (`chunk_store::Options::gc_free_space`), which `slicefs scrub` uses.
pub fn fs_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut sv: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `sv` a valid out buffer.
    if unsafe { libc::statvfs(c.as_ptr(), &mut sv) } != 0 || sv.f_blocks == 0 {
        return None;
    }
    // (f64: the field types differ between macOS and Linux; exact up to 2^53.)
    let unit = sv.f_frsize as f64;
    Some(((sv.f_bavail as f64 * unit) as u64, (sv.f_blocks as f64 * unit) as u64))
}

/// Open the content store of `store` to write. The header check comes
/// first (`Want::Write`): a new store gets its header durably before the
/// chunk store makes `packs/`; a store that this build may not write is
/// refused.
pub fn open(store: &Path) -> std::io::Result<Content> {
    open_with_salt(store).map(|(cs, _)| cs)
}

/// [`open`], with the boundary salt of the header that the open parsed
/// (no second header read).
fn open_with_salt(store: &Path) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    let opened = header::check(store, Want::Write)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let opts = Options { gc_tmp_dir: Some(store.join(GC_TMP_DIR)), idx_tmp_dir: Some(store.join(IDX_TMP_DIR)), gc_free_space: Some(fs_space), ..Options::default() };
    let cs = ChunkStore::open_with(storage(store), opts).map_err(std::io::Error::other)?;
    Ok((Arc::new(cs), salt))
}

/// The storage strategy of a store: chosen here, once, and injected into the
/// chunk store (the store itself makes no checks of its environment). Files,
/// with a retry of failed syncs that rewrites the unsynced data first.
fn storage(store: &Path) -> Arc<dyn chunk_store::pack_io::PackIo> {
    let files = Arc::new(chunk_store::pack_io::FileIo::new(store.join("packs")));
    Arc::new(chunk_store::retry::RetryingIo::new(files))
}

/// The node store (metadata) of `store`, on the same chunk store as the
/// file content.
///
/// The trees of the store are written with the boundary salt of its header
/// (none if the header has no salt), so every writer cuts them the same way.
pub fn store_io(store: &Path) -> std::io::Result<metadata::store_io::StoreIo> {
    let (cs, salt) = open_with_salt(store)?;
    Ok(metadata::store_io::StoreIo::new(store, cs).with_tree_salt(salt))
}

/// The node store of `store` for reading only (see [`open_read_only`]).
/// Load the root from the segments first, then open this: the open sees
/// only the objects that are in the packs at that time.
pub fn store_io_read_only(store: &Path) -> std::io::Result<metadata::store_io::StoreIo> {
    let (cs, salt) = open_read_only_with_salt(store)?;
    Ok(metadata::store_io::StoreIo::new(store, cs).with_tree_salt(salt))
}

/// Open the content store of `store` for reading only (for `scrub`): the
/// open writes nothing, also while a mount writes to the store. The header
/// check comes first (`Want::Read`). The GC sorters of scrub may make a
/// temp directory `<store>/gc-tmp/<pid>-<n>` (only when their records pass
/// the RAM part) and remove it when they end; a read-only open never
/// removes `gc-tmp` (a writable open removes what a crash left).
pub fn open_read_only(store: &Path) -> std::io::Result<Content> {
    open_read_only_with_salt(store).map(|(cs, _)| cs)
}

/// [`open_read_only`], with the boundary salt of the header it parsed.
fn open_read_only_with_salt(store: &Path) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    let opened = header::check(store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let opts = Options {
        read_only: true,
        gc_tmp_dir: Some(store.join(GC_TMP_DIR)),
        ..Options::default()
    };
    let cs = ChunkStore::open_with(storage(store), opts).map_err(std::io::Error::other)?;
    Ok((Arc::new(cs), salt))
}

/// Parse `--compression`: `none`, `zstd` (level 3) or `zstd:LEVEL` (1-22).
/// Returns the zstd level, 0 for none.
pub fn parse_compression(s: &str) -> Result<i32, String> {
    match s {
        "none" | "off" => Ok(0),
        "zstd" => Ok(3),
        _ => {
            let level = s
                .strip_prefix("zstd:")
                .and_then(|l| l.parse::<i32>().ok())
                .ok_or_else(|| format!("unknown compression {s:?}; use zstd, zstd:LEVEL or none"))?;
            if (1..=22).contains(&level) {
                Ok(level)
            } else {
                Err(format!("zstd level {level} is not in 1-22"))
            }
        }
    }
}

/// Parse a size: a whole number of bytes, with an optional binary suffix
/// `K`, `M` or `G` (also `KiB`, `MiB`, `GiB`; any case; 1024-based).
/// Refuses a sign, a fraction, another suffix and an overflow.
fn parse_size(s: &str) -> Result<usize, String> {
    let bad = || format!("invalid size {s:?}; use bytes, or a whole number with K, M or G (1024-based)");
    let digits = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, suffix) = s.split_at(digits);
    if num.is_empty() {
        return Err(bad());
    }
    let unit: usize = match suffix.to_ascii_lowercase().as_str() {
        "" => 1,
        "k" | "kib" => 1 << 10,
        "m" | "mib" => 1 << 20,
        "g" | "gib" => 1 << 30,
        _ => return Err(bad()),
    };
    num.parse::<usize>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .ok_or_else(|| format!("size {s:?} is too large"))
}

/// Parse `--dirty-budget` and `--dirty-limit`: a size (see `parse_size`)
/// of at least `MIN_DIRTY_BYTES` (this also refuses 0).
pub fn parse_dirty_bytes(s: &str) -> Result<usize, String> {
    use crate::filesystem::MIN_DIRTY_BYTES;
    let bytes = parse_size(s)?;
    if bytes < MIN_DIRTY_BYTES {
        return Err(format!("size {s:?} is below the minimum of {}M ({MIN_DIRTY_BYTES} bytes)", MIN_DIRTY_BYTES >> 20));
    }
    Ok(bytes)
}

/// Parse `--meta-cache-size`: the size syntax of `--dirty-budget`, but any
/// size above 0 (a small cache only costs reads; 0 is refused).
pub fn parse_meta_cache_bytes(s: &str) -> Result<usize, String> {
    match parse_size(s)? {
        0 => Err(format!("size {s:?} is 0; the cache needs at least 1 byte")),
        bytes => Ok(bytes),
    }
}

pub use metadata::store_io::{to_key, to_id};

/// A content stream of a file being written. `clone()` + `finish()` gives the content so far.
#[derive(Clone, Default)]
pub struct Stream(FileWriter);

impl Stream {
    pub fn push(&mut self, cs: &ChunkStore, data: &[u8]) -> std::io::Result<()> {
        self.0.write(cs, data).map_err(std::io::Error::other)
    }

    pub fn push_zeros(&mut self, cs: &ChunkStore, n: u64) -> std::io::Result<()> {
        self.0.write_zeros(cs, n).map_err(std::io::Error::other)
    }

    pub fn len(&self) -> u64 {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn finish(self, cs: &ChunkStore) -> std::io::Result<ObjectKey> {
        self.0.finish(cs).map(to_key).map_err(std::io::Error::other)
    }
}

/// A new content from the content `base`: the bytes of `src` in the
/// `changed` ranges, the base bytes below `keep`, zeros up to `new_len`
/// (`chunk_store::file::splice`). Only the chunks near the changed bytes are
/// cut and hashed again; the key is the key of a full write of the same bytes.
pub fn splice(
    cs: &ChunkStore,
    base: Option<&ObjectKey>,
    keep: u64,
    changed: &[std::ops::Range<u64>],
    new_len: u64,
    src: &mut dyn chunk_store::file::SpliceSource,
) -> std::io::Result<(ObjectKey, chunk_store::file::SpliceStats)> {
    chunk_store::file::splice(cs, base.map(to_id), keep, changed, new_len, src)
        .map(|(id, stats)| (to_key(id), stats))
        .map_err(std::io::Error::other)
}

/// Store `data` as one file content and return its key.
pub fn put_all(cs: &ChunkStore, data: &[u8]) -> std::io::Result<ObjectKey> {
    let mut s = Stream::default();
    s.push(cs, data)?;
    s.finish(cs)
}

/// The read size of [`put_reader`].
pub const READ_BUF: usize = 1 << 20;

/// Store all bytes of `r` as one file content, in reads of [`READ_BUF`]
/// bytes; return its key and length. The memory does not depend on the
/// length of the content. The key is the same as of [`put_all`] for the
/// same bytes.
pub fn put_reader(cs: &ChunkStore, r: &mut impl std::io::Read) -> std::io::Result<(ObjectKey, u64)> {
    let mut s = Stream::default();
    let mut buf = vec![0u8; READ_BUF];
    loop {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => s.push(cs, &buf[..n])?,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = s.len();
    Ok((s.finish(cs)?, len))
}

/// All bytes of the content `key`, or `None` if an object is missing or
/// damaged.
pub fn get_all(cs: &ChunkStore, key: &ObjectKey) -> Option<Vec<u8>> {
    let mut r = FileReader::open(cs, to_id(key)).ok()?;
    let n = r.len() as usize;
    r.read(cs, 0, n).ok()
}

/// A reader of one content; reads keep their node and chunk caches.
pub struct Reader(FileReader);

impl Reader {
    pub fn open(cs: &ChunkStore, key: &ObjectKey) -> std::io::Result<Self> {
        FileReader::open(cs, to_id(key)).map(Reader).map_err(std::io::Error::other)
    }

    pub fn key(&self) -> ObjectKey {
        to_key(self.0.key())
    }

    pub fn len(&self) -> u64 {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn read(&mut self, cs: &ChunkStore, offset: u64, size: usize) -> std::io::Result<Vec<u8>> {
        self.0.read(cs, offset, size).map_err(std::io::Error::other)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn compression_specs_parse_to_zstd_levels() {
        assert_eq!(parse_compression("none"), Ok(0));
        assert_eq!(parse_compression("zstd"), Ok(3));
        assert_eq!(parse_compression("zstd:19"), Ok(19));
        assert!(parse_compression("zstd:0").is_err());
        assert!(parse_compression("zstd:23").is_err());
        assert!(parse_compression("lz4").is_err());
    }

    #[test]
    fn dirty_bytes_parse_with_binary_suffixes() {
        assert_eq!(parse_dirty_bytes("64M"), Ok(67108864));
        assert_eq!(parse_dirty_bytes("4M"), Ok(4194304));
        assert_eq!(parse_dirty_bytes("1G"), Ok(1073741824));
        assert_eq!(parse_dirty_bytes("67108864"), Ok(67108864));
        assert_eq!(parse_dirty_bytes("4MiB"), parse_dirty_bytes("4M"));
        assert_eq!(parse_dirty_bytes("64m"), parse_dirty_bytes("64M"));
        assert_eq!(parse_dirty_bytes("4096K"), parse_dirty_bytes("4M"));
        assert_eq!(parse_dirty_bytes("4096kib"), Ok(4194304));
        assert_eq!(parse_dirty_bytes("1gib"), Ok(1073741824));
    }

    #[test]
    fn meta_cache_size_takes_any_size_above_zero() {
        assert_eq!(parse_meta_cache_bytes("64M"), Ok(64 << 20));
        assert_eq!(parse_meta_cache_bytes("1M"), Ok(1 << 20));
        assert_eq!(parse_meta_cache_bytes("1"), Ok(1));
        assert_eq!(parse_meta_cache_bytes("2gib"), Ok(2 << 30));
        for v in ["0", "0K", "1.5M", "64X", "", "-1", "99999999999G"] {
            assert!(parse_meta_cache_bytes(v).is_err(), "{v:?} is refused");
        }
    }

    #[test]
    fn dirty_bytes_refuse_bad_values() {
        for v in ["3M", "4194303"] {
            let err = parse_dirty_bytes(v).expect_err(v);
            assert!(err.contains("4M") && err.contains("4194304"), "{v}: the message names the minimum: {err}");
        }
        for v in ["0", "1.5M", "64X", "64MB", "", "M", "+4M", "-4M", " 4M", "99999999999G", "99999999999999999999999"] {
            assert!(parse_dirty_bytes(v).is_err(), "{v:?} is refused");
        }
    }

    /// Pseudo-random bytes (xorshift64): no FastCDC cut is at a fixed place.
    pub(crate) fn random_bytes(n: usize, mut seed: u64) -> Vec<u8> {
        (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect()
    }

    /// A reader gives the same key as `put_all` for the same bytes, also
    /// across chunk and read-buffer boundaries.
    #[test]
    fn put_reader_key_equals_put_all_key() {
        let d = tempfile::TempDir::new().unwrap();
        let cs = open(d.path()).unwrap();
        let max = chunk_store::CHUNK_MAX as usize;
        let cases: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![7],
            random_bytes(max, 1),
            random_bytes(2 * max + 1, 2),
            random_bytes(3 * READ_BUF + 12_345, 3),
        ];
        for data in cases {
            let (key, len) = put_reader(&cs, &mut data.as_slice()).unwrap();
            assert_eq!(len, data.len() as u64);
            assert_eq!(key, put_all(&cs, &data).unwrap(), "key differs for {} bytes", data.len());
            assert_eq!(get_all(&cs, &key).unwrap(), data);
        }
    }

    #[test]
    fn digest_and_id_convert_both_ways() {
        let id = chunk_store::ObjectHasher::id(&chunk_store::Blake3_256, b"abc");
        assert_eq!(to_id(&to_key(id)), id);
    }

    /// [New store]: a new store gets the header at its first open; a store
    /// with data and no header is refused by both opens, and no header is
    /// written.
    #[test]
    fn a_new_store_gets_the_header_and_data_with_no_header_is_refused() {
        let d = tempfile::TempDir::new().unwrap();
        let cs = open(d.path()).unwrap();
        let k = put_all(&cs, b"hello").unwrap();
        assert_eq!(get_all(&cs, &k).unwrap(), b"hello");
        drop(cs);
        let text = std::fs::read_to_string(d.path().join(FORMAT_FILE)).unwrap();
        let node = header::parse(d.path(), &text).unwrap().node().expect("a node line");
        assert_eq!(text, marker(node));
        std::fs::remove_file(d.path().join(FORMAT_FILE)).unwrap();
        for err in [open(d.path()).err(), open_read_only(d.path()).err()] {
            let err = err.expect("refused").to_string();
            assert!(err.contains("FORMAT is missing"), "{err}");
        }
        assert!(!d.path().join(FORMAT_FILE).exists(), "no header is written");
    }

    /// The free-space reader gives (available, total) for a real folder and
    /// `None` for a path that does not exist.
    #[test]
    fn fs_space_reads_a_folder_and_not_a_missing_path() {
        let d = tempfile::TempDir::new().unwrap();
        let (avail, total) = fs_space(d.path()).expect("a folder has a size");
        assert!(total > 0 && avail <= total, "{avail} of {total}");
        assert_eq!(fs_space(&d.path().join("missing")), None);
    }
}
