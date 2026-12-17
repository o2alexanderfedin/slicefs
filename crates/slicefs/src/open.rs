//! The opens of a store, on the services of an `App`.
//!
//! Each function here builds its engine store with the one factory
//! ([`StoreOpener::open_store`]) and the row of the open matrix of ADR 0002:
//! the front options, and a lease proof (the node id of the header) or none.
//! The journal folder and the host ids come from [`HostPlaces`], and the
//! hashers from [`Hashers`]. No function here sets a part of the engine store
//! by hand, so a new open cannot forget the lease home or set it in another
//! folder than the journal.
//!
//! The lease times of every store are the `Tuning` of the `App`
//! (`crate::AppBuilder::tuning`): no open sets them.

use std::io;
use std::path::Path;
use std::sync::Arc;

use chunk_store::{hasher_names, ChunkStore, ObjectHasher, Options, DEFAULT_HASHER};
use metadata::names::RefMap;
use metadata::store_io::StoreIo;
use crate::{Hashers, HostPlaces, Location, OpenMode, StoreOpener};
use storage_engine::{BranchLog, Commit, OpenOptions, Reader, Store};

use crate::content::{profile_of, Content, DEFAULT_ZSTD_LEVEL};
use crate::header::{self, Header, Want};
use crate::lease::LeaseSetup;

/// What a writable open of one branch gives: the front, the journal of the
/// branch on this machine, and the boundary salt of the header.
pub struct BranchOpen {
    pub content: Content,
    pub log: Arc<BranchLog>,
    pub salt: Option<[u8; 32]>,
}

/// The location of the path `store`. An `s3://` store in a build with no S3
/// code is refused with [`crate::store_spec::NO_FEATURE`].
fn location(store: &Path) -> io::Result<Location> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(io::Error::other)?;
    if matches!(spec, crate::store_spec::StoreSpec::S3 { .. }) && !cfg!(feature = "s3") {
        return Err(io::Error::other(crate::store_spec::NO_FEATURE));
    }
    Ok(spec.location())
}

/// The parsed header of `store`, with no decision on its flags (`None`: no
/// header), read through the factory of `app`.
fn read_parsed(app: &impl StoreOpener, store: &Path) -> io::Result<Option<Header>> {
    header::read(app, store)?.map(|text| header::parse(store, &text)).transpose()
}

/// The write hash of the parsed header `h` of `store`, from the hashers of
/// `app`: blake3-256 if there is no header or no hash line. A name that `app`
/// does not know is an error.
pub fn hasher_of(app: &impl Hashers, store: &Path, h: Option<&Header>) -> io::Result<&'static dyn ObjectHasher> {
    let Some(name) = h.and_then(Header::hash) else { return Ok(DEFAULT_HASHER) };
    app.hasher_by_name(name).ok_or_else(|| {
        io::Error::other(format!("{} records the write hash {name:?}, which this SliceFS does not know (known: {})", store.display(), hasher_names()))
    })
}

/// The options of the front for a store: its hash and its chunk profile come
/// from the header (no header: blake3-256 and 4/8/32 KiB), and the zstd level
/// is [`DEFAULT_ZSTD_LEVEL`].
fn front_options(hasher: &'static dyn ObjectHasher, header: Option<&Header>, read_only: bool) -> Options {
    Options { hasher, profile: profile_of(header), read_only, zstd_level: DEFAULT_ZSTD_LEVEL, ..metadata::refs::options() }
}

/// Removes the temp files of a crashed rehash into `store` (see
/// [`crate::content::rehash_tmp_dir_in`]), in the folder of `app`.
fn remove_rehash_tmp(app: &impl HostPlaces, at: &Location, store: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(crate::content::rehash_tmp_dir_in(store, &app.journal_dir(at, None))) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The text of an engine error of a branch open.
fn branch_error(branch: &str, e: storage_engine::Error) -> io::Error {
    match e {
        storage_engine::Error::BranchBusy => io::Error::other(crate::lease::busy_text(branch)),
        e => io::Error::other(chunk_store::engine::map_err(e)),
    }
}

/// Open the content store of `store` to write. The header check comes
/// first (`Want::Write`): a new store gets its header durably before the
/// chunk store makes `packs/`; a store that this build may not write is
/// refused. The temp files of a crashed rehash are removed.
pub fn open(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> io::Result<Content> {
    open_parsed(app, store, None, None, true).map(|(cs, _)| cs)
}

/// [`open`], but new objects use `hasher`, not the write hash of the
/// header. The header does not change.
pub fn open_with_hasher(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, hasher: &'static dyn ObjectHasher) -> io::Result<Content> {
    open_parsed(app, store, Some(hasher), None, true).map(|(cs, _)| cs)
}

/// [`open`] with the boundary salt of the header that the open parsed. With
/// `decide` false the flags of the header are not decided (`seed` writes the
/// store that it made, with the lines that it was given).
fn open_parsed(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    hasher: Option<&'static dyn ObjectHasher>,
    zstd_level: Option<i32>,
    decide: bool,
) -> io::Result<(Content, Option<[u8; 32]>)> {
    let header = if decide { header::check(app, store, Want::Write)?.header } else { read_parsed(app, store)? };
    let salt = header.as_ref().and_then(Header::boundary_salt);
    let hasher = match hasher {
        Some(h) => h,
        None => hasher_of(app, store, header.as_ref())?,
    };
    let at = location(store)?;
    remove_rehash_tmp(app, &at, store)?;
    let mut opts = front_options(hasher, header.as_ref(), false);
    if let Some(level) = zstd_level {
        opts.zstd_level = level;
    }
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: header.as_ref().and_then(Header::node), scratch: opts.scratch.clone(), local: None };
    let es = app.open_store(&at, &mode)?;
    let cs = ChunkStore::new(es, opts).map_err(io::Error::other)?;
    Ok((Arc::new(cs), salt))
}

/// Open the new store of a rehash copy to write (`slicefs rehash SRC DST`),
/// on the branch `branch` (its journal is in `local`, else in the journal
/// folder of `app`). The header is the one of [`header::check_copy_target`],
/// which does not refuse a copy that is not done. New objects use the write
/// hash and the chunk profile of that header. The branch is opened first (its
/// lease and its journal lock are the fence of a second run of rehash into the
/// same store, which gets `BranchBusy`); then the temp files of a crashed copy
/// are removed.
pub fn open_copy_target(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
) -> io::Result<(Content, Arc<BranchLog>)> {
    let header = header::check_copy_target(app, store)?;
    let hasher = hasher_of(app, store, Some(&header))?;
    let opts = front_options(hasher, Some(&header), false);
    let at = location(store)?;
    // The ids must read: the journal of the branch needs them.
    let ids = app.host_ids(&at, local)?;
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: header.node(), scratch: None, local: local.map(Path::to_path_buf) };
    let es = app.open_store(&at, &mode)?;
    let journal = app.journal_dir(&at, local);
    // The copy has its own node id, so its leases have a proof of their own.
    let take = OpenOptions { store_id: header.node(), ..OpenOptions::default() };
    let (writer, log) = BranchLog::open_with(&es, branch, &storage_engine::DirHome::with_ids(&journal, ids).with_sync(app.file_sync()), &take).map_err(|e| branch_error(branch, e))?;
    // The lease is held: no other run of rehash writes this store, so the temp
    // files of the copy are stale.
    remove_rehash_tmp(app, &at, store)?;
    let cs = ChunkStore::on_branch(es, writer, opts).map_err(io::Error::other)?;
    Ok((Arc::new(cs), Arc::new(log)))
}

/// Opens the branch `branch` for writing, with its journal in `local` (else in
/// the journal folder of `app`). The branch is made when it is not there; its
/// head is [`ChunkStore::branch_head`]. `decide` is as in [`open_parsed`].
/// Every later write of the front goes to this branch, and a commit goes
/// through `ChunkStore::commit_branch`. The caller replays the journal.
pub fn open_branch(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    decide: bool,
    take: &OpenOptions,
) -> io::Result<BranchOpen> {
    open_branch_by(app, store, branch, local, zstd_level, decide, |_| take.clone())
}

/// [`open_branch`], where `take` makes the options of the open from the
/// `Tuning` of the store (the line of a restart names its times).
fn open_branch_by(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    decide: bool,
    take: impl FnOnce(&storage_engine::Tuning) -> OpenOptions,
) -> io::Result<BranchOpen> {
    let header = if decide { header::check(app, store, Want::Write)?.header } else { read_parsed(app, store)? };
    let salt = header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(app, store, header.as_ref())?;
    let at = location(store)?;
    remove_rehash_tmp(app, &at, store)?;
    let mut opts = front_options(hasher, header.as_ref(), false);
    if let Some(level) = zstd_level {
        opts.zstd_level = level;
    }
    let node = header.as_ref().and_then(Header::node);
    // The ids must read: the journal of the branch needs them.
    let ids = app.host_ids(&at, local)?;
    // The writer is made from the store of the front, so it has the hash, the
    // sizes of the profile and the level of the store.
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: node, scratch: None, local: local.map(Path::to_path_buf) };
    let es = app.open_store(&at, &mode)?;
    let journal = app.journal_dir(&at, local);
    // The proof of a lease is salted with the id of the store (row 3 when it has none).
    let take = take(&es.t);
    let take = OpenOptions { store_id: take.store_id.or(node), ..take };
    let (writer, log) = BranchLog::open_with(&es, branch, &storage_engine::DirHome::with_ids(&journal, ids).with_sync(app.file_sync()), &take).map_err(|e| branch_error(branch, e))?;
    let cs = ChunkStore::on_branch(es, writer, opts).map_err(io::Error::other)?;
    Ok(BranchOpen { content: Arc::new(cs), log: Arc::new(log), salt })
}

/// The node store of the branch `branch`, for writing (see [`open_branch`]).
/// A wait for a dead writer prints its progress on stderr.
pub fn store_io_on_branch(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
) -> io::Result<(StoreIo, Arc<BranchLog>)> {
    store_io_on_branch_with(app, store, branch, local, zstd_level, &LeaseSetup::default(), false)
}

/// [`store_io_on_branch`], with the lease setup of the caller (its printer)
/// and `force` (`--force-takeover`: take the branch at once). The lease times
/// are the `Tuning` of the store.
pub fn store_io_on_branch_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
    zstd_level: Option<i32>,
    lease: &LeaseSetup,
    force: bool,
) -> io::Result<(StoreIo, Arc<BranchLog>)> {
    let o = open_branch_by(app, store, branch, local, zstd_level, true, |t| lease.open_options(force, t))?;
    Ok((StoreIo::new(store, o.content).with_tree_salt(o.salt), o.log))
}

/// [`store_io_on_branch`] for `seed`: the flags of the header are not decided
/// (see [`store_io_unchecked`]).
pub fn store_io_on_branch_unchecked(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store: &Path,
    branch: &str,
    local: Option<&Path>,
) -> io::Result<(StoreIo, Arc<BranchLog>)> {
    let o = open_branch(app, store, branch, local, None, false, &OpenOptions::default())?;
    Ok((StoreIo::new(store, o.content).with_tree_salt(o.salt), o.log))
}

/// The node store of a lean writer of tags (`ChunkStore::open_lean`), for a
/// `seed` that writes a new root (R-1 of Phase 49): a lease and no branch, no
/// journal. `snaps` are the snapshot objects of `--dedup-from` (newest
/// first). As for [`store_io_unchecked`], the flags of the header are not
/// decided here: the seed checked the header before.
pub fn store_io_lean(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, snaps: &[storage::SnapName]) -> io::Result<StoreIo> {
    let header = read_parsed(app, store)?;
    let salt = header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(app, store, header.as_ref())?;
    let opts = front_options(hasher, header.as_ref(), false);
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: header.as_ref().and_then(Header::node), scratch: opts.scratch.clone(), local: None };
    let es = app.open_store(&location(store)?, &mode)?;
    let cs = ChunkStore::open_lean(es, snaps, opts).map_err(io::Error::other)?;
    Ok(StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt))
}

/// The two hash-only fronts of `store` (`ChunkStore::hash_only`, #623): the
/// node store of the metadata maps, which keeps every object (the maps read
/// their nodes back during a build), and the front of the file content,
/// which keeps the objects of `content`. They give the object IDs that
/// [`store_io_lean`] gives (the hash, the chunk profile and the boundary salt
/// of the header), and they take no lease, open no writer and write nothing
/// to the store. The kept objects are files below `scratch` (host scratch),
/// gone when the fronts are dropped. A store with no header is an error.
pub fn hash_only_fronts(app: &(impl StoreOpener + Hashers), store: &Path, content: chunk_store::Keep, scratch: &Path) -> io::Result<(StoreIo, Content)> {
    let header = read_parsed(app, store)?.ok_or_else(|| io::Error::other(format!("{} has no store header", store.display())))?;
    let hasher = hasher_of(app, store, Some(&header))?;
    let mut opts = front_options(hasher, Some(&header), false);
    opts.scratch = Some(scratch.to_path_buf());
    let nodes = ChunkStore::hash_only(opts.clone(), chunk_store::Keep::All).map_err(io::Error::other)?;
    let files = ChunkStore::hash_only(opts, content).map_err(io::Error::other)?;
    Ok((StoreIo::new(store, Arc::new(nodes)).with_tree_salt(header.boundary_salt()), Arc::new(files)))
}

/// The engine store that a collector uses (`slicefs gc` and the collector
/// thread of a mount): the hash and the chunk profile of the header give the
/// hash and the sizes (a store with 16 MiB chunks needs the big sizes for the
/// copies of a round), and `app` gives the lease times (its `Tuning`). It
/// takes no lock and opens no writer: [`storage_engine::collect`] opens its
/// own. The caller decided about the header flags before (`header::check`).
pub fn collector_store(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<Store> {
    let header = read_parsed(app, store)?;
    let hasher = hasher_of(app, store, header.as_ref())?;
    let opts = front_options(hasher, header.as_ref(), false);
    let mode = OpenMode { front: Some(opts), lease_proof: header.as_ref().and_then(Header::node), ..OpenMode::bare() };
    app.open_store(&location(store)?, &mode)
}

/// The refs of `store` as the engine has them (`metadata::names::RefMap`). The
/// header check comes first (`Want::Read`). The map takes no lease and no
/// lock: a ref change is one swap of the engine, so it is safe beside a mount.
pub fn ref_map(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> io::Result<RefMap> {
    ref_map_for(app, store, false)
}

/// [`ref_map`] for a command that makes or deletes a ref: the header check is
/// `Want::Write` (a store that this build may not write is refused).
pub fn ref_map_for_write(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> io::Result<RefMap> {
    ref_map_for(app, store, true)
}

fn ref_map_for(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, write: bool) -> io::Result<RefMap> {
    crate::content::require_store(app, store).map_err(io::Error::other)?;
    let opened = header::check(app, store, if write { Want::Write } else { Want::Read })?;
    let header = opened.header.as_ref();
    let salt = header.and_then(Header::boundary_salt);
    let node = header.and_then(Header::node).ok_or_else(|| io::Error::other("the store header has no node line"))?;
    let hasher = hasher_of(app, store, header)?;
    let opts = front_options(hasher, header, false);
    let at = location(store)?;
    let es = app.open_store(&at, &OpenMode { front: Some(opts.clone()), lease_proof: Some(node), ..OpenMode::bare() })?;
    // The journal home of this machine: the sweep, `root keep` and `root delete`
    // end the lease of a writer that the proof of the lease says is dead.
    let home = storage_engine::DirHome::with_ids(&app.journal_dir(&at, None), app.host_ids(&at, None)?).with_sync(app.file_sync());
    let on_wait = LeaseSetup::default().on_wait();
    Ok(RefMap::new(es, opts, store.to_path_buf(), node, salt).with_lease_home(Arc::new(home), Some(on_wait)))
}

/// A front of the copy `store` that `slicefs rehash` makes
/// (`header::check_copy_target`: a copy that is not done is not refused),
/// whose writer has no branch (`ChunkStore::new`). The run publishes the done
/// tag through it after it closed the branch of the copy, so a done copy
/// never keeps the branch lease of the run (#686). The writer gets the proof
/// of the node of the copy, as the hold of [`copy_ref_map`]. The caller
/// closes the front.
pub fn open_copy_front(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<ChunkStore> {
    let header = header::check_copy_target(app, store)?;
    let hasher = hasher_of(app, store, Some(&header))?;
    let opts = front_options(hasher, Some(&header), false);
    let es = app.open_store(&location(store)?, &OpenMode { front: Some(opts.clone()), lease_proof: header.node(), ..OpenMode::bare() })?;
    ChunkStore::new(es, opts).map_err(io::Error::other)
}

/// The refs of the copy `store` that `slicefs rehash` makes (`header::check_copy_target`:
/// a copy that is not done is not refused). The map takes no lease and no lock;
/// the caller holds the store lock of the copy. The hold and the writers of the
/// copy get the proof of a lock file: a killed run leaves no lease that makes a
/// later gc of the copy wait.
pub fn copy_ref_map(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<RefMap> {
    let header = header::check_copy_target(app, store)?;
    let salt = header.boundary_salt();
    let node = header.node().ok_or_else(|| io::Error::other("the store header has no node line"))?;
    let hasher = hasher_of(app, store, Some(&header))?;
    let opts = front_options(hasher, Some(&header), false);
    let es = app.open_store(&location(store)?, &OpenMode { front: Some(opts.clone()), lease_proof: Some(node), ..OpenMode::bare() })?;
    Ok(RefMap::new(es, opts, store.to_path_buf(), node, salt))
}

/// The node store of the branch `branch` for reading only: a reader of its
/// head commit (`Reader::open_branch`), and the head commit. `None` for the
/// commit: the branch has no commit. The header check comes first
/// (`Want::Read`).
///
/// The reader writes no lease record and the store has no lease proof. Use it
/// only where no collector can run, or for a read that ends at once. A mount
/// uses [`store_io_read_branch_holding`].
pub fn store_io_read_branch(app: &(impl StoreOpener + Hashers), store: &Path, branch: &str) -> io::Result<(StoreIo, Option<Commit>)> {
    read_branch(app, store, branch, false)
}

/// [`store_io_read_branch`] with a hold: the reader writes a hold lease (the
/// same record as any reader of a tag or a pin) and the store has a lease
/// proof, so the collector of any host keeps the head commit while the front
/// lives. A branch with no commit has nothing to hold. The caller renews the
/// hold ([`crate::lease::RenewThread::start_hold`]) and closes the front. The
/// hold lease is the only record that this open writes: it is allowed for a
/// store that this release can only read (lease records only, never data).
pub fn store_io_read_branch_holding(app: &(impl StoreOpener + Hashers), store: &Path, branch: &str) -> io::Result<(StoreIo, Option<Commit>)> {
    read_branch(app, store, branch, true)
}

fn read_branch(app: &(impl StoreOpener + Hashers), store: &Path, branch: &str, hold: bool) -> io::Result<(StoreIo, Option<Commit>)> {
    let opened = header::check(app, store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(app, store, opened.header.as_ref())?;
    let opts = front_options(hasher, opened.header.as_ref(), true);
    let lease_proof = if hold { opened.header.as_ref().and_then(Header::node) } else { None };
    let es = app.open_store(&location(store)?, &OpenMode { front: Some(opts.clone()), lease_proof, ..OpenMode::bare() })?;
    match Reader::open_branch(&es, branch, hold) {
        Ok(reader) => {
            let commit = reader.commit().clone();
            let cs = ChunkStore::on_reader(es, reader, opts).map_err(io::Error::other)?;
            Ok((StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), Some(commit)))
        }
        Err(storage_engine::Error::NotFound) => {
            // No commit: the front reads every pack (there is nothing to read).
            let cs = ChunkStore::new(es, opts).map_err(io::Error::other)?;
            Ok((StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), None))
        }
        Err(e) => Err(branch_error(branch, e)),
    }
}

/// The node store of the tag `tag` (a tag or a pin) for reading only: a reader
/// of its commit (`Reader::open_tag`), and that commit. With `hold` the
/// collector keeps the commit while the front lives, also when the tag is
/// deleted; the caller renews the hold ([`crate::lease::RenewThread::start_hold`])
/// and closes the front. A store that this release can only read gets the
/// same hold lease: lease records only, never data. The header check comes
/// first (`Want::Read`).
pub fn store_io_read_tag(app: &(impl StoreOpener + Hashers), store: &Path, tag: &str, hold: bool) -> io::Result<(StoreIo, Commit)> {
    store_io_read_held(app, store, tag, hold, Reader::open_tag)
}

/// The node store of the head that the branch `branch` has now, for reading
/// only, with a hold: the collector keeps that commit while the front lives.
/// A following mount ([`crate::follow`]) opens one of these for each commit
/// that it shows. The caller renews the hold and closes the front. The
/// branch has no lease and no journal here: nothing is written but the hold.
/// The header check comes first (`Want::Read`).
pub fn store_io_read_branch_held(app: &(impl StoreOpener + Hashers), store: &Path, branch: &str) -> io::Result<(StoreIo, Commit)> {
    store_io_read_held(app, store, branch, true, Reader::open_branch)
}

/// The node store of the commit that the ref `name` names now (a branch with
/// `branch`, else a tag or a pin), for reading only, and that commit. With
/// `hold` the collector keeps the commit while the front lives, on this and on
/// every other machine (the hold is a lease record of the store); the caller
/// renews it ([`crate::lease::RenewThread::start_hold`]) and closes the front.
/// `scrub` and `stats` read through it, with a hold also for a store that this
/// release can only read (lease records only, never data). The header check
/// comes first (`Want::Read`). A ref that is not there is `NotFound`.
pub fn store_io_read_ref(
    app: &(impl StoreOpener + Hashers),
    store: &Path,
    name: &str,
    branch: bool,
    hold: bool,
) -> io::Result<(StoreIo, Commit)> {
    let open: OpenReader = if branch { Reader::open_branch } else { Reader::open_tag };
    store_io_read_held(app, store, name, hold, open)
}

/// The engine store of `store` as a reader sees it, with the lease times of
/// `app`: what a poll of a branch head reads (`Store::branch`). No pack is
/// read and nothing is written. No front and no lease proof.
pub fn engine_store_for_read(app: &impl StoreOpener, store: &Path) -> io::Result<Store> {
    app.open_store(&location(store)?, &OpenMode::bare())
}

type OpenReader = fn(&Store, &str, bool) -> storage_engine::Result<Reader>;

/// The front that reads the ref `name` (the open matrix: the front read only,
/// and a lease proof when the header has a node id).
fn store_io_read_held(
    app: &(impl StoreOpener + Hashers),
    store: &Path,
    name: &str,
    hold: bool,
    open: OpenReader,
) -> io::Result<(StoreIo, Commit)> {
    let opened = header::check(app, store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(app, store, opened.header.as_ref())?;
    let opts = front_options(hasher, opened.header.as_ref(), true);
    let mode = OpenMode { front: Some(opts.clone()), lease_proof: opened.header.as_ref().and_then(Header::node), ..OpenMode::bare() };
    let es = app.open_store(&location(store)?, &mode)?;
    let reader = open(&es, name, hold).map_err(|e| match e {
        // The kind says "not there": a caller (a following mount) tells it
        // from a store that fails.
        storage_engine::Error::NotFound => io::Error::new(io::ErrorKind::NotFound, chunk_store::engine::map_err(e)),
        e => branch_error(name, e),
    })?;
    let commit = reader.commit().clone();
    let cs = ChunkStore::on_reader(es, reader, opts).map_err(io::Error::other)?;
    Ok((StoreIo::new(store, Arc::new(cs)).with_tree_salt(salt), commit))
}

/// [`store_io`] for `seed`: the flags of the header are not decided, so a store
/// that `seed` made with a hidden `--format-line` flag is written to the end.
pub fn store_io_unchecked(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> io::Result<StoreIo> {
    let (cs, salt) = open_parsed(app, store, None, None, false)?;
    Ok(StoreIo::new(store, cs).with_tree_salt(salt))
}

/// The node store (metadata) of `store`, on the same chunk store as the
/// file content.
///
/// The trees of the store are written with the boundary salt of its header
/// (none if the header has no salt), so every writer cuts them the same way.
pub fn store_io(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path) -> io::Result<StoreIo> {
    store_io_with_level(app, store, None)
}

/// [`store_io`] with the zstd level of new objects (`--compression`; `None`:
/// [`DEFAULT_ZSTD_LEVEL`]). The level is set when the front opens: the
/// writer is not opened again for it. 0 is the default level of zstd.
pub fn store_io_with_level(app: &(impl StoreOpener + HostPlaces + Hashers), store: &Path, zstd_level: Option<i32>) -> io::Result<StoreIo> {
    let (cs, salt) = open_parsed(app, store, None, zstd_level, true)?;
    Ok(StoreIo::new(store, cs).with_tree_salt(salt))
}

/// The node store of `store` for reading only (see [`open_read_only`]).
/// Load the head of the branch first, then open this: the open sees
/// only the objects that are in the packs at that time.
pub fn store_io_read_only(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<StoreIo> {
    let (cs, salt) = open_read_only_with_salt(app, store)?;
    Ok(StoreIo::new(store, cs).with_tree_salt(salt))
}

/// Open the content store of `store` for reading only (for `scrub`): the
/// open writes no object and takes no lease, also while a mount writes to the
/// store. The header check comes first (`Want::Read`). The sorters of scrub
/// make temporary files in `<store>/local/scratch/gc`.
pub fn open_read_only(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<Content> {
    open_read_only_with_salt(app, store).map(|(cs, _)| cs)
}

/// [`open_read_only`], with the boundary salt of the header it parsed.
fn open_read_only_with_salt(app: &(impl StoreOpener + Hashers), store: &Path) -> io::Result<(Content, Option<[u8; 32]>)> {
    let opened = header::check(app, store, Want::Read)?;
    let salt = opened.header.as_ref().and_then(Header::boundary_salt);
    let hasher = hasher_of(app, store, opened.header.as_ref())?;
    let opts = front_options(hasher, opened.header.as_ref(), true);
    let es = app.open_store(&location(store)?, &OpenMode { front: Some(opts.clone()), scratch: opts.scratch.clone(), ..OpenMode::bare() })?;
    let cs = ChunkStore::new(es, opts).map_err(io::Error::other)?;
    Ok((Arc::new(cs), salt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use crate::{App, Config};
    use storage_engine::HostIds;

    /// An `App` that records the mode of each open (the open matrix).
    struct Recorder {
        app: App,
        modes: Mutex<Vec<OpenMode>>,
    }

    impl Recorder {
        fn new(app: App) -> Recorder {
            Recorder { app, modes: Mutex::new(Vec::new()) }
        }

        /// The (front, lease proof, local) of the last open, and forget the others.
        fn last(&self) -> (bool, bool, Option<PathBuf>) {
            let mut modes = self.modes.lock().unwrap();
            let m = modes.last().cloned().expect("an open");
            modes.clear();
            (m.front.is_some(), m.lease_proof.is_some(), m.local)
        }
    }

    impl StoreOpener for Recorder {
        fn open_store(&self, at: &Location, mode: &OpenMode) -> io::Result<Store> {
            self.modes.lock().unwrap().push(mode.clone());
            self.app.open_store(at, mode)
        }
    }

    impl HostPlaces for Recorder {
        fn branch(&self) -> io::Result<String> {
            self.app.branch()
        }
        fn journal_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf {
            self.app.journal_dir(at, local)
        }
        fn ctl_dir(&self, at: &Location, local: Option<&Path>) -> PathBuf {
            self.app.ctl_dir(at, local)
        }
        fn host_ids(&self, at: &Location, local: Option<&Path>) -> io::Result<HostIds> {
            self.app.host_ids(at, local)
        }
    }

    impl Hashers for Recorder {
        fn hasher_by_name(&self, name: &str) -> Option<&'static dyn ObjectHasher> {
            self.app.hasher_by_name(name)
        }
        fn hasher_by_tag(&self, tag: u8) -> Option<&'static dyn ObjectHasher> {
            self.app.hasher_by_tag(tag)
        }
    }

    /// Hashers that know no hash.
    struct NoHashers;

    impl Hashers for NoHashers {
        fn hasher_by_name(&self, _: &str) -> Option<&'static dyn ObjectHasher> {
            None
        }
        fn hasher_by_tag(&self, _: u8) -> Option<&'static dyn ObjectHasher> {
            None
        }
    }

    fn app() -> App {
        App::builder(Config::default()).host_ids(HostIds::new(None, Some([7; 16]))).build().unwrap()
    }

    #[test]
    fn each_open_has_the_row_of_the_open_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let r = Recorder::new(app());
        // A writer open makes the header (with a node id).
        drop(open(&r, &store).unwrap());
        assert_eq!(r.last(), (true, true, None), "open");
        drop(store_io(&r, &store).unwrap());
        assert_eq!(r.last(), (true, true, None), "store_io");
        drop(collector_store(&r, &store).unwrap());
        assert_eq!(r.last(), (true, true, None), "collector_store");
        drop(ref_map(&r, &store).unwrap());
        assert_eq!(r.last(), (true, true, None), "ref_map");
        // No such tag: the open is made, and then the reader is refused.
        let e = store_io_read_ref(&r, &store, "no-such-tag", false, false).map(drop).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
        assert_eq!(r.last(), (true, true, None), "store_io_read_ref");
        // The readers that must write nothing have no lease proof.
        drop(store_io_read_branch(&r, &store, "main").unwrap());
        assert_eq!(r.last(), (true, false, None), "store_io_read_branch");
        drop(open_read_only(&r, &store).unwrap());
        assert_eq!(r.last(), (true, false, None), "open_read_only");
        drop(engine_store_for_read(&r, &store).unwrap());
        assert_eq!(r.last(), (false, false, None), "engine_store_for_read");
        // The local folder of the call goes to the factory, so the lease home
        // and the journal of the branch are one folder.
        let local = dir.path().join("local-of-call");
        let o = open_branch(&r, &store, "b", Some(&local), None, true, &OpenOptions::default()).unwrap();
        assert_eq!(r.last(), (true, true, Some(local.clone())), "open_branch");
        let journal = r.journal_dir(&location(&store).unwrap(), Some(&local));
        assert!(journal.starts_with(&local) && journal.is_dir(), "{}", journal.display());
        drop(o);
    }

    #[test]
    fn the_hasher_of_a_store_comes_from_the_app() {
        let plain = App::new(Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let keyed: &'static dyn ObjectHasher = &chunk_store::hash::TestKeyedBlake3;
        crate::content::select_hash(&plain, &store, Some(keyed.name())).unwrap();
        let app = App::builder(Config::default()).hasher(keyed).build().unwrap();
        assert_eq!(open(&app, &store).unwrap().hasher().name(), keyed.name());
        // The lookup is the one of the app: an app that knows no hash refuses
        // the store, and names the hash.
        let h = header::read_parsed(&app, &store).unwrap();
        let e = hasher_of(&NoHashers, &store, h.as_ref()).map(drop).unwrap_err().to_string();
        assert!(e.contains(keyed.name()) && e.contains("does not know"), "{e}");
    }
}
