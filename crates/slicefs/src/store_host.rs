//! The store process of Phase 60 (D1, D2): the part of a mount that is the
//! same for every root of a store on this machine.
//!
//! The first `slicefs mount` of a store opens a [`StoreHost`] at the point
//! where a mount took its `ctl/` locks before ([`crate::ctl::prepare`]). The
//! host owns `ctl/server.lock`, `ctl/mounted.lock`, the one request thread
//! (`slicefs-ctl`) and the registry of the roots that it serves. A later
//! `slicefs mount` of another root of the store sends [`Op::Mount`] through
//! the spool; the request thread hands the request to a [`Joiner`], which
//! starts the root on a thread of its own (`slicefs-join-<n>`) with the host
//! ([`crate::mount::start_in`]) and serves its FUSE session there.
//!
//! The public [`crate::mount::start`] keeps its behaviour: it opens a private
//! host that refuses a mount request, so a program that embeds SliceFS
//! serves its own session.
//!
//! Each root has a request lock ([`RootGate`]): the request thread holds it
//! while it runs a request on that root. `SliceFsFilesystem::stop_ctl` closes
//! the root: it waits for the request in flight on the root, so no request of
//! the root runs after its final commit (F2 for each root). A request that
//! meets a closed root gets [`crate::ctl::ENDING`]. When no root is open and
//! no join runs, the request thread ends (with it `server.lock`); when the
//! last root has left the registry, the host frees `mounted.lock`. With one
//! root this is the order of a mount before Phase 60.
//!
//! Lock rule (PD-10): the registry lock is a leaf. It is never held across a
//! start, a FUSE callback, a commit, a lease call or any I/O. The request
//! lock of a root is not a ranked lock; the request thread takes it with no
//! ranked lock held, and takes the lock of one root at a time.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};

use fuser::SessionStop;

use crate::ctl::{self, MountRoot, Op, Responder};
use crate::filesystem::{CtlState, SliceFsFilesystem};
use crate::header;
use crate::stop::StopSignal;
use crate::{Hashers, HostPlaces, MountServices, StoreOpener};

/// What a store process does with a request `mount`: start the root with the
/// host and serve it, on the thread that calls it (a join thread of the
/// host), until its mount ends. It answers `responder` when the mount is made
/// or failed.
pub(crate) trait Joiner: Send + Sync {
    fn join(&self, host: &StoreHost, mountpoint: PathBuf, root: MountRoot, responder: Responder);
}

/// The reply to a mount request that comes when the host is ending.
fn ending_text(store: &Path) -> String {
    format!("the store process of {} is ending; run the mount again", store.display())
}

/// The store process of one store (see the module doc). A clone is one more
/// handle to the same host.
#[derive(Clone)]
pub(crate) struct StoreHost {
    inner: Arc<Inner>,
}

struct Inner {
    store: PathBuf,
    /// The `ctl/` folder.
    dir: PathBuf,
    /// `None`: a private host, which refuses a mount request.
    joiner: Option<Arc<dyn Joiner>>,
    reg: Mutex<Registry>,
    /// Woken when the host ends ([`StoreHost::wait_end`]).
    ended: Condvar,
    /// `ctl/server.lock` until the request thread takes it.
    server: Mutex<Option<header::Flock>>,
    /// `ctl/mounted.lock`, freed when the host ends.
    mounted: Mutex<Option<header::Flock>>,
    /// The request thread and its stop.
    thread: Mutex<Option<(std::thread::JoinHandle<()>, Arc<StopSignal>)>>,
    thread_id: OnceLock<std::thread::ThreadId>,
}

#[derive(Default)]
struct Registry {
    roots: Vec<Entry>,
    /// Join threads that run (from the accept of the request to the end of
    /// their mount, `.end` written).
    pending: usize,
    /// No root is open and no join runs: the request thread ends, and no
    /// root can join.
    closing: bool,
    /// The host freed its locks.
    ended: bool,
    next_key: u64,
    joins: u64,
}

struct Entry {
    key: u64,
    /// The engine name of the ref of the root (a branch, or the tag or pin
    /// of a fixed commit), for the routing of a commit with a selector.
    name: Option<String>,
    fs: Weak<SliceFsFilesystem>,
    gate: Arc<RootGate>,
    /// The mount point and the stop of the FUSE session of a joined root.
    session: Option<(PathBuf, SessionStop)>,
}

impl StoreHost {
    /// Open the host of `store`: [`ctl::prepare`] (the `ctl/` folder, the
    /// cleanup, both locks). `joiner`: `None` for a host that refuses a mount
    /// request. The request thread starts later ([`Self::start_server`]).
    pub(crate) fn prepare(places: &impl HostPlaces, store: &Path, joiner: Option<Arc<dyn Joiner>>) -> Result<StoreHost, Box<dyn Error>> {
        let (dir, server, mounted) = ctl::prepare(places, store)?.into_parts();
        Ok(StoreHost {
            inner: Arc::new(Inner {
                store: store.to_path_buf(),
                dir,
                joiner,
                reg: Mutex::new(Registry::default()),
                ended: Condvar::new(),
                server: Mutex::new(server),
                mounted: Mutex::new(mounted),
                thread: Mutex::new(None),
                thread_id: OnceLock::new(),
            }),
        })
    }

    /// The `ctl/` folder.
    pub(crate) fn dir(&self) -> &Path {
        &self.inner.dir
    }

    fn reg(&self) -> MutexGuard<'_, Registry> {
        self.inner.reg.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Write `pid` into `ctl/mounted.lock` ([`ctl::record_pid`]); nothing on a
    /// file system with no `flock`.
    pub(crate) fn record_pid(&self, pid: u32) -> std::io::Result<()> {
        match self.inner.mounted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            Some(lock) => ctl::record_pid(lock, pid),
            None => Ok(()),
        }
    }

    /// Add the root of `fs` (the ref with the engine name `name`) to the
    /// registry and give `fs` its request lock. Refused when the host is
    /// ending. Returns the key of the entry.
    pub(crate) fn register(&self, fs: &Arc<SliceFsFilesystem>, name: Option<String>) -> Result<u64, String> {
        let gate = Arc::new(RootGate::new(Arc::downgrade(&self.inner)));
        let key = {
            let mut r = self.reg();
            if r.closing {
                return Err(ending_text(&self.inner.store));
            }
            r.next_key += 1;
            let key = r.next_key;
            r.roots.push(Entry { key, name, fs: Arc::downgrade(fs), gate: Arc::clone(&gate), session: None });
            key
        };
        fs.set_ctl_gate(gate);
        Ok(key)
    }

    /// Keep the mount point and the session stop of the root `key`, for the
    /// signal stop of the host ([`Self::sessions`]).
    pub(crate) fn set_session(&self, key: u64, mountpoint: PathBuf, stop: SessionStop) {
        if let Some(e) = self.reg().roots.iter_mut().find(|e| e.key == key) {
            e.session = Some((mountpoint, stop));
        }
    }

    /// The mount points and session stops of the joined roots.
    pub(crate) fn sessions(&self) -> Vec<(PathBuf, SessionStop)> {
        self.reg().roots.iter().filter_map(|e| e.session.clone()).collect()
    }

    /// The count of roots in the registry.
    pub(crate) fn roots(&self) -> usize {
        self.reg().roots.len()
    }

    /// Remove the root `key` from the registry (`Started::stop`, after the
    /// record of the root is gone). The last root of a host that no join
    /// holds ends the host.
    pub(crate) fn leave(&self, key: u64) {
        self.reg().roots.retain(|e| e.key != key);
        self.maybe_close();
    }

    /// Wait until the host has ended: the last root has left and no join
    /// runs. An event wait: it lasts as long as the other mounts.
    pub(crate) fn wait_end(&self) {
        let mut r = self.reg();
        while !r.ended {
            r = self.inner.ended.wait(r).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    /// Start the request thread `slicefs-ctl`, with its own clone of `app`. It
    /// owns `server.lock` for its whole life, and serves the spool until the
    /// host closes. It holds only a weak handle of the host.
    pub(crate) fn start_server<A: MountServices>(&self, app: &A) -> std::io::Result<()> {
        let lock = self.inner.server.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let weak = Arc::downgrade(&self.inner);
        let app = app.clone();
        let dir = self.inner.dir.clone();
        // real time: real client processes (slicefs root ..., slicefs mount) write this spool; a manual clock would never serve them
        let stop = StopSignal::new();
        let signal = Arc::clone(&stop);
        let h = std::thread::Builder::new().name("slicefs-ctl".into()).spawn(move || {
            // The thread owns the server lock: it ends with the thread.
            let _lock = lock;
            loop {
                if signal.wait(ctl::POLL) {
                    break;
                }
                let Some(inner) = weak.upgrade() else { break };
                let host = StoreHost { inner };
                if !host.serving() {
                    continue;
                }
                ctl::serve_once(&dir, || signal.is_stopped() || !host.serving(), |op, r| host.route(&app, op, r));
            }
        })?;
        let _ = self.inner.thread_id.set(h.thread().id());
        *self.inner.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((h, stop));
        Ok(())
    }

    /// True when a root is open for requests: not closed, and its file system
    /// is there and not shut down.
    fn serving(&self) -> bool {
        self.reg().roots.iter().any(|e| !e.gate.is_stopping() && e.fs.upgrade().is_some_and(|fs| !fs.is_shut_down()))
    }

    /// Run one request (on the request thread).
    fn route<A: StoreOpener + HostPlaces + Hashers>(&self, app: &A, op: Op, responder: Responder) {
        match op {
            Op::Mount { mountpoint, root, client_pid: _ } => {
                let Some(joiner) = self.inner.joiner.clone() else {
                    return responder.answer(Err(ctl::no_more_mounts(&self.inner.store)), Vec::new());
                };
                let Some(n) = self.accept() else {
                    return responder.answer(Err(ending_text(&self.inner.store)), Vec::new());
                };
                let busy = Busy(self.clone());
                let host = self.clone();
                // A spawn that fails drops the closure here: the `Responder`
                // answers with an error and `busy` ends the join.
                let spawned = std::thread::Builder::new().name(format!("slicefs-join-{n}")).spawn(move || {
                    let _busy = busy;
                    joiner.join(&host, mountpoint, root, responder);
                });
                if let Err(e) = spawned {
                    eprintln!("[slicefs-ctl] cannot start the thread of a mount: {e}");
                }
            }
            Op::Commit { sel, message, snapshot, name } => {
                let target = self.target(app, sel.as_deref());
                let Some((gate, fs)) = target else {
                    return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new());
                };
                let Some(held) = gate.enter() else {
                    return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new());
                };
                let Some(fs) = fs.upgrade() else {
                    drop(held);
                    return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new());
                };
                let (result, notes) = ctl::handle(app, &fs, &self.inner.store, Op::Commit { sel, message, snapshot, name });
                // The file system goes before the lock: the stop of the root
                // drops the last strong handle after the lock.
                drop(fs);
                drop(held);
                responder.answer(result, notes);
            }
        }
    }

    /// The root of a commit with the selector `sel`: the one root; else the
    /// root whose ref `sel` names; else the first root (the commit then gives
    /// the head of the ref, as before). `None`: no root.
    fn target<A: StoreOpener + HostPlaces + Hashers>(&self, app: &A, sel: Option<&str>) -> Option<(Arc<RootGate>, Weak<SliceFsFilesystem>)> {
        let roots: Vec<(Option<String>, Arc<RootGate>, Weak<SliceFsFilesystem>)> =
            self.reg().roots.iter().map(|e| (e.name.clone(), Arc::clone(&e.gate), e.fs.clone())).collect();
        let named = |sel: &str| -> Option<String> { crate::open::ref_map(app, &self.inner.store).ok()?.resolve(sel, |_| true).ok().map(|i| i.engine_name) };
        if roots.len() > 1
            && let Some(name) = sel.and_then(named)
            && let Some(hit) = roots.iter().find(|(r, _, _)| r.as_deref() == Some(name.as_str()))
        {
            return Some((Arc::clone(&hit.1), hit.2.clone()));
        }
        roots.into_iter().next().map(|(_, g, f)| (g, f))
    }

    /// Accept a join: refused when the host is ending. Returns the number of
    /// the join; the caller holds a [`Busy`] for it.
    fn accept(&self) -> Option<u64> {
        let mut r = self.reg();
        if r.closing {
            return None;
        }
        r.pending += 1;
        r.joins += 1;
        Some(r.joins)
    }

    /// When no root is open and no join runs: set `closing`, then stop and
    /// join the request thread (not from the thread itself). Then end the
    /// host when the registry is empty.
    fn maybe_close(&self) {
        let thread = {
            let mut r = self.reg();
            if !r.closing && r.pending == 0 && r.roots.iter().all(|e| e.gate.is_stopping()) {
                r.closing = true;
                self.inner.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
            } else {
                None
            }
        };
        if let Some((h, stop)) = thread {
            stop.stop();
            if h.thread().id() != std::thread::current().id() && h.join().is_err() {
                eprintln!("[slicefs-ctl] the request thread ended with a panic");
            }
        }
        let end = {
            let mut r = self.reg();
            let end = r.closing && !r.ended && r.pending == 0 && r.roots.is_empty();
            r.ended |= end;
            end
        };
        if end {
            drop(self.inner.server.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
            drop(self.inner.mounted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take());
            self.inner.ended.notify_all();
        }
    }
}

/// A join that runs: from the accept to the end of the thread of the mount.
/// Its drop may close and end the host.
struct Busy(StoreHost);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.reg().pending -= 1;
        self.0.maybe_close();
    }
}

/// The request lock of one root (PD-03): the request thread holds it while
/// it runs a request on the root; `close` waits for that request and marks
/// the root closed.
pub(crate) struct RootGate {
    /// True when closed. Not a ranked lock.
    run: Mutex<bool>,
    stopping: AtomicBool,
    stopped: AtomicBool,
    host: Weak<Inner>,
}

impl RootGate {
    fn new(host: Weak<Inner>) -> Self {
        RootGate { run: Mutex::new(false), stopping: AtomicBool::new(false), stopped: AtomicBool::new(false), host }
    }

    fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Hold the lock for one request; `None` when the root is closed or
    /// closing.
    fn enter(&self) -> Option<MutexGuard<'_, bool>> {
        if self.is_stopping() {
            return None;
        }
        let g = self.run.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (!*g).then_some(g)
    }

    /// The state for `SliceFsFilesystem::ctl_state`.
    pub(crate) fn state(&self) -> CtlState {
        if self.stopped.load(Ordering::SeqCst) {
            CtlState::Stopped
        } else if self.is_stopping() {
            CtlState::Stopping
        } else {
            CtlState::Running
        }
    }

    /// Close the root (`SliceFsFilesystem::stop_ctl`): no new request, wait
    /// for the request in flight, then close the host when this was its last
    /// open root. On the request thread itself it does not wait.
    pub(crate) fn close(&self) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        self.stopping.store(true, Ordering::SeqCst);
        let host = self.host.upgrade();
        if host.as_ref().is_some_and(|h| h.thread_id.get() == Some(&std::thread::current().id())) {
            return;
        }
        *self.run.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        if let Some(inner) = host {
            StoreHost { inner }.maybe_close();
        }
        self.stopped.store(true, Ordering::SeqCst);
    }
}

