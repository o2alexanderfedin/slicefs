//! A read-only mount of a branch that follows new commits (plan 41-24).
//!
//! A mount of the branch of another machine (`--read-only --branch NAME`)
//! shows one commit of that branch at a time. A [`View`] is one commit: a read
//! only file system over the tree of that commit, on a front that holds the
//! commit (`Reader::open_branch` with a hold, so the collector keeps its
//! packs). There is one view for each commit, shared by every handle of that
//! commit. A view is never made for a handle: each view reads the table of
//! every pack of its commit.
//!
//! The [`Follower`] thread looks at the head of the branch every
//! `--follow-interval` seconds (one read of the branch record). A head with a
//! new `Commit.mark` gets a new view, which becomes the current one. Lookups,
//! attributes and directory listings that start now use the current view. A
//! file handle keeps the view that it was opened on, so a reader never sees a
//! file change under an open handle ([`crate::filesystem::SliceFsFilesystem`]
//! keeps that link in its handle table).
//!
//! A view ends with its last user: the follower moved on, and no handle and
//! no request uses it. The last drop gives the hold back
//! ([`View`] `Drop`). [`crate::lease::RenewThread::start_views`] renews the
//! hold of each live view. A hold that was lost makes a read of data that the
//! collector freed fail with an I/O error (`LeaseLost`, never `Corrupt`).
//!
//! The number of live views is the number of commits that open handles use,
//! plus one, and at most [`MAX_VIEWS`]: each view has a reader index, a node
//! cache of up to `--meta-cache-size` and a hold, so the memory of the mount
//! must not grow with the commits that long-lived handles keep. When the limit
//! is reached and the current view is in use, the mount keeps the current
//! view, says so once, and moves on when handles of older commits close. No
//! file is read into RAM here.

use std::error::Error;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use chunk_store::sync::{self, Rank};
use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;

use crate::content::Content;
use crate::filesystem::SliceFsFilesystem;
use crate::lease::Sink;
use crate::stop::StopSignal;

/// The most live views of a following mount (WR-06 of the Phase 41 review):
/// the current one and three older ones that open handles use.
pub const MAX_VIEWS: usize = 4;

/// The default of `--follow-interval`, in seconds. One poll is one read of
/// the branch record, so a short interval is cheap, and a person who waits for
/// a commit of another machine does not wait long.
pub const DEFAULT_INTERVAL_SECS: u64 = 10;

/// One commit of the followed branch, as a read-only file system. The front
/// of its file system holds the commit (the reader of the front has the
/// hold), so the view needs no other field for it.
pub struct View {
    fs: SliceFsFilesystem,
    mark: u128,
    number: u64,
    /// The hold was lost: the renew thread said so once and renews it no more.
    lost: AtomicBool,
}

impl View {
    /// The read-only file system over the tree of this commit.
    pub fn fs(&self) -> &SliceFsFilesystem {
        &self.fs
    }

    /// The front of this commit (it has the reader and its hold).
    pub fn front(&self) -> &Content {
        self.fs.content()
    }

    /// `Commit.mark` of the commit of this view: random for each commit.
    pub fn mark(&self) -> u128 {
        self.mark
    }

    /// The count of the commits of the branch at this commit, from 1.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// True after [`View::set_lost`].
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Records that the hold of this view is lost; true for the first call.
    pub fn set_lost(&self) -> bool {
        !self.lost.swap(true, Ordering::SeqCst)
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // The hold ends with the last user of the view, at once and not when
        // the last clone of the front goes: the reads of the commit can go
        // on, the collector may free it now.
        let _ = self.fs.content().close();
    }
}

/// The views of a following mount: the current one, and the list of every
/// view that is alive.
pub struct Following {
    current: sync::Mutex<Arc<View>>,
    live: sync::Mutex<Vec<Weak<View>>>,
    interval: Duration,
}

impl Following {
    /// A list with `first` as the current view. `interval` is the time between
    /// two polls (zero: no poll, the mount shows `first` for ever).
    pub fn new(first: Arc<View>, interval: Duration) -> Arc<Following> {
        let live = vec![Arc::downgrade(&first)];
        Arc::new(Following { current: sync::Mutex::new(Rank::Short, first), live: sync::Mutex::new(Rank::Short, live), interval })
    }

    /// The time between two polls (zero: the mount does not follow).
    pub fn interval(&self) -> Duration {
        self.interval
    }

    /// The view that new lookups and new opens use.
    pub fn current(&self) -> Arc<View> {
        Arc::clone(&self.current.lock())
    }

    /// `Commit.mark` of the current view.
    pub fn current_mark(&self) -> u128 {
        self.current.lock().mark
    }

    /// Makes `next` the current view, and returns the old one. The caller
    /// drops it with no lock held: the last drop of a view is a store write.
    pub fn swap_in(&self, next: Arc<View>) -> Arc<View> {
        self.live.lock().push(Arc::downgrade(&next));
        std::mem::replace(&mut *self.current.lock(), next)
    }

    /// Makes `next` the current view as [`Following::swap_in`] does, only when
    /// the live views stay at most `max`: when `max` views are alive and the
    /// current one is in use (a handle or a request has it), `next` is given
    /// back and nothing changes. The look at the current view and the swap are
    /// one step under its lock, so no handle takes the current view between
    /// them; the count can only get smaller meanwhile (only the follower adds a
    /// view). The two locks are never held together. The caller drops the view
    /// that it gets back with no lock held.
    pub fn swap_in_at_most(&self, next: Arc<View>, max: usize) -> Result<Arc<View>, Arc<View>> {
        let alive = self.live_count();
        let old = {
            let mut current = self.current.lock();
            // The count has the current view too.
            if alive >= max && Arc::strong_count(&current) > 1 {
                return Err(next);
            }
            std::mem::replace(&mut *current, Arc::clone(&next))
        };
        self.live.lock().push(Arc::downgrade(&next));
        Ok(old)
    }

    /// True when the live views are `max` or more and the current view is in
    /// use, so a new view would make one more ([`Following::swap_in_at_most`]).
    pub fn full(&self, max: usize) -> bool {
        self.live_count() >= max && Arc::strong_count(&self.current.lock()) > 1
    }

    /// Every view that is alive now (the current one and the older ones that
    /// a handle or a request uses). A view that ended leaves the list.
    pub fn views(&self) -> Vec<Arc<View>> {
        let mut live = self.live.lock();
        live.retain(|w| w.strong_count() > 0);
        live.iter().filter_map(Weak::upgrade).collect()
    }

    /// The number of views that are alive now.
    pub fn live_count(&self) -> usize {
        self.views().len()
    }
}

/// The open of a view of the branch, with a clone of the services of the
/// mount in it. A box, so [`Source`] has no type parameter for the services.
type ViewOpen = Box<dyn Fn() -> Result<Arc<View>, Box<dyn Error>> + Send + Sync>;

/// What a view of the branch is made from: the services that open the store
/// (also the times of the hold), the store and the branch.
pub struct Source {
    branch: String,
    es: storage_engine::Store,
    open: ViewOpen,
}

impl Source {
    /// The source of the views of `branch` of the store `store_path`. Each
    /// open of the store, also the opens of the follower thread, goes through
    /// `app` (a clone of it, which the open of a view keeps).
    pub fn new<A: crate::MountServices>(app: &A, store_path: &Path, branch: &str, meta_cache_size: usize) -> io::Result<Source> {
        let es = crate::open::engine_store_for_read(app, store_path)?;
        let (app, store_path, name) = (app.clone(), store_path.to_path_buf(), branch.to_owned());
        let open = Box::new(move || open_view(&app, &store_path, &name, meta_cache_size));
        Ok(Source { branch: branch.to_owned(), es, open })
    }

    /// The branch that the views show.
    pub fn branch(&self) -> &str {
        &self.branch
    }

    /// A view of the head that the branch has now: a reader of that commit
    /// with a hold, and the tree of the commit. A branch with no commit is an
    /// error that names the branch.
    pub fn open_view(&self) -> Result<Arc<View>, Box<dyn Error>> {
        (self.open)()
    }
}

/// [`Source::open_view`] with the services `app`.
fn open_view(app: &(impl crate::StoreOpener + crate::HostPlaces + crate::Hashers), store_path: &Path, branch: &str, meta_cache_size: usize) -> Result<Arc<View>, Box<dyn Error>> {
    let (mut node_io, commit) = crate::open::store_io_read_branch_held(app, store_path, branch).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            io::Error::other(no_commit_text(store_path, branch))
        } else {
            e
        }
    })?;
    node_io.set_node_cache_bytes(meta_cache_size);
    let cs = Arc::clone(node_io.store());
    let state = crate::mount::read_branch_state(&cs, Some(&commit), None)?;
    let (meta, io) = crate::mount::load_read_only_at(app, store_path, Arc::new(Mutex::new(node_io)), &state)?;
    let mut fs = SliceFsFilesystem::with_stall_limit(meta, io, Some(store_path.to_path_buf()), app.stall_limit());
    fs.set_read_only(true);
    Ok(Arc::new(View { fs, mark: commit.mark, number: commit.number, lost: AtomicBool::new(false) }))
}

/// The error of a mount of a branch that has no commit.
pub fn no_commit_text(store: &Path, branch: &str) -> String {
    format!("the branch {branch} of {} has no commit; a read-only mount shows a commit, so the writer must make one first", store.display())
}

/// The note when a poll cannot read the head of the branch.
pub fn poll_failed_text(branch: &str, why: &str) -> String {
    format!("cannot read the head of branch {branch}: {why}; the mount keeps the last commit that it has")
}

/// The note when the branch has no commit now (it was deleted).
pub fn branch_gone_text(branch: &str) -> String {
    format!("branch {branch} has no commit now; the mount keeps the last commit that it has")
}

/// The note when the live views are at [`MAX_VIEWS`]: open handles keep
/// older commits, so the mount keeps the commit that it shows.
pub fn views_full_text(branch: &str) -> String {
    format!("open files and directories keep {MAX_VIEWS} commits of branch {branch}; the mount keeps the last commit that it has until some of them are closed")
}

/// The note when a new commit cannot be opened.
pub fn open_failed_text(branch: &str, why: &str) -> String {
    format!("cannot open the new commit of branch {branch}: {why}; the mount keeps the last commit that it has")
}

/// The part of the poll that a test and the thread share.
struct Shared {
    src: Source,
    following: Arc<Following>,
    sink: Sink,
    /// The last note. A note that is the same as this one is not printed again
    /// (a store that is down gives one line, not one for each poll).
    last_note: Mutex<Option<String>>,
    /// One poll at a time.
    one: Mutex<()>,
}

impl Shared {
    /// One poll. True when the current view changed.
    fn poll(&self) -> bool {
        let _one = self.one.lock().unwrap_or_else(PoisonError::into_inner);
        match self.look() {
            Ok(changed) => {
                *self.last_note.lock().unwrap_or_else(PoisonError::into_inner) = None;
                changed
            }
            Err(text) => {
                let mut last = self.last_note.lock().unwrap_or_else(PoisonError::into_inner);
                if last.as_deref() != Some(text.as_str()) {
                    (self.sink)(&text);
                    *last = Some(text);
                }
                false
            }
        }
    }

    fn look(&self) -> Result<bool, String> {
        let name = self.src.branch();
        let head = match self.src.es.branch(name) {
            Ok(head) => head,
            Err(storage_engine::Error::NotFound) => return Err(branch_gone_text(name)),
            Err(e) => return Err(poll_failed_text(name, &chunk_store::engine::map_err(e).to_string())),
        };
        if head.mark == self.following.current_mark() {
            return Ok(false);
        }
        // No reader is opened for a view that could not be swapped in.
        if self.following.full(MAX_VIEWS) {
            return Err(views_full_text(name));
        }
        let view = self.src.open_view().map_err(|e| open_failed_text(name, &e.to_string()))?;
        // The branch moved between the poll and the open, and the open found
        // the commit that is shown already: the new view is not needed.
        if view.mark() == self.following.current_mark() {
            return Ok(false);
        }
        match self.following.swap_in_at_most(view, MAX_VIEWS) {
            Ok(old) => {
                drop(old);
                Ok(true)
            }
            Err(view) => {
                drop(view);
                Err(views_full_text(name))
            }
        }
    }
}

/// The thread that follows the branch: every `interval` it looks at the head
/// and swaps in a new view for a new commit.
pub struct Follower {
    shared: Arc<Shared>,
    stop: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl Follower {
    /// Starts the thread. The interval is the one of `following` and is not
    /// zero. `sink` prints the notes of a poll that failed.
    pub fn start(src: Source, following: Arc<Following>, sink: Sink) -> io::Result<Follower> {
        let every = following.interval();
        let shared = Arc::new(Shared { src, following, sink, last_note: Mutex::new(None), one: Mutex::new(()) });
        // The clock of the store: a test that moves it moves this loop.
        let stop = StopSignal::with_clock(shared.following.current().front().clock());
        let work = Arc::clone(&shared);
        // The thread has its track before the start returns.
        let handle = stop.spawn_loop("follow", move |flag| {
            while !flag.wait(every) {
                work.poll();
            }
        })?;
        Ok(Follower { shared, stop, handle: Some(handle) })
    }

    /// One poll now, on the calling thread. True when the current view
    /// changed. A test uses it to see a new commit with no wait for the
    /// interval.
    pub fn poll_now(&self) -> bool {
        self.shared.poll()
    }

    /// Ends the thread and waits for it.
    pub fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        self.stop.stop();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.end();
    }
}

/// A file system with no data, for the entry of a following mount: the
/// requests go to the views, so nothing of the first commit stays in memory
/// when the mount moves on, and the hold of each commit ends with its last
/// user.
pub(crate) fn placeholder(store_path: &Path) -> io::Result<(DictMetadataStore, Arc<Mutex<StoreIo>>)> {
    let cs = Arc::new(ChunkStore::in_memory().map_err(io::Error::other)?);
    let io = Arc::new(Mutex::new(StoreIo::new(store_path, cs)));
    Ok((DictMetadataStore::new(Arc::clone(&io)), io))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_texts_name_the_branch() {
        let store = Path::new("/s");
        for text in [no_commit_text(store, "b1"), poll_failed_text("b1", "why"), branch_gone_text("b1"), open_failed_text("b1", "why"), views_full_text("b1")] {
            assert!(text.contains("b1"), "{text}");
        }
        assert!(poll_failed_text("b1", "disk").contains("disk"));
        assert!(open_failed_text("b1", "pack").contains("keeps the last commit"));
    }

    /// Review WR-05: the file system of a follow view gets `mount.stall_limit`
    /// of the config, not the default of `SliceFsFilesystem::new`.
    #[test]
    #[cfg(not(loom))]
    fn a_follow_view_gets_the_stall_limit_of_the_config() {
        let config = crate::Config::builder().mount_stall_limit(7u64).build().unwrap();
        let app = crate::App::builder(config).build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("seed.txt"), b"seed").unwrap();
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let branch = crate::HostPlaces::branch(&app).unwrap();
        let view = open_view(&app, &store, &branch, metadata::store_io::NODE_CACHE_BYTES).expect("a view of the branch");
        assert_eq!(view.fs.stall_limit(), std::time::Duration::from_secs(7), "the configured limit reaches the view");
    }
}
