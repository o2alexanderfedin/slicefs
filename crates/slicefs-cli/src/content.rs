//! File content on the chunk store (docs/design/chunk-store.md, step 2).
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
//! The metadata nodes are in the same chunk store (`metadata::store_io`,
//! step 3).

use std::path::Path;
use std::sync::Arc;

use slicefs_traits::key::ObjectKey;
use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{hasher_by_name, hasher_names, ChunkProfile, ChunkStore, ObjectHasher, Options, DEFAULT_HASHER};

/// Shared handle of the content store.
pub type Content = Arc<ChunkStore>;

/// The store header (`FORMAT`, its first line and the header of a new
/// store) is owned by `crate::header`.
pub use crate::header::{marker, FORMAT, FORMAT_FILE};
use crate::header::{self, Header, Want};
use slicefs::{HostPlaces, OpenMode, StoreOpener};

/// Refuse a path that is not an existing store (none of the directories `pack/`,
/// `name/` and `branch/` of the engine layout, and no FORMAT file of an old store).
/// The commands that write an existing store (gc and rehash)
/// call it before the header check, so that they make nothing on
/// such a path. `seed` and `mount` make new stores and do not call it.
pub fn require_store(store: &Path) -> Result<(), String> {
    require_store_in(&crate::compose::current().map_err(|e| e.to_string())?, store)
}

/// [`require_store`], with the engine store of an S3 store from the factory of `app`.
pub fn require_store_in(app: &impl StoreOpener, store: &Path) -> Result<(), String> {
    if crate::store_spec::StoreSpec::is_s3(store) {
        // An S3 store has no folders: it is a store when it has a tag or a branch.
        return match header::has_data_in(app, store) {
            Ok(true) => Ok(()),
            Ok(false) => Err(format!("store not found at {}: it has no tag and no branch", store.display())),
            Err(e) => Err(e.to_string()),
        };
    }
    // An old store has a FORMAT file: it is a store, and the header check says
    // that this SliceFS does not read it.
    if ["pack", "name", "branch"].iter().any(|d| store.join(d).is_dir()) || store.join(FORMAT_FILE).is_file() {
        return Ok(());
    }
    Err(format!("store not found at {}: no pack/, name/ or branch/ directory", store.display()))
}

/// The write hash that the header of `store` records: blake3-256 if there
/// is no header or no hash line. A name this build does not know is an
/// error.
pub fn write_hasher(store: &Path) -> std::io::Result<&'static dyn ObjectHasher> {
    let h = header::read_parsed(store)?;
    hasher_of(store, h.as_ref())
}

/// The write hash of the parsed header `h` of `store` (see [`write_hasher`]).
fn hasher_of(store: &Path, h: Option<&Header>) -> std::io::Result<&'static dyn ObjectHasher> {
    let Some(name) = h.and_then(Header::hash) else { return Ok(DEFAULT_HASHER) };
    hasher_by_name(name).ok_or_else(|| {
        std::io::Error::other(format!(
            "{} records the write hash {name:?}, which this SliceFS does not know (known: {})",
            store.display(),
            hasher_names()
        ))
    })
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
pub fn check_seed_options(store: &Path, profile: Option<ChunkProfile>, salt: Option<SaltOpt>) -> std::io::Result<()> {
    let existing = header::read_parsed(store)?;
    if let Some(want) = salt {
        check_salt(store, existing.as_ref(), want)?;
    }
    check_profile(store, existing.as_ref(), profile)
}

/// Parse `--hash`: the name of a known hasher.
pub fn parse_hash(s: &str) -> Result<String, String> {
    hasher_by_name(s)
        .map(|h| h.name().to_string())
        .ok_or_else(|| format!("unknown hash {s:?}; known: {}", hasher_names()))
}

/// Check `name` (if given) against the hash of `store` (`--hash`). A new
/// store gets it; an existing store has one hash for all its life, so another
/// hash is refused (see [`check_write`]). Call before the store opens.
pub fn select_hash(store: &Path, name: Option<&str>) -> std::io::Result<()> {
    if name.is_none() {
        return Ok(());
    }
    if let Some(line) = check_write(store, name)? {
        println!("{line}");
    }
    Ok(())
}

/// The header check of a command that writes (`Want::Write`), with the
/// write hash `name` of `--hash` (`None`: keep the recorded one) and the
/// default chunk profile for a new store: [`check_write_with`] with no
/// `--chunk-profile`.
pub fn check_write(store: &Path, name: Option<&str>) -> std::io::Result<Option<String>> {
    check_write_with(store, name, None)
}

/// The header check of a command that writes (`Want::Write`), with the
/// write hash `name` of `--hash` (`None`: keep the recorded one) and the
/// chunk profile `profile` of `--chunk-profile` (`None`: the recorded one,
/// the default for a new store). A store that this build may not write is
/// refused, and is never rewritten. A new store gets the hash and the
/// profile in its first header write. On an existing store, another
/// profile is refused before any rewrite ([`check_profile`]). The hash is
/// recorded in the header, and the line to print is returned when it
/// changes the hash of an existing store. The rewrite changes only the hash
/// line (it is line 2 when there was none); every other line stays in its
/// order. A hash that needs a flag ([`header::hash_flag`]: SHA-256) gets it
/// at the end of the lines in the same header write, so the flag is on disk
/// before the first object of that hash. The flag stays when the hash
/// changes back.
pub fn check_write_with(store: &Path, name: Option<&str>, profile: Option<ChunkProfile>) -> std::io::Result<Option<String>> {
    check_write_with_salt(store, name, profile, None)
}

/// [`check_write_with`] with `salt`, the boundary salt of
/// `--boundary-salt` (`None`: keep the recorded one, no salt for a new
/// store). A new store records it in its first header write. On an existing
/// store any salt option is checked first and refused unless it is the
/// recorded value ([`check_salt`], M18); nothing is written before that
/// check.
pub fn check_write_with_salt(store: &Path, name: Option<&str>, profile: Option<ChunkProfile>, salt: Option<SaltOpt>) -> std::io::Result<Option<String>> {
    check_write_full(store, name, profile, salt, &[])
}

/// [`check_write_with_salt`], where a new store also gets the header lines
/// `lines` (see [`header::check_with_lines`]; the hidden `--format-line` of
/// `seed`). On an existing store the lines are not used.
pub fn check_write_full(
    store: &Path,
    name: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<SaltOpt>,
    lines: &[String],
) -> std::io::Result<Option<String>> {
    // The name first, so that an unknown name makes nothing; a new store
    // gets the new hash and profile in its first header write.
    let new = match name {
        Some(n) => Some(hasher_by_name(n).ok_or_else(|| std::io::Error::other(parse_hash(n).unwrap_err()))?),
        None => None,
    };
    // The salt next: an existing header refuses another salt before any
    // write; a new store gets random bytes now, so a failed read of the
    // random source makes nothing.
    let new_salt = match salt {
        None => None,
        Some(want) => {
            let existing = header::read_parsed(store)?;
            check_salt(store, existing.as_ref(), want)?;
            Some(match want {
                SaltOpt::Random => random_salt()?,
                SaltOpt::Value(v) => v,
            })
        }
    };
    let opened = header::check_with_lines(store, Want::Write, new.unwrap_or(DEFAULT_HASHER), profile.unwrap_or(ChunkProfile::DEFAULT), new_salt, lines)?;
    check_profile(store, opened.header.as_ref(), profile)?;
    // A header that a parallel create installed after the read above.
    if let Some(v) = new_salt {
        check_salt(store, opened.header.as_ref(), SaltOpt::Value(v))?;
    }
    let Some(new) = new else { return Ok(None) };
    let h = opened.header.ok_or_else(|| std::io::Error::other(format!("{}: the tag sys/format is missing after its write", store.display())))?;
    let current = hasher_of(store, Some(&h))?;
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
pub fn ensure_hash_flag(store: &Path, hasher: &dyn ObjectHasher) -> std::io::Result<bool> {
    let opened = header::check(store, Want::Write)?;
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

/// The available and total bytes of the file system that holds `path`
/// (`statvfs`); `None` on an error or a file system that reports no blocks
/// (some do on macOS). The temp space check of the sorters of the chunk
/// store, which `slicefs scrub` uses.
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

/// The temp files of `slicefs rehash` (`<store>/rehash-tmp`): the
/// old-to-new map and the refcount sort files. A writable open removes what
/// a crash left. It is not under `gc-tmp`, which a second open in one
/// process would remove.
pub const REHASH_TMP_DIR: &str = "rehash-tmp";

/// The folder of the temp files of a rehash into `store`: `rehash-tmp` in the
/// store directory, and for an S3 store (it has no directory) in the folder of
/// the store in `--local-dir` ([`crate::store_spec::store_home_in`]).
pub fn rehash_tmp_dir(store: &Path) -> std::path::PathBuf {
    rehash_tmp_dir_in(store, &crate::store_spec::local_home(store))
}

/// [`rehash_tmp_dir`] with the home of this machine given.
pub(crate) fn rehash_tmp_dir_in(store: &Path, home: &Path) -> std::path::PathBuf {
    if crate::store_spec::StoreSpec::is_s3(store) {
        return home.join(REHASH_TMP_DIR);
    }
    store.join(REHASH_TMP_DIR)
}

/// Remove `<store>/rehash-tmp` with all its files; no such directory is no
/// error.
pub fn remove_rehash_tmp(store: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(rehash_tmp_dir(store)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Open the content store of `store` to write. The header check comes
/// first (`Want::Write`): a new store gets its header durably before the
/// chunk store makes `packs/`; a store that this build may not write is
/// refused. The temp files of a crashed rehash are removed.
pub fn open(store: &Path) -> std::io::Result<Content> {
    open_inner(store, None)
}

/// [`open`], but new objects use `hasher`, not the write hash of the
/// header (step 3 of `slicefs rehash`). The header does not change.
pub fn open_with_hasher(store: &Path, hasher: &'static dyn ObjectHasher) -> std::io::Result<Content> {
    open_inner(store, Some(hasher))
}

/// The options of the front for a store: its hash and its chunk profile come
/// from the header (no header: blake3-256 and 4/8/32 KiB).
/// The zstd level of new objects when the command gives none: the level that
/// the old store used, and the default of `--compression` (`zstd:3`). The front
/// has the engine default, level 1.
pub const DEFAULT_ZSTD_LEVEL: i32 = 3;

fn front_options(hasher: &'static dyn ObjectHasher, header: Option<&Header>, read_only: bool) -> Options {
    Options { hasher, profile: profile_of(header), read_only, zstd_level: DEFAULT_ZSTD_LEVEL, ..metadata::refs::options() }
}

/// Open the new store of a rehash copy to write (`slicefs rehash SRC DST`),
/// on the branch `branch` (its journal is in `local`, else `local` of the
/// store). The header is the one of [`header::check_copy_target`], which does
/// not refuse a copy that is not done. New objects use the write hash and the
/// chunk profile of that header. The branch is opened first (its lease and its
/// journal lock are the fence of a second run of rehash into the same store, which
/// gets `BranchBusy`); then the temp files of a crashed copy are removed.
pub fn open_copy_target(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
) -> std::io::Result<(Content, Arc<storage_engine::BranchLog>)> {
    let header = header::check_copy_target(store)?;
    let hasher = hasher_of(store, Some(&header))?;
    let opts = front_options(hasher, Some(&header), false);
    let mut es = ChunkStore::prepare(crate::store_spec::engine_store(store)?, &opts).map_err(std::io::Error::other)?;
    let ids = crate::lease::host_ids(store, &machine_dir(store, local))?;
    es.lease_home = lease_home(store, Some(&header), Some(ids.clone()));
    let local = journal_dir(store, local);
    // The copy has its own node id, so its leases have a proof of their own.
    let take = storage_engine::OpenOptions { store_id: header.node(), ..storage_engine::OpenOptions::default() };
    let (writer, log) = storage_engine::BranchLog::open_with(&es, branch, &storage_engine::DirHome::with_ids(&local, ids), &take).map_err(|e| branch_error(branch, e))?;
    // The lease is held: no other run of rehash writes this store, so the temp
    // files of the copy are stale.
    remove_rehash_tmp(store)?;
    let cs = ChunkStore::on_branch(es, writer, opts).map_err(std::io::Error::other)?;
    Ok((Arc::new(cs), Arc::new(log)))
}

/// [`open`], with the boundary salt of the header that the open parsed
/// (no second header read).
fn open_with_salt(store: &Path, zstd_level: Option<i32>) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    open_parsed(store, None, zstd_level)
}

fn open_inner(store: &Path, hasher: Option<&'static dyn ObjectHasher>) -> std::io::Result<Content> {
    open_parsed(store, hasher, None).map(|(cs, _)| cs)
}

fn open_parsed(store: &Path, hasher: Option<&'static dyn ObjectHasher>, zstd_level: Option<i32>) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    open_parsed_with(store, hasher, zstd_level, true)
}

/// [`open_parsed`]; with `decide` false the flags of the header are not decided
/// (`seed` writes the store that it made, with the lines that it was given).
fn open_parsed_with(
    store: &Path,
    hasher: Option<&'static dyn ObjectHasher>,
    zstd_level: Option<i32>,
    decide: bool,
) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    let header = if decide { header::check(store, Want::Write)?.header } else { header::read_parsed(store)? };
    let salt = header.as_ref().and_then(Header::boundary_salt);
    let hasher = match hasher {
        Some(h) => h,
        None => hasher_of(store, header.as_ref())?,
    };
    remove_rehash_tmp(store)?;
    let mut opts = front_options(hasher, header.as_ref(), false);
    if let Some(level) = zstd_level {
        opts.zstd_level = level;
    }
    let es = engine_store_with(store, header.as_ref())?;
    let cs = crate::store_spec::open_chunk_store_on(es, opts).map_err(std::io::Error::other)?;
    Ok((Arc::new(cs), salt))
}

/// The directory of this machine that holds the write log (the journal of the
/// branch) when `--local-dir` gives none: `local` in the store directory.
pub fn default_local_dir(store: &Path) -> std::path::PathBuf {
    if crate::store_spec::StoreSpec::is_s3(store) {
        // An S3 store has no directory: `--local-dir` is the home (a command
        // without it was refused before this call).
        return crate::store_spec::local_home(store);
    }
    store.join("local")
}

/// The journal folder of the branches of `store` on this machine: the folder
/// of the store ([`crate::store_spec::store_home_in`]) in `local` (the
/// argument, a `--local-dir`), else in `--local-dir`, else
/// [`default_local_dir`]. Every open, read and replay of a journal of the store
/// takes its folder from here: a journal that one path reads in another
/// folder than the open wrote counts no record and replays nothing.
pub fn journal_dir(store: &Path, local: Option<&Path>) -> std::path::PathBuf {
    match local.map(Path::to_path_buf).or_else(crate::host::selected_local) {
        Some(local) => crate::store_spec::store_home_in(store, &local),
        None => default_local_dir(store),
    }
}

/// The whole folder of this machine that holds the journals: `local` (the
/// argument), else `--local-dir`, else [`default_local_dir`]. The machine id
/// file must be outside all of it, not only outside the folder of this store
/// ([`journal_dir`]): a copy of `--local-dir` must not carry the id.
fn machine_dir(store: &Path, local: Option<&Path>) -> std::path::PathBuf {
    local.map(Path::to_path_buf).or_else(crate::host::selected_local).unwrap_or_else(|| default_local_dir(store))
}

/// The lock files of this machine that prove the holds, the writers of tags and
/// the branch writers with no journal of `store` (`Store::lease_home`), in its
/// journal folder: a lease
/// of a process that was killed is then ended at once by a collector of this
/// machine, not after `expire`. `None` (the leases have no proof, as before)
/// when the header has no node id or the host ids do not read.
fn lease_home(store: &Path, header: Option<&Header>, ids: Option<storage_engine::HostIds>) -> Option<Arc<storage_engine::liveness::LeaseHome>> {
    let node = header?.node()?;
    let ids = match ids {
        Some(ids) => ids,
        None => crate::lease::host_ids(store, &machine_dir(store, None)).ok()?,
    };
    Some(Arc::new(storage_engine::liveness::LeaseHome::new(&journal_dir(store, None), ids, node)))
}

/// The engine store of `store` with the lease home of this machine ([`lease_home`]).
fn engine_store_with(store: &Path, header: Option<&Header>) -> std::io::Result<storage_engine::Store> {
    let mut es = crate::store_spec::engine_store(store)?;
    es.lease_home = lease_home(store, header, None);
    Ok(es)
}

/// The text of an engine error of a branch open.
fn branch_error(branch: &str, e: storage_engine::Error) -> std::io::Error {
    match e {
        storage_engine::Error::BranchBusy => std::io::Error::other(crate::lease::busy_text(branch)),
        e => std::io::Error::other(chunk_store::engine::map_err(e)),
    }
}

/// What a writable open of one branch gives: the front, the journal of the
/// branch on this machine, and the boundary salt of the header.
pub struct BranchOpen {
    pub content: Content,
    pub log: Arc<storage_engine::BranchLog>,
    pub salt: Option<[u8; 32]>,
}

/// Opens the branch `branch` for writing, with its journal in `local` (default:
/// [`default_local_dir`]). The branch is made when it is not there; its head
/// is [`ChunkStore::branch_head`]. `decide` is as in [`open_parsed_with`].
/// Every later write of the front goes to this branch, and a commit goes
/// through `ChunkStore::commit_branch`. The caller replays the journal.
pub fn open_branch(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    decide: bool,
    take: &storage_engine::OpenOptions,
) -> std::io::Result<BranchOpen> {
    open_branch_timed(store, branch, local, zstd_level, decide, take, &crate::lease::LeaseSetup::default())
}

/// [`open_branch`], with the lease times of `lease` (a test sets short ones).
pub fn open_branch_timed(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    decide: bool,
    take: &storage_engine::OpenOptions,
    lease: &crate::lease::LeaseSetup,
) -> std::io::Result<BranchOpen> {
    let header = if decide { header::check(store, Want::Write)?.header } else { header::read_parsed(store)? };
    let salt = header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(store, header.as_ref())?;
    remove_rehash_tmp(store)?;
    let mut opts = front_options(hasher, header.as_ref(), false);
    if let Some(level) = zstd_level {
        opts.zstd_level = level;
    }
    // The writer is made from the store of the front, so it has the hash, the
    // sizes of the profile and the level of the store.
    let mut es = ChunkStore::prepare(crate::store_spec::engine_store(store)?, &opts).map_err(std::io::Error::other)?;
    lease.apply(&mut es.t);
    let machine = machine_dir(store, local);
    let local = journal_dir(store, local);
    // The proof of a lease is salted with the id of the store (row 3 when it has none).
    let take = storage_engine::OpenOptions { store_id: take.store_id.or_else(|| header.as_ref().and_then(Header::node)), ..take.clone() };
    let system = lease.host_ids.clone().unwrap_or_else(storage_engine::HostIds::system);
    let file = lease.machine_id_file.clone().or_else(crate::host::machine_id_file);
    let ids = crate::lease::host_ids_from(system, file.as_deref(), store, &machine)?;
    if let Some(node) = header.as_ref().and_then(Header::node) {
        es.lease_home = Some(Arc::new(storage_engine::liveness::LeaseHome::new(&local, ids.clone(), node)));
    }
    let (writer, log) = storage_engine::BranchLog::open_with(&es, branch, &storage_engine::DirHome::with_ids(&local, ids), &take).map_err(|e| branch_error(branch, e))?;
    let cs = ChunkStore::on_branch(es, writer, opts).map_err(std::io::Error::other)?;
    Ok(BranchOpen { content: Arc::new(cs), log: Arc::new(log), salt })
}

/// The node store of the branch `branch`, for writing (see [`open_branch`]).
/// A wait for a dead writer prints its progress on stderr.
pub fn store_io_on_branch(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
) -> std::io::Result<(metadata::store_io::StoreIo, Arc<storage_engine::BranchLog>)> {
    store_io_on_branch_with(store, branch, local, zstd_level, &crate::lease::LeaseSetup::default(), false)
}

/// [`store_io_on_branch`], with the lease setup of the caller: its times, its
/// printer, and `force` (`--force-takeover`: take the branch at once).
pub fn store_io_on_branch_with(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    lease: &crate::lease::LeaseSetup,
    force: bool,
) -> std::io::Result<(metadata::store_io::StoreIo, Arc<storage_engine::BranchLog>)> {
    let o = open_branch_timed(store, branch, local, zstd_level, true, &lease.open_options(force), lease)?;
    Ok((metadata::store_io::StoreIo::new(store, o.content).with_tree_salt(o.salt), o.log))
}

/// [`store_io_on_branch`] for `seed`: the flags of the header are not decided
/// (see [`store_io_unchecked`]).
pub fn store_io_on_branch_unchecked(
    store: &Path,
    branch: &str,
    local: Option<&Path>,
) -> std::io::Result<(metadata::store_io::StoreIo, Arc<storage_engine::BranchLog>)> {
    let o = open_branch(store, branch, local, None, false, &storage_engine::OpenOptions::default())?;
    Ok((metadata::store_io::StoreIo::new(store, o.content).with_tree_salt(o.salt), o.log))
}

/// The engine store that a collector uses (`slicefs gc` and the collector
/// thread of a mount): the hash and the chunk profile of the header give the
/// hash and the sizes (a store with 16 MiB chunks needs the big sizes for the
/// copies of a round), `lease` gives the times. It takes no lock and opens no
/// writer: [`storage_engine::collect`] opens its own. The caller decided
/// about the header flags before (`header::check`).
pub fn collector_store(store: &Path, lease: &crate::lease::LeaseSetup) -> std::io::Result<storage_engine::Store> {
    let header = header::read_parsed(store)?;
    let hasher = hasher_of(store, header.as_ref())?;
    let opts = front_options(hasher, header.as_ref(), false);
    let mut es = ChunkStore::prepare(engine_store_with(store, header.as_ref())?, &opts).map_err(std::io::Error::other)?;
    lease.apply(&mut es.t);
    Ok(es)
}

/// The refs of `store` as the engine has them (`metadata::names::RefMap`). The
/// header check comes first: `Want::Write` for a command that makes or deletes
/// a ref (a store that this build may not write is refused), else `Want::Read`.
/// The map takes no lease and no lock: a ref change is one swap of the engine,
/// so it is safe beside a mount.
pub fn ref_map(store: &Path) -> std::io::Result<metadata::names::RefMap> {
    ref_map_for(store, false)
}

/// [`ref_map`] for a command that changes refs.
pub fn ref_map_for_write(store: &Path) -> std::io::Result<metadata::names::RefMap> {
    ref_map_for(store, true)
}

fn ref_map_for(store: &Path, write: bool) -> std::io::Result<metadata::names::RefMap> {
    ref_map_in(&crate::compose::current()?, store, write)
}

/// [`ref_map`] (with `write`: [`ref_map_for_write`]), with the engine store
/// and the places of this machine from `app`.
pub fn ref_map_in(app: &(impl StoreOpener + HostPlaces), store: &Path, write: bool) -> std::io::Result<metadata::names::RefMap> {
    require_store_in(app, store).map_err(std::io::Error::other)?;
    let opened = header::check_in(app, store, if write { Want::Write } else { Want::Read })?;
    let header = opened.header.as_ref();
    let salt = header.and_then(Header::boundary_salt);
    let node = header.and_then(Header::node).ok_or_else(|| std::io::Error::other("the store header has no node line"))?;
    let hasher = hasher_of(store, header)?;
    let opts = front_options(hasher, header, false);
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: Some(node), ..OpenMode::bare() };
    let es = crate::store_spec::open_store_in(app, &spec, &mode)?;
    // The journal home of this machine: the sweep, `root keep` and `root delete`
    // end the lease of a writer that the proof of the lease says is dead.
    let at = spec.location();
    let home = storage_engine::DirHome::with_ids(&app.journal_dir(&at, None), app.host_ids(&at, None)?);
    let on_wait = crate::lease::LeaseSetup::default().open_options(false).on_wait;
    Ok(metadata::names::RefMap::new(es, opts, store.to_path_buf(), node, salt).with_lease_home(Arc::new(home), on_wait))
}

/// The refs of the copy `store` that `slicefs rehash` makes (`header::check_copy_target`:
/// a copy that is not done is not refused). The map takes no lease and no lock;
/// the caller holds the store lock of the copy.
pub fn copy_ref_map(store: &Path) -> std::io::Result<metadata::names::RefMap> {
    let header = header::check_copy_target(store)?;
    let salt = header.boundary_salt();
    let node = header.node().ok_or_else(|| std::io::Error::other("the store header has no node line"))?;
    let hasher = hasher_of(store, Some(&header))?;
    let opts = front_options(hasher, Some(&header), false);
    let mut es = ChunkStore::prepare(crate::store_spec::engine_store(store)?, &opts).map_err(std::io::Error::other)?;
    // The hold and the writers of the copy get the proof of a lock file: a
    // killed run leaves no lease that makes a later gc of the copy wait.
    es.lease_home = lease_home(store, Some(&header), None);
    Ok(metadata::names::RefMap::new(es, opts, store.to_path_buf(), node, salt))
}

/// The node store of the branch `branch` for reading only: a reader of its
/// head commit (`Reader::open_branch`), and the head commit. `None` for the
/// commit: the branch has no commit. The header check comes first
/// (`Want::Read`).
///
/// The reader takes no hold (no lease record): a mount of a store that this
/// release can only read writes nothing. The collector does not run beside
/// such a mount (`header::refuse_beside_readers`), and the reader that follows
/// new commits (plan 41-24) takes its hold then.
pub fn store_io_read_branch(
    store: &Path,
    branch: &str,
) -> std::io::Result<(metadata::store_io::StoreIo, Option<storage_engine::Commit>)> {
    let opened = header::check(store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(store, opened.header.as_ref())?;
    let opts = front_options(hasher, opened.header.as_ref(), true);
    let es = ChunkStore::prepare(crate::store_spec::engine_store(store)?, &opts).map_err(std::io::Error::other)?;
    match storage_engine::Reader::open_branch(&es, branch, false) {
        Ok(reader) => {
            let commit = reader.commit().clone();
            let cs = ChunkStore::on_reader(es, reader, opts).map_err(std::io::Error::other)?;
            Ok((metadata::store_io::StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), Some(commit)))
        }
        Err(storage_engine::Error::NotFound) => {
            // No commit: the front reads every pack (there is nothing to read).
            let cs = ChunkStore::new(es, opts).map_err(std::io::Error::other)?;
            Ok((metadata::store_io::StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), None))
        }
        Err(e) => Err(branch_error(branch, e)),
    }
}

/// The node store of the tag `tag` (a tag or a pin) for reading only: a reader
/// of its commit (`Reader::open_tag`), and that commit. With `hold` the
/// collector keeps the commit while the front lives, also when the tag is
/// deleted; the caller renews the hold ([`crate::lease::RenewThread::start_hold`])
/// and closes the front. A store that this release can only read takes no hold:
/// it writes no lease record. The header check comes first (`Want::Read`).
pub fn store_io_read_tag(
    store: &Path,
    tag: &str,
    hold: bool,
    lease: &crate::lease::LeaseSetup,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    store_io_read_held(store, tag, hold, lease, storage_engine::Reader::open_tag)
}

/// The node store of the head that the branch `branch` has now, for reading
/// only, with a hold: the collector keeps that commit while the front lives.
/// A following mount ([`crate::follow`]) opens one of these for each commit
/// that it shows. The caller renews the hold and closes the front. The
/// branch has no lease and no journal here: nothing is written but the hold.
/// The header check comes first (`Want::Read`).
pub fn store_io_read_branch_held(
    store: &Path,
    branch: &str,
    lease: &crate::lease::LeaseSetup,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    store_io_read_held(store, branch, true, lease, storage_engine::Reader::open_branch)
}

/// The node store of the commit that the ref `name` names now (a branch with
/// `branch`, else a tag or a pin), for reading only, and that commit. With
/// `hold` the collector keeps the commit while the front lives, on this and on
/// every other machine (the hold is a lease record of the store); the caller
/// renews it ([`crate::lease::RenewThread::start_hold`]) and closes the front.
/// `scrub` and `stats` read through it. A store that this release can only
/// read takes no hold: it writes no lease record. The header check comes first
/// (`Want::Read`). A ref that is not there is `NotFound`.
pub fn store_io_read_ref(
    store: &Path,
    name: &str,
    branch: bool,
    hold: bool,
    lease: &crate::lease::LeaseSetup,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    store_io_read_ref_in(&crate::compose::current()?, store, name, branch, hold, lease)
}

/// [`store_io_read_ref`], with the engine store from the factory of `app`.
pub fn store_io_read_ref_in(
    app: &impl StoreOpener,
    store: &Path,
    name: &str,
    branch: bool,
    hold: bool,
    lease: &crate::lease::LeaseSetup,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    let open: OpenReader = if branch { storage_engine::Reader::open_branch } else { storage_engine::Reader::open_tag };
    store_io_read_held_in(app, store, name, hold, lease, open)
}

/// The engine store of `store` as a reader sees it, with the lease times of
/// `lease`: what a poll of a branch head reads (`Store::branch`). No pack is
/// read and nothing is written.
pub fn engine_store_for_read(store: &Path, lease: &crate::lease::LeaseSetup) -> std::io::Result<storage_engine::Store> {
    let mut es = crate::store_spec::engine_store(store)?;
    lease.apply(&mut es.t);
    Ok(es)
}

type OpenReader = fn(&storage_engine::Store, &str, bool) -> storage_engine::Result<storage_engine::Reader>;

fn store_io_read_held(
    store: &Path,
    name: &str,
    hold: bool,
    lease: &crate::lease::LeaseSetup,
    open: OpenReader,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    store_io_read_held_in(&crate::compose::current()?, store, name, hold, lease, open)
}

/// The front that reads the ref `name` (the open matrix: the front read only,
/// and a lease home when the header has a node id).
fn store_io_read_held_in(
    app: &impl StoreOpener,
    store: &Path,
    name: &str,
    hold: bool,
    lease: &crate::lease::LeaseSetup,
    open: OpenReader,
) -> std::io::Result<(metadata::store_io::StoreIo, storage_engine::Commit)> {
    let opened = header::check_in(app, store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(store, opened.header.as_ref())?;
    let opts = front_options(hasher, opened.header.as_ref(), true);
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: opened.header.as_ref().and_then(Header::node), ..OpenMode::bare() };
    let mut es = crate::store_spec::open_store_in(app, &spec, &mode)?;
    lease.apply(&mut es.t);
    let reader = open(&es, name, hold).map_err(|e| match e {
        // The kind says "not there": a caller (a following mount) tells it
        // from a store that fails.
        storage_engine::Error::NotFound => std::io::Error::new(std::io::ErrorKind::NotFound, chunk_store::engine::map_err(e)),
        e => branch_error(name, e),
    })?;
    let commit = reader.commit().clone();
    let cs = ChunkStore::on_reader(es, reader, opts).map_err(std::io::Error::other)?;
    Ok((metadata::store_io::StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), commit))
}

/// [`store_io`] for `seed`: the flags of the header are not decided, so a store
/// that `seed` made with a hidden `--format-line` flag is written to the end.
pub fn store_io_unchecked(store: &Path) -> std::io::Result<metadata::store_io::StoreIo> {
    let (cs, salt) = open_parsed_with(store, None, None, false)?;
    Ok(metadata::store_io::StoreIo::new(store, cs).with_tree_salt(salt))
}

/// The node store (metadata) of `store`, on the same chunk store as the
/// file content.
///
/// The trees of the store are written with the boundary salt of its header
/// (none if the header has no salt), so every writer cuts them the same way.
pub fn store_io(store: &Path) -> std::io::Result<metadata::store_io::StoreIo> {
    store_io_with_level(store, None)
}

/// [`store_io`] with the zstd level of new objects (`--compression`; `None`:
/// [`DEFAULT_ZSTD_LEVEL`]). The level is set when the front opens: the
/// writer is not opened again for it. 0 is the default level of zstd.
pub fn store_io_with_level(store: &Path, zstd_level: Option<i32>) -> std::io::Result<metadata::store_io::StoreIo> {
    let (cs, salt) = open_with_salt(store, zstd_level)?;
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
/// open writes no object and takes no lease, also while a mount writes to the
/// store. The header check comes first (`Want::Read`). The sorters of scrub
/// make temporary files in `<store>/local/scratch/gc`.
pub fn open_read_only(store: &Path) -> std::io::Result<Content> {
    open_read_only_with_salt(store).map(|(cs, _)| cs)
}

/// [`open_read_only`], with the boundary salt of the header it parsed.
fn open_read_only_with_salt(store: &Path) -> std::io::Result<(Content, Option<[u8; 32]>)> {
    let opened = header::check(store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(store, opened.header.as_ref())?;
    let cs = crate::store_spec::open_chunk_store(store, front_options(hasher, opened.header.as_ref(), true)).map_err(std::io::Error::other)?;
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
        cs.sync().unwrap();
        drop(cs);
        let text = header::read(d.path()).unwrap().unwrap();
        let node = header::parse(d.path(), &text).unwrap().node().expect("a node line");
        assert_eq!(text, marker(DEFAULT_HASHER, node));
        assert!(!d.path().join(FORMAT_FILE).exists(), "there is no FORMAT file");
        // Data with no header: the tags are gone, and a head log is there.
        std::fs::remove_dir_all(d.path().join("name")).unwrap();
        std::fs::create_dir_all(d.path().join("segments")).unwrap();
        std::fs::write(d.path().join("segments").join("segment-000001.seg"), b"x").unwrap();
        for err in [open(d.path()).err(), open_read_only(d.path()).err()] {
            let err = err.expect("refused").to_string();
            assert!(err.contains("sys/format is missing"), "{err}");
        }
        assert!(header::read(d.path()).unwrap().is_none(), "no header is written");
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
