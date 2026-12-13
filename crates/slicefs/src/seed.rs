//! `seed` subcommand — imports a directory tree into a SliceFS CAS store.
//!
//! Walks the source directory recursively, stores file content in the chunk
//! store (FastCDC + BLAKE3 in `pack/`) and builds inode and directory records
//! in `DictMetadataStore`. Then it commits:
//!
//! - into a new store (or a store with a header and no ref: a seed that a
//!   crash stopped), with no `--name`: the first commit of the branch of this
//!   host, with a snapshot object;
//! - into a store with data, or with `--name`: a new root (OBJ-04, R-1 of
//!   Phase 49). A lean writer (`ChunkStore::open_lean`: a lease, no branch, no
//!   journal) puts the data and the nodes and publishes one tag with a
//!   snapshot object. The tag has no parent. Its name is `--name`, else the
//!   text of its ID. A name that a tag of the same tree has already is a
//!   success (D-6 of Phase 49).
//!
//! Both writers renew their lease from a [`RenewThread`] (R-2), so a seed
//! that runs longer than the lease (`Tuning::expire`) keeps its packs against
//! a collector.
//!
//! Metadata nodes and file content go to `pack/`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::content::{self, Content};
use crate::lease::RenewThread;
use crate::spill_map::SpillStats;
use chunk_store::{ChunkProfile, ObjectId};
use metadata::names::{Props, RefError, RefId, RefKind};
use metadata::store::{DictMetadataStore, RefsInit};
use crate::{Hashers, HostPlaces, OpenMode, StoreOpener};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, InodeId, MetadataStore};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// The error type of a seed.
type SeedResult<T> = Result<T, Box<dyn std::error::Error>>;

// POSIX type bits
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;

/// Test seams of a seed (none by default). No `static`: a test gives them in
/// [`SeedOptions::hooks`].
#[derive(Clone, Default)]
pub struct SeedHooks {
    /// Called after each regular file is stored, before the next one.
    pub after_file: Option<Arc<dyn Fn() + Send + Sync>>,
    /// No renew thread: only for a test that shows the loss without it.
    pub no_renew: bool,
}

impl std::fmt::Debug for SeedHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedHooks").field("after_file", &self.after_file.is_some()).field("no_renew", &self.no_renew).finish()
    }
}

/// The options of a seed (the flags of `slicefs seed`).
#[derive(Clone, Debug, Default)]
pub struct SeedOptions {
    /// `--hash`: the write hash of a new store (`None`: the recorded one).
    pub hash: Option<String>,
    /// `--chunk-profile` (`None`: the recorded one, 4/8/32 KiB for a new store).
    pub profile: Option<ChunkProfile>,
    /// `--boundary-salt` (`None`: no salt for a new store, the recorded one
    /// for an existing store).
    pub salt: Option<content::SaltOpt>,
    /// The hidden `--format-line` options: header lines of a new store.
    pub lines: Vec<String>,
    /// `--name`: the name of the new tag (D-6). With it, a seed into a new
    /// store makes a tag too, not the branch of this host.
    pub name: Option<String>,
    /// `--dedup-from`: the refs whose snapshot objects the lean writer reads
    /// for dedup (R-4), newest first. Each must have a snapshot object.
    pub dedup_from: Vec<String>,
    /// Test seams.
    pub hooks: SeedHooks,
    /// The folder of the scratch files of the walk: the sort runs of the
    /// names of a huge directory and the runs of the hard-link map (host
    /// scratch, removed when the seed ends). `None`: [`std::env::temp_dir`].
    pub scratch: Option<PathBuf>,
    /// The most names of one directory that the walk holds in RAM; a
    /// directory with more names is sorted in scratch files. `None`:
    /// [`DEFAULT_NAME_BUDGET`].
    pub name_budget: Option<usize>,
    /// The most bytes of the hard-link map in RAM; past it, the map spills
    /// to scratch files. `None`: [`DEFAULT_LINK_BUDGET`].
    pub link_budget: Option<usize>,
}

/// The default of [`SeedOptions::name_budget`]: 65,536 names (16 MiB of
/// sort records) for each open directory level.
pub const DEFAULT_NAME_BUDGET: usize = 1 << 16;

/// The default of [`SeedOptions::link_budget`]: 64 MiB (as the canonical tar
/// walk).
pub const DEFAULT_LINK_BUDGET: usize = 64 << 20;

/// The counts of a seed walk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeedStats {
    /// Regular files stored (each inode once).
    pub files: u64,
    /// Directories below the root.
    pub dirs: u64,
    /// Symlinks.
    pub symlinks: u64,
    /// FIFOs.
    pub fifos: u64,
    /// Char and block devices.
    pub devices: u64,
    /// Names that are a further link to an inode stored before.
    pub hard_links: u64,
    /// Sockets skipped (a socket has nothing to store).
    pub sockets: u64,
    /// The most names that the walk held in RAM at one time (in all open
    /// levels and in the listing of a directory).
    pub names_in_ram_high_water: usize,
    /// Directory listings that were sorted in scratch files.
    pub name_spills: u64,
    /// The counts of the hard-link map.
    pub links: SpillStats,
}

/// Import a directory tree rooted at `source_dir` into a CAS store at `store_path`.
///
/// Creates:
/// - `<store_path>/pack/` and the other engine spaces — metadata nodes and
///   file content (the engine front of the chunk store)
/// - the branch of this host (`--branch` names another) with its first commit,
///   whose root is the commit object, or a new tag in a store with data (see
///   the module text)
///
/// `hash` is `--hash`: the write hash of the new objects (`None`: the
/// store's recorded hash, blake3-256 for a new store). The chunk profile is
/// the recorded one (4/8/32 KiB for a new store): see [`run_seed_with`]. The
/// opens of the store and the branch of this host come from `app`.
pub fn run_seed(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, source_dir: &Path, hash: Option<&str>) -> SeedResult<()> {
    run_seed_with(app, store_path, source_dir, hash, None)
}

/// [`run_seed`] with `profile`, the chunk profile of `--chunk-profile`
/// (`None`: the recorded one, 4/8/32 KiB for a new store). A new store
/// records it in its first header write; a store with another profile is
/// refused before anything is written.
pub fn run_seed_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
) -> SeedResult<()> {
    run_seed_with_salt(app, store_path, source_dir, hash, profile, None)
}

/// [`run_seed_with`] with `salt`, the boundary salt of `--boundary-salt`
/// (`None`: no salt for a new store, the recorded one for an existing
/// store). A new store records it in its first header write. An existing
/// store refuses any salt that is not its own (M18) before anything is
/// written: the salt of a store is fixed when the store is made.
pub fn run_seed_with_salt(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<content::SaltOpt>,
) -> SeedResult<()> {
    run_seed_full(app, store_path, source_dir, hash, profile, salt, &[])
}

/// [`run_seed_with_salt`] with `lines`, the hidden `--format-line` options:
/// header lines that a new store gets after its own lines (for the scripts that
/// test unknown feature flags). The whole header is parsed before anything is
/// written, so a bad line makes no store. An existing store ignores them.
pub fn run_seed_full(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    source_dir: &Path,
    hash: Option<&str>,
    profile: Option<ChunkProfile>,
    salt: Option<content::SaltOpt>,
    lines: &[String],
) -> SeedResult<()> {
    let opts = SeedOptions { hash: hash.map(str::to_owned), profile, salt, lines: lines.to_vec(), ..SeedOptions::default() };
    run_seed_opts(app, store_path, source_dir, &opts).map(drop)
}

/// The seed with all its options (see the module text).
pub fn run_seed_opts(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, source_dir: &Path, opts: &SeedOptions) -> SeedResult<SeedStats> {
    // Seed takes no store lock. On the branch of this host it takes the lease
    // of that branch, so a mount of the branch (or another seed) makes it fail
    // with `BranchBusy`; a new root takes a lease of its own and no branch.
    // The store directory is not made here: the engine open of the header
    // write makes it.
    // First the source and the name, before any store write: a bad source
    // path must not make the header (it fixes the chunk profile), the packs
    // of a store with no data or the store directory.
    let source_meta = std::fs::metadata(source_dir).map_err(|e| format!("source {}: {e}", source_dir.display()))?;
    if !source_meta.is_dir() {
        return Err(format!("source {} is not a directory", source_dir.display()).into());
    }
    std::fs::read_dir(source_dir).map_err(|e| format!("source {}: {e}", source_dir.display()))?;
    if let Some(n) = &opts.name {
        crate::roots::check_name(n)?;
    }
    // Then the store with data: its header and a ref (a branch or a tag). The
    // tag `sys/format` is looked at first and read only, so a refused seed
    // writes nothing. A salt or profile that differs is refused first (M18,
    // M16), then a header that this build may not write (M1, M5, M6w). A
    // store that has the header and no ref is a seed that a crash stopped: it
    // goes on as a new store.
    let has_data = crate::header::read(app, store_path)?.is_some() && has_refs(app, store_path)?;
    if has_data {
        content::check_seed_options(app, store_path, opts.profile, opts.salt)?;
        crate::header::check(app, store_path, crate::header::Want::Write)?;
    }
    // The dedup bases (R-4): each ref must have a snapshot object, and this is
    // checked before anything is written.
    let snaps = dedup_bases(app, store_path, &opts.dedup_from)?;
    // Then the store header: a new store gets it durably, as the tag
    // `sys/format`, before any tree is written (with the hash of `--hash`, the
    // profile of `--chunk-profile`, the salt of `--boundary-salt` and the
    // lines of `--format-line`); a store that this build may not write, or
    // that has another hash, profile or salt, is refused.
    if let Some(line) = content::check_write_full(app, store_path, opts.hash.as_deref(), opts.profile, opts.salt, &opts.lines)? {
        println!("{line}");
    }

    // The node ID of the header. The flags of the header are not decided
    // here: the lines of `--format-line` are the caller's own.
    let node_id = crate::header::read(app, store_path)?
        .map(|text| crate::header::parse(store_path, &text))
        .transpose()?
        .and_then(|h| h.node())
        .ok_or("the store header has no node line")?;

    let seed = Seed { app, store: store_path, source: source_dir, source_meta: &source_meta, node_id, opts };
    match has_data || opts.name.is_some() {
        true => seed_new_root(&seed, &snaps)?,
        false => seed_on_branch(&seed)?,
    }
    Ok(SeedStats::default())
}

/// What both kinds of seed share.
struct Seed<'a, A> {
    app: &'a A,
    store: &'a Path,
    source: &'a Path,
    source_meta: &'a std::fs::Metadata,
    node_id: [u8; 16],
    opts: &'a SeedOptions,
}

/// The first commit of the branch of this host, with a snapshot object: a
/// seed into a new store with no `--name`.
fn seed_on_branch(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>) -> SeedResult<()> {
    // The branch of this host (the journal is in `local/`): the writer lease
    // is taken here, and the first commit goes to this branch. It is an engine
    // branch of that name, and its properties are written once, into the note
    // of its commits: a new ref ID, the kind branch, the name, the time.
    let branch = seed.app.branch()?;
    crate::roots::check_name(&branch)?;
    let now = crate::roots::Now::read();
    let mut props = Props::new(RefId::new_v7(now.ms, content::random_bytes::<10>()?), RefKind::Branch, now.secs);
    props.name = Some(branch.clone());
    let note = props.encode()?;
    let (node_io, log) = crate::open::store_io_on_branch_unchecked(seed.app, seed.store, &branch, None)?;
    let io = Arc::new(Mutex::new(node_io));
    let cs = Arc::clone(io.lock().unwrap().store());
    let target = format!("the branch {branch}");
    let renew = start_renew(&cs, &target, &seed.opts.hooks);
    let made = fill(seed, &io, &cs, &note).and_then(|commit| {
        // The end of a seed is a published snapshot: its commit gets a
        // snapshot metadata object (D-16).
        cs.commit_branch_with_snapshot(&log, ObjectId(commit.0), metadata::kinds::K_COMMIT, &note, None)?;
        Ok(())
    });
    finish(&cs, renew, &target, made)
}

/// The end of each seed: the renew thread stops, then the front gives its
/// lease back, also after an error. A lost lease ends the seed with
/// [`crate::lease::seed_lost_text`]: the seed has published nothing.
fn finish<T>(cs: &Content, renew: Option<RenewThread>, target: &str, made: SeedResult<T>) -> SeedResult<T> {
    drop(renew);
    let closed = cs.close();
    if cs.is_failed() {
        return Err(crate::lease::seed_lost_text(target).into());
    }
    let out = made?;
    closed?;
    Ok(out)
}

/// A new root (R-1): a lean writer puts the tree and publishes one tag with a
/// snapshot object. No branch, no journal, no parent. The tag is `--name`,
/// else the text of its ID. A taken name is a success only when it is a live
/// tag of the same tree (D-6); else it is `NameTaken`, and no tag is made.
/// It prints the ID of the tag (and its name) on stdout.
fn seed_new_root(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>, snaps: &[storage::SnapName]) -> SeedResult<()> {
    let now = crate::roots::Now::read();
    let mut props = Props::new(RefId::new_v7(now.ms, content::random_bytes::<10>()?), RefKind::Tag, now.secs);
    props.name = seed.opts.name.clone();
    let note = props.encode()?;
    let engine_name = props.name.clone().unwrap_or_else(|| props.id.to_string());
    let refs = crate::open::ref_map(seed.app, seed.store)?;
    let io = Arc::new(Mutex::new(crate::open::store_io_lean(seed.app, seed.store, snaps)?));
    let cs = Arc::clone(io.lock().unwrap().store());
    let target = format!("the tag {}", crate::roots::printable(&engine_name));
    let renew = start_renew(&cs, &target, &seed.opts.hooks);
    let made = fill(seed, &io, &cs, &note).and_then(|commit| publish_root(&refs, &cs, &engine_name, commit, &note));
    let existing = finish(&cs, renew, &target, made)?;
    match existing {
        Some(info) => {
            eprintln!("{}", crate::roots::existed_note(&info));
            println!("{}", tag_line(&info.id, info.props.name.as_deref()));
        }
        None => println!("{}", tag_line(&props.id, props.name.as_deref())),
    }
    Ok(())
}

/// The tag `engine_name` of the commit object `commit` (note `note`) from the
/// lean front `cs`, with the D-6 rule: `Some` is the live tag of the same
/// tree that has the name already, and nothing is made.
fn publish_root(refs: &metadata::names::RefMap, cs: &Content, engine_name: &str, commit: ObjectKey, note: &[u8]) -> SeedResult<Option<metadata::names::RefInfo>> {
    let tree = metadata::commit::Commit::decode(&cs.read(&ObjectId(commit.0))?)?.tree;
    // Look first, so that a live tag of the same tree builds nothing.
    if let Some(info) = refs.same_tree_tag(engine_name, &tree)? {
        return Ok(Some(info));
    }
    match cs.publish_snapshot_tag(engine_name, ObjectId(commit.0), metadata::kinds::K_COMMIT, note) {
        Ok(_) => Ok(None),
        // Made meanwhile, or of another tree, or a deleted name in its grace
        // time.
        Err(chunk_store::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => match refs.same_tree_tag(engine_name, &tree)? {
            Some(info) => Ok(Some(info)),
            None => Err(RefError::NameTaken(engine_name.to_owned()).into()),
        },
        Err(e) => Err(e.into()),
    }
}

/// The output line of a new root: the ID of the tag, then its name.
fn tag_line(id: &RefId, name: Option<&str>) -> String {
    match name {
        Some(n) => format!("{id} {}", crate::roots::printable(n)),
        None => id.to_string(),
    }
}

/// The renew thread of the writer of a seed (R-2), unless a test turned it
/// off. Dropping it stops it.
fn start_renew(cs: &Content, target: &str, hooks: &SeedHooks) -> Option<RenewThread> {
    (!hooks.no_renew).then(|| RenewThread::start_seed(Arc::clone(cs), target.to_owned(), crate::lease::stderr_sink()))
}

/// The tree of the source into the node store `io` (front `cs`), and its
/// commit object, whose note is `note`. Returns the commit object.
fn fill(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>, io: &Arc<Mutex<metadata::store_io::StoreIo>>, cs: &Content, note: &[u8]) -> SeedResult<ObjectKey> {
    let meta_store = DictMetadataStore::new(io.clone());
    meta_store.attach_refs(RefsInit { node_id: seed.node_id, head: None, note: note.to_vec() });
    let sync = Arc::clone(cs);
    meta_store.set_pre_root_sync(Arc::new(move || sync.sync().map_err(std::io::Error::other)));

    // Update root inode (ino=1) permissions from source directory.
    // DictMetadataStore::new() creates it with uid=0/gid=0/0o755 by default,
    // which blocks non-root writes when DefaultPermissions is used.
    let root_inode_meta = dir_inode_meta(seed.source_meta);
    let mut root_inode = meta_store.get_inode(1)?;
    root_inode.mode = root_inode_meta.mode;
    root_inode.uid = root_inode_meta.uid;
    root_inode.gid = root_inode_meta.gid;
    // The time of the root is the mtime of the source directory, not the
    // time of the seed: a seed of the same directory gives the same tree, so
    // a taken name of the same tree is a success (D-6).
    let (secs, nsecs) = dir_mtime(seed.source_meta);
    (root_inode.mtime_sec, root_inode.mtime_nsec, root_inode.ctime_sec, root_inode.ctime_nsec) = (secs, nsecs, secs, nsecs);
    meta_store.update_inode(&root_inode)?;

    // Walk the source: its root maps to inode 1 (the pre-created root dir).
    let after_file = seed.opts.hooks.after_file.clone();
    walk_dir(seed.source, 1, &meta_store, cs, &|| {
        if let Some(f) = &after_file {
            f();
        }
    })?;

    // Commit the metadata nodes into the chunk store; get the root key.
    meta_store.commit()?;
    Ok(meta_store.head_commit().ok_or("seed: the commit wrote no commit object")?)
}

/// The snapshot objects of the refs of `--dedup-from`, in their order. A ref
/// that does not resolve, or whose commit has no snapshot object, is refused.
/// It reads the refs only.
fn dedup_bases(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sels: &[String]) -> SeedResult<Vec<storage::SnapName>> {
    if sels.is_empty() {
        return Ok(Vec::new());
    }
    if crate::header::read(app, store)?.is_none() {
        return Err(format!("--dedup-from {}: the store {} has no refs", crate::roots::printable(&sels[0]), store.display()).into());
    }
    let refs = crate::open::ref_map(app, store)?;
    let mut out = Vec::with_capacity(sels.len());
    for sel in sels {
        let info = refs.resolve(sel, |_| true).map_err(|e| format!("--dedup-from {}: {e}", crate::roots::printable(sel)))?;
        let snap = info.head.snap.ok_or_else(|| {
            format!(
                "--dedup-from {}: its commit has no snapshot object, so it cannot be a dedup base; give a tag, or a branch whose head a seed made",
                crate::roots::printable(sel)
            )
        })?;
        out.push(snap);
    }
    Ok(out)
}

/// True when the store has a ref: a branch, or a tag that is not a name of
/// the system (`sys/`, the store header). A header with no ref is a seed that
/// a crash stopped (see `header::has_data`), and the same seed goes on.
///
/// It runs after `header::read` found a header, so the store is there; the
/// names are listed through the engine for every backend.
fn has_refs(app: &impl StoreOpener, store: &Path) -> std::io::Result<bool> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    let engine = crate::store_spec::open_store(app, &spec, &OpenMode::bare())?;
    let err = |e| std::io::Error::other(chunk_store::engine::map_err(e));
    if !engine.list_branches("", None, 1).map_err(err)?.is_empty() {
        return Ok(true);
    }
    // The names of the system sort together: page past them.
    const PAGE: usize = 64;
    let mut after: Option<String> = None;
    loop {
        let page = engine.list_tags("", after.as_deref(), PAGE).map_err(err)?;
        if page.iter().any(|n| !n.starts_with("sys/")) {
            return Ok(true);
        }
        if page.len() < PAGE {
            return Ok(false);
        }
        after = page.last().cloned();
    }
}

/// Recursively walk `dir_path`, creating inodes/dirs/manifests under `parent_ino`.
///
/// D-4 of Phase 49: below the source root no symlink is followed (`lstat`);
/// a symlink is stored as a symlink with its target bytes; a name is stored
/// as its raw bytes (UTF-8 or not); a directory keeps its mtime, set after
/// its last child.
fn walk_dir(
    dir_path: &Path,
    parent_ino: InodeId,
    meta_store: &DictMetadataStore,
    cs: &Content,
    after_file: &dyn Fn(),
) -> SeedResult<()> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir_path)? {
        let entry = entry?;
        entries.push(entry);
    }
    // Sort for deterministic output: by the name bytes.
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let file_name = entry.file_name();
        let name = name_bytes(&file_name);
        let fs_meta = std::fs::symlink_metadata(&path)?;
        let ty = fs_meta.file_type();

        if ty.is_dir() {
            let dir_meta = dir_inode_meta(&fs_meta);
            let ino = meta_store.create_directory_name(parent_ino, name, &dir_meta)?;
            walk_dir(&path, ino, meta_store, cs, after_file)?;
            set_dir_mtime(meta_store, ino, &fs_meta)?;
        } else if ty.is_file() {
            let (ino, content_digest) = seed_file(&path, &fs_meta, meta_store, cs)?;
            meta_store.link_name(parent_ino, name, ino)?;
            meta_store.set_manifest(ino, &[content_digest])?;
            after_file();
        } else if ty.is_symlink() {
            seed_symlink(&path, &fs_meta, parent_ino, name, meta_store, cs)?;
        }
    }
    Ok(())
}

/// The raw bytes of a name (D-4: no lossy change of a name that is not
/// UTF-8).
fn name_bytes(name: &std::ffi::OsStr) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes()
}

/// The mtime of the source directory `fs_meta` on the stored directory
/// `ino` (and its ctime, as the root has): set after its last child, so no
/// link of a child changes it.
fn set_dir_mtime(meta_store: &DictMetadataStore, ino: InodeId, fs_meta: &std::fs::Metadata) -> SeedResult<()> {
    let (secs, nsecs) = dir_mtime(fs_meta);
    meta_store.modify_inode(ino, |m| (m.mtime_sec, m.mtime_nsec, m.ctime_sec, m.ctime_nsec) = (secs, nsecs, secs, nsecs))?;
    Ok(())
}

/// A symlink as a symlink (D-4): its target bytes are its content, mode
/// `S_IFLNK | 0o777`, size the target length (as `symlink` of the file
/// system stores one), the owner and mtime of the link itself.
fn seed_symlink(path: &Path, fs_meta: &std::fs::Metadata, parent_ino: InodeId, name: &[u8], meta_store: &DictMetadataStore, cs: &Content) -> SeedResult<InodeId> {
    use std::os::unix::ffi::OsStrExt;
    let target = std::fs::read_link(path)?;
    let target = target.as_os_str().as_bytes();
    let key = content::put_all(cs, target)?;
    let mut meta = special_inode_meta(fs_meta, S_IFLNK | 0o777);
    meta.size = target.len() as u64;
    let ino = meta_store.create_inode(&meta)?;
    meta_store.link_name(parent_ino, name, ino)?;
    meta_store.set_manifest(ino, &[key])?;
    Ok(ino)
}

/// The inode of a file that is not a regular file or a directory, with the
/// mode `mode`, and the owner and the mtime of `fs_meta` (no content).
fn special_inode_meta(fs_meta: &std::fs::Metadata, mode: u32) -> InodeMeta {
    use std::os::unix::fs::MetadataExt;
    let mut meta = InodeMeta::new_file(0, fs_meta.uid(), fs_meta.gid(), mode);
    meta.mtime_sec = fs_meta.mtime();
    meta.mtime_nsec = fs_meta.mtime_nsec() as u32;
    meta
}

/// Create an inode for a regular file and write its content into the chunk store.
/// Returns (ino, content_digest).
fn seed_file(
    path: &Path,
    fs_meta: &std::fs::Metadata,
    meta_store: &DictMetadataStore,
    cs: &Content,
) -> Result<(InodeId, ObjectKey), Box<dyn std::error::Error>> {
    // Stream the content into the chunk store (FastCDC chunks): the memory
    // does not depend on the file size.
    let mut file = std::fs::File::open(path)?;
    let (content_digest, size) = content::put_reader(cs, &mut file)?;

    let inode_meta = file_inode_meta(fs_meta, size);
    let ino = meta_store.create_inode(&inode_meta)?;

    Ok((ino, content_digest))
}

/// Build an `InodeMeta` for a regular file.
fn file_inode_meta(fs_meta: &std::fs::Metadata, size: u64) -> InodeMeta {
    #[cfg(unix)]
    let (mode, uid, gid, mtime_sec, mtime_nsec) = {
        use std::os::unix::fs::MetadataExt;
        let m = fs_meta.permissions().mode();
        let mode = S_IFREG | (m & 0o7777);
        let uid = fs_meta.uid();
        let gid = fs_meta.gid();
        let mtime_sec = fs_meta.mtime();
        let mtime_nsec = fs_meta.mtime_nsec() as u32;
        (mode, uid, gid, mtime_sec, mtime_nsec)
    };
    #[cfg(not(unix))]
    let (mode, uid, gid, mtime_sec, mtime_nsec) = (S_IFREG | 0o644, 0u32, 0u32, 0i64, 0u32);

    let mut meta = InodeMeta::new_file(0, uid, gid, mode);
    meta.size = size;
    meta.mtime_sec = mtime_sec;
    meta.mtime_nsec = mtime_nsec;
    meta
}

/// The mtime of a directory, in seconds and nanoseconds.
fn dir_mtime(fs_meta: &std::fs::Metadata) -> (i64, u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (fs_meta.mtime(), fs_meta.mtime_nsec() as u32)
    }
    #[cfg(not(unix))]
    {
        let _ = fs_meta;
        (0, 0)
    }
}

/// Build an `InodeMeta` for a directory.
fn dir_inode_meta(fs_meta: &std::fs::Metadata) -> InodeMeta {
    #[cfg(unix)]
    let (mode, uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        let m = fs_meta.permissions().mode();
        let mode = S_IFDIR | (m & 0o7777);
        (mode, fs_meta.uid(), fs_meta.gid())
    };
    #[cfg(not(unix))]
    let (mode, uid, gid) = (S_IFDIR | 0o755, 0u32, 0u32);

    InodeMeta::new_directory(0, uid, gid, mode)
}

// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use slicefs_traits::metadata::MetadataStore;
    use tempfile::TempDir;

    /// The node store of the seeded store, read on the branch of this host, and
    /// the tree root of its head.
    fn seeded(store: &Path) -> (Arc<Mutex<StoreIo>>, ObjectKey) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::open::store_io_read_branch(&app, store, &branch).expect("the branch opens");
        let cs = Arc::clone(io.store());
        let head = metadata::commit::read_head(&cs, &commit.expect("seed made a commit")).expect("the head commit reads");
        (Arc::new(Mutex::new(io)), head.root)
    }

    fn make_tempdir() -> TempDir {
        tempfile::tempdir().expect("failed to create tempdir")
    }

    /// Seed an empty directory — store/pack/ and the branch of this host are made.
    #[test]
    fn test_seed_empty_directory() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let branch = crate::host::default_branch().unwrap();
        assert!(store_dir.path().join("branch").join(branch).is_file(), "the branch of this host must exist after seed");
        assert!(!store_dir.path().join("segments").exists(), "no segment file: the head is in the engine");
        assert!(store_dir.path().join("pack").is_dir(), "pack/ must exist after seed (metadata nodes)");
        assert!(!store_dir.path().join("vt0").exists(), "nothing is stored in vt0/ any more");
    }

    /// A seed into a store path whose parent directories are not there makes
    /// the store (the engine open makes the directories), and the branch of
    /// this host reads back.
    #[test]
    fn test_seed_makes_a_store_whose_parent_is_missing() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        let store = dir.path().join("a").join("b").join("store");
        let source_dir = make_tempdir();
        std::fs::write(source_dir.path().join("f.txt"), b"hello").unwrap();
        run_seed(&app, &store, source_dir.path(), None).expect("seed failed");
        drop(seeded(&store));
        assert!(has_refs(&app, &store).unwrap(), "the branch of this host is there");
    }

    /// A seed with a bad source fails before the store is made: the store
    /// path stays missing.
    #[test]
    fn test_seed_with_a_bad_source_makes_no_store_directory() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        let store = dir.path().join("store");
        let err = run_seed(&app, &store, &dir.path().join("missing"), None).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
        assert!(!store.exists(), "a failed seed makes no store directory");
    }

    /// [`has_refs`]: a store with the header and no ref (a seed that a
    /// crash stopped) has no branch; through the engine.
    #[test]
    fn test_has_refs_of_a_store_with_the_header_only() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = make_tempdir();
        crate::header::create(&app, dir.path()).unwrap();
        assert!(!has_refs(&app, dir.path()).unwrap());
    }

    /// [`dedup_bases`] gives the snapshot objects of the refs in the order
    /// of the refs (newest first), and none for no ref.
    #[test]
    fn test_dedup_bases_keep_the_order_of_the_refs() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();
        std::fs::write(source_dir.path().join("f"), b"one").unwrap();
        let named = |n: &str| SeedOptions { name: Some(n.into()), ..SeedOptions::default() };
        run_seed_opts(&app, store_dir.path(), source_dir.path(), &named("t1")).unwrap();
        std::fs::write(source_dir.path().join("g"), b"two").unwrap();
        run_seed_opts(&app, store_dir.path(), source_dir.path(), &named("t2")).unwrap();
        let es = chunk_store::engine::dir_store(store_dir.path()).unwrap();
        let snap = |t: &str| es.tag(t).unwrap().snap.expect("a seed tag has a snapshot object");
        let (s1, s2) = (snap("t1"), snap("t2"));
        assert_ne!(s1, s2);
        let got = dedup_bases(&app, store_dir.path(), &["t2".into(), "t1".into()]).unwrap();
        assert_eq!(got, vec![s2, s1]);
        assert!(dedup_bases(&app, store_dir.path(), &[]).unwrap().is_empty());
    }

    /// Seed commits the commit object to the branch of this host as the root of
    /// its first engine commit, with the properties of the branch in the note:
    /// the ID, the kind and the name of the branch.
    #[test]
    fn test_seed_commits_a_commit_object_with_the_properties_of_the_branch() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let branch = crate::host::default_branch().unwrap();
        let (io, commit) = crate::open::store_io_read_branch(&app, store_dir.path(), &branch).unwrap();
        let commit = commit.expect("the branch has a commit");
        assert_eq!(commit.kind, metadata::kinds::K_COMMIT, "the root of the commit is a commit object");
        let head = metadata::commit::read_head(io.store(), &commit).unwrap();
        assert_eq!(head.commit.0, commit.root.0, "the root is the head commit");
        let props = metadata::names::Props::decode(&commit.note).expect("the note holds the properties");
        assert_eq!((props.kind, props.name.as_deref()), (metadata::names::RefKind::Branch, Some(branch.as_str())));
        assert_ne!(props.id, metadata::names::RefId::NIL);
    }

    /// Seed a directory with one file — content is retrievable via get_node.
    #[test]
    fn test_seed_single_file_content_round_trip() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let content = b"hello from SliceFS seed test";
        std::fs::write(source_dir.path().join("hello.txt"), content).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io.clone(), &root).expect("load_from_root failed");

        // Find the file inode via lookup.
        let file_ino = reloaded.lookup(1, "hello.txt").expect("lookup failed");

        // Get the manifest (content digest).
        let manifest = reloaded.get_manifest(file_ino).expect("get_manifest failed");
        assert_eq!(manifest.len(), 1, "expected exactly one block in manifest");

        // Read the content back from the chunk store.
        let cs = crate::open::open(&app, store_dir.path()).unwrap();
        let read_back = content::get_all(&cs, &manifest[0]).expect("content read failed");
        assert_eq!(read_back, content.as_slice(), "content mismatch after round-trip");
    }

    /// Seed a directory with nested subdirectories — all dirs appear after load_from_root.
    #[test]
    fn test_seed_nested_directories() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        // Build: source/
        //   a/
        //     b/
        //       deep.txt
        //   top.txt
        std::fs::create_dir_all(source_dir.path().join("a").join("b")).unwrap();
        std::fs::write(source_dir.path().join("top.txt"), b"top level").unwrap();
        std::fs::write(source_dir.path().join("a").join("b").join("deep.txt"), b"deep file").unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // top.txt in root
        assert!(reloaded.lookup(1, "top.txt").is_ok(), "top.txt not found in root");

        // dir "a" in root
        let a_ino = reloaded.lookup(1, "a").expect("dir a not found");

        // dir "b" in a
        let b_ino = reloaded.lookup(a_ino, "b").expect("dir b not found");

        // deep.txt in b
        assert!(reloaded.lookup(b_ino, "deep.txt").is_ok(), "deep.txt not found in b");
    }

    /// A file larger than the read buffer is stored in parts and reads back
    /// byte-exact, with the correct size.
    #[test]
    fn test_seed_file_larger_than_read_buffer() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let data = content::tests::random_bytes(2 * content::READ_BUF + 4321, 9);
        std::fs::write(source_dir.path().join("big.bin"), &data).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let ino = reloaded.lookup(1, "big.bin").unwrap();
        assert_eq!(reloaded.get_inode(ino).unwrap().size, data.len() as u64);
        let manifest = reloaded.get_manifest(ino).unwrap();
        let cs = crate::open::open(&app, store_dir.path()).unwrap();
        assert_eq!(manifest[0], content::put_all(&cs, &data).unwrap(), "key differs from put_all");
        assert!(content::get_all(&cs, &manifest[0]).unwrap() == data, "content mismatch");
    }

    /// Seed preserves file metadata — size matches original file size in InodeMeta.
    #[test]
    fn test_seed_preserves_file_size() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store_dir = make_tempdir();
        let source_dir = make_tempdir();

        let content: Vec<u8> = (0u8..200u8).collect();
        std::fs::write(source_dir.path().join("sized.bin"), &content).unwrap();

        run_seed(&app, store_dir.path(), source_dir.path(), None).expect("seed failed");

        let (io, root) = seeded(store_dir.path());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let ino = reloaded.lookup(1, "sized.bin").unwrap();
        let meta = reloaded.get_inode(ino).unwrap();
        assert_eq!(meta.size, 200, "file size mismatch: expected 200, got {}", meta.size);
    }
}
