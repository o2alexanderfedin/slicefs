//! File content on the chunk store (docs/design/chunk-store.md).
//!
//! File data goes into the engine spaces of the store (`<store>/pack/` and the
//! others) through `chunk_store`: FastCDC chunks with tagged object IDs (a
//! hash tag + a 32-byte digest), a manifest tree, zstd. The metadata keeps a
//! file's content key as an `ObjectKey` (the same 33 bytes as an `ObjectId`).
//!
//! The format marker (`FORMAT`) also records the hash of the store: the hash
//! of the IDs of its objects, as a line `hash <name>`. A marker without that
//! line means blake3-256. A store has one hash for all its life; `slicefs
//! rehash` makes a copy with another one. A line `chunks <min> <avg> <max>`
//! records the chunk profile of the store; no such line means 4/8/32 KiB.
//! Every open gives both to the front (`chunk_store::Options`).
//! The metadata nodes are in the same chunk store (`metadata::store_io`).

use std::path::Path;
use std::sync::Arc;

use slicefs_traits::key::ObjectKey;
use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{hasher_names, ChunkProfile, ChunkStore, ObjectHasher, ReadOut, DEFAULT_HASHER};

/// Shared handle of the content store.
pub type Content = Arc<ChunkStore>;

/// The store header (`FORMAT`, its first line and the header of a new
/// store) is owned by `crate::header`.
pub use crate::header::{marker, FORMAT, FORMAT_FILE};
use crate::header::{self, Header, Want};
use crate::{Hashers, StoreOpener};

/// Refuse a path that is not an existing store (none of the directories `pack/`,
/// `name/` and `branch/` of the engine layout, and no FORMAT file of an old store).
/// The commands that write an existing store (gc and rehash)
/// call it before the header check, so that they make nothing on
/// such a path. `seed` and `mount` make new stores and do not call it.
///
/// The engine store of an S3 store comes from the factory of `app`.
pub fn require_store(app: &impl StoreOpener, store: &Path) -> Result<(), String> {
    if crate::store_spec::StoreSpec::is_s3(store) {
        // An S3 store has no folders: it is a store when it has a tag or a branch.
        return match header::has_data(app, store) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("store not found at {}: it has no tag and no branch", store.display())),
            Err(e) => Err(e.to_string()),
        };
    }
    // An old store has a FORMAT file: it is a store, and the header check says
    // that this SliceFS does not read it.
    if crate::backend::dir::looks_like_store(store) {
        return Ok(());
    }
    Err(format!("store not found at {}: no pack/, name/ or branch/ directory", store.display()))
}

/// The write hash that the header of `store` records: blake3-256 if there
/// is no header or no hash line. A name this build does not know is an
/// error.
pub fn write_hasher(app: &(impl StoreOpener + Hashers), store: &Path) -> std::io::Result<&'static dyn ObjectHasher> {
    let h = header::read_parsed(app, store)?;
    crate::open::hasher_of(app, store, h.as_ref())
}

/// The chunk profile of the parsed header `h`: the default profile
/// (4/8/32 KiB) if there is no header or no `chunks` line.
pub fn profile_of(h: Option<&Header>) -> ChunkProfile {
    h.and_then(Header::chunk_profile).unwrap_or(ChunkProfile::DEFAULT)
}

/// Check `want` (`--chunk-profile`, `None`: none given) against the profile
/// of the parsed header `h` of `store`. The profile of a store is fixed
/// when the store is made: another profile is an error, never a rewrite.
pub fn check_profile(store: &Path, h: Option<&Header>, want: Option<ChunkProfile>) -> std::io::Result<()> {
    let have = profile_of(h);
    match want {
        Some(want) if want != have => Err(std::io::Error::other(header::msg_profile_differs(store, have, want))),
        _ => Ok(()),
    }
}

/// Parse `--chunk-profile`: `MIN/AVG/MAX`, three whole numbers of KiB (for
/// example `16/64/256`) that [`ChunkProfile::new`] accepts. Refuses a sign,
/// a unit, a space, an empty part and an overflow of the byte size.
pub fn parse_chunk_profile(s: &str) -> Result<ChunkProfile, String> {
    let bad = || format!("invalid chunk profile {s:?}; use MIN/AVG/MAX in KiB, for example 16/64/256");
    let kib = |w: &str| {
        if w.is_empty() || !w.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        w.parse::<u32>().ok()?.checked_mul(1024)
    };
    let parts: Vec<&str> = s.split('/').collect();
    let [min, avg, max] = parts[..] else { return Err(bad()) };
    let (min, avg, max) = (kib(min).ok_or_else(bad)?, kib(avg).ok_or_else(bad)?, kib(max).ok_or_else(bad)?);
    ChunkProfile::new(min, avg, max).map_err(|reason| format!("chunk profile {s} KiB: {reason}"))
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

/// The refusals of `seed` options on an existing store: another salt
/// ([`check_salt`], M18) and another profile ([`check_profile`], M16), against
/// the header of `store` (no header: nothing to differ from). Writes nothing.
pub fn check_seed_options(app: &impl StoreOpener, store: &Path, profile: Option<ChunkProfile>, salt: Option<SaltOpt>) -> std::io::Result<()> {
    let existing = header::read_parsed(app, store)?;
    if let Some(want) = salt {
        check_salt(store, existing.as_ref(), want)?;
    }
    check_profile(store, existing.as_ref(), profile)
}

/// Parse `--hash`: the name of a hasher of the default list
/// (`chunk_store::hashers()`; a clap parser has no `App`).
pub fn parse_hash(s: &str) -> Result<String, String> {
    chunk_store::hashers()
        .iter()
        .find(|h| h.name() == s)
        .map(|h| h.name().to_string())
        .ok_or_else(|| format!("unknown hash {s:?}; known: {}", hasher_names()))
}

/// Check `name` (if given) against the hash of `store` (`--hash`). A new
/// store gets it; an existing store has one hash for all its life, so another
/// hash is refused (see [`check_write`]). Call before the store opens. The
/// reads and the header write of the store and the hashers come from `app`.
pub fn select_hash(app: &(impl StoreOpener + Hashers), store: &Path, name: Option<&str>) -> std::io::Result<()> {
    if name.is_none() {
        return Ok(());
    }
    if let Some(line) = check_write_full(app, store, name, None, None, &[])? {
        println!("{line}");
    }
    Ok(())
}

/// The header check of a command that writes (`Want::Write`), with the
/// write hash `name` of `--hash` (`None`: keep the recorded one) and the
/// default chunk profile for a new store: [`check_write_with`] with no
/// `--chunk-profile`.
pub fn check_write(app: &(impl StoreOpener + Hashers), store: &Path, name: Option<&str>) -> std::io::Result<Option<String>> {
    check_write_with(app, store, name, None)
}

/// The header check of a command that writes (`Want::Write`), with the
/// write hash `name` of `--hash` (`None`: keep the recorded one) and the
/// chunk profile `profile` of `--chunk-profile` (`None`: the recorded one,
/// the default for a new store). A store that this build may not write is
/// refused. A new store gets the hash and the profile in its first header
/// write. A hash that needs a flag ([`header::hash_flag`]: SHA-256) gets it
/// in the same header write, so the flag is on disk before the first object
/// of that hash. The header of an existing store is never rewritten: another
/// profile ([`check_profile`]) or another hash is refused. A store has one
/// hash for all its life; `slicefs rehash` copies it to a new store with
/// another hash. Returns `None` when there is no line to print.
pub fn check_write_with(app: &(impl StoreOpener + Hashers), store: &Path, name: Option<&str>, profile: Option<ChunkProfile>) -> std::io::Result<Option<String>> {
    check_write_with_salt(app, store, name, profile, None)
}

/// [`check_write_with`] with `salt`, the boundary salt of
/// `--boundary-salt` (`None`: keep the recorded one, no salt for a new
/// store). A new store records it in its first header write. On an existing
/// store any salt option is checked first and refused unless it is the
/// recorded value ([`check_salt`], M18); nothing is written before that
/// check.
pub fn check_write_with_salt(
    app: &(impl StoreOpener + Hashers),
    store: &Path,
    name: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<SaltOpt>,
) -> std::io::Result<Option<String>> {
    check_write_full(app, store, name, profile, salt, &[])
}

/// [`check_write_with_salt`], where a new store also gets the header lines
/// `lines` (see [`header::check_with_lines`]; the hidden `--format-line` of
/// `seed`). On an existing store the lines are not used.
pub fn check_write_full(
    app: &(impl StoreOpener + Hashers),
    store: &Path,
    name: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<SaltOpt>,
    lines: &[String],
) -> std::io::Result<Option<String>> {
    // The name first, so that an unknown name makes nothing; a new store
    // gets the new hash and profile in its first header write.
    let new = match name {
        Some(n) => Some(app.hasher_by_name(n).ok_or_else(|| std::io::Error::other(format!("unknown hash {n:?}; known: {}", hasher_names())))?),
        None => None,
    };
    // The salt next: an existing header refuses another salt before any
    // write; a new store gets random bytes now, so a failed read of the
    // random source makes nothing.
    let new_salt = match salt {
        None => None,
        Some(want) => {
            let existing = header::read_parsed(app, store)?;
            check_salt(store, existing.as_ref(), want)?;
            Some(match want {
                SaltOpt::Random => random_salt()?,
                SaltOpt::Value(v) => v,
            })
        }
    };
    let opened = header::check_with_lines(app, store, Want::Write, new.unwrap_or(DEFAULT_HASHER), profile.unwrap_or(ChunkProfile::DEFAULT), new_salt, lines)?;
    check_profile(store, opened.header.as_ref(), profile)?;
    // A header that a parallel create installed after the read above.
    if let Some(v) = new_salt {
        check_salt(store, opened.header.as_ref(), SaltOpt::Value(v))?;
    }
    let Some(new) = new else { return Ok(None) };
    let h = opened.header.ok_or_else(|| std::io::Error::other(format!("{}: the tag sys/format is missing after its write", store.display())))?;
    let current = crate::open::hasher_of(app, store, Some(&h))?;
    if current.name() == new.name() {
        return Ok(None);
    }
    // One store has one hash for all its life: the engine checks every object
    // with the hash of the store. `slicefs rehash` makes a copy with another
    // hash.
    Err(std::io::Error::other(header::msg_hash_differs(store, current.name(), new.name())))
}

/// Check that the header of `store` has the flag that `hasher` needs
/// ([`header::hash_flag`]: SHA-256): the flag must be on disk before the first
/// object of `hasher`. Returns `false`: the header has the flag, or `hasher`
/// needs none. A header is a create-once tag and is never rewritten, so a
/// header that lacks the flag is an error: make a new store (`slicefs rehash`
/// writes the copy with the flag from its first header).
pub fn ensure_hash_flag(app: &impl StoreOpener, store: &Path, hasher: &dyn ObjectHasher) -> std::io::Result<bool> {
    let opened = header::check(app, store, Want::Write)?;
    let h = opened.header.ok_or_else(|| std::io::Error::other(format!("{}: the tag sys/format is missing after its write", store.display())))?;
    match header::hash_flag(hasher) {
        Some(f) if !h.flags().any(|g| g.name == f.name) => Err(std::io::Error::other(format!(
            "{} has no feature {} in its header, and a header is never rewritten: copy the store with `slicefs rehash --to {}`",
            store.display(),
            f.name,
            hasher.name()
        ))),
        _ => Ok(false),
    }
}

/// The temp files of `slicefs rehash` (`<store>/rehash-tmp`): the
/// old-to-new map. A writable open removes what
/// a crash left. It is not under `gc-tmp`, which a second open in one
/// process would remove.
pub const REHASH_TMP_DIR: &str = "rehash-tmp";

/// The folder of the temp files of a rehash into `store`: `rehash-tmp` in the
/// store directory, and for an S3 store (it has no directory) in `home`, the
/// folder of the store in `--local-dir` ([`HostPlaces::journal_dir`]).
pub(crate) fn rehash_tmp_dir_in(store: &Path, home: &Path) -> std::path::PathBuf {
    if crate::store_spec::StoreSpec::is_s3(store) {
        return home.join(REHASH_TMP_DIR);
    }
    store.join(REHASH_TMP_DIR)
}

// The opens of a store are in `crate::open`: each one takes the `App`.

/// The zstd level of new objects when the command gives none: the level that
/// the old store used, and the default of `--compression` (`zstd:3`). The front
/// has the engine default, level 1.
pub const DEFAULT_ZSTD_LEVEL: i32 = 3;

/// The directory of this machine that holds the write log (the journal of the
/// branch) when `--local-dir` gives none: `local` in the store directory. An
/// S3 store has no directory and needs `--local-dir`; a command without it
/// was refused before, and the path here is one that no command uses.
pub fn default_local_dir(store: &Path) -> std::path::PathBuf {
    if crate::store_spec::StoreSpec::is_s3(store) {
        return std::path::PathBuf::from("/nonexistent/slicefs-local-dir-is-required");
    }
    store.join("local")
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

    /// Up to `size` bytes from `offset` in one `Vec`: [`Reader::read_into`]
    /// in windows of at most 1 MiB, so the batch of one window holds at most
    /// 1 MiB plus two chunks and 64 KiB of gap bytes (see
    /// `chunk_store::file::FileReader::read_into`).
    pub fn read(&mut self, cs: &ChunkStore, offset: u64, size: usize) -> std::io::Result<Vec<u8>> {
        self.0.read(cs, offset, size).map_err(std::io::Error::other)
    }

    /// Up to `size` bytes from `offset` (fewer at the end of the content) as
    /// slices of pooled buffers: one walk of the cursor and one batched
    /// fetch. `size` is cut to [`READ_INTO_MAX`], so one call never holds
    /// more than that plus two chunks and 64 KiB of gap bytes (and the
    /// decoded bytes of compressed chunks), whatever the caller asks.
    pub fn read_into(&mut self, cs: &ChunkStore, offset: u64, size: usize) -> std::io::Result<ReadOut> {
        self.0.read_into(cs, offset, size.min(READ_INTO_MAX)).map_err(std::io::Error::other)
    }

    /// A reader of the same content for a READ that runs while another READ
    /// holds this one: it shares the cursor path and the node cache (no node
    /// is loaded again) and the decoded-chunk slot, so a chunk that one of
    /// them fetched and checked is a hit for the other.
    pub fn fork(&self) -> Reader {
        Reader(self.0.fork())
    }

    /// This reader with the decoded-chunk slot `slot` in place of its own:
    /// the readers of one inode share one slot (one entry of the global
    /// slot cap of the store buffers).
    pub fn with_slot(self, slot: Arc<storage_engine::SlotOwner>) -> Reader {
        Reader(self.0.with_slot(slot))
    }
}

/// The most bytes of one [`Reader::read_into`]: the largest FUSE message of
/// the vendored fuser (16 MiB, as `tar::mount::READ_MAX`). The kernel asks
/// for less (its `max_read`, 128 KiB to 1 MiB), so this cut never makes a
/// short READ before the end of the file; it only bounds the memory of a
/// call whose size is not real.
pub const READ_INTO_MAX: usize = 16 << 20;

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

    #[test]
    fn parse_chunk_profile_takes_whole_kib() {
        assert_eq!(parse_chunk_profile("16/64/256"), Ok(ChunkProfile::new(16384, 65536, 262144).unwrap()));
        assert_eq!(parse_chunk_profile("4/8/32"), Ok(ChunkProfile::DEFAULT));
        for v in ["8/32/128", "32/128/512", "64/256/1024", "1024/4096/16384"] {
            assert!(parse_chunk_profile(v).is_ok(), "{v}");
        }
    }

    #[test]
    fn parse_chunk_profile_refuses_bad_values() {
        for v in [
            "16/64",
            "16/64/256/1024",
            "16k/64/256",
            "+16/64/256",
            "-16/64/256",
            " 16/64/256",
            "16//256",
            "12/24/48",
            "64/16/256",
            "0/8/32",
            "1/2/32768",
            "4194304/8388608/16777216",
            "4096/16384/32768",
        ] {
            assert!(parse_chunk_profile(v).is_err(), "{v:?} is refused");
        }
        let err = parse_chunk_profile("16/64").unwrap_err();
        assert!(err.contains("MIN/AVG/MAX"), "{err}");
    }

    /// A refused profile is named once, in KiB as typed, with the reason.
    #[test]
    fn a_refused_profile_is_named_once_in_kib() {
        for (v, reason) in [
            ("12/24/48", "each size must be a power of two"),
            ("64/16/256", "min < avg < max"),
            ("4096/16384/32768", "16384 KiB (16 MiB)"),
        ] {
            let err = parse_chunk_profile(v).unwrap_err();
            assert_eq!(err.matches("chunk profile").count(), 1, "{err}");
            assert!(err.starts_with(&format!("chunk profile {v} KiB: ")), "{err}");
            assert!(err.contains(reason) && !err.contains("bytes"), "{err}");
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
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::TempDir::new().unwrap();
        let cs = crate::open::open(&app, d.path()).unwrap();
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

    /// `read_into` gives the bytes of `read`, also at the end and past it;
    /// a fork reads the same bytes; a size above `READ_INTO_MAX` is cut.
    #[test]
    fn read_into_and_fork_give_the_bytes_of_read() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::TempDir::new().unwrap();
        let cs = crate::open::open(&app, d.path()).unwrap();
        // Random bytes, then zeros (zero chunks are cheap) past READ_INTO_MAX.
        let mut data = random_bytes(400_001, 11);
        data.resize(READ_INTO_MAX + 300_001, 0);
        let key = put_all(&cs, &data).unwrap();
        let mut r = Reader::open(&cs, &key).unwrap();
        let n = data.len() as u64;
        for (o, size) in [(0, 4096), (77_777, 131_072), (350_000, 131_072), (n - 10, 4096), (n, 10), (n + 5, 10)] {
            let want = r.read(&cs, o, size).unwrap();
            assert_eq!(r.read_into(&cs, o, size).unwrap().to_vec(), want, "read_into at {o}");
            let mut f = r.fork();
            assert_eq!((f.key(), f.len()), (r.key(), r.len()));
            assert_eq!(f.read_into(&cs, o, size).unwrap().to_vec(), want, "fork at {o}");
        }
        let all = r.read_into(&cs, 0, data.len()).unwrap();
        assert_eq!(all.len(), READ_INTO_MAX, "the size is cut to READ_INTO_MAX");
        assert!(all.to_vec() == data[..READ_INTO_MAX]);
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
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::TempDir::new().unwrap();
        let cs = crate::open::open(&app, d.path()).unwrap();
        let k = put_all(&cs, b"hello").unwrap();
        assert_eq!(get_all(&cs, &k).unwrap(), b"hello");
        cs.sync().unwrap();
        drop(cs);
        let text = header::read(&app, d.path()).unwrap().unwrap();
        let node = header::parse(d.path(), &text).unwrap().node().expect("a node line");
        assert_eq!(text, marker(DEFAULT_HASHER, node));
        assert!(!d.path().join(FORMAT_FILE).exists(), "there is no FORMAT file");
        // Data with no header: the tags are gone, and a branch is there.
        std::fs::remove_dir_all(d.path().join("name")).unwrap();
        let engine = chunk_store::engine::dir_store(d.path()).unwrap();
        storage_engine::Writer::open_branch_new(&engine, "b", &mut |_, _| Ok(())).unwrap().close().unwrap();
        for err in [crate::open::open(&app, d.path()).err(), crate::open::open_read_only(&app, d.path()).err()] {
            let err = err.expect("refused").to_string();
            assert!(err.contains("sys/format is missing"), "{err}");
        }
        assert!(header::read(&app, d.path()).unwrap().is_none(), "no header is written");
    }
}
