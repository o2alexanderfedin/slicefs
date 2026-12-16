//! `seed` subcommand — imports a directory tree into a SliceFS CAS store.
//!
//! Walks the source directory (depth first, names in byte order, with an
//! explicit stack of open directories), stores file content in the chunk
//! store (FastCDC + BLAKE3 in `pack/`) and builds inode and directory records
//! in `DictMetadataStore`. `--jobs N` workers store the content of N files at
//! the same time; one thread applies every metadata change in walk order, so
//! the root ID does not depend on N (see `seed_tree`). It keeps the facts of the source (D-4 of Phase 49,
//! see `Walk`): symlinks (never followed), hard links, directory mtimes,
//! raw names, FIFOs and devices; it skips sockets. Then it commits:
//!
//! - into a new store (or a store with a header and no ref: a seed that a
//!   crash stopped), with no `--name`: the first commit of the branch of this
//!   host, with a snapshot object;
//! - into a store with data, or with `--name`: a new root (OBJ-04, R-1 of
//!   Phase 49). A lean writer (`ChunkStore::open_lean`: a lease, no branch, no
//!   journal) puts the data and the nodes and publishes one tag with a
//!   snapshot object. The tag has no parent. Its name is `--name`, else the
//!   text of its ID. A name that a tag of the same tree has already is a
//!   success (D-6 of Phase 49), and nothing is written: a hash-only pass
//!   computes the tree before any writer opens (#623, see `new_root`). With
//!   no `--name`, a live tag or branch of the
//!   same tree is a success too, and nothing is made (#621, see
//!   `RefMap::same_tree_root`): so a repeat of a seed makes no new root.
//!
//! With `--tar-view`, the seed also stores the canonical tar of the stored
//! tree as a view (`crate::tar::view`, D-1 of Phase 49) before the commit,
//! and the commit object links it.
//!
//! Both writers renew their lease from a [`RenewThread`] (R-2), so a seed
//! that runs longer than the lease (`Tuning::expire`) keeps its packs against
//! a collector.
//!
//! Metadata nodes and file content go to `pack/`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use crate::content::{self, Content};
use crate::lease::RenewThread;
use crate::spill_map::{SpillMap, SpillStats};
use object_core::extsort::{RecReader, SortCfg, SortedFile, Sorter, TmpDir, MERGE_FAN_IN};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use chunk_store::{ChunkProfile, ObjectId};
use metadata::names::{Props, RefError, RefId, RefKind, TagLook};
use metadata::store::{DictMetadataStore, RefsInit};
use crate::{Hashers, HostPlaces, OpenMode, StoreOpener};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, InodeId, MetadataStore};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// The error type of a seed.
pub(crate) type SeedResult<T> = Result<T, Box<dyn std::error::Error>>;

// POSIX type bits
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

/// The type of [`SeedHooks::before_open`].
pub type OpenHook = Arc<dyn Fn(&Path) -> std::io::Result<()> + Send + Sync>;

/// Test seams of a seed (none by default). No `static`: a test gives them in
/// [`SeedOptions::hooks`].
#[derive(Clone, Default)]
pub struct SeedHooks {
    /// Called after each regular file is stored, before the next one.
    pub after_file: Option<Arc<dyn Fn() + Send + Sync>>,
    /// No renew thread: only for a test that shows the loss without it.
    pub no_renew: bool,
    /// Called by a worker before it opens a file; an error is an error of
    /// that file (as if it went away). It can hold the worker.
    pub before_open: Option<OpenHook>,
    /// Called by the walk when 2 * jobs files are in flight and it must wait.
    pub walk_full: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Called when the walk thread or a worker ends.
    pub thread_end: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for SeedHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SeedHooks")
            .field("after_file", &self.after_file.is_some())
            .field("no_renew", &self.no_renew)
            .field("before_open", &self.before_open.is_some())
            .field("walk_full", &self.walk_full.is_some())
            .field("thread_end", &self.thread_end.is_some())
            .finish()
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
    /// scratch, removed when the seed ends). `None`: the folder
    /// `slicefs-seed` in [`std::env::temp_dir`].
    pub scratch: Option<PathBuf>,
    /// The most names of one directory that the walk holds in RAM; a
    /// directory with more names is sorted in scratch files. Each open
    /// directory level holds at most this many, so RAM is at most the depth
    /// of the tree times this budget. `None`: [`DEFAULT_NAME_BUDGET`].
    pub name_budget: Option<usize>,
    /// The most bytes of the hard-link map in RAM; past it, the map spills
    /// to scratch files. `None`: [`DEFAULT_LINK_BUDGET`].
    pub link_budget: Option<usize>,
    /// `--jobs`: the files whose content the seed chunks and stores at the
    /// same time. `None`: [`default_jobs`].
    pub jobs: Option<usize>,
    /// `--tar-view`: store the canonical tar of the seeded tree as a view
    /// that the commit object links (D-1 of Phase 49).
    pub tar_view: bool,
}

/// The default of [`SeedOptions::name_budget`]: 65,536 names (16 MiB of
/// sort records) for each open directory level.
pub const DEFAULT_NAME_BUDGET: usize = 1 << 16;

/// The default of [`SeedOptions::link_budget`]: 64 MiB (as the canonical tar
/// walk).
pub const DEFAULT_LINK_BUDGET: usize = 64 << 20;

/// The most workers that [`default_jobs`] gives.
pub const MAX_DEFAULT_JOBS: usize = 8;

/// The default of [`SeedOptions::jobs`] and of `seed --jobs`: the CPU count,
/// at most [`MAX_DEFAULT_JOBS`].
pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map(std::num::NonZeroUsize::get).unwrap_or(1).min(MAX_DEFAULT_JOBS)
}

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
    /// The worker threads that chunked file content.
    pub workers: usize,
    /// The most files in flight at one time (sent to a worker, not yet
    /// applied): at most 2 * jobs.
    pub jobs_in_flight_high_water: usize,
    /// The most results that waited in the reorder buffer at one time.
    pub reorder_high_water: usize,
    /// The counts of the tar view (`--tar-view`), or `None`.
    pub view: Option<crate::tar::view::ViewStats>,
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
    let Prepared { has_data, made_store, snaps, node_id } = prepare_store(app, store_path, opts)?;
    let run = crate::transition::Run { cmd: crate::transition::Cmd::Seed, made_store, has_data, named: opts.name.is_some() };
    crate::transition::warn(run, store_path, || app.branch());

    let seed = Seed { app, store: store_path, source: source_dir, source_meta: &source_meta, node_id, opts };
    let stats = match has_data || opts.name.is_some() {
        true => seed_new_root(&seed, &snaps)?,
        false => seed_on_branch(&seed)?,
    };
    if let Some(line) = skipped_note(&stats) {
        eprintln!("{line}");
    }
    Ok(stats)
}

/// What [`prepare_store`] found: the store has data, the run made the store
/// (it had no header), the snapshot objects of `--dedup-from`, and the node
/// ID of the store header.
pub(crate) struct Prepared {
    pub(crate) has_data: bool,
    pub(crate) made_store: bool,
    pub(crate) snaps: Vec<storage::SnapName>,
    pub(crate) node_id: [u8; 16],
}

/// The checks of a seed or an import before its first write of a tree, and
/// the header of a new store (`seed` and `import` share them).
pub(crate) fn prepare_store(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, opts: &SeedOptions) -> SeedResult<Prepared> {
    if let Some(n) = &opts.name {
        crate::roots::check_name(n)?;
    }
    // Then the store with data: its header and a ref (a branch or a tag). The
    // tag `sys/format` is looked at first and read only, so a refused seed
    // writes nothing. A salt or profile that differs is refused first (M18,
    // M16), then a header that this build may not write (M1, M5, M6w). A
    // store that has the header and no ref is a seed that a crash stopped: it
    // goes on as a new store.
    let had_header = crate::header::read(app, store_path)?.is_some();
    let has_data = had_header && has_refs(app, store_path)?;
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
    Ok(Prepared { has_data, made_store: !had_header, snaps, node_id })
}

/// The note line of the files that a seed skipped (sockets: a socket has
/// nothing to store), or `None`.
fn skipped_note(stats: &SeedStats) -> Option<String> {
    match stats.sockets {
        0 => None,
        1 => Some("seed: skipped 1 socket".to_owned()),
        n => Some(format!("seed: skipped {n} sockets")),
    }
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
fn seed_on_branch(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>) -> SeedResult<SeedStats> {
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
    cs.wait_for_upload_slots()?;
    let target = format!("the branch {branch}");
    let renew = start_renew(&cs, &target, &seed.opts.hooks);
    let made = fill(seed, &io, &cs, &note).and_then(|(commit, stats)| {
        // The end of a seed is a published snapshot: its commit gets a
        // snapshot metadata object (D-16).
        cs.commit_branch_with_snapshot(&log, ObjectId(commit.0), metadata::kinds::K_COMMIT, &note, None)?;
        Ok(stats)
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

/// A new root of a seed: see [`new_root`]. A seed with no `--name` takes a
/// live root of the same tree (#621).
fn seed_new_root(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>, snaps: &[storage::SnapName]) -> SeedResult<SeedStats> {
    let any_root = seed.opts.name.is_none();
    new_root(seed.app, seed.store, seed.opts, snaps, any_root, |io, cs, note| fill(seed, io, cs, note))
}

/// A new root (R-1), for a seed and an import: a lean writer puts the tree
/// that `build` makes (it gets the node store, its front and the note of the
/// commit, and gives the commit object) and publishes one tag with a
/// snapshot object. No branch, no journal, no parent. The tag is
/// `opts.name`, else the text of its ID. It prints the ID of the tag (and
/// its name) on stdout, or the ID and the name of the root that was there.
///
/// A given name is looked at before any writer opens (#623,
/// `RefMap::look_tag`), so each refusal below comes before any write:
/// - a live tag of the name: `build` runs on hash-only fronts (see
///   [`repeat`]). The same tree is a success that makes nothing (the note of
///   [`same_tree_note`]); another tree is the error of [`taken_text`];
/// - any other holder of the name (a deleted tag in its grace time, a pin)
///   is `NameTaken`; a tag whose note or commit object does not read is an
///   error that names the tag;
/// - a free name: the writer makes the tag. When older tags have the same
///   tree, the note of [`same_tree_as_note`] names the oldest of them.
///
/// The `--tar-view` rule for a tag of the same tree (a tag never changes, so
/// it cannot get a view): a tag with no view refuses a seed or an import
/// with `opts.tar_view`; a view that the build made must have the root of
/// the view of the tag. A seed on hash-only fronts makes no view (its content
/// front keeps no file content, which the view reads), so there the trees
/// are compared only. See [`check_view`].
///
/// With `any_root` (a seed with no name), a live tag or branch of the same
/// tree, and of the same view with `opts.tar_view`, is a success, and no tag
/// is made (#621, `RefMap::same_tree_root`).
pub(crate) fn new_root<T>(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    opts: &SeedOptions,
    snaps: &[storage::SnapName],
    any_root: bool,
    build: impl FnOnce(&Arc<Mutex<metadata::store_io::StoreIo>>, &Content, &[u8]) -> SeedResult<(ObjectKey, T)>,
) -> SeedResult<T> {
    let now = crate::roots::Now::read();
    let mut props = Props::new(RefId::new_v7(now.ms, content::random_bytes::<10>()?), RefKind::Tag, now.secs);
    props.name = opts.name.clone();
    let note = props.encode()?;
    let engine_name = props.name.clone().unwrap_or_else(|| props.id.to_string());
    let refs = crate::open::ref_map(app, store)?;
    // A given name is looked at before any writer opens (#623): a live tag
    // of the name gets a hash-only build, which writes nothing.
    if opts.name.is_some() {
        match refs.look_tag(&engine_name)? {
            TagLook::Free => {}
            TagLook::Tag(info, theirs) => return repeat(app, store, opts, &engine_name, &info, &theirs, &note, build),
            TagLook::Taken => return Err(RefError::NameTaken(engine_name).into()),
        }
    }
    let io = Arc::new(Mutex::new(crate::open::store_io_lean(app, store, snaps)?));
    let cs = Arc::clone(io.lock().unwrap().store());
    cs.wait_for_upload_slots()?;
    let target = format!("the tag {}", crate::roots::printable(&engine_name));
    let renew = start_renew(&cs, &target, &opts.hooks);
    let made = build(&io, &cs, &note).and_then(|(commit, out)| {
        let made = metadata::commit::Commit::decode(&cs.read(&ObjectId(commit.0))?)?;
        let view = made.view.as_ref().map(|v| &v.root);
        if any_root && let Some(info) = refs.same_tree_root(&made.tree, view)? {
            return Ok((Outcome::Root(info), out));
        }
        // Looked up before the publish, so the new tag is not one of them.
        let older = match opts.name.is_some() {
            true => refs.oldest_tag_of_tree(&made.tree)?,
            false => None,
        };
        let got = match publish_root(&refs, &cs, &engine_name, commit, &made.tree, &note)? {
            Some((info, theirs)) => {
                check_view(&engine_name, opts.tar_view, theirs.view.as_ref(), made.view.as_ref())?;
                Outcome::Same(info)
            }
            None => Outcome::New(older),
        };
        Ok((got, out))
    });
    // The counts of the base lookup (D-9), read before the writer closes.
    let counts = cs.base_counts();
    let (got, out) = finish(&cs, renew, &target, made)?;
    if let Some(line) = base_counts_line(snaps, counts) {
        eprintln!("{line}");
    }
    match got {
        Outcome::Root(info) => {
            eprintln!("{}", crate::roots::existed_note(&info));
            println!("{}", tag_line(&info.id, info.props.name.as_deref()));
        }
        Outcome::Same(info) => {
            eprintln!("{}", same_tree_note(&engine_name));
            println!("{}", tag_line(&info.id, info.props.name.as_deref()));
        }
        Outcome::New(older) => {
            println!("{}", tag_line(&props.id, props.name.as_deref()));
            if let Some(o) = older {
                eprintln!("{}", same_tree_as_note(&o));
            }
        }
    }
    Ok(out)
}

/// What the writer of [`new_root`] gave.
enum Outcome {
    /// A live root of the same tree that `any_root` found: nothing was made.
    Root(metadata::names::RefInfo),
    /// The tag of the name, of the same tree, made by another seed during
    /// this one: nothing was made.
    Same(metadata::names::RefInfo),
    /// A new tag, and the oldest older tag of the same tree.
    New(Option<metadata::names::RefInfo>),
}

/// A seed or an import with the name of the live tag `info` (commit
/// `theirs`), #623: `build` runs on the hash-only fronts of the store
/// ([`crate::open::hash_only_fronts`]): no writer, no lease, no write to the
/// store. The same tree prints the note of [`same_tree_note`] and the line of
/// the tag, and nothing is made; another tree is the error of
/// [`taken_text`].
#[allow(clippy::too_many_arguments, reason = "the parts of new_root that a repeat needs")]
fn repeat<T>(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    opts: &SeedOptions,
    engine_name: &str,
    info: &metadata::names::RefInfo,
    theirs: &metadata::commit::Commit,
    note: &[u8],
    build: impl FnOnce(&Arc<Mutex<metadata::store_io::StoreIo>>, &Content, &[u8]) -> SeedResult<(ObjectKey, T)>,
) -> SeedResult<T> {
    // A tar view puts nodes of kind 1 and reads them back; file chunks are
    // never read back.
    let keep = match opts.tar_view {
        true => chunk_store::Keep::Nodes,
        false => chunk_store::Keep::Nothing,
    };
    let scratch = opts.scratch.clone().unwrap_or_else(|| std::env::temp_dir().join("slicefs-seed"));
    let (node_io, files) = crate::open::hash_only_fronts(app, store, keep, &scratch)?;
    let nodes = Arc::clone(node_io.store());
    let io = Arc::new(Mutex::new(node_io));
    let (commit, out) = build(&io, &files, note)?;
    // The commit object is in the node front, which keeps every object.
    let made = metadata::commit::Commit::decode(&nodes.read(&ObjectId(commit.0))?)?;
    if made.tree != theirs.tree {
        return Err(taken_text(engine_name).into());
    }
    check_view(engine_name, opts.tar_view, theirs.view.as_ref(), made.view.as_ref())?;
    eprintln!("{}", same_tree_note(engine_name));
    println!("{}", tag_line(&info.id, info.props.name.as_deref()));
    Ok(out)
}

/// The note of a seed or an import whose name is a tag of the same tree:
/// nothing was made (#623).
fn same_tree_note(engine_name: &str) -> String {
    format!("note: tag {} exists with the same tree; nothing was made", crate::roots::printable(engine_name))
}

/// The error of a seed or an import whose name is a tag of another tree
/// (#623).
fn taken_text(engine_name: &str) -> String {
    format!("tag {} is taken by another tree", crate::roots::printable(engine_name))
}

/// The note of a new tag whose tree the older tag `other` has (#623).
fn same_tree_as_note(other: &metadata::names::RefInfo) -> String {
    format!("note: the tree is the same as tag {}", crate::roots::printable(&other.engine_name))
}

/// The `--tar-view` rule for the tag `engine_name` of the same tree, whose
/// view is `theirs` (see [`new_root`]): with `tar_view`, a tag with no view
/// is refused, and so is a view root other than the root of `made`, the view
/// that the build made. A build that made no view (a seed on hash-only
/// fronts) compares no view root.
fn check_view(engine_name: &str, tar_view: bool, theirs: Option<&metadata::commit::View>, made: Option<&metadata::commit::View>) -> SeedResult<()> {
    let why = match (tar_view, theirs, made) {
        (false, ..) => return Ok(()),
        (true, None, _) => "has no tar view",
        (true, Some(t), Some(m)) if t.root != m.root => "has another tar view",
        (true, Some(_), _) => return Ok(()),
    };
    Err(format!("the tag {} exists with the same tree but {why}; use another name", crate::roots::printable(engine_name)).into())
}

/// The note line of the base lookup of `--dedup-from` (D-9, plan 49-16):
/// the objects that the base snapshots gave, the reads of them, and the
/// bases that were gone or damaged. `None` with no base.
fn base_counts_line(snaps: &[storage::SnapName], counts: Option<storage_engine::dedup::BaseCounts>) -> Option<String> {
    let c = counts.filter(|_| !snaps.is_empty())?;
    Some(format!("dedup-from: {} objects found in the base snapshots ({} reads, {} bases not read)", c.found, c.reads, c.unread))
}

/// The tag `engine_name` of the commit object `commit` (note `note`) from the
/// lean front `cs`. `Some`: a live tag of the same tree `tree` that another
/// seed made during this one, with its commit object, and nothing is made.
/// A live tag of another tree is the error of [`taken_text`], any other
/// holder of the name `NameTaken`.
fn publish_root(
    refs: &metadata::names::RefMap,
    cs: &Content,
    engine_name: &str,
    commit: ObjectKey,
    tree: &ObjectKey,
    note: &[u8],
) -> SeedResult<Option<(metadata::names::RefInfo, metadata::commit::Commit)>> {
    match cs.publish_snapshot_tag(engine_name, ObjectId(commit.0), metadata::kinds::K_COMMIT, note) {
        Ok(_) => Ok(None),
        // Made meanwhile, or a deleted name in its grace time.
        Err(chunk_store::Error::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists => match refs.look_tag(engine_name)? {
            TagLook::Tag(info, theirs) if theirs.tree == *tree => Ok(Some((*info, *theirs))),
            TagLook::Tag(..) => Err(taken_text(engine_name).into()),
            TagLook::Free | TagLook::Taken => Err(RefError::NameTaken(engine_name.to_owned()).into()),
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
/// commit object, whose note is `note`. Returns the commit object and the
/// counts of the walk.
fn fill(seed: &Seed<'_, impl StoreOpener + HostPlaces + Hashers>, io: &Arc<Mutex<metadata::store_io::StoreIo>>, cs: &Content, note: &[u8]) -> SeedResult<(ObjectKey, SeedStats)> {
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
    let opts = seed.opts;
    let scratch = opts.scratch.clone().unwrap_or_else(|| std::env::temp_dir().join("slicefs-seed"));
    let mut stats = seed_tree(seed.source, &meta_store, cs, opts, scratch)?;

    // The tar view (D-1 of Phase 49): the canonical tar of the tree that was
    // just stored, made before the commit, so the commit object links it.
    // A hash-only content front keeps no file content, which the view
    // reads: a repeat compares the trees only (see `repeat`).
    if opts.tar_view && !cs.is_hash_only() {
        // Its scratch folder is new for this run, in `--scratch` or else in
        // the temp folder itself: no fixed shared folder is made for it.
        let base = opts.scratch.clone().unwrap_or_else(std::env::temp_dir);
        stats.view = Some(store_view(&meta_store, cs, &base, opts.link_budget.unwrap_or(DEFAULT_LINK_BUDGET))?);
    }

    // Commit the metadata nodes into the chunk store; get the root key.
    meta_store.commit()?;
    Ok((meta_store.head_commit().ok_or("seed: the commit wrote no commit object")?, stats))
}

/// Stores the tar view of the tree of `meta` and sets it as the view of the
/// next commit. The hard-link map of the walk spills into a folder of its
/// own in `base` (its files have no name), and the folder goes when the view
/// is made.
fn store_view(meta: &DictMetadataStore, cs: &Content, base: &Path, link_budget: usize) -> SeedResult<crate::tar::view::ViewStats> {
    std::fs::create_dir_all(base).map_err(|e| format!("seed: scratch folder {}: {e}", base.display()))?;
    let scratch = tempfile::Builder::new()
        .prefix("slicefs-view-")
        .tempdir_in(base)
        .map_err(|e| format!("seed: scratch folder in {}: {e}", base.display()))?;
    let walk = crate::tar::tree::WalkOptions { scratch: scratch.path().to_path_buf(), link_budget };
    let (root, _, view) = crate::tar::view::build_view(meta, cs, &walk).map_err(|e| format!("seed: the tar view: {e}"))?;
    meta.set_next_view(Some(metadata::commit::View { kind: metadata::commit::VIEW_TAR_V1, root }));
    Ok(view)
}

/// The snapshot objects of the refs of `--dedup-from`, in their order. A ref
/// that does not resolve, or whose commit has no snapshot object, is refused.
/// It reads the refs only.
pub(crate) fn dedup_bases(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, sels: &[String]) -> SeedResult<Vec<storage::SnapName>> {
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

/// The bytes of one sort record of a name: the name bytes, padded with 0
/// bytes, and the length of the name in the last byte. A name has no 0 byte,
/// so the byte order of the records is the byte order of the names.
const NAME_REC: usize = 256;

/// The sort record of the name bytes `name` of an entry of `dir` (at most
/// 255 bytes: the name rule of the store).
fn name_record(name: &[u8], dir: &Path) -> WalkResult<[u8; NAME_REC]> {
    if name.len() >= NAME_REC {
        return Err(format!("{}: a name of {} bytes is longer than 255 bytes", dir.display(), name.len()).into());
    }
    let mut rec = [0u8; NAME_REC];
    rec[..name.len()].copy_from_slice(name);
    rec[NAME_REC - 1] = name.len() as u8;
    Ok(rec)
}

/// The names of one source directory, in byte order.
enum Names {
    /// In RAM: sorted, last name first (`pop` gives the next one).
    Ram(Vec<Vec<u8>>),
    /// Sorted in a scratch file (removed on drop).
    Disk { reader: RecReader<NAME_REC>, _file: SortedFile<NAME_REC> },
}

impl Names {
    /// The next name, or `None` at the end.
    fn next(&mut self) -> WalkResult<Option<Vec<u8>>> {
        match self {
            Names::Ram(v) => Ok(v.pop()),
            Names::Disk { reader, .. } => Ok(reader.next_rec()?.map(|r| r[..r[NAME_REC - 1] as usize].to_vec())),
        }
    }

    /// The names that it holds in RAM.
    fn in_ram(&self) -> usize {
        match self {
            Names::Ram(v) => v.len(),
            Names::Disk { .. } => 0,
        }
    }
}

/// One open directory of the walk: the source path, the source mtime (sent
/// when the level ends; `None` for the root, whose times `fill` sets) and
/// the names not yet visited.
struct Level {
    path: PathBuf,
    mtime: Option<(i64, u32)>,
    names: Names,
}

/// The error type of the walk thread and the workers (it crosses threads).
type WalkResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// The error of a walk whose apply thread stopped first (the apply error is
/// the one that the seed gives).
const STOPPED: &str = "seed: the apply thread stopped";

/// The ops that the walk may be ahead of the apply thread, past the files
/// in flight: directories, symlinks and other names.
const OPS_AHEAD: usize = 64;

/// The key of a source inode in the hard-link maps: its device and inode
/// numbers.
type LinkKey = [u8; 16];

/// One step of the walk, sent to the apply thread in walk order.
enum Op {
    /// A directory in the open directory; it opens.
    Dir { name: Vec<u8>, meta: InodeMeta },
    /// The open directory ends: its source mtime.
    DirEnd { mtime: (i64, u32) },
    /// A regular file whose content is the file job `seq`; `meta` has no
    /// size yet. `key`: the first name of a source inode with more links.
    File { name: Vec<u8>, meta: InodeMeta, key: Option<LinkKey>, seq: u64 },
    /// A symlink (D-4) with its target bytes.
    Symlink { name: Vec<u8>, meta: InodeMeta, target: Vec<u8>, key: Option<LinkKey> },
    /// A FIFO, or a char or block device (`device`): no content.
    Special { name: Vec<u8>, meta: InodeMeta, key: Option<LinkKey>, device: bool },
    /// A further name of a source inode that an op before it stored.
    Link { name: Vec<u8>, key: LinkKey },
}

/// A file job of a worker: the content of the file `path`.
struct Job {
    seq: u64,
    path: PathBuf,
}

/// The result of a file job: its sequence number, and the content key and
/// size, or the error text (with the path).
type Done = (u64, Result<(ObjectKey, u64), String>);

/// The tree of `source` into `meta` (front `cs`), with
/// [`SeedOptions::jobs`] workers (OBJ-04):
///
/// - the walk thread ([`Walk`]) lists the tree in order and sends each step
///   to the apply thread, and each regular file as a job to the workers;
/// - each worker streams the content of one file at a time through the
///   chunker (fixed buffer) into the chunk store;
/// - the apply thread (this thread, [`apply_in_order`]) makes every metadata
///   change in walk order.
///
/// So the root ID does not depend on the job count. At most 2 * jobs files
/// are in flight (sent to a worker, not yet applied): the reorder buffer
/// holds results only (content key and size), never data. The first error
/// stops the seed; every thread is joined, and nothing is published.
fn seed_tree(source: &Path, meta: &DictMetadataStore, cs: &Content, opts: &SeedOptions, scratch: PathBuf) -> SeedResult<SeedStats> {
    let jobs = opts.jobs.unwrap_or_else(default_jobs).max(1);
    let window = 2 * jobs;
    // The link budget is for both hard-link maps: the walk keeps the source
    // inodes that it saw (16-byte records), the apply thread the stored
    // inode of each (24-byte records).
    let link_budget = opts.link_budget.unwrap_or(DEFAULT_LINK_BUDGET);
    let seen_budget = link_budget * 2 / 5;
    let (op_tx, op_rx) = mpsc::sync_channel::<Op>(window + OPS_AHEAD);
    // The slots of the window: the walk puts one in before each file job,
    // the apply thread takes it out when it has applied the file.
    let (slot_tx, slot_rx) = mpsc::sync_channel::<()>(window);
    // No bound needed: the slots hold the jobs and the results to 2 * jobs.
    let (job_tx, job_rx) = mpsc::channel::<Job>();
    let (done_tx, done_rx) = mpsc::channel::<Done>();
    let job_rx = Mutex::new(job_rx);
    let applied = AtomicU64::new(0);
    let stop = AtomicBool::new(false);
    let workers = AtomicUsize::new(0);
    let hooks = &opts.hooks;
    let walk = Walk {
        ops: op_tx,
        jobs: job_tx,
        slots: slot_tx,
        applied: &applied,
        hooks,
        name_budget: opts.name_budget.unwrap_or(DEFAULT_NAME_BUDGET).max(1),
        seen: SpillMap::new(scratch.clone(), seen_budget),
        scratch: scratch.clone(),
        issued: 0,
        stats: SeedStats::default(),
    };
    let mut apply = Apply { meta, cs, after_file: hooks.after_file.as_deref(), links: SpillMap::new(scratch, link_budget - seen_budget), stats: SeedStats::default() };
    let (walked, made) = std::thread::scope(|s| {
        let walker = s.spawn(move || {
            let _end = ThreadEnd(hooks.thread_end.as_deref());
            let mut walk = walk;
            walk.run(source).map(|()| walk.stats)
        });
        for _ in 0..jobs {
            let done = done_tx.clone();
            let (job_rx, stop, workers) = (&job_rx, &stop, &workers);
            s.spawn(move || work(job_rx, done, cs, hooks, stop, workers));
        }
        drop(done_tx);
        // The receivers drop when it returns: a walk that waits on a full
        // channel then stops, and the workers end with the jobs.
        let made = apply_in_order(&mut apply, op_rx, done_rx, slot_rx, &applied);
        if made.is_err() {
            stop.store(true, Ordering::Relaxed);
        }
        (walker.join(), made)
    });
    made?;
    let walked = walked.unwrap_or_else(|p| std::panic::resume_unwind(p)).map_err(|e| -> Box<dyn std::error::Error> { e })?;
    let mut stats = apply.stats;
    (stats.dirs, stats.sockets, stats.names_in_ram_high_water, stats.name_spills) = (walked.dirs, walked.sockets, walked.names_in_ram_high_water, walked.name_spills);
    stats.jobs_in_flight_high_water = walked.jobs_in_flight_high_water;
    stats.links = apply.links.stats();
    stats.workers = workers.load(Ordering::Relaxed);
    Ok(stats)
}

/// A worker: it takes file jobs until the walk ends, and sends each result.
/// After an error of the seed (`stop`) it drops its jobs.
fn work(jobs: &Mutex<mpsc::Receiver<Job>>, done: mpsc::Sender<Done>, cs: &Content, hooks: &SeedHooks, stop: &AtomicBool, workers: &AtomicUsize) {
    let _end = ThreadEnd(hooks.thread_end.as_deref());
    workers.fetch_add(1, Ordering::Relaxed);
    loop {
        let next = jobs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).recv();
        let Ok(job) = next else { return };
        if stop.load(Ordering::Relaxed) {
            continue;
        }
        // A panic is an error of this file: the apply thread must not wait
        // for a result that never comes.
        let stored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store_file(&job.path, cs, hooks)))
            .unwrap_or_else(|_| Err(format!("{}: the seed worker panicked", job.path.display())));
        if done.send((job.seq, stored)).is_err() {
            return;
        }
    }
}

/// The content of the file `path` into the chunk store: streamed through
/// the chunker (FastCDC chunks) with a fixed buffer, so the memory does not
/// depend on the file size. An error names the path.
fn store_file(path: &Path, cs: &Content, hooks: &SeedHooks) -> Result<(ObjectKey, u64), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(h) = &hooks.before_open {
        h(path).map_err(fail)?;
    }
    let mut file = std::fs::File::open(path).map_err(fail)?;
    content::put_reader(cs, &mut file).map_err(fail)
}

/// Calls the `thread_end` hook when a thread of a seed ends (also by a
/// panic).
struct ThreadEnd<'a>(Option<&'a (dyn Fn() + Send + Sync)>);

impl Drop for ThreadEnd<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.0 {
            f();
        }
    }
}

/// The metadata side of a seed: the apply thread.
struct Apply<'a> {
    meta: &'a DictMetadataStore,
    cs: &'a Content,
    after_file: Option<&'a (dyn Fn() + Send + Sync)>,
    /// The source inodes with more links (key) to the stored inode.
    links: SpillMap<16, 8>,
    stats: SeedStats,
}

impl Apply<'_> {
    /// Keep the stored inode `ino` of the source inode `key` (more links).
    fn remember(&mut self, key: Option<LinkKey>, ino: InodeId) -> SeedResult<()> {
        if let Some(k) = key {
            self.links.insert(k, ino.to_be_bytes())?;
        }
        Ok(())
    }

    /// A new inode `meta` named `name` in `parent`.
    fn create(&self, parent: InodeId, name: &[u8], meta: &InodeMeta) -> SeedResult<InodeId> {
        let ino = self.meta.create_inode(meta)?;
        self.meta.link_name(parent, name, ino)?;
        Ok(ino)
    }
}

/// Apply the ops of the walk strictly in walk order, so the tree (and its
/// root ID) does not depend on the job count. The op of a file waits for the
/// result of its job; results of later jobs wait in the reorder buffer
/// ([`result_of`]). When a file is applied, its slot of the window is free.
/// The ops are the order of the serial walk: each inode is made at the same
/// point, so it gets the same inode number.
fn apply_in_order(a: &mut Apply<'_>, ops: mpsc::Receiver<Op>, done: mpsc::Receiver<Done>, slots: mpsc::Receiver<()>, applied: &AtomicU64) -> SeedResult<()> {
    let mut open: Vec<InodeId> = vec![1];
    let mut early = HashMap::new();
    for op in ops {
        let parent = *open.last().ok_or("seed: no open directory")?;
        match op {
            Op::Dir { name, meta } => open.push(a.meta.create_directory_name(parent, &name, &meta)?),
            Op::DirEnd { mtime } => {
                if open.len() < 2 {
                    return Err("seed: a directory end with no open directory".into());
                }
                set_dir_mtime(a.meta, parent, mtime)?;
                open.pop();
            }
            Op::File { name, mut meta, key, seq } => {
                let (content, size) = result_of(seq, &mut early, &done, &mut a.stats)??;
                // First the count, then the slot: the walk never sees more
                // than 2 * jobs in flight.
                applied.fetch_add(1, Ordering::Release);
                let _ = slots.recv();
                meta.size = size;
                let ino = a.create(parent, &name, &meta)?;
                a.meta.set_manifest(ino, &[content])?;
                a.stats.files += 1;
                if let Some(f) = a.after_file {
                    f();
                }
                a.remember(key, ino)?;
            }
            Op::Symlink { name, mut meta, target, key } => {
                let content = content::put_all(a.cs, &target)?;
                meta.size = target.len() as u64;
                let ino = a.create(parent, &name, &meta)?;
                a.meta.set_manifest(ino, &[content])?;
                a.stats.symlinks += 1;
                a.remember(key, ino)?;
            }
            Op::Special { name, meta, key, device } => {
                let ino = a.create(parent, &name, &meta)?;
                match device {
                    true => a.stats.devices += 1,
                    false => a.stats.fifos += 1,
                }
                a.remember(key, ino)?;
            }
            Op::Link { name, key } => {
                let ino = a.links.get(&key)?.map(u64::from_be_bytes).ok_or("seed: a further name of an inode that was not stored")?;
                a.meta.link_name(parent, &name, ino)?;
                a.meta.modify_inode(ino, |m| m.nlinks += 1)?;
                a.stats.hard_links += 1;
            }
        }
    }
    Ok(())
}

/// The result of the file job `seq`: from the reorder buffer `early`, else
/// from `done`; a result of a later job waits in `early` (at most 2 * jobs).
fn result_of(seq: u64, early: &mut HashMap<u64, Result<(ObjectKey, u64), String>>, done: &mpsc::Receiver<Done>, stats: &mut SeedStats) -> SeedResult<Result<(ObjectKey, u64), String>> {
    loop {
        if let Some(r) = early.remove(&seq) {
            return Ok(r);
        }
        let (s, r) = done.recv().map_err(|_| "seed: the workers stopped before the last file")?;
        if s == seq {
            return Ok(r);
        }
        early.insert(s, r);
        stats.reorder_high_water = stats.reorder_high_water.max(early.len());
    }
}

/// The walk of a seed (D-4 of Phase 49), on its own thread: depth first,
/// names in byte order. It sends each step to the apply thread in walk
/// order, so two seeds of one tree give one root ID.
///
/// - Below the source root no symlink is followed (`lstat`); a symlink is
///   stored as a symlink with its target bytes.
/// - A name is stored as its raw bytes (UTF-8 or not).
/// - A directory keeps its mtime, set after its last child.
/// - A file with more than one link is stored once; each further name of it
///   in the tree is a link to the stored inode (the maps of (dev, ino)
///   spill past their RAM budget).
/// - A FIFO is stored (mode, no content); a char or block device is stored
///   with its `rdev` in the stored form ([`stored_rdev`], Q-49-2); a socket
///   is skipped and counted.
///
/// RAM: an explicit stack of open levels (no recursion); each holds its
/// names in RAM up to the name budget, else in a sorted scratch file. So RAM
/// is at most the depth times the budget, and never grows with the entry
/// count of a directory. The channels to the apply thread and the workers
/// are bounded (see [`seed_tree`]).
struct Walk<'a> {
    ops: mpsc::SyncSender<Op>,
    jobs: mpsc::Sender<Job>,
    slots: mpsc::SyncSender<()>,
    /// The files that the apply thread applied (for the in-flight count).
    applied: &'a AtomicU64,
    hooks: &'a SeedHooks,
    scratch: PathBuf,
    name_budget: usize,
    /// The source inodes with more links that the walk saw.
    seen: SpillMap<16, 0>,
    /// The file jobs sent.
    issued: u64,
    stats: SeedStats,
}

impl Walk<'_> {
    /// Walk the source root `root` into the stored root (inode 1).
    fn run(&mut self, root: &Path) -> WalkResult<()> {
        let names = self.list(root, 0)?;
        let mut stack = vec![Level { path: root.to_path_buf(), mtime: None, names }];
        while let Some(top) = stack.last_mut() {
            let Some(name) = top.names.next()? else {
                if let Some(mtime) = top.mtime {
                    self.send(Op::DirEnd { mtime })?;
                }
                stack.pop();
                continue;
            };
            let path = top.path.join(std::ffi::OsStr::from_bytes(&name));
            let fs_meta = std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if fs_meta.is_dir() {
                self.send(Op::Dir { name, meta: dir_inode_meta(&fs_meta) })?;
                self.stats.dirs += 1;
                let held = stack.iter().map(|l| l.names.in_ram()).sum();
                let names = self.list(&path, held)?;
                stack.push(Level { path, mtime: Some(dir_mtime(&fs_meta)), names });
            } else {
                self.entry(name, &path, &fs_meta)?;
            }
        }
        Ok(())
    }

    /// Send `op` to the apply thread (it waits when the channel is full).
    fn send(&self, op: Op) -> WalkResult<()> {
        self.ops.send(op).map_err(|_| STOPPED.into())
    }

    /// The names of the source directory `dir` in byte order: in RAM up to
    /// the name budget, else sorted in scratch files. `held` is the count of
    /// names that the open levels hold in RAM (for the high-water count).
    fn list(&mut self, dir: &Path, held: usize) -> WalkResult<Names> {
        let budget = self.name_budget;
        let mut ram: Vec<Vec<u8>> = Vec::new();
        let mut sorter: Option<Sorter<NAME_REC>> = None;
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name().into_vec();
            match sorter.as_mut() {
                Some(s) => s.push(name_record(&name, dir)?)?,
                None if ram.len() < budget => {
                    ram.push(name);
                    self.note_held(held + ram.len());
                }
                None => {
                    // Past the budget: the names go to a sorter, whose
                    // buffer holds at most `budget` records (it writes a
                    // sorted run when full).
                    let tmp = Arc::new(TmpDir::new(&self.scratch)?);
                    let mut s = Sorter::new(tmp, "seed-names", SortCfg { chunk_records: budget, fan_in: MERGE_FAN_IN });
                    for n in std::mem::take(&mut ram) {
                        s.push(name_record(&n, dir)?)?;
                    }
                    s.push(name_record(&name, dir)?)?;
                    sorter = Some(s);
                    self.stats.name_spills += 1;
                }
            }
        }
        match sorter {
            Some(s) => {
                let file = s.finish()?;
                Ok(Names::Disk { reader: file.reader()?, _file: file })
            }
            None => {
                ram.sort_unstable_by(|a, b| b.cmp(a));
                Ok(Names::Ram(ram))
            }
        }
    }

    /// Note `n` names in RAM for the high-water count.
    fn note_held(&mut self, n: usize) {
        self.stats.names_in_ram_high_water = self.stats.names_in_ram_high_water.max(n);
    }

    /// The entry `name` (source `path`, `lstat` meta `fs_meta`) of the open
    /// directory: anything but a directory.
    fn entry(&mut self, name: Vec<u8>, path: &Path, fs_meta: &std::fs::Metadata) -> WalkResult<()> {
        let ty = fs_meta.file_type();
        if ty.is_socket() {
            self.stats.sockets += 1;
            return Ok(());
        }
        if !(ty.is_file() || ty.is_symlink() || ty.is_fifo() || ty.is_char_device() || ty.is_block_device()) {
            return Ok(());
        }
        // A further name of a source inode seen before: a link, no new
        // inode and no file job.
        let key = (fs_meta.nlink() > 1).then(|| link_key(fs_meta));
        if let Some(k) = key
            && !self.seen.insert(k, [])?
        {
            return self.send(Op::Link { name, key: k });
        }
        let op = if ty.is_file() {
            let seq = self.issue(path)?;
            Op::File { name, meta: file_inode_meta(fs_meta, 0), key, seq }
        } else if ty.is_symlink() {
            let target = std::fs::read_link(path).map_err(|e| format!("{}: {e}", path.display()))?;
            Op::Symlink { name, meta: special_inode_meta(fs_meta, S_IFLNK | 0o777), target: target.into_os_string().into_vec(), key }
        } else if ty.is_fifo() {
            Op::Special { name, meta: special_inode_meta(fs_meta, S_IFIFO | (fs_meta.mode() & 0o7777)), key, device: false }
        } else {
            let kind = if ty.is_char_device() { S_IFCHR } else { S_IFBLK };
            let rdev = stored_rdev(fs_meta.rdev()).map_err(|(major, minor)| {
                format!("{}: the device numbers ({major}, {minor}) do not fit the stored form (major up to 4095, minor up to 1048575)", path.display())
            })?;
            let mut meta = special_inode_meta(fs_meta, kind | (fs_meta.mode() & 0o7777));
            meta.rdev = rdev;
            Op::Special { name, meta, key, device: true }
        };
        self.send(op)
    }

    /// Send the file `path` to the workers as the next job: first a free
    /// slot of the window (it waits while 2 * jobs files are in flight).
    /// Returns the sequence number of the job.
    fn issue(&mut self, path: &Path) -> WalkResult<u64> {
        match self.slots.try_send(()) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(())) => {
                if let Some(h) = &self.hooks.walk_full {
                    h();
                }
                self.slots.send(()).map_err(|_| STOPPED)?;
            }
            Err(mpsc::TrySendError::Disconnected(())) => return Err(STOPPED.into()),
        }
        let seq = self.issued;
        self.issued += 1;
        let in_flight = self.issued - self.applied.load(Ordering::Acquire);
        self.stats.jobs_in_flight_high_water = self.stats.jobs_in_flight_high_water.max(in_flight as usize);
        self.jobs.send(Job { seq, path: path.to_path_buf() }).map_err(|_| STOPPED)?;
        Ok(seq)
    }
}


/// The stored `rdev` of the host device number `host` (`st_rdev`), by the
/// owner answer to Q-49-2: the Linux kernel `new_encode_dev` form (the form
/// that FUSE gives; [`crate::tar::tree::rdev_numbers`] reads it back). Bits
/// 8 to 19 hold the 12-bit major number; bits 0 to 7 and 20 to 31 hold the
/// 20-bit minor number. A seed on macOS reads the major and minor numbers of
/// the host value and stores them in this form. `Err((major, minor))` when a
/// number does not fit (major above 4095, minor above 1048575).
pub fn stored_rdev(host: u64) -> Result<u32, (u64, u64)> {
    let (major, minor) = host_dev_numbers(host);
    if major > 0xfff || minor > 0xf_ffff {
        return Err((major, minor));
    }
    Ok(((minor & 0xff) | (major << 8) | ((minor & !0xff) << 12)) as u32)
}

/// The major and minor numbers of a macOS `dev_t` (32 bits, sign-extended
/// in `st_rdev`): major in the high 8 bits, minor in the low 24 bits.
#[cfg(target_os = "macos")]
fn host_dev_numbers(host: u64) -> (u64, u64) {
    let d = host & 0xffff_ffff;
    (d >> 24, d & 0xff_ffff)
}

/// The major and minor numbers of a Linux `dev_t` (the glibc `major` and
/// `minor`).
#[cfg(not(target_os = "macos"))]
fn host_dev_numbers(host: u64) -> (u64, u64) {
    let major = ((host >> 8) & 0xfff) | ((host >> 32) & 0xffff_f000);
    let minor = (host & 0xff) | ((host >> 12) & 0xffff_ff00);
    (major, minor)
}

/// The key of a source inode in the hard-link map: its device and inode
/// numbers.
fn link_key(fs_meta: &std::fs::Metadata) -> [u8; 16] {
    let mut k = [0u8; 16];
    k[..8].copy_from_slice(&fs_meta.dev().to_be_bytes());
    k[8..].copy_from_slice(&fs_meta.ino().to_be_bytes());
    k
}

/// The mtime `(secs, nsecs)` of a source directory on the stored directory
/// `ino` (and as its ctime, as the root has): set after its last child, so
/// no link of a child changes it.
fn set_dir_mtime(meta_store: &DictMetadataStore, ino: InodeId, (secs, nsecs): (i64, u32)) -> SeedResult<()> {
    meta_store.modify_inode(ino, |m| (m.mtime_sec, m.mtime_nsec, m.ctime_sec, m.ctime_nsec) = (secs, nsecs, secs, nsecs))?;
    Ok(())
}

/// The inode of a file that is not a regular file or a directory, with the
/// mode `mode`, and the owner and the mtime of `fs_meta` (no content).
fn special_inode_meta(fs_meta: &std::fs::Metadata, mode: u32) -> InodeMeta {
    let mut meta = InodeMeta::new_file(0, fs_meta.uid(), fs_meta.gid(), mode);
    meta.mtime_sec = fs_meta.mtime();
    meta.mtime_nsec = fs_meta.mtime_nsec() as u32;
    meta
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

    /// [`stored_rdev`] is the inverse of the decode of the tar walk at the
    /// edges of each field, for the host form of this OS.
    #[test]
    fn stored_rdev_at_the_field_edges() {
        let host = |major: u64, minor: u64| -> u64 {
            if cfg!(target_os = "macos") {
                (major << 24) | minor
            } else {
                // The glibc `makedev`.
                ((major & 0xfff) << 8) | ((major & !0xfff) << 32) | (minor & 0xff) | ((minor & !0xff) << 12)
            }
        };
        let cases = [(0, 0, 0x0000_0000), (0, 0xff, 0x0000_00ff), (1, 0, 0x0000_0100), (1, 3, 0x0000_0103), (7, 0, 0x0000_0700), (0xff, 0, 0x0000_ff00), (0, 0x100, 0x0010_0000), (0, 0xf_ffff, 0xfff0_00ff), (0xff, 0xf_ffff, 0xfff0_ffff)];
        for (major, minor, want) in cases {
            assert_eq!(stored_rdev(host(major, minor)), Ok(want), "({major}, {minor})");
            assert_eq!(crate::tar::tree::rdev_numbers(want), (major as u32, minor as u32));
        }
        if cfg!(target_os = "macos") {
            // A macOS minor has 24 bits: past 20 bits it does not fit.
            assert_eq!(stored_rdev(host(1, 0x10_0000)), Err((1, 0x10_0000)));
            // A negative dev_t (sign-extended to 64 bits) is read as 32 bits.
            assert_eq!(stored_rdev(0xffff_ffff_ff00_0003), Ok(0x0000_ff03));
        } else {
            assert_eq!(stored_rdev(host(0xfff, 0xf_ffff)), Ok(0xffff_ffff));
            assert_eq!(stored_rdev(host(0x1000, 0)), Err((0x1000, 0)), "a major of 13 bits does not fit");
            assert_eq!(stored_rdev(host(0, 0x10_0000)), Err((0, 0x10_0000)), "a minor of 21 bits does not fit");
        }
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
