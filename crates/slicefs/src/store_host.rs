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
//! Lock rule (PD-10): the registry lock is held across no start, FUSE
//! callback, commit, lease call or I/O. It is a leaf but for one order:
//! `maybe_close` takes the lock of the request thread handle while it holds
//! the registry lock (`reg -> thread`); no code takes them in the other
//! order (IN-04 of the Phase 60 review). The request
//! lock of a root is not a ranked lock; the request thread takes it with no
//! ranked lock held, and takes the lock of one root at a time.
//!
//! One collector per store process (R3 of Phase 61): the collector slot
//! (`Inner::collector`, its own lock) holds the one collector thread of the
//! host and the count of the writable roots that use it. The first such root
//! starts the thread ([`StoreHost::use_collector`]); the drop of the
//! [`CollectorUse`] of the last one takes the thread out and stops it. The
//! slot lock is a leaf: no other lock is taken while it is held, and it is
//! never taken while the registry lock is held. A thread is never stopped
//! or joined while any lock of the host is held.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use fuser::SessionStop;
use storage_engine::{Clock, StopFlag};

use crate::ctl::{self, MountRoot, Op, Responder, StoreOption};
use crate::filesystem::{CtlState, SliceFsFilesystem};
use crate::header;
use crate::stop::StopSignal;
use crate::{Hashers, HostPlaces, MountServices, StoreOpener};

/// A request `mount` that the host accepted ([`Op::Mount`]): the mount point
/// (absolute and canonical), the root, the process of the client, and the
/// values of the whole store that the client gives (D3).
pub(crate) struct JoinRequest {
    pub mountpoint: PathBuf,
    pub root: MountRoot,
    pub client_pid: u32,
    pub store_options: Vec<StoreOption>,
}

/// What a store process does with a request `mount`: start the root with the
/// host and serve it, on the thread that calls it (a join thread of the
/// host), until its mount ends. It answers `responder` when the mount is made
/// or failed.
pub(crate) trait Joiner: Send + Sync {
    fn join(&self, host: &StoreHost, req: JoinRequest, responder: Responder);
}

/// The most roots that one store process serves (T-60-08).
pub(crate) const MAX_ROOTS: usize = 64;

/// The error of a mount of `store` whose store process ends now (PD-13): a
/// join that meets the closing host, or a live `mounted.lock` with no server.
pub(crate) fn ending_text(store: &Path) -> String {
    format!("the store process of {} is ending now; run the mount again when it has ended", store.display())
}

/// D3 of Phase 60 (PD-11): each value of the whole store that a joining mount
/// gives (`given`) must be the value that the store process of `store` runs
/// with (`own`, the full list of [`crate::mount::store_options`]). A name
/// that `own` does not have is not compared. The refusal names each option
/// that differs on a line of its own.
pub(crate) fn check_store_options(store: &Path, own: &[StoreOption], given: &[StoreOption]) -> Result<(), String> {
    let differ: Vec<String> = given
        .iter()
        .filter_map(|g| {
            let o = own.iter().find(|o| o.name == g.name)?;
            (o.value != g.value).then(|| format!("{}: the store process has {}, this mount has {}", g.name, o.value, g.value))
        })
        .collect();
    if differ.is_empty() {
        return Ok(());
    }
    Err(format!(
        "this mount gives other values for options of the whole store than the store process of {} runs with:\n{}\ngive the same values, or leave these options out, or unmount the other mounts of the store first",
        store.display(),
        differ.join("\n")
    ))
}

/// PD-15 (T-60-09): the mount point of a request must be absolute and its
/// own canonical form (no symlink, no `..`).
fn check_mountpoint(mountpoint: &Path) -> Result<(), String> {
    if mountpoint.is_absolute() && std::fs::canonicalize(mountpoint).is_ok_and(|c| c == mountpoint) {
        return Ok(());
    }
    Err(format!("the mount point {} of the request is not an absolute path with no symlink in it; the store process mounts only such a path", mountpoint.display()))
}

/// The mount namespace of this process (`/proc/self/ns/mnt` on Linux);
/// `None` where the system has none.
pub(crate) fn own_mnt_ns() -> Option<String> {
    std::fs::read_link("/proc/self/ns/mnt").ok().map(|p| p.to_string_lossy().into_owned())
}

/// PD-15 (T-60-07): a client in another mount namespace than the store
/// process would not see the mount. No check when one side has no namespace.
fn check_mnt_ns(store: &Path, own: Option<&str>, client: Option<&str>) -> Result<(), String> {
    match (own, client) {
        (Some(o), Some(c)) if o != c => Err(format!(
            "this mount runs in another mount namespace ({c}) than the store process of {} ({o}), so it would not see the mount; run it in the mount namespace of the store process, or unmount the other mounts of the store first",
            store.display()
        )),
        _ => Ok(()),
    }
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
    /// The one collector thread of the store process and the count of the
    /// writable roots that use it (R3). A leaf lock (see the module doc).
    collector: Mutex<CollectorSlot>,
}

/// The collector of a store process: the thread (`None` before the first
/// writable root with `--gc-interval`) and the count of its users.
#[derive(Default)]
struct CollectorSlot {
    users: usize,
    thread: Option<crate::collector::CollectorThread>,
}

/// The use of the collector of a store process by one writable root
/// ([`StoreHost::use_collector`]). Its drop gives the use back; the drop of
/// the last one stops the collector thread, outside all locks of the host.
pub(crate) struct CollectorUse(Arc<Inner>);

impl Drop for CollectorUse {
    fn drop(&mut self) {
        let last = {
            let mut slot = self.0.collector.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.users -= 1;
            if slot.users == 0 { slot.thread.take() } else { None }
        };
        if let Some(t) = last {
            t.stop();
        }
    }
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
    /// A signal stops the store process ([`StoreHost::begin_stop`]): no root
    /// joins any more, and a join that is still in its start ends.
    stopping: bool,
    next_key: u64,
    joins: u64,
    /// The engine names of the branches that a join opens writable now, from
    /// the check of D4(d) to the end of its start ([`StoreHost::reserve_writable`]).
    starting: Vec<String>,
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
    /// The mount point of the root (the first root and each joined root).
    mountpoint: Option<PathBuf>,
    /// The root came through a join (its join thread counts in `pending`).
    joined: bool,
    /// The root writes (a branch with its lease); a tag, a pin, a temp
    /// view or a `--read-only` root does not.
    writable: bool,
}

/// The refusal of a second writable mount of the root `name` (the engine
/// name of a branch) that the store process serves writable at `mountpoint`
/// (D4(d), PD-17).
pub(crate) fn already_writable_text(name: &str, mountpoint: Option<&Path>) -> String {
    let at = mountpoint.map_or_else(|| "a mount point that is starting now".to_owned(), |p| p.display().to_string());
    format!(
        "root {} is already mounted writable at {at} by the store process of this store; a root has one writable mount. Unmount it first, or mount a tag of it, or mount it with --read-only",
        crate::roots::printable(name)
    )
}

/// The refusal of `root commit` with no ref while several roots of `store`
/// are mounted (D4(a), PD-18).
pub(crate) fn give_the_ref_text(store: &Path) -> String {
    format!("several roots of {} are mounted; give the ref: slicefs root commit {} REF", store.display(), store.display())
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
                collector: Mutex::new(CollectorSlot::default()),
            }),
        })
    }

    /// One more writable root uses the collector of the store process (R3):
    /// the first one starts the thread with `start`; a later one does not
    /// call it (the interval is the same for all roots, D3). The thread runs
    /// until the returned [`CollectorUse`] of the last user drops.
    pub(crate) fn use_collector(&self, start: impl FnOnce() -> crate::collector::CollectorThread) -> CollectorUse {
        let mut slot = self.inner.collector.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.thread.is_none() {
            slot.thread = Some(start());
        }
        slot.users += 1;
        CollectorUse(Arc::clone(&self.inner))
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

    /// Add the root of `fs` (the ref with the engine name `name`; `joined`:
    /// a root of a join; `writable`: a root that writes) to the registry and
    /// give `fs` its request lock. Refused when the host is ending. Returns
    /// the key of the entry.
    pub(crate) fn register(&self, fs: &Arc<SliceFsFilesystem>, name: Option<String>, joined: bool, writable: bool) -> Result<u64, String> {
        let gate = Arc::new(RootGate::new(Arc::downgrade(&self.inner)));
        let key = {
            let mut r = self.reg();
            if r.closing || r.stopping {
                return Err(ending_text(&self.inner.store));
            }
            r.next_key += 1;
            let key = r.next_key;
            r.roots.push(Entry { key, name, fs: Arc::downgrade(fs), gate: Arc::clone(&gate), session: None, mountpoint: None, joined, writable });
            key
        };
        fs.set_ctl_gate(gate);
        Ok(key)
    }

    /// Keep the mount point and the session stop of the root `key`, for the
    /// signal stop of the host ([`Self::begin_stop`]). False when a signal
    /// stops the host: nothing is kept, and the caller ends its root before
    /// it makes the session (WR-04 of the Phase 60 review). The check and the
    /// keep are under one lock, so each session is either in the list of the
    /// signal stop or sees the stop here.
    #[must_use]
    pub(crate) fn set_session(&self, key: u64, mountpoint: PathBuf, stop: SessionStop) -> bool {
        let mut r = self.reg();
        if r.stopping {
            return false;
        }
        if let Some(e) = r.roots.iter_mut().find(|e| e.key == key) {
            e.mountpoint = Some(mountpoint.clone());
            e.session = Some((mountpoint, stop));
        }
        true
    }

    /// Keep the mount point of the root `key` (the first root; a joined root
    /// gets it with [`Self::set_session`]).
    pub(crate) fn set_mountpoint(&self, key: u64, mountpoint: PathBuf) {
        if let Some(e) = self.reg().roots.iter_mut().find(|e| e.key == key) {
            e.mountpoint = Some(mountpoint);
        }
    }

    /// D4(d) (PD-17): `Err` with the refusal text when a writable root of the
    /// branch with the engine name `name` is in the registry, or a join
    /// starts it writable now. A read-only root of the same branch does not
    /// count. Else the name is reserved for the caller until the returned
    /// [`Reservation`] drops (the caller holds it to the end of its start,
    /// after [`Self::register`]): two joins of one branch at the same time
    /// cannot both pass the check, so the process never takes the lease from
    /// itself, also with `--force-takeover` (WR-03 of the Phase 60 review).
    pub(crate) fn reserve_writable(&self, name: &str) -> Result<Reservation, String> {
        let mut r = self.reg();
        if let Some(e) = r.roots.iter().find(|e| e.writable && e.name.as_deref() == Some(name)) {
            return Err(already_writable_text(name, e.mountpoint.as_deref()));
        }
        if r.starting.iter().any(|n| n == name) {
            return Err(already_writable_text(name, None));
        }
        r.starting.push(name.to_owned());
        Ok(Reservation { host: self.clone(), name: name.to_owned() })
    }

    /// True after [`Self::begin_stop`].
    pub(crate) fn is_stopping(&self) -> bool {
        self.reg().stopping
    }

    /// The signal stop of the store process (WR-04 of the Phase 60 review):
    /// from now on the host takes no join ([`Self::accept`] and
    /// [`Self::register`] refuse with [`ending_text`]), and a join that has no
    /// session yet ends at [`Self::set_session`]. Returns the mount points and
    /// session stops of the joined roots that serve now, and the count of
    /// joins that are still in their start (they end when their start ends).
    pub(crate) fn begin_stop(&self) -> (Vec<(PathBuf, SessionStop)>, usize) {
        let mut r = self.reg();
        r.stopping = true;
        let sessions: Vec<(PathBuf, SessionStop)> = r.roots.iter().filter_map(|e| e.session.clone()).collect();
        let starting = r.pending.saturating_sub(r.roots.iter().filter(|e| e.joined && e.session.is_some()).count());
        (sessions, starting)
    }

    /// The count of roots in the registry.
    #[cfg(test)]
    pub(crate) fn roots(&self) -> usize {
        self.reg().roots.len()
    }

    /// True when the host freed its locks.
    pub(crate) fn has_ended(&self) -> bool {
        self.reg().ended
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
            Op::Mount { mountpoint, root, client_pid, store_options, mnt_ns } => {
                let Some(joiner) = self.inner.joiner.clone() else {
                    return responder.answer(Err(ctl::no_more_mounts(&self.inner.store)), Vec::new());
                };
                let checked = check_mountpoint(&mountpoint).and_then(|()| check_mnt_ns(&self.inner.store, own_mnt_ns().as_deref(), mnt_ns.as_deref()));
                if let Err(e) = checked {
                    return responder.answer(Err(e), Vec::new());
                }
                let n = match self.accept() {
                    Ok(n) => n,
                    Err(e) => return responder.answer(Err(e), Vec::new()),
                };
                let req = JoinRequest { mountpoint, root, client_pid, store_options };
                let busy = Busy(self.clone());
                let host = self.clone();
                // A spawn that fails drops the closure here: the `Responder`
                // answers with an error and `busy` ends the join.
                let spawned = std::thread::Builder::new().name(format!("slicefs-join-{n}")).spawn(move || {
                    let _busy = busy;
                    joiner.join(&host, req, responder);
                });
                if let Err(e) = spawned {
                    eprintln!("[slicefs-ctl] cannot start the thread of a mount: {e}");
                }
            }
            Op::Commit { sel, message, snapshot, name } => {
                let (gate, fs) = match self.target(app, sel.as_deref()) {
                    Ok(Some(t)) => t,
                    Ok(None) => return responder.answer(Err(ctl::ENDING.to_owned()), Vec::new()),
                    Err(e) => return responder.answer(Err(e), Vec::new()),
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
                responder.answer_failed(result, notes);
            }
            Op::Stats => match self.live_counters() {
                Some(c) => responder.answer(Ok(ctl::Reply::Stats { live: crate::stats::LiveStats::of(&c) }), Vec::new()),
                None => responder.answer(Err(ctl::ENDING.to_owned()), Vec::new()),
            },
        }
    }

    /// The busy-source counters of the store process, from the first root
    /// whose file system is still there. All roots of one store process
    /// open through one `App` (`MountJoiner.app`), so one root has the
    /// counters of all roots and nothing is summed. No gate: the answer is
    /// O(1). `None`: no root is left.
    fn live_counters(&self) -> Option<Arc<storage_engine::BusyCounters>> {
        let fs = self.reg().roots.iter().find_map(|e| e.fs.upgrade())?;
        let counters = fs.busy_counters();
        // The registry lock is free here; the file system goes before the
        // answer, as in the commit arm.
        drop(fs);
        Some(counters)
    }

    /// The root of a commit with the selector `sel`: the one root; with two
    /// or more roots of any kind, `sel` must be given (D4(a), PD-18) and
    /// goes to the writable root whose ref it names; else to the first root
    /// (the commit then gives the head of the ref, as before). `Ok(None)`:
    /// no root.
    #[allow(clippy::type_complexity, reason = "the request lock and the file system of one root")]
    fn target<A: StoreOpener + HostPlaces + Hashers>(&self, app: &A, sel: Option<&str>) -> Result<Option<(Arc<RootGate>, Weak<SliceFsFilesystem>)>, String> {
        let roots: Vec<(Option<String>, bool, Arc<RootGate>, Weak<SliceFsFilesystem>)> =
            self.reg().roots.iter().map(|e| (e.name.clone(), e.writable, Arc::clone(&e.gate), e.fs.clone())).collect();
        if roots.len() > 1 && sel.is_none() {
            return Err(give_the_ref_text(&self.inner.store));
        }
        let named = |sel: &str| -> Option<String> { crate::open::ref_map(app, &self.inner.store).ok()?.resolve(sel, |_| true).ok().map(|i| i.engine_name) };
        if roots.len() > 1
            && let Some(name) = sel.and_then(named)
            && let Some(hit) = roots.iter().find(|(r, w, _, _)| *w && r.as_deref() == Some(name.as_str()))
        {
            return Ok(Some((Arc::clone(&hit.2), hit.3.clone())));
        }
        Ok(roots.into_iter().next().map(|(_, _, g, f)| (g, f)))
    }

    /// Accept a join: refused when the host is ending or a signal stops it, and when it serves
    /// [`MAX_ROOTS`] roots (each join that runs counts, also in its start).
    /// Returns the number of the join; the caller holds a [`Busy`] for it.
    fn accept(&self) -> Result<u64, String> {
        let mut r = self.reg();
        if r.closing || r.stopping {
            return Err(ending_text(&self.inner.store));
        }
        let count = r.pending + r.roots.iter().filter(|e| !e.joined).count();
        if count >= MAX_ROOTS {
            return Err(format!("the store process of {} serves {MAX_ROOTS} mounts, the most that it takes; unmount one of them first", self.inner.store.display()));
        }
        r.pending += 1;
        r.joins += 1;
        Ok(r.joins)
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

/// How often the store process looks whether the client of a joined mount
/// still runs ([`spawn_client_watch`]).
pub(crate) const CLIENT_POLL: Duration = Duration::from_secs(1);

/// What the signal stop of a store process gives ([`signal_stop`]).
#[derive(Debug, Default)]
pub(crate) struct SignalStop {
    /// The mount points that did not unmount within the limit: their
    /// sessions were stopped after the limit.
    #[cfg_attr(not(test), expect(dead_code, reason = "StopOps::late prints the line of each late mount; the list is for the tests"))]
    pub(crate) late: Vec<PathBuf>,
    /// The joins that are still in their start (they end when their start
    /// ends).
    pub(crate) starting: usize,
}

/// The stop of a store process at its first signal (Pattern 7):
/// [`StoreHost::begin_stop`] (no join after it), then [`stop_all`] of each
/// joined session and of `own` (the mount point and the session stop of the
/// first root; `None` when its session has already ended). The rule of
/// Phase 64 (D-01, in place of E3 of Phase 61): a mount that unmounts gets
/// its session stop at once; a mount that is still busy at the limit is named
/// ([`StopOps::late`]), [`StopOps::force`] runs, and its session is stopped.
/// So each session ends in bounded time, and `destroy` does its final commit.
/// A signal after the first mount point ended does not try that mount point
/// (Pitfall 4).
///
/// It first sets the process stop flag (STALL-04), so each wait on `Stall` of
/// every mount of the process ends at once. The flag is set here, on the
/// signal-stop thread, and not in the C signal handler.
pub(crate) fn signal_stop(
    host: Option<&StoreHost>,
    own: Option<(PathBuf, SessionStop)>,
    stop_flag: &StopFlag,
    ops: &StopOps,
    clock: &Arc<dyn Clock>,
    times: StopTimes,
) -> SignalStop {
    stop_flag.stop_process();
    let (sessions, starting) = host.map(StoreHost::begin_stop).unwrap_or_default();
    let late = stop_all(sessions.into_iter().chain(own).collect(), ops, clock, times);
    SignalStop { late, starting }
}

/// The default of `mount.unmount_limit`: the time that a mount has at the
/// first stop signal to unmount before its FUSE session is stopped (D-03 of
/// Phase 64). The same key also bounds the upload waits of the final commit
/// after the stop: the final commit ends when no upload ends for this time,
/// if it is below the stall limit (D-01 of Phase 73.1). The whole stop is the
/// unmount wait (this limit plus `FORCE_LIMIT`) and then the final commit
/// wait, so it does not fit in one limit: a stop fits in the 10 s stop grace
/// of Docker only when the commit is fast, as on a directory store (an S3
/// store can need more, #760).
pub(crate) const UNMOUNT_LIMIT: Duration = Duration::from_secs(5);

/// How often the stop tries the unmount of a busy mount again within the
/// limit (D-05 of Phase 64). A busy unmount returns quickly, and the files
/// can close within the limit.
pub(crate) const UNMOUNT_POLL: Duration = Duration::from_millis(200);

/// The bound of the step after the limit ([`StopOps::force`]), and how much
/// longer than the limit the stop thread waits for a mount.
pub(crate) const FORCE_LIMIT: Duration = Duration::from_secs(2);

/// The time from now on `clock` to `deadline`; zero at and after it.
pub(crate) fn time_left(clock: &dyn Clock, deadline: Duration) -> Duration {
    deadline.saturating_sub(clock.now())
}

/// The times of a signal stop ([`stop_all`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct StopTimes {
    /// The time that each mount has to unmount.
    pub(crate) limit: Duration,
    /// How often a busy unmount is tried again.
    pub(crate) poll: Duration,
    /// The bound of the step after the limit.
    pub(crate) force: Duration,
}

impl StopTimes {
    /// The limit `limit`, with [`UNMOUNT_POLL`] and [`FORCE_LIMIT`].
    pub(crate) fn with_limit(limit: Duration) -> Self {
        Self { limit, poll: UNMOUNT_POLL, force: FORCE_LIMIT }
    }
}

/// The time left to the deadline of a step of a signal stop, on the clock of
/// the stop.
pub(crate) type Left<'a> = dyn Fn() -> Duration + 'a;

/// [`StopOps::unmount`].
pub(crate) type UnmountOp = Arc<dyn Fn(&Path, &Left<'_>) -> bool + Send + Sync>;

/// [`StopOps::force`].
pub(crate) type ForceOp = Arc<dyn Fn(&Path, &Left<'_>) + Send + Sync>;

/// The steps of a signal stop ([`stop_all`]), injectable for tests. `left`
/// gives the time left to the deadline of the step on the clock of the stop.
#[derive(Clone)]
pub(crate) struct StopOps {
    /// True when the mount point is unmounted, or not mounted any more.
    pub(crate) unmount: UnmountOp,
    /// The step after the limit (Linux: a lazy unmount; macOS: a forced
    /// unmount that ends the FUSE-T session). It runs before the session
    /// stop of its mount, so it is done before the process can end.
    pub(crate) force: ForceOp,
    /// Names a mount that did not unmount within the limit (production
    /// prints its line). It runs before the session stop of that mount.
    pub(crate) late: Arc<dyn Fn(&Path) + Send + Sync>,
}

/// How [`stop_all_by`] starts the worker thread of a mount on `ticks`:
/// [`StopSignal::spawn_loop`] in production; a test can make it fail.
type Spawn<'a> = dyn Fn(&Arc<StopSignal>, Box<dyn FnOnce(&StopSignal) + Send>) -> std::io::Result<()> + 'a;

/// The stop of each mount in `mounts` at the first signal (D-01, D-04, D-05
/// and D-07 of Phase 64). Each mount gets its own worker thread: it tries the
/// unmount, and again every `times.poll` of `clock` while the mount is busy,
/// until `times.limit`. A mount that unmounts gets its session stop at once.
/// A mount that does not unmount within the limit is named ([`StopOps::late`],
/// at most once), then [`StopOps::force`] runs, then its session is stopped:
/// the end of a session can end the process, and nothing waits for a worker.
/// The calling thread never joins a worker: it waits on `clock` until each
/// worker reported, at most `limit + force`, and then names and stops each
/// mount that did not report its unmount. A mount whose worker thread cannot
/// start gets the same steps on the calling thread (WR-02 of the Phase 64
/// review). Returns the late mount points, in the order of `mounts`.
pub(crate) fn stop_all(mounts: Vec<(PathBuf, SessionStop)>, ops: &StopOps, clock: &Arc<dyn Clock>, times: StopTimes) -> Vec<PathBuf> {
    stop_all_by(mounts, ops, clock, times, &|ticks, body| ticks.spawn_loop("slicefs-signal-unmount", body).map(drop))
}

/// [`stop_all`], with the start of each worker thread by `spawn`.
fn stop_all_by(mounts: Vec<(PathBuf, SessionStop)>, ops: &StopOps, clock: &Arc<dyn Clock>, times: StopTimes, spawn: &Spawn<'_>) -> Vec<PathBuf> {
    if mounts.is_empty() {
        return Vec::new();
    }
    let deadline = clock.now().saturating_add(times.limit);
    let bound = deadline.saturating_add(times.force);
    let ticks = StopSignal::with_clock(Arc::clone(clock));
    let done = StopSignal::with_clock(Arc::clone(clock));
    let named: Vec<Arc<Mutex<bool>>> = mounts.iter().map(|_| Arc::new(Mutex::new(false))).collect();
    let open = Arc::new(AtomicUsize::new(mounts.len()));
    let (tx, rx) = std::sync::mpsc::channel::<(usize, bool)>();
    // The mounts whose worker thread did not start: this thread runs them.
    let mut inline = Vec::new();
    for (index, ((mp, stop), named)) in mounts.iter().zip(&named).enumerate() {
        let worker = UnmountWorker {
            index,
            mp: mp.clone(),
            stop: stop.clone(),
            named: Arc::clone(named),
            ops: ops.clone(),
            clock: Arc::clone(clock),
            deadline,
            bound,
            poll: times.poll,
            tx: tx.clone(),
            open: Arc::clone(&open),
            done: Arc::clone(&done),
        };
        // The worker stays here until its thread takes it: a thread that
        // does not start leaves it to this thread.
        let slot = Arc::new(Mutex::new(Some(worker)));
        let take = |slot: &Mutex<Option<UnmountWorker>>| slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let body_slot = Arc::clone(&slot);
        let body: Box<dyn FnOnce(&StopSignal) + Send> = Box::new(move |signal| {
            if let Some(worker) = take(&body_slot) {
                worker.run(signal);
            }
        });
        if spawn(&ticks, body).is_err()
            && let Some(worker) = take(&slot)
        {
            inline.push(worker);
            if open.fetch_sub(1, Ordering::SeqCst) == 1 {
                done.stop();
            }
        }
    }
    drop(tx);
    let mut unmounted = vec![false; mounts.len()];
    // This thread tries the unmount of each mount whose worker did not start
    // every poll until the deadline, as a worker does; at the deadline each
    // mount still busy is named, forced and stopped. Then it waits until
    // each started worker reported, at most to the bound. The wait reads the
    // clock every poll, as each worker does: so a clock that a test moves
    // cannot run on to the bound between the last report and the wake of
    // this thread (a woken wait of slices counts as waiting until its thread
    // runs). The stop returns at most one poll after the last report.
    loop {
        inline.retain(|w: &UnmountWorker| {
            let ok = (w.ops.unmount)(&w.mp, &|| time_left(&**clock, deadline));
            if ok {
                w.stop.stop();
                unmounted[w.index] = true;
            }
            !ok
        });
        let to_deadline = time_left(&**clock, deadline);
        if !inline.is_empty() && to_deadline.is_zero() {
            for w in inline.drain(..) {
                w.end_late();
            }
        }
        if inline.is_empty() {
            let left = time_left(&**clock, bound);
            if left.is_zero() || done.wait(times.poll.min(left)) {
                break;
            }
        } else {
            // Not `done`: it can be set already, and its wait would not wait.
            ticks.wait(times.poll.min(to_deadline));
        }
    }
    ticks.stop();
    for (index, ok) in rx.try_iter() {
        if let Some(u) = unmounted.get_mut(index) {
            *u |= ok;
        }
    }
    let mut late = Vec::new();
    for (((mp, stop), named), unmounted) in mounts.into_iter().zip(&named).zip(unmounted) {
        if !unmounted {
            name_late(named, &*ops.late, &mp);
            stop.stop();
            late.push(mp);
        }
    }
    late
}

/// Calls `late` for `mp` when `named` is not set yet, and sets it. The lock
/// is held over the call, so a session stop after this comes after the line.
fn name_late(named: &Mutex<bool>, late: &(dyn Fn(&Path) + Send + Sync), mp: &Path) {
    let mut named = named.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !*named {
        late(mp);
        *named = true;
    }
}

/// The worker of one mount in [`stop_all`]. It owns all that it uses, as it
/// can run on after `stop_all` returned (an unmount that did not return).
struct UnmountWorker {
    index: usize,
    mp: PathBuf,
    stop: SessionStop,
    named: Arc<Mutex<bool>>,
    ops: StopOps,
    clock: Arc<dyn Clock>,
    deadline: Duration,
    bound: Duration,
    poll: Duration,
    tx: std::sync::mpsc::Sender<(usize, bool)>,
    open: Arc<AtomicUsize>,
    done: Arc<StopSignal>,
}

impl UnmountWorker {
    /// The unmount, tried again on `signal` until the deadline; then the end
    /// step of a late mount; then the report.
    fn run(self, signal: &StopSignal) {
        let left = || time_left(&*self.clock, self.deadline);
        let unmounted = loop {
            if (self.ops.unmount)(&self.mp, &left) {
                self.stop.stop();
                break true;
            }
            if left().is_zero() || signal.wait(self.poll.min(left())) {
                break false;
            }
        };
        if !unmounted {
            self.end_late();
        }
        // An error: the stop thread has returned and takes no report.
        let _ = self.tx.send((self.index, unmounted));
        if self.open.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.done.stop();
        }
    }

    /// The end of a mount that did not unmount within the limit: its line,
    /// the step after the limit, its session stop. The force comes before
    /// the session stop: the end of the session can end the process (nothing
    /// waits for this worker), so the step after the limit is done by then.
    /// The force is bounded by `bound`, so the session stop still comes in
    /// bounded time.
    fn end_late(&self) {
        name_late(&self.named, &*self.ops.late, &self.mp);
        (self.ops.force)(&self.mp, &|| time_left(&*self.clock, self.bound));
        self.stop.stop();
    }
}

/// WR-05 of the Phase 60 review: the thread that watches the client process
/// `pid` of a joined mount while its session serves. Each `every` of the
/// clock of `stop` it looks, when `armed()` is true (the client got its
/// answer), whether the client still runs ([`crate::unmount::runs`]). When
/// it does not run (killed, or ended by a signal before its handler was
/// there), the thread calls `on_gone` once (the caller unmounts the mount
/// point and ends the session) and ends with `true`. A stop ends it with
/// `false`. Before Phase 60, the end of the process of a mount ended its
/// mount; this keeps that for a joined mount.
pub(crate) fn spawn_client_watch(
    stop: &Arc<StopSignal>,
    pid: u32,
    every: Duration,
    armed: impl Fn() -> bool + Send + 'static,
    on_gone: impl FnOnce() + Send + 'static,
) -> std::io::Result<std::thread::JoinHandle<bool>> {
    stop.spawn_loop("slicefs-client-watch", move |signal| {
        let pid = i32::try_from(pid).unwrap_or(-1);
        loop {
            if signal.wait(every) {
                return false;
            }
            if armed() && !crate::unmount::runs(pid) {
                on_gone();
                return true;
            }
        }
    })
}

/// The name of a branch that a join opens writable ([`StoreHost::reserve_writable`]).
/// Its drop frees the name; the root is in the registry by then, or its
/// start failed.
pub(crate) struct Reservation {
    host: StoreHost,
    name: String,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut r = self.host.reg();
        if let Some(i) = r.starting.iter().position(|n| *n == self.name) {
            r.starting.swap_remove(i);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers::{self, CreateResult, DataResult, EmptyResult, EntryResult, OpenResult, WriteResult};
    use crate::mount::{start, start_in, HostRole, StartArgs, Started};
    use std::time::Duration;

    /// A joiner that a test never calls: a host of `run_mount` with no joins.
    struct NoJoin;

    impl Joiner for NoJoin {
        fn join(&self, _host: &StoreHost, _req: JoinRequest, responder: Responder) {
            responder.answer(Err("no join in this test".into()), Vec::new());
        }
    }

    /// The builder of the services of these tests, on `clock`. The stores
    /// are in temporary folders, so they make no disk sync
    /// (`FileSync::Skip`): with full syncs, the real-time bound of a wait
    /// for a pass of the commit timer also bounds the disk syncs of its
    /// pre-gate sync, and a slow disk of the host fails the test (#909; the
    /// rule of #463, #728 and #907).
    fn services(clock: Arc<storage_engine::ManualClock>) -> crate::AppBuilder {
        crate::App::builder(crate::Config::default()).clock(clock).file_sync(crate::FileSync::Skip)
    }

    /// The services on a manual clock that nobody moves.
    fn app() -> crate::App {
        services(storage_engine::ManualClock::new()).build().unwrap()
    }

    /// A seeded store (tag `base`, branch of the host, branches `a` and `b`)
    /// in a new folder.
    fn seeded(app: &crate::App) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (src, store) = (dir.path().join("src"), dir.path().join("store"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("seed.txt"), b"seed").unwrap();
        crate::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
        for name in ["a", "b"] {
            crate::roots::clone(app, &store, "base", Some(name), metadata::names::RefKind::Branch, false).unwrap();
        }
        (dir, store)
    }

    /// The root of the branch `branch` (new when it is not there).
    fn branch(name: &str) -> StartArgs {
        StartArgs { branch: Some(name.into()), ..StartArgs::default() }
    }

    /// The host of `run_mount` with its first root, the branch `a`.
    fn host_with(app: &crate::App, store: &Path, first: &str) -> Started {
        start_in(app, store, &branch(first), None, HostRole::Own(Some(Arc::new(NoJoin))), &crate::mount::print_sink()).expect("the first root")
    }

    /// A root of `branch` that joins `host`.
    fn joined(app: &crate::App, store: &Path, host: &StoreHost, name: &str) -> Started {
        start_in(app, store, &branch(name), None, HostRole::Joined(host), &crate::mount::print_sink()).expect("the joined root")
    }

    fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
        let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
            CreateResult::Ok(ino, fh, _) => (ino, fh),
            _ => panic!("create {name}"),
        };
        assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), WriteResult::Ok(_)), "write {name}");
        assert!(matches!(handlers::handle_release(fs, ino, fh), EmptyResult::Ok), "release {name}");
    }

    /// The bytes of `name` in the root directory; `None` when it is not there.
    fn read_file(fs: &SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
        let EntryResult::Ok(ino, _) = handlers::handle_lookup(fs, 1, name) else { return None };
        let OpenResult::Ok(fh, _) = handlers::handle_open(fs, ino, libc::O_RDONLY) else { panic!("open {name}") };
        let mut data = Vec::new();
        loop {
            let DataResult::Ok(piece) = handlers::handle_read(fs, ino, data.len() as u64, 64 << 10) else { panic!("read {name}") };
            if piece.is_empty() {
                break;
            }
            data.extend_from_slice(&piece);
        }
        assert!(matches!(handlers::handle_release(fs, ino, fh), EmptyResult::Ok), "release {name}");
        Some(data)
    }

    /// The end of a session: `destroy` (the final commit), then the stop.
    fn end(s: Started) {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        assert!(s.fs.final_commit_ok(), "the final commit works");
        s.stop();
    }

    /// `send` of `op` with a bound that fails the test.
    fn send(app: &crate::App, store: &Path, op: Op) -> Result<ctl::Reply, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (app, store) = (app.clone(), store.to_path_buf());
        std::thread::spawn(move || {
            let _ = tx.send(ctl::send(&app, &store, op).map(|(r, _)| r).map_err(|e| e.to_string()));
        });
        rx.recv_timeout(Duration::from_secs(30)).expect("the request got an answer")
    }

    fn commit(sel: &str) -> Op {
        Op::Commit { sel: Some(sel.into()), message: None, snapshot: false, name: None }
    }

    /// MULTI-01 in one process: two roots of one store in one host. Each
    /// root reads its own file and not the file of the other; after the end
    /// of both and a new start of each alone, each root still has its file.
    #[test]
    fn two_roots_in_one_host_keep_their_own_files() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().expect("a host");
        let b = joined(&app, &store, &host, "b");
        write_file(&a.fs, "in-a.txt", b"bytes of a");
        write_file(&b.fs, "in-b.txt", b"bytes of b");
        assert_eq!(read_file(&a.fs, "in-a.txt").as_deref(), Some(&b"bytes of a"[..]));
        assert_eq!(read_file(&b.fs, "in-b.txt").as_deref(), Some(&b"bytes of b"[..]));
        assert_eq!(read_file(&a.fs, "in-b.txt"), None, "root a does not have the file of b");
        assert_eq!(read_file(&b.fs, "in-a.txt"), None, "root b does not have the file of a");
        assert_eq!(ctl::mount_records(&app, &store).unwrap().len(), 2, "one record for each root");
        end(b);
        end(a);
        for (name, file, bytes, other) in [("a", "in-a.txt", &b"bytes of a"[..], "in-b.txt"), ("b", "in-b.txt", &b"bytes of b"[..], "in-a.txt")] {
            let alone = start(&app, &store, &branch(name), None).expect("the root alone");
            assert_eq!(read_file(&alone.fs, file).as_deref(), Some(bytes), "root {name} keeps its file");
            assert_eq!(read_file(&alone.fs, other), None, "root {name} has no file of the other root");
            end(alone);
        }
    }

    /// EVID-01: one forced gate-deadline error of a joined root is read back
    /// as `gate_deadline: 1` through the ctl request `stats` of the started
    /// host, with two roots and no ref to give. All roots share the counters
    /// of the one `App`. `stats::live_stats` and the JSON show the same.
    #[test]
    fn a_stats_request_reads_the_live_counters_of_every_root() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().expect("a host");
        let b = joined(&app, &store, &host, "b");
        assert!(Arc::ptr_eq(&a.fs.busy_counters(), &b.fs.busy_counters()), "one App, one counter set");
        let held = std::sync::Barrier::new(2);
        let release = std::sync::Barrier::new(2);
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let _x = b.fs.gate_exclusive();
                held.wait();
                release.wait();
            });
            held.wait();
            {
                let _scope = crate::request::RequestScope::enter(b.fs.clock(), Duration::ZERO);
                assert_eq!(b.fs.gate_shared_bounded().err(), Some(libc::EIO));
            }
            release.wait();
        });
        let want = crate::stats::BusySources { gate_deadline: 1, ..Default::default() };
        match send(&app, &store, Op::Stats) {
            Ok(ctl::Reply::Stats { live }) => assert_eq!(live.busy_sources, want, "the host answers with the counters of both roots"),
            other => panic!("the stats request: {other:?}"),
        }
        let (live, note) = crate::stats::live_stats(&app, &store);
        assert_eq!(note, None);
        let live = live.expect("a live mount");
        assert_eq!(live.busy_sources, want);
        let mut stats = crate::stats::store_stats(&app, &store).expect("stats of the store");
        stats.live = Some(live);
        let v = serde_json::to_value(&stats).unwrap();
        let keys = &v["live"]["busy_sources"];
        assert_eq!(keys["gate_deadline"], 1);
        for k in ["slot_wait", "step_wait", "step_tries", "request_deadline", "parked_queue_space", "busy_limit"] {
            assert_eq!(keys[k], 0, "{k}");
        }
        assert_eq!(keys.as_object().unwrap().len(), 7, "the seven keys");
        end(b);
        end(a);
    }

    /// STEP-02: a write that met 16 dropped steps falls back after 3 and
    /// finishes. Both step counters go up (3 and 1) and are read back through
    /// the ctl request `stats` of the started host, `stats::live_stats`, the
    /// JSON and the text of `slicefs stats`. `busy_sources` stays at 0.
    #[test]
    fn a_stats_request_reads_the_step_counters_of_a_fallback_write() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let (_ino, fh) = a.fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
        a.fs.test_write(fh, 0, &[7u8; 16 << 10]).unwrap();
        a.fs.test_drop_steps(16);
        let result = a.fs.test_write(fh, 16 << 10, &[8u8; 16 << 10]);
        a.fs.test_drop_steps(0);
        assert_eq!(result, Ok(16 << 10), "the write finishes");
        let want = crate::stats::LiveStats { busy_sources: crate::stats::BusySources::default(), steps_dropped: 3, step_fallbacks: 1 };
        match send(&app, &store, Op::Stats) {
            Ok(ctl::Reply::Stats { live }) => assert_eq!(live, want, "the host answers with both step counters"),
            other => panic!("the stats request: {other:?}"),
        }
        let (live, note) = crate::stats::live_stats(&app, &store);
        assert_eq!(note, None);
        let live = live.expect("a live mount");
        assert_eq!(live, want);
        let mut stats = crate::stats::store_stats(&app, &store).expect("stats of the store");
        stats.live = Some(live);
        let v = serde_json::to_value(&stats).unwrap();
        assert_eq!(v["live"]["steps_dropped"], 3);
        assert_eq!(v["live"]["step_fallbacks"], 1);
        assert_eq!(v["live"]["busy_sources"].as_object().unwrap().len(), 7, "busy_sources keeps its seven keys");
        let text = crate::stats::human_stats(&stats);
        let row = |label: &str, n: u64| text.lines().any(|l| l.trim_start().starts_with(label) && l.ends_with(&format!(": {n}")));
        assert!(row("Steps dropped", 3), "{text}");
        assert!(row("Step fallbacks", 1), "{text}");
        end(a);
    }

    /// A one-session server (`ctl::handle`) answers `stats` with the
    /// counters of its file system.
    #[test]
    fn a_single_session_server_answers_stats() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        a.fs.busy_counters().step_wait.fetch_add(3, std::sync::atomic::Ordering::Relaxed);
        let (result, notes) = ctl::handle(&app, &a.fs, &store, Op::Stats);
        assert!(notes.is_empty());
        match result {
            Ok(ctl::Reply::Stats { live }) => assert_eq!(live.busy_sources, crate::stats::BusySources { step_wait: 3, ..Default::default() }),
            other => panic!("the answer of handle: {other:?}"),
        }
        end(a);
    }

    /// A prepared host with no root has no counters to give: the route
    /// answers with the ending text.
    #[test]
    fn the_counters_of_a_host_with_no_root_are_none() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let host = StoreHost::prepare(&app, &store, None).expect("a host");
        assert!(host.live_counters().is_none());
    }

    /// The registry has an entry for each root; the host ends after the last
    /// root, and `mounted.lock` is free after the end and not before. The
    /// request thread lives while a root is open.
    #[test]
    fn the_host_ends_after_its_last_root() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        assert_eq!(host.roots(), 2);
        end(a);
        assert_eq!(host.roots(), 1, "the first root left");
        assert!(ctl::mount_live(&app, &store), "mounted.lock is held while root b runs");
        assert!(ctl::server_live(&app, &store), "the request thread serves root b");
        assert!(!host.has_ended());
        end(b);
        assert_eq!(host.roots(), 0);
        assert!(host.has_ended(), "the host ended after its last root");
        assert!(!ctl::mount_live(&app, &store), "mounted.lock is free after the end");
        assert!(!ctl::server_live(&app, &store), "server.lock is free after the end");
        host.wait_end();
    }

    /// F2 for each root (PD-03, T-60-04): a commit request routed to root a
    /// after the shutdown of a (its final commit) gets the `ENDING` reply; a
    /// commit request of root b is served, also after the end of a.
    #[test]
    fn a_request_of_an_ending_root_gets_ending_and_the_other_root_is_served() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        write_file(&b.fs, "in-b.txt", b"b");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&a.fs), None));
        assert_eq!(a.fs.ctl_state(), Some(CtlState::Stopped), "root a is closed for requests");
        assert_eq!(b.fs.ctl_state(), Some(CtlState::Running), "root b is open");
        assert_eq!(send(&app, &store, commit("a")).unwrap_err(), ctl::ENDING);
        let r = send(&app, &store, commit("b"));
        assert!(matches!(r, Ok(ctl::Reply::Committed { new: true, .. })), "root b commits its change: {r:?}");
        a.stop();
        write_file(&b.fs, "more-b.txt", b"b2");
        assert!(matches!(send(&app, &store, commit("b")), Ok(ctl::Reply::Committed { new: true, .. })), "root b is served after the end of a");
        end(b);
    }

    /// A joiner that parks until the test lets it go, then refuses.
    struct ParkJoin {
        entered: Mutex<std::sync::mpsc::Sender<()>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl Joiner for ParkJoin {
        fn join(&self, _host: &StoreHost, _req: JoinRequest, responder: Responder) {
            let _ = self.entered.lock().unwrap().send(());
            self.release.lock().unwrap().recv_timeout(Duration::from_secs(30)).expect("the test lets the join go");
            responder.answer(Err("parked".into()), Vec::new());
        }
    }

    /// D1: a join that runs (here in its start) keeps the host alive after
    /// the end of its first root: the request thread and `mounted.lock`
    /// stay until the join ends, then the host ends.
    #[test]
    fn a_join_that_runs_keeps_the_host_after_its_first_root() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let joiner = Arc::new(ParkJoin { entered: Mutex::new(entered_tx), release: Mutex::new(release_rx) });
        let a = start_in(&app, &store, &branch("a"), None, HostRole::Own(Some(joiner)), &crate::mount::print_sink()).expect("the first root");
        let host = a.host().cloned().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (app2, store2) = (app.clone(), store.clone());
        let mp = std::fs::canonicalize(_dir.path()).unwrap();
        std::thread::spawn(move || {
            let op = Op::Mount { mountpoint: mp, root: MountRoot::default(), client_pid: 1, store_options: Vec::new(), mnt_ns: None };
            let _ = tx.send(ctl::send(&app2, &store2, op).map(|_| ()).map_err(|e| e.to_string()));
        });
        entered_rx.recv_timeout(Duration::from_secs(30)).expect("the join started");
        end(a);
        assert_eq!(host.roots(), 0);
        assert!(!host.has_ended(), "the join keeps the host");
        assert!(ctl::mount_live(&app, &store), "mounted.lock is held while the join runs");
        assert!(ctl::server_live(&app, &store), "the request thread lives while the join runs");
        release_tx.send(()).unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(30)).expect("the client got the answer"), Err("parked".to_owned()));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waiter = host.clone();
        std::thread::spawn(move || {
            waiter.wait_end();
            let _ = done_tx.send(());
        });
        done_rx.recv_timeout(Duration::from_secs(30)).expect("the host ends after the join");
        assert!(!ctl::mount_live(&app, &store), "mounted.lock is free after the join");
        assert!(!ctl::server_live(&app, &store));
    }

    /// A bare `start()` makes a private host: a request `mount` gets an
    /// error reply and adds no root; its stop frees `mounted.lock` as before.
    #[test]
    fn a_bare_start_makes_a_private_host() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let s = start(&app, &store, &StartArgs::default(), None).expect("start");
        let host = s.host().cloned().expect("a private host");
        let op = Op::Mount { mountpoint: PathBuf::from("/m/x"), root: MountRoot::default(), client_pid: 1, store_options: Vec::new(), mnt_ns: None };
        assert_eq!(send(&app, &store, op).unwrap_err(), ctl::no_more_mounts(&store));
        assert_eq!(host.roots(), 1, "no new root");
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        assert!(!ctl::server_live(&app, &store), "the request thread ended at the shutdown, as before");
        assert!(ctl::mount_live(&app, &store), "mounted.lock is held until the stop");
        s.stop();
        assert!(!ctl::mount_live(&app, &store), "mounted.lock is free after the stop");
        assert!(host.has_ended());
    }

    fn opt(name: &str, value: &str) -> StoreOption {
        StoreOption { name: name.to_owned(), value: value.to_owned() }
    }

    /// D3 (PD-11): a given value equal to the value of the store process, or
    /// none given: accepted. A value that differs: one line for each option,
    /// with both values, and the advice at the end. A name that the store
    /// process does not have is not compared.
    #[test]
    fn check_store_options_names_each_value_that_differs() {
        let store = Path::new("/s");
        let own = vec![opt("--commit-interval", "10"), opt("--gc-interval", "0"), opt("--workers", "4")];
        assert_eq!(check_store_options(store, &own, &[]), Ok(()));
        assert_eq!(check_store_options(store, &own, &[opt("--commit-interval", "10")]), Ok(()));
        assert_eq!(check_store_options(store, &own, &[opt("--not-an-option", "1")]), Ok(()));
        assert_eq!(
            check_store_options(store, &own, &[opt("--commit-interval", "30")]).unwrap_err(),
            "this mount gives other values for options of the whole store than the store process of /s runs with:\n--commit-interval: the store process has 10, this mount has 30\ngive the same values, or leave these options out, or unmount the other mounts of the store first"
        );
        let two = check_store_options(store, &own, &[opt("--commit-interval", "30"), opt("--workers", "4"), opt("--gc-interval", "60")]).unwrap_err();
        let lines: Vec<&str> = two.lines().collect();
        assert_eq!(lines.len(), 4, "{two}");
        assert_eq!(lines[1], "--commit-interval: the store process has 10, this mount has 30");
        assert_eq!(lines[2], "--gc-interval: the store process has 0, this mount has 60");
    }

    /// PD-15 (T-60-07): a client in another mount namespace is refused; no
    /// check when one side has no namespace (macOS).
    #[test]
    fn a_client_in_another_mount_namespace_is_refused() {
        let store = Path::new("/s");
        assert_eq!(check_mnt_ns(store, Some("mnt:[1]"), Some("mnt:[1]")), Ok(()));
        assert_eq!(check_mnt_ns(store, None, Some("mnt:[1]")), Ok(()));
        assert_eq!(check_mnt_ns(store, Some("mnt:[1]"), None), Ok(()));
        let err = check_mnt_ns(store, Some("mnt:[1]"), Some("mnt:[2]")).unwrap_err();
        assert!(err.starts_with("this mount runs in another mount namespace (mnt:[2]) than the store process of /s (mnt:[1])"), "{err}");
    }

    /// PD-15 (T-60-09, T-60-08): a request whose mount point is relative or
    /// goes through a symlink is refused; with 64 roots the host takes no
    /// more. Each refusal adds no root.
    #[test]
    fn the_host_refuses_a_bad_mount_point_and_a_65th_root() {
        let app = app();
        let (dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap().join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mount_op = |mp: PathBuf| Op::Mount { mountpoint: mp, root: MountRoot::default(), client_pid: std::process::id(), store_options: Vec::new(), mnt_ns: None };
        for bad in [PathBuf::from("rel/mp"), link.clone(), real.join("..").join("real")] {
            let err = send(&app, &store, mount_op(bad.clone())).unwrap_err();
            assert_eq!(err, format!("the mount point {} of the request is not an absolute path with no symlink in it; the store process mounts only such a path", bad.display()));
        }
        // The first root counts: 63 joins more fill the host.
        let busy: Vec<Busy> = (0..MAX_ROOTS - 1).map(|_| host.accept().map(|_| Busy(host.clone())).expect("room for a join")).collect();
        let err = send(&app, &store, mount_op(real.clone())).unwrap_err();
        assert_eq!(err, format!("the store process of {} serves 64 mounts, the most that it takes; unmount one of them first", store.display()));
        assert_eq!(host.roots(), 1, "no root was added");
        drop(busy);
        end(a);
        assert!(host.has_ended());
    }

    /// PD-13: a join that comes when the host is closing gets the ending text.
    #[test]
    fn a_join_after_the_close_gets_the_ending_text() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        end(a);
        assert_eq!(host.accept().unwrap_err(), ending_text(&store));
        assert_eq!(ending_text(Path::new("/s")), "the store process of /s is ending now; run the mount again when it has ended");
    }

    /// The commit request of `sel` with no message.
    fn commit_of(sel: Option<&str>) -> Op {
        Op::Commit { sel: sel.map(str::to_owned), message: None, snapshot: false, name: None }
    }

    /// The writer of the branch `name` (its lease), if any.
    fn writer_of(app: &crate::App, store: &Path, name: &str) -> Option<String> {
        let refs = crate::open::ref_map(app, store).unwrap();
        let info = refs.list(&[metadata::names::RefKind::Branch]).unwrap().into_iter().find(|i| i.engine_name == name)?;
        refs.writer(&info).map(|w| format!("{w:?}"))
    }

    /// D4(d) (PD-17, MULTI-05): a second writable root of a branch that the
    /// host serves writable is refused with the text that names its mount
    /// point, also with `--force-takeover`; the lease and the head of the
    /// branch do not change, and the first root still writes.
    #[test]
    fn a_second_writable_mount_of_a_root_names_its_mount_point() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        host.set_mountpoint(a.host_key().unwrap(), PathBuf::from("/m/a"));
        let lease = writer_of(&app, &store, "a");
        assert!(lease.is_some(), "root a holds the lease of a");
        let head = crate::open::ref_map(&app, &store).unwrap().resolve("a", |_| true).unwrap().commit_key();
        let want = "root a is already mounted writable at /m/a by the store process of this store; a root has one writable mount. Unmount it first, or mount a tag of it, or mount it with --read-only";
        for force_takeover in [false, true] {
            let args = StartArgs { force_takeover, ..branch("a") };
            let err = start_in(&app, &store, &args, None, HostRole::Joined(&host), &crate::mount::print_sink()).err().expect("refused").to_string();
            assert_eq!(err, want, "force_takeover {force_takeover}");
        }
        assert_eq!(writer_of(&app, &store, "a"), lease, "the lease of a did not change");
        assert_eq!(crate::open::ref_map(&app, &store).unwrap().resolve("a", |_| true).unwrap().commit_key(), head, "the head of a did not change");
        assert_eq!(host.roots(), 1);
        write_file(&a.fs, "still.txt", b"a writes");
        assert_eq!(read_file(&a.fs, "still.txt").as_deref(), Some(&b"a writes"[..]));
        end(a);
    }

    /// WR-05 of the Phase 60 review: the watch of the client of a joined
    /// mount calls `on_gone` once when the client process has ended, not
    /// while it runs and not before the client got its answer (`armed`). On
    /// a manual clock: only the test moves it.
    #[test]
    fn the_client_watch_sees_the_end_of_the_client() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let manual = storage_engine::ManualClock::new();
        let stop = StopSignal::with_clock(manual.clone());
        let mut client = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let (armed, gone) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (a, g) = (Arc::clone(&armed), Arc::clone(&gone));
        let h = spawn_client_watch(&stop, client.id(), CLIENT_POLL, move || a.load(Ordering::SeqCst), move || g.store(true, Ordering::SeqCst)).unwrap();
        for _ in 0..3 {
            manual.advance(CLIENT_POLL);
        }
        assert!(!gone.load(Ordering::SeqCst), "the client runs");
        client.kill().unwrap();
        client.wait().unwrap();
        manual.advance(CLIENT_POLL);
        assert!(!gone.load(Ordering::SeqCst), "not armed: the check at the answer handles a client that is gone");
        armed.store(true, Ordering::SeqCst);
        manual.advance_until(CLIENT_POLL, Duration::from_secs(10), || gone.load(Ordering::SeqCst));
        assert!(h.join().unwrap(), "the watch ended with the end of the client");
        // A stop ends a watch at once.
        let other = StopSignal::with_clock(manual.clone());
        let h = spawn_client_watch(&other, std::process::id(), CLIENT_POLL, || true, || panic!("this process runs")).unwrap();
        other.stop();
        assert!(!h.join().unwrap());
    }

    /// WR-04 of the Phase 60 review: after the signal stop of the store
    /// process begins, the host accepts no join, a join that comes to its
    /// registry entry is refused, and a root that has no session yet gets
    /// `false` from `set_session` (it ends before its session).
    #[test]
    fn a_signal_stop_takes_no_join_and_ends_a_join_in_its_start() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let (sessions, starting) = host.begin_stop();
        assert!(sessions.is_empty(), "the first root has no joined session");
        assert_eq!(starting, 0);
        assert_eq!(host.accept().err(), Some(ending_text(&store)), "no join is accepted");
        let err = start_in(&app, &store, &branch("b"), None, HostRole::Joined(&host), &crate::mount::print_sink()).err().expect("refused").to_string();
        assert_eq!(err, ending_text(&store), "a join in its start is refused at its registry entry");
        assert_eq!(writer_of(&app, &store, "b"), None, "the refused root gave its lease back");
        assert!(!host.set_session(a.host_key().unwrap(), PathBuf::from("/m/a"), SessionStop::new().unwrap()), "no session is kept after the stop");
        assert!(host.is_stopping(), "the mount that is made after the stop ends at its ready step");
        assert_eq!(host.roots(), 1);
        end(a);
    }

    /// R6 (Pitfall 4): a signal after the first mount point ended (its
    /// session is gone) unmounts the joined root b and stops its session; it
    /// names no late mount point, and it does not try the ended mount point.
    #[test]
    fn a_signal_after_the_first_root_ended_stops_the_others() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        let stop_b = SessionStop::new().unwrap();
        assert!(host.set_session(b.host_key().unwrap(), PathBuf::from("/m/b"), stop_b.clone()));
        let clock = storage_engine::ManualClock::new();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &[(PathBuf::from("/m/b"), stop_b.clone())], &calls, |_, _| true);
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        assert!(!app.stop_flag().is_set() && !a.fs.stop_flag().is_set() && !b.fs.stop_flag().is_set(), "no flag is set before the signal");
        let stopped = clock.drive(Duration::from_millis(100), Duration::from_secs(60), || signal_stop(Some(&host), None, &app.stop_flag(), &ops, &dyn_clock, TIMES));
        assert!(app.stop_flag().is_set() && a.fs.stop_flag().is_set() && b.fs.stop_flag().is_set(), "the signal sets the process flag of each root");
        assert!(stopped.late.is_empty(), "no late mount point: {:?}", stopped.late);
        assert_eq!(stopped.starting, 0);
        assert!(stop_b.is_stopped(), "the session of b is stopped");
        let tried: Vec<PathBuf> = calls.unmount.lock().unwrap().iter().map(|(mp, ..)| mp.clone()).collect();
        assert_eq!(tried, vec![PathBuf::from("/m/b")], "only the mount point of b is unmounted");
        assert!(calls.late.lock().unwrap().is_empty() && calls.force.lock().unwrap().is_empty(), "no late step");
        assert!(host.is_stopping());
        end(b);
        end(a);
    }

    /// D-01 of Phase 64 (in place of E3 of Phase 61): one joined mount point
    /// is busy (its unmount fails until the limit): the stop names it, and
    /// still stops its session after the limit; the other joined root and
    /// the first root unmount and get their stop.
    #[test]
    fn a_busy_joined_mount_is_stopped_after_the_limit() {
        let app = app();
        let (_dir, store) = seeded(&app);
        crate::roots::clone(&app, &store, "base", Some("c"), metadata::names::RefKind::Branch, false).unwrap();
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        let c = joined(&app, &store, &host, "c");
        let mounts = three_mounts();
        let (stop_a, stop_b, stop_c) = (mounts[0].1.clone(), mounts[1].1.clone(), mounts[2].1.clone());
        assert!(host.set_session(b.host_key().unwrap(), PathBuf::from("/m/b"), stop_b.clone()));
        assert!(host.set_session(c.host_key().unwrap(), PathBuf::from("/m/c"), stop_c.clone()));
        let clock = storage_engine::ManualClock::new();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |mp, _| mp != Path::new("/m/b"));
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let own = Some((PathBuf::from("/m/a"), stop_a.clone()));
        assert!(!a.fs.stop_flag().is_set() && !b.fs.stop_flag().is_set() && !c.fs.stop_flag().is_set(), "no flag is set before the signal");
        b.fs.stop_flag().stop_own();
        assert!(b.fs.stop_flag().is_set(), "the own stop sets b");
        assert!(!a.fs.stop_flag().is_set() && !c.fs.stop_flag().is_set(), "the own stop of b leaves a and c");
        let stopped = clock.drive(Duration::from_millis(100), Duration::from_secs(60), || signal_stop(Some(&host), own, &a.fs.stop_flag(), &ops, &dyn_clock, TIMES));
        assert_eq!(stopped.late, vec![PathBuf::from("/m/b")], "the busy mount point is named late");
        assert_eq!(stopped.starting, 0);
        assert_eq!(*calls.late.lock().unwrap(), vec![(PathBuf::from("/m/b"), false)], "b is named before its session stop");
        assert!(a.fs.stop_flag().is_set() && b.fs.stop_flag().is_set() && c.fs.stop_flag().is_set(), "the signal sets the process flag of each root");
        assert!(stop_a.is_stopped() && stop_b.is_stopped() && stop_c.is_stopped(), "each session is stopped, also the busy one");
        end(c);
        end(b);
        end(a);
    }

    /// D-08 of Phase 73.1: two mounts of one store process. Each root opens
    /// its own store with its own stop part and the shared process part. The
    /// own stop of root `a` (its unmount) gives `a` the stop bound
    /// (`mount.unmount_limit`) and leaves root `b` with none: the final limit
    /// of `b` stays the stall limit, so its waits are not shortened. The
    /// first signal (the process part) then gives both the bound.
    #[test]
    fn stop731_a_stop_of_one_mount_leaves_the_stop_bound_of_another_mount() {
        const BOUND: Duration = Duration::from_secs(2);
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().expect("a host");
        let b = joined(&app, &store, &host, "b");
        for s in [&a, &b] {
            s.fs.set_unmount_limit(BOUND);
            assert!(BOUND < s.fs.stall_limit(), "the bound is below the stall limit of the rig");
            assert_eq!(s.fs.stop_bound(), None, "no stop: no bound");
        }
        a.fs.stop_flag().stop_own();
        assert_eq!(a.fs.stop_bound(), Some(BOUND), "the own stop of a gives a the unmount limit");
        assert_eq!(b.fs.stop_bound(), None, "the own stop of a must not give b a stop bound");
        assert_eq!(b.fs.final_limit(), b.fs.stall_limit(), "the final limit of b stays the stall limit after the stop of a");
        assert!(!b.fs.stop_flag().is_set(), "the own stop of a must not set the stop flag of b");
        b.fs.stop_flag().stop_process();
        assert_eq!(a.fs.stop_bound(), Some(BOUND), "the first signal keeps the bound of a");
        assert_eq!(b.fs.stop_bound(), Some(BOUND), "the first signal (the process part) gives b the bound");
        assert_eq!(b.fs.final_limit(), BOUND);
        end(b);
        end(a);
    }

    /// The times of the stop tests: the limit 5 s, a try every 200 ms, 2 s
    /// for the step after the limit.
    const TIMES: StopTimes = StopTimes { limit: Duration::from_secs(5), poll: Duration::from_millis(200), force: Duration::from_secs(2) };

    /// What the fake steps of a stop did, with the clock time of each call.
    #[derive(Default)]
    struct Calls {
        /// The mount point, the clock time and `left()` of each unmount.
        unmount: Mutex<Vec<(PathBuf, Duration, Duration)>>,
        /// The mount point of each late call, and whether its session stop
        /// was already set at that call.
        late: Mutex<Vec<(PathBuf, bool)>>,
        /// The mount point, the clock time and `left()` of each force, and
        /// whether its session stop was already set at that call.
        force: Mutex<Vec<(PathBuf, Duration, Duration, bool)>>,
    }

    /// The mount points /m/a, /m/b and /m/c, each with a new session stop.
    fn three_mounts() -> Vec<(PathBuf, SessionStop)> {
        ["/m/a", "/m/b", "/m/c"].into_iter().map(|mp| (PathBuf::from(mp), SessionStop::new().unwrap())).collect()
    }

    /// Fake steps that record each call in `calls`; `unmount(mp, now)` gives
    /// the result of an unmount at clock time `now`.
    fn fake_ops(
        clock: &Arc<storage_engine::ManualClock>,
        mounts: &[(PathBuf, SessionStop)],
        calls: &Arc<Calls>,
        unmount: impl Fn(&Path, Duration) -> bool + Send + Sync + 'static,
    ) -> StopOps {
        let (c1, c2) = (clock.clone(), clock.clone());
        let (k1, k2, k3) = (Arc::clone(calls), Arc::clone(calls), Arc::clone(calls));
        let stops = mounts.to_vec();
        let set = move |mp: &Path| stops.iter().any(|(p, s)| p == mp && s.is_stopped());
        let set_late = set.clone();
        StopOps {
            unmount: Arc::new(move |mp, left| {
                let now = c1.now();
                k1.unmount.lock().unwrap().push((mp.to_path_buf(), now, left()));
                unmount(mp, now)
            }),
            force: Arc::new(move |mp, left| k2.force.lock().unwrap().push((mp.to_path_buf(), c2.now(), left(), set(mp)))),
            late: Arc::new(move |mp| k3.late.lock().unwrap().push((mp.to_path_buf(), set_late(mp)))),
        }
    }

    /// `stop_all` of `mounts` on `clock` in `drive`; the late mount points
    /// and the clock time at the return.
    fn drive_stop(clock: &Arc<storage_engine::ManualClock>, mounts: &[(PathBuf, SessionStop)], ops: &StopOps) -> (Vec<PathBuf>, Duration) {
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        clock.drive(Duration::from_millis(100), Duration::from_secs(60), || {
            let late = stop_all(mounts.to_vec(), ops, &dyn_clock, TIMES);
            (late, dyn_clock.now())
        })
    }

    /// D-01, D-04, D-05 of Phase 64: the mounts that unmount get their
    /// session stop at once; the busy mount /m/b is tried again until the
    /// limit, then named, then forced, then stopped. The force comes before
    /// the session stop: the end of the session can end the process, so the
    /// step after the limit must be done by then (on Linux, else the mount
    /// point stays as a dead entry of the mount table).
    #[test]
    fn the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |mp, _| mp != Path::new("/m/b"));
        let (late, back) = drive_stop(&clock, &mounts, &ops);
        let b = PathBuf::from("/m/b");
        assert_eq!(late, vec![b.clone()], "only b is late");
        assert_eq!(*calls.late.lock().unwrap(), vec![(b.clone(), false)], "b is named once, before its session stop");
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
        let unmounts = calls.unmount.lock().unwrap().clone();
        for mp in ["/m/a", "/m/c"] {
            let first = unmounts.iter().find(|(p, ..)| p == Path::new(mp)).expect("an unmount");
            assert_eq!(first.1, Duration::ZERO, "the unmount of {mp} is at once");
        }
        assert!(unmounts.iter().filter(|(p, ..)| *p == b).count() > 1, "the busy mount is tried again");
        let force = calls.force.lock().unwrap().clone();
        assert_eq!(force.len(), 1, "one force: {force:?}");
        assert_eq!(force[0].0, b, "the force is for b");
        assert!(force[0].1 >= TIMES.limit, "the force is at the limit or later: {:?}", force[0].1);
        assert!(!force[0].3, "the force of b comes before its session stop");
        assert!(back >= TIMES.limit && back <= TIMES.limit + TIMES.poll, "the stop returns at most one poll after the limit: {back:?}");
    }

    /// `time_left` gives the rest before the deadline, and zero at and after it.
    #[test]
    fn time_left_is_zero_after_the_deadline() {
        let clock = storage_engine::ManualClock::new();
        let deadline = Duration::from_secs(5);
        assert_eq!(time_left(&*clock, deadline), deadline);
        clock.advance(Duration::from_secs(3));
        assert_eq!(time_left(&*clock, deadline), Duration::from_secs(2));
        clock.advance(Duration::from_secs(2));
        assert_eq!(time_left(&*clock, deadline), Duration::ZERO);
        clock.advance(Duration::from_secs(1));
        assert_eq!(time_left(&*clock, deadline), Duration::ZERO);
    }

    /// D-05 of Phase 64: a busy mount whose files close within the limit
    /// unmounts on a later try; it is not late and gets no force.
    #[test]
    fn a_mount_that_becomes_free_unmounts_within_the_limit() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |mp, now| mp != Path::new("/m/b") || now >= Duration::from_secs(1));
        let (late, back) = drive_stop(&clock, &mounts, &ops);
        assert!(late.is_empty(), "no late mount: {late:?}");
        assert!(calls.late.lock().unwrap().is_empty(), "no late line");
        assert!(calls.force.lock().unwrap().is_empty(), "no force");
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
        let free = Duration::from_secs(1);
        assert!(back <= free + TIMES.poll, "the stop returns at most one poll after the unmount of b at 1 s: {back:?}");
    }

    /// D-04, D-07 of Phase 64: the unmount of /m/b does not return (it
    /// sleeps an hour on the clock). The other mounts stop at once, and the
    /// stop returns at limit + force with b named and stopped. When the
    /// unmount of b returns at last, its worker runs its end step with no
    /// second late line, and ends.
    #[test]
    fn a_hanging_unmount_does_not_delay_the_other_mounts() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let hang = clock.clone();
        let ops = fake_ops(&clock, &mounts, &calls, move |mp, _| {
            if mp != Path::new("/m/b") {
                return true;
            }
            hang.sleep(Duration::from_secs(3600));
            false
        });
        let (late, back) = drive_stop(&clock, &mounts, &ops);
        let b = PathBuf::from("/m/b");
        assert_eq!(back, TIMES.limit + TIMES.force, "the stop returns at the bound");
        assert_eq!(late, vec![b.clone()]);
        assert_eq!(*calls.late.lock().unwrap(), vec![(b.clone(), false)], "b is named once, before its session stop");
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
        for mp in ["/m/a", "/m/c"] {
            let first = calls.unmount.lock().unwrap().iter().find(|(p, ..)| p == Path::new(mp)).cloned().expect("an unmount");
            assert_eq!(first.1, Duration::ZERO, "the unmount of {mp} is at once");
        }
        assert!(calls.force.lock().unwrap().is_empty(), "the worker of b still waits in its unmount");
        clock.advance(Duration::from_secs(3600));
        assert_eq!(calls.late.lock().unwrap().len(), 1, "no second late line");
        let force = calls.force.lock().unwrap().clone();
        assert_eq!(force.len(), 1, "one force: {force:?}");
        assert_eq!((&force[0].0, force[0].2), (&b, Duration::ZERO), "the force of b, with no time left");
        assert_eq!(clock.sleepers(), 0, "the worker of b has ended its sleep");
    }

    /// D-05 of Phase 64: each unmount gets the rest of the limit, and the
    /// force gets the rest of limit + force (the cap of each command).
    #[test]
    fn the_unmount_gets_the_time_left_to_its_deadline() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |mp, _| mp != Path::new("/m/b"));
        drive_stop(&clock, &mounts, &ops);
        let unmounts: Vec<_> = calls.unmount.lock().unwrap().iter().filter(|(p, ..)| p == Path::new("/m/b")).cloned().collect();
        assert!(unmounts.len() > 1, "b is tried again");
        for (_, now, left) in &unmounts {
            assert_eq!(*now + *left, TIMES.limit, "the unmount at {now:?} gets the rest of the limit");
            assert!(*left <= TIMES.limit);
        }
        let force = calls.force.lock().unwrap().clone();
        assert_eq!(force.len(), 1);
        assert_eq!(force[0].1 + force[0].2, TIMES.limit + TIMES.force, "the force gets the rest of the bound");
    }

    /// `stop_all_by` of `mounts` on `clock` in `drive`, with a start of the
    /// worker threads that fails for each start whose number (from 0)
    /// `fails` gives; the late mount points and the clock time at the return.
    fn drive_stop_failing(clock: &Arc<storage_engine::ManualClock>, mounts: &[(PathBuf, SessionStop)], ops: &StopOps, fails: impl Fn(usize) -> bool) -> (Vec<PathBuf>, Duration) {
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let count = AtomicUsize::new(0);
        let spawn = |ticks: &Arc<StopSignal>, body: Box<dyn FnOnce(&StopSignal) + Send>| {
            if fails(count.fetch_add(1, Ordering::SeqCst)) {
                return Err(std::io::Error::other("no thread"));
            }
            ticks.spawn_loop("slicefs-signal-unmount", body).map(drop)
        };
        clock.drive(Duration::from_millis(100), Duration::from_secs(60), || {
            let late = stop_all_by(mounts.to_vec(), ops, &dyn_clock, TIMES, &spawn);
            (late, dyn_clock.now())
        })
    }

    /// WR-02 of the Phase 64 review: when no worker thread starts, the stop
    /// thread unmounts each mount itself. Mounts that unmount get their
    /// session stop at once: no late line, no force, no wait.
    #[test]
    fn mounts_with_no_worker_thread_unmount_at_once() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |_, _| true);
        let (late, back) = drive_stop_failing(&clock, &mounts, &ops, |_| true);
        assert!(late.is_empty(), "no late mount: {late:?}");
        assert_eq!(back, Duration::ZERO, "no wait");
        assert!(calls.late.lock().unwrap().is_empty(), "no late line");
        assert!(calls.force.lock().unwrap().is_empty(), "no force");
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
    }

    /// WR-02: with no worker thread, a busy mount is tried again every poll
    /// until the limit, as by a worker; then it is named once, forced with
    /// the rest of the bound, and stopped, in that order. The free mounts
    /// stop at once.
    #[test]
    fn a_busy_mount_with_no_worker_thread_is_tried_then_forced_at_the_limit() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |mp, _| mp != Path::new("/m/b"));
        let (late, back) = drive_stop_failing(&clock, &mounts, &ops, |_| true);
        let b = PathBuf::from("/m/b");
        assert_eq!(late, vec![b.clone()], "only b is late");
        assert_eq!(*calls.late.lock().unwrap(), vec![(b.clone(), false)], "b is named once, before its session stop");
        let unmounts = calls.unmount.lock().unwrap().clone();
        let tries: Vec<_> = unmounts.iter().filter(|(p, ..)| *p == b).collect();
        assert_eq!(tries[0].1, Duration::ZERO, "the first try is at once");
        assert!(tries.len() > 1, "b is tried again: {tries:?}");
        for (_, now, left) in &tries {
            assert_eq!(*now + *left, TIMES.limit, "each try gets the rest of the limit");
        }
        let force = calls.force.lock().unwrap().clone();
        assert_eq!(force.len(), 1, "one force: {force:?}");
        assert_eq!(force[0].0, b);
        assert!(force[0].1 >= TIMES.limit, "the force is at the limit: {:?}", force[0].1);
        assert_eq!(force[0].1 + force[0].2, TIMES.limit + TIMES.force, "the force gets the rest of the bound");
        assert!(!force[0].3, "the force of b comes before its session stop");
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
        assert!(back >= TIMES.limit && back <= TIMES.limit + TIMES.poll, "the stop returns at the limit: {back:?}");
    }

    /// WR-02: one worker thread does not start, and all mounts are free:
    /// the stop does not wait to the bound for a report that never comes.
    #[test]
    fn a_worker_that_cannot_start_does_not_hold_the_stop() {
        let clock = storage_engine::ManualClock::new();
        let mounts = three_mounts();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &mounts, &calls, |_, _| true);
        let (late, back) = drive_stop_failing(&clock, &mounts, &ops, |n| n == 0);
        assert!(late.is_empty(), "no late mount: {late:?}");
        assert!(back <= TIMES.poll, "no wait to the bound: {back:?}");
        assert!(calls.late.lock().unwrap().is_empty() && calls.force.lock().unwrap().is_empty());
        assert!(mounts.iter().all(|(_, s)| s.is_stopped()), "each session is stopped");
    }

    /// A stop with no mount returns at once: no worker, no wait.
    #[test]
    fn a_stop_with_no_mount_returns_at_once() {
        let clock = storage_engine::ManualClock::new();
        let calls = Arc::new(Calls::default());
        let ops = fake_ops(&clock, &[], &calls, |_, _| true);
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        assert!(stop_all(Vec::new(), &ops, &dyn_clock, TIMES).is_empty());
        assert_eq!(clock.now(), Duration::ZERO, "the clock did not move");
        assert!(calls.unmount.lock().unwrap().is_empty());
    }

    /// WR-03 of the Phase 60 review: while one join of branch b is in its
    /// start (it holds the reservation, it has no registry entry yet), a
    /// second join of b is refused before its branch open, also with
    /// `--force-takeover`; nothing takes the lease of b. When the first start
    /// ends (its reservation drops), b can be mounted writable.
    #[test]
    fn a_join_of_a_branch_that_another_join_starts_is_refused() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let first = host.reserve_writable("b").expect("the first join reserves b");
        assert!(host.reserve_writable("b").is_err(), "a second reservation of b is refused");
        let want = "root b is already mounted writable at a mount point that is starting now by the store process of this store; a root has one writable mount. Unmount it first, or mount a tag of it, or mount it with --read-only";
        for force_takeover in [false, true] {
            let args = StartArgs { force_takeover, ..branch("b") };
            let err = start_in(&app, &store, &args, None, HostRole::Joined(&host), &crate::mount::print_sink()).err().expect("refused").to_string();
            assert_eq!(err, want, "force_takeover {force_takeover}");
        }
        assert_eq!(writer_of(&app, &store, "b"), None, "nobody took a lease of b");
        drop(first);
        let b = start_in(&app, &store, &branch("b"), None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("b mounts after the first start ended");
        assert_eq!(host.reserve_writable("b").err().as_deref().map(|e| e.starts_with("root b is already mounted writable")), Some(true), "the registry entry of b refuses now");
        assert_eq!(host.roots(), 2);
        end(b);
        end(a);
    }

    /// MULTI-05: a tag, a pin and a `--read-only` root of branch a run beside
    /// the writable roots a and b; each reads the seed file of its commit;
    /// the registry has five entries.
    #[test]
    fn read_only_roots_run_beside_two_writable_roots() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        crate::pins::add(&app, &store, None, Some("base"), Some("p1"), None, false).expect("a pin of base");
        let tag = start_in(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("a tag root");
        let pin = start_in(&app, &store, &StartArgs { root: Some("p1".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("a pin root");
        let ro = start_in(&app, &store, &StartArgs { read_only: true, follow_interval_secs: Some(0), ..branch("a") }, None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("a read-only root of a");
        assert_eq!(host.roots(), 5);
        for (what, s) in [("tag", &tag), ("pin", &pin), ("read-only", &ro), ("a", &a), ("b", &b)] {
            assert_eq!(read_file(&s.fs, "seed.txt").as_deref(), Some(&b"seed"[..]), "{what} reads its commit");
        }
        for s in [tag, pin, ro, b] {
            fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
            s.stop();
        }
        assert_eq!(host.roots(), 1);
        end(a);
    }

    /// D4(a) (PD-18): `root commit` with no ref is refused while two or more
    /// roots of any kind are mounted; with the ref it commits that root and
    /// not the other; with one root it works as before.
    #[test]
    fn a_commit_with_no_ref_is_refused_while_several_roots_are_mounted() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        write_file(&a.fs, "one.txt", b"1");
        assert!(matches!(send(&app, &store, commit_of(None)), Ok(ctl::Reply::Committed { new: true, .. })), "one root: the commit of the mounted branch");
        let b = joined(&app, &store, &host, "b");
        write_file(&a.fs, "a2.txt", b"2");
        write_file(&b.fs, "b2.txt", b"2");
        assert_eq!(send(&app, &store, commit_of(None)).unwrap_err(), give_the_ref_text(&store));
        assert_eq!(give_the_ref_text(Path::new("/s")), "several roots of /s are mounted; give the ref: slicefs root commit /s REF");
        let head_a = crate::open::ref_map(&app, &store).unwrap().resolve("a", |_| true).unwrap().commit_key();
        assert!(matches!(send(&app, &store, commit_of(Some("b"))), Ok(ctl::Reply::Committed { new: true, .. })), "the commit of b");
        assert_eq!(crate::open::ref_map(&app, &store).unwrap().resolve("a", |_| true).unwrap().commit_key(), head_a, "a is not committed");
        // A tag root beside one writable root also counts.
        end(b);
        let tag = start_in(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("a tag root");
        assert_eq!(send(&app, &store, commit_of(None)).unwrap_err(), give_the_ref_text(&store));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&tag.fs), None));
        tag.stop();
        end(a);
    }

    /// The services on the manual clock `clock`.
    fn app_on(clock: &Arc<storage_engine::ManualClock>) -> crate::App {
        services(clock.clone()).build().unwrap()
    }

    /// A root of `name` with a commit timer of 1 s, in its own host or
    /// joined to `host`.
    fn timed(app: &crate::App, store: &Path, name: &str, host: Option<&StoreHost>) -> Started {
        let args = StartArgs { commit_interval_secs: 1, ..branch(name) };
        let role = match host {
            Some(h) => HostRole::Joined(h),
            None => HostRole::Own(Some(Arc::new(NoJoin))),
        };
        start_in(app, store, &args, None, role, &crate::mount::print_sink()).expect("a timed root")
    }

    /// The work of root b while the commit of a is held: a create, 1 MiB of
    /// writes in pieces of 64 KiB, an fsync and a commit through the gate of
    /// b. It runs on its own thread; the test waits for its end with a bound
    /// that fails the test (a wait for a lock of a would never end).
    fn b_works(fs: Arc<SliceFsFilesystem>, commit: bool) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (ino, fh) = match handlers::handle_create(&fs, 1, "b-big.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
                CreateResult::Ok(ino, fh, _) => (ino, fh),
                _ => panic!("create in b"),
            };
            let piece = vec![0x5a_u8; 64 << 10];
            for i in 0..16u64 {
                assert!(matches!(handlers::handle_write(&fs, fh, i * (64 << 10), &piece), WriteResult::Ok(_)), "write {i} in b");
            }
            assert!(matches!(handlers::handle_fsync(&fs, ino, fh), EmptyResult::Ok), "fsync in b");
            assert!(matches!(handlers::handle_release(&fs, ino, fh), EmptyResult::Ok), "release in b");
            if commit {
                let head = fs.hold_head();
                // The timer of b runs on the same manual clock as the timer of
                // a, so it can commit these writes first; then this commit
                // finds nothing new. Either way the writes of b are committed
                // while a is held.
                crate::commit_timer::commit_now(&fs, &fs.commit_gate(), Some("b".into()), &head).expect("the commit of b");
                assert!(!fs.meta().has_uncommitted_changes(), "the writes of b are committed");
            }
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(30)).expect("the work of b ended while a was held");
    }

    /// MULTI-02: the timed commit of root a is held after its cut
    /// (`Pause::CommitGateReleased`: it holds the head lock and the commit
    /// lock of a). A create, writes, an fsync and a commit of root b all end
    /// meanwhile. Then a goes on and its commit ends; both roots read back
    /// their data. The clock is a manual clock: the timer of a fires only by
    /// `advance`.
    #[test]
    fn commit_of_a_does_not_stop_b() {
        let clock = storage_engine::ManualClock::new();
        let app = app_on(&clock);
        let (_dir, store) = seeded(&app);
        let a = timed(&app, &store, "a", None);
        let host = a.host().cloned().unwrap();
        let b = timed(&app, &store, "b", Some(&host));
        write_file(&a.fs, "in-a.txt", b"bytes of a");
        let (parked_tx, parked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (parked_tx, release_rx) = (Mutex::new(parked_tx), Mutex::new(release_rx));
        // The hook runs on the timer thread, after the cut of its commit: it
        // sends the disk syncs of that thread so far.
        a.fs.test_set_pause_hook(Some(Arc::new(move |at| {
            if at == crate::filesystem::Pause::CommitGateReleased {
                let _ = parked_tx.lock().unwrap().send(storage::syncs_on_this_thread());
                release_rx.lock().unwrap().recv_timeout(Duration::from_secs(50)).expect("the test lets the commit of a go");
            }
        })));
        let syncs = std::thread::scope(|sc| {
            let adv = sc.spawn(|| clock.advance(Duration::from_millis(1200)));
            let syncs = parked_rx.recv_timeout(Duration::from_secs(30)).expect("the timed commit of a is held after its cut");
            b_works(Arc::clone(&b.fs), true);
            release_tx.send(()).unwrap();
            adv.join().expect("the advance ended");
            syncs
        });
        a.fs.test_set_pause_hook(None);
        // #909: no disk sync in the pass that the bound of the hook spans.
        assert_eq!(syncs, 0, "the timed commit of a made no disk sync up to its cut");
        assert!(!a.fs.meta().has_uncommitted_changes(), "the timed commit of a ended");
        assert_eq!(read_file(&a.fs, "in-a.txt").as_deref(), Some(&b"bytes of a"[..]));
        assert_eq!(read_file(&b.fs, "b-big.bin").map(|d| d.len()), Some(1 << 20));
        end(b);
        end(a);
    }

    /// MULTI-02: the test holds the gate of a shared; the timed commit of a
    /// waits for it (after `Pause::CommitGateWait`, queued for the
    /// exclusive gate). A write and an fsync of b end meanwhile: the gates
    /// are different locks.
    #[test]
    fn the_gate_of_a_is_not_the_gate_of_b() {
        let clock = storage_engine::ManualClock::new();
        let app = app_on(&clock);
        let (_dir, store) = seeded(&app);
        let a = timed(&app, &store, "a", None);
        let host = a.host().cloned().unwrap();
        let b = timed(&app, &store, "b", Some(&host));
        write_file(&a.fs, "in-a.txt", b"bytes of a");
        let (at_gate_tx, at_gate_rx) = std::sync::mpsc::channel();
        let at_gate_tx = Mutex::new(at_gate_tx);
        // The hook runs on the timer thread, after the pre-gate sync of its
        // commit: it sends the disk syncs of that thread so far.
        a.fs.test_set_pause_hook(Some(Arc::new(move |at| {
            if at == crate::filesystem::Pause::CommitGateWait {
                let _ = at_gate_tx.lock().unwrap().send(storage::syncs_on_this_thread());
            }
        })));
        let gate = a.fs.commit_gate();
        let held = gate.read().unwrap();
        std::thread::scope(|sc| {
            let adv = sc.spawn(|| clock.advance(Duration::from_millis(1200)));
            let syncs = at_gate_rx.recv_timeout(Duration::from_secs(30)).expect("the timed commit of a is at its gate");
            // #909: the bound of this wait spans the pass of the timer up to
            // its gate. A disk sync there makes the real time of the pass
            // follow the disk of the host: on a loaded host, two pack uploads
            // with full syncs can take more than 30 s.
            assert_eq!(syncs, 0, "the timed commit of a made no disk sync before its gate");
            // The hook runs just before the gate request: wait for the queue
            // of the gate. The state of a or the end of the advance (its
            // settle cap, when a never queues) ends this loop, not a time.
            while a.fs.test_gate_exclusive_waiters() != 1 {
                assert!(!adv.is_finished(), "the advance ended, and the commit of a did not wait for its gate");
                std::thread::yield_now();
            }
            b_works(Arc::clone(&b.fs), false);
            assert_eq!(a.fs.test_gate_exclusive_waiters(), 1, "a still waits for its gate");
            drop(held);
            adv.join().expect("the advance ended");
        });
        a.fs.test_set_pause_hook(None);
        assert!(!a.fs.meta().has_uncommitted_changes(), "the timed commit of a ended after the gate was free");
        end(b);
        end(a);
    }

    /// Bytes that do not compress.
    fn noise(seed: u64, len: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    /// A commit of the root of `fs` now, on the branch `name`.
    fn commit_root(fs: &SliceFsFilesystem, name: &str) {
        let head = fs.hold_head();
        let out = crate::commit_timer::commit_now(fs, &fs.commit_gate(), Some(name.into()), &head).expect("the commit");
        assert!(out.is_some_and(|o| o.new), "{name} made a new commit");
    }

    /// MULTI-01 "stored once" (D4(c)): root a writes 4 MiB and commits, so
    /// its data is durable; then root b writes the same bytes and commits.
    /// The growth of the pack bytes at the commit of b. With the sibling
    /// lookup each chunk of b is a hit on a pack of a; with it off, b stores
    /// a second copy.
    fn growth_of_b(share: bool) -> (u64, u64) {
        let app = services(storage_engine::ManualClock::new()).share_dedup(share).build().unwrap();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let b = joined(&app, &store, &host, "b");
        let data = noise(606, 4 << 20);
        write_file(&a.fs, "same.bin", &data);
        commit_root(&a.fs, "a");
        let after_a = crate::gc::store_usage(&app, &store).unwrap().bytes;
        write_file(&b.fs, "same.bin", &data);
        commit_root(&b.fs, "b");
        let after_b = crate::gc::store_usage(&app, &store).unwrap().bytes;
        assert_eq!(read_file(&b.fs, "same.bin").as_deref(), Some(&data[..]));
        end(b);
        end(a);
        (after_a, after_b - after_a)
    }

    #[test]
    fn stored_once() {
        let (after_a, shared) = growth_of_b(true);
        let (_, apart) = growth_of_b(false);
        eprintln!("stored_once: pack bytes after a {after_a}; growth at b: {shared} with the sibling lookup, {apart} with it off");
        assert!(shared < (4 << 20) / 20, "b stored more than its tree nodes: {shared} bytes");
        assert!(apart > (4 << 20) * 9 / 10, "with the sharing off, b stores its own copy: {apart} bytes");
    }

    /// The lock of the mount of `s` at `mp`, as `run_mount` and a join take it.
    fn mount_lock(app: &crate::App, store: &Path, s: &Started, mp: &str) -> ctl::MountLock {
        ctl::take_mount_lock(app, store, s.mount_id().expect("a mount ID"), Path::new(mp)).expect("the lock of the mount")
    }

    /// The files of root a and root b: one file in each root, the same bytes
    /// in both (a hit of b on a pack of a), and the commit of each root.
    fn two_roots_written(a: &SliceFsFilesystem, b: &SliceFsFilesystem) -> [(&'static str, Vec<u8>); 3] {
        let files = [("only-a.bin", noise(11, 300 << 10)), ("only-b.bin", noise(12, 300 << 10)), ("same.bin", noise(13, 600 << 10))];
        write_file(a, files[0].0, &files[0].1);
        write_file(a, files[2].0, &files[2].1);
        commit_root(a, "a");
        write_file(b, files[1].0, &files[1].1);
        write_file(b, files[2].0, &files[2].1);
        commit_root(b, "b");
        files
    }

    /// Each file of `files` that `fs` has reads back with its bytes.
    fn read_back(fs: &SliceFsFilesystem, files: &[(&str, Vec<u8>)]) {
        for (name, bytes) in files {
            assert_eq!(read_file(fs, name).as_deref(), Some(&bytes[..]), "{name} reads back with its bytes");
        }
    }

    /// E1 of Phase 61: `slicefs gc` runs while two roots are mounted on this
    /// machine (two live mount locks), also when one record is missing; the
    /// files of each root read back after it. The engine round is the cut
    /// over all writers; no count of roots stops it.
    #[test]
    fn gc_runs_while_two_roots_are_mounted() {
        let app = crate::App::builder(crate::Config::default()).collector(Arc::new(crate::collector::NoCollector)).build().unwrap();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let la = mount_lock(&app, &store, &a, "/m/a");
        let b = joined(&app, &store, &host, "b");
        let lb = mount_lock(&app, &store, &b, "/m/b");
        let [only_a, only_b, same] = two_roots_written(&a.fs, &b.fs);
        let opts = crate::gc::GcOptions::default();
        crate::gc::gc_report(&app, &store, &opts).expect("two roots: gc runs");
        // One record is missing (its write failed): gc runs too.
        std::fs::remove_file(host.dir().join(format!("mount-{}.json", b.mount_id().unwrap()))).unwrap();
        crate::gc::gc_report(&app, &store, &opts).expect("two roots, one record: gc runs");
        read_back(&a.fs, &[only_a, same.clone()]);
        read_back(&b.fs, &[only_b, same]);
        lb.release();
        end(b);
        la.release();
        end(a);
    }

    /// E1, B1: two read-only mounts alone (two live per-mount locks, no
    /// store process): `slicefs gc` runs.
    #[test]
    fn gc_runs_beside_two_read_only_mounts_alone() {
        let app = crate::App::builder(crate::Config::default()).collector(Arc::new(crate::collector::NoCollector)).build().unwrap();
        let (_dir, store) = seeded(&app);
        let dir = store.join("ctl");
        std::fs::create_dir_all(&dir).unwrap();
        let l1 = ctl::take_mount_lock(&app, &store, &"1".repeat(32), Path::new("/m/1")).unwrap();
        let l2 = ctl::take_mount_lock(&app, &store, &"2".repeat(32), Path::new("/m/2")).unwrap();
        crate::gc::gc_report(&app, &store, &crate::gc::GcOptions::default()).expect("two read-only mounts alone: gc runs");
        let tag = start(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None).expect("a mount of the tag base");
        assert_eq!(read_file(&tag.fs, "seed.txt").as_deref(), Some(&b"seed"[..]));
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&tag.fs), None));
        tag.stop();
        l2.release();
        l1.release();
    }

    /// A collector that counts its rounds and does nothing.
    #[derive(Default)]
    struct Rounds(std::sync::atomic::AtomicUsize);

    impl crate::collector::Collector for Rounds {
        fn collect(&self, _step: &crate::collector::CollectStep<'_>, _opts: &storage_engine::CollectOptions) -> storage_engine::Result<storage_engine::Collected> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(storage_engine::Collected::default())
        }
    }

    /// The services on `clock` with the collector `rounds`.
    fn gc_app(clock: &Arc<storage_engine::ManualClock>, rounds: &Arc<Rounds>) -> crate::App {
        services(clock.clone()).collector(Arc::clone(rounds) as Arc<dyn crate::collector::Collector>).build().unwrap()
    }

    /// A sink of lines and the lines that it got.
    fn line_sink() -> (crate::lease::Sink, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&lines);
        (Arc::new(move |l: &str| into.lock().unwrap().push(l.to_owned())), lines)
    }

    /// The setup of a root with a collector thread every second and the
    /// lease sink `sink`.
    fn gc_args(args: StartArgs, sink: crate::lease::Sink) -> StartArgs {
        StartArgs { gc_interval_secs: 1, lease: crate::lease::LeaseSetup { sink, ..Default::default() }, ..args }
    }

    /// The count of skip lines of the collector thread in `lines`.
    fn skips(lines: &Mutex<Vec<String>>) -> usize {
        lines.lock().unwrap().iter().filter(|l| l.starts_with("gc: this round is skipped:")).count()
    }

    /// The count of rounds of `rounds`.
    fn rounds_of(rounds: &Rounds) -> usize {
        rounds.0.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The end of a root with a collector thread on a manual clock: the stop
    /// on its own thread, with a bound that fails the test.
    fn end_on(clock: &Arc<storage_engine::ManualClock>, s: Started) {
        fuser::Filesystem::destroy(&mut crate::fuse_callbacks::MountedFs::new(Arc::clone(&s.fs), None));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            s.stop();
            let _ = tx.send(());
        });
        std::thread::scope(|sc| {
            sc.spawn(|| clock.advance(Duration::ZERO));
        });
        rx.recv_timeout(Duration::from_secs(60)).expect("the stop ended");
    }

    /// E1: with two writable roots, the timer runs its rounds and says no
    /// skip; the files of each root read back after the rounds. After the end
    /// of b the rounds of a go on.
    #[test]
    fn the_timer_runs_rounds_with_two_roots() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        let (sink_a, lines_a) = line_sink();
        let (sink_b, lines_b) = line_sink();
        let a = start_in(&app, &store, &gc_args(branch("a"), sink_a), None, HostRole::Own(Some(Arc::new(NoJoin))), &crate::mount::print_sink()).unwrap();
        let host = a.host().cloned().unwrap();
        let b = start_in(&app, &store, &gc_args(branch("b"), sink_b), None, HostRole::Joined(&host), &crate::mount::print_sink()).unwrap();
        let [only_a, only_b, same] = two_roots_written(&a.fs, &b.fs);
        clock.advance(Duration::from_millis(1200));
        clock.advance(Duration::from_secs(1));
        assert_eq!((skips(&lines_a), skips(&lines_b)), (0, 0), "no skip: {:?} {:?}", lines_a.lock().unwrap(), lines_b.lock().unwrap());
        let ran = rounds_of(&rounds);
        assert!(ran >= 1, "the rounds ran with two roots");
        read_back(&a.fs, &[only_a, same.clone()]);
        read_back(&b.fs, &[only_b, same]);
        end_on(&clock, b);
        clock.advance(Duration::from_secs(1));
        assert!(rounds_of(&rounds) > ran, "one root left: the rounds of a go on");
        end_on(&clock, a);
    }

    /// E1, D4(b): a tag root beside a writable root: the timer runs its
    /// rounds, and the files of both roots read back after them.
    #[test]
    fn a_tag_root_beside_a_writable_root_keeps_its_files_through_gc() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        let (sink_a, lines_a) = line_sink();
        let a = start_in(&app, &store, &gc_args(branch("a"), sink_a), None, HostRole::Own(Some(Arc::new(NoJoin))), &crate::mount::print_sink()).unwrap();
        let host = a.host().cloned().unwrap();
        let tag = start_in(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).unwrap();
        let in_a = noise(21, 200 << 10);
        write_file(&a.fs, "in-a.bin", &in_a);
        commit_root(&a.fs, "a");
        clock.advance(Duration::from_millis(1200));
        assert_eq!(skips(&lines_a), 0, "{:?}", lines_a.lock().unwrap());
        assert!(rounds_of(&rounds) >= 1, "the rounds ran beside the tag root");
        assert_eq!(read_file(&tag.fs, "seed.txt").as_deref(), Some(&b"seed"[..]));
        assert_eq!(read_file(&a.fs, "in-a.bin").as_deref(), Some(&in_a[..]));
        end_on(&clock, tag);
        end_on(&clock, a);
    }

    /// B1 (PD-19c): a read-only mount alone takes its lock and record first
    /// (the function of `run_mount`); then a store process starts with a
    /// writable root: its `prepare` keeps them, its timer runs its rounds,
    /// and `slicefs gc` runs. The files of the writable root read back.
    #[test]
    fn gc_runs_with_a_read_only_mount_first_then_a_writable_root() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (dir, store) = seeded(&app);
        let mp = dir.path().join("ro");
        std::fs::create_dir_all(&mp).unwrap();
        let (out, kept) = crate::mount::collect_sink();
        let mark = crate::mount::count_read_only_alone(&app, &store, &mp, &ctl::MountRecord::sample(), &out).expect("the lock and the record of the read-only mount");
        assert!(kept.lock().unwrap().is_empty(), "no note");
        let (sink_a, lines_a) = line_sink();
        let a = start_in(&app, &store, &gc_args(branch("a"), sink_a), None, HostRole::Own(Some(Arc::new(NoJoin))), &crate::mount::print_sink()).unwrap();
        assert!(ctl::mount_lock_of(&app, &store, &mp).is_some(), "prepare kept the lock of the read-only mount");
        let in_a = noise(31, 200 << 10);
        write_file(&a.fs, "in-a.bin", &in_a);
        commit_root(&a.fs, "a");
        clock.advance(Duration::from_millis(1200));
        assert_eq!(skips(&lines_a), 0, "{:?}", lines_a.lock().unwrap());
        let ran = rounds_of(&rounds);
        assert!(ran >= 1, "the timer ran its rounds beside the read-only mount");
        crate::gc::gc_report(&app, &store, &crate::gc::GcOptions::default()).expect("gc runs beside the read-only mount and the writable root");
        assert!(rounds_of(&rounds) > ran, "slicefs gc ran a round");
        assert_eq!(read_file(&a.fs, "in-a.bin").as_deref(), Some(&in_a[..]));
        mark.end();
        end_on(&clock, a);
    }

    /// A writable root with a collector thread every second, the lease sink
    /// `sink`, in its own host or joined to `host`.
    fn gc_root(app: &crate::App, store: &Path, name: &str, sink: crate::lease::Sink, host: Option<&StoreHost>) -> Started {
        let role = match host {
            Some(h) => HostRole::Joined(h),
            None => HostRole::Own(Some(Arc::new(NoJoin))),
        };
        start_in(app, store, &gc_args(branch(name), sink), None, role, &crate::mount::print_sink()).expect("a root with a collector")
    }

    /// True when `lines` has the busy note of a collector.
    fn busy(lines: &Mutex<Vec<String>>) -> bool {
        lines.lock().unwrap().iter().any(|l| l == crate::collector::BUSY_NOTE)
    }

    /// R3 (Pitfall 3): a store process with three writable roots runs one
    /// collector thread: one round each interval, not three, and no busy note.
    #[test]
    fn one_collector_per_store_process() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        crate::roots::clone(&app, &store, "base", Some("c"), metadata::names::RefKind::Branch, false).unwrap();
        let (sink, lines) = line_sink();
        let a = gc_root(&app, &store, "a", Arc::clone(&sink), None);
        let host = a.host().cloned().unwrap();
        let b = gc_root(&app, &store, "b", Arc::clone(&sink), Some(&host));
        let c = gc_root(&app, &store, "c", Arc::clone(&sink), Some(&host));
        clock.advance(Duration::from_millis(1200));
        assert_eq!(rounds_of(&rounds), 1, "one round in the first interval");
        clock.advance(Duration::from_secs(1));
        assert_eq!(rounds_of(&rounds), 2, "one round in the second interval");
        assert!(!busy(&lines), "no busy note: {:?}", lines.lock().unwrap());
        end_on(&clock, c);
        end_on(&clock, b);
        end_on(&clock, a);
    }

    /// R3: the first root ends while a joined writable root runs: the
    /// collector of the store process goes on, one round each interval.
    #[test]
    fn the_collector_runs_on_when_the_first_root_ends() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        let (sink, _) = line_sink();
        let a = gc_root(&app, &store, "a", Arc::clone(&sink), None);
        let host = a.host().cloned().unwrap();
        let b = gc_root(&app, &store, "b", sink, Some(&host));
        clock.advance(Duration::from_millis(1200));
        assert_eq!(rounds_of(&rounds), 1);
        end_on(&clock, a);
        let ran = rounds_of(&rounds);
        clock.advance(Duration::from_secs(1));
        assert_eq!(rounds_of(&rounds), ran + 1, "the rounds go on after the end of the first root");
        clock.advance(Duration::from_secs(1));
        assert_eq!(rounds_of(&rounds), ran + 2);
        end_on(&clock, b);
    }

    /// R3, T-61-05: with a tag root left in the host, the end of the last
    /// writable root stops the collector before its renew thread: the stop
    /// returns, and no round runs after it.
    #[test]
    fn the_collector_stops_with_the_last_writable_root() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        let (sink, _) = line_sink();
        let a = gc_root(&app, &store, "a", sink, None);
        let host = a.host().cloned().unwrap();
        let tag = start_in(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).unwrap();
        clock.advance(Duration::from_millis(1200));
        assert_eq!(rounds_of(&rounds), 1);
        end_on(&clock, a);
        let ran = rounds_of(&rounds);
        clock.advance(Duration::from_secs(3));
        assert_eq!(rounds_of(&rounds), ran, "no round after the end of the last writable root");
        assert_eq!(read_file(&tag.fs, "seed.txt").as_deref(), Some(&b"seed"[..]));
        end_on(&clock, tag);
    }

    /// R3: a bare `start()` (a program that embeds SliceFS) of one writable
    /// root with `--gc-interval` runs its rounds as before.
    #[test]
    fn a_bare_start_keeps_its_own_collector() {
        let clock = storage_engine::ManualClock::new();
        let rounds = Arc::new(Rounds::default());
        let app = gc_app(&clock, &rounds);
        let (_dir, store) = seeded(&app);
        let (sink, _) = line_sink();
        let s = start(&app, &store, &gc_args(branch("a"), sink), None).expect("start");
        clock.advance(Duration::from_millis(1200));
        assert_eq!(rounds_of(&rounds), 1);
        clock.advance(Duration::from_secs(1));
        assert_eq!(rounds_of(&rounds), 2);
        end_on(&clock, s);
    }

    /// The freed packs and the copied bytes of a round line of the
    /// collector (`gc: freed N packs, B bytes; copied C bytes; ...`).
    fn round_work(line: &str) -> Option<(u64, u64)> {
        let rest = line.strip_prefix("gc: freed ")?;
        let packs = rest.split(' ').next()?.parse().ok()?;
        let copied = rest.split("copied ").nth(1)?.split(' ').next()?.parse().ok()?;
        Some((packs, copied))
    }

    /// MULTI-03, E1: a store process with writable roots a and b and the tag
    /// root base, on one ManualClock, with the real collector of the App (its
    /// timer). a and b write files (one with the same bytes in both: b hits
    /// packs of a), and commit; then a deletes its copy of the shared file
    /// and a large file of its own, and commits (garbage). The timer runs
    /// rounds until one frees or copies; then every file of a, b and the tag
    /// root reads back with its bytes, and scrub finds no damage.
    #[test]
    fn gc_beside_two_roots_frees_nothing_they_use() {
        let clock = storage_engine::ManualClock::new();
        let app = app_on(&clock);
        let (_dir, store) = seeded(&app);
        let (sink, lines) = line_sink();
        let a = gc_root(&app, &store, "a", sink, None);
        let host = a.host().cloned().unwrap();
        let b = gc_root(&app, &store, "b", line_sink().0, Some(&host));
        let tag = start_in(&app, &store, &StartArgs { root: Some("base".into()), ..StartArgs::default() }, None, HostRole::Joined(&host), &crate::mount::print_sink()).unwrap();
        let [only_a, only_b, same] = two_roots_written(&a.fs, &b.fs);
        write_file(&a.fs, "big-a.bin", &noise(14, 2 << 20));
        commit_root(&a.fs, "a");
        for name in ["same.bin", "big-a.bin"] {
            assert!(matches!(handlers::handle_unlink(&a.fs, 1, name), EmptyResult::Ok), "unlink {name} in a");
        }
        commit_root(&a.fs, "a");
        // The timer runs a round each second of the clock; a bound of steps
        // fails the test.
        let mut work = None;
        for _ in 0..120 {
            clock.advance(Duration::from_secs(1));
            work = lines.lock().unwrap().iter().filter_map(|l| round_work(l)).find(|(packs, copied)| *packs > 0 || *copied > 0);
            if work.is_some() {
                break;
            }
        }
        let (packs, copied) = work.unwrap_or_else(|| panic!("no round freed or copied in 120 s of the clock: {:?}", lines.lock().unwrap()));
        eprintln!("gc_beside_two_roots_frees_nothing_they_use: a round freed {packs} packs and copied {copied} bytes");
        assert!(!lines.lock().unwrap().iter().any(|l| l == crate::collector::BUSY_NOTE), "{:?}", lines.lock().unwrap());
        read_back(&a.fs, &[only_a]);
        read_back(&b.fs, &[only_b, same]);
        assert!(read_file(&a.fs, "same.bin").is_none() && read_file(&a.fs, "big-a.bin").is_none(), "a deleted its files");
        assert_eq!(read_file(&tag.fs, "seed.txt").as_deref(), Some(&b"seed"[..]));
        let report = crate::scrub::scrub(&app, &store, false).expect("scrub runs");
        assert_eq!((report.status.as_str(), report.bad_objects, report.corrupted_roots), ("clean", 0, 0), "{:?}", report.errors);
        end_on(&clock, tag);
        end_on(&clock, b);
        end_on(&clock, a);
    }

    /// A collector whose first round parks inside the collector until the
    /// test lets it go.
    struct Parked {
        parked: Mutex<std::sync::mpsc::Sender<()>>,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        rounds: std::sync::atomic::AtomicUsize,
    }

    impl crate::collector::Collector for Parked {
        fn collect(&self, _step: &crate::collector::CollectStep<'_>, _opts: &storage_engine::CollectOptions) -> storage_engine::Result<storage_engine::Collected> {
            if self.rounds.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                let _ = self.parked.lock().unwrap().send(());
                // A watchdog: a test that never lets the round go fails.
                self.release.lock().unwrap().recv_timeout(Duration::from_secs(50)).expect("the test lets the round go");
            }
            Ok(storage_engine::Collected::default())
        }
    }

    /// E1 "No root stops during GC": while a round of the collector of the
    /// store process is parked inside the collector, writes and commits of a
    /// and b end (a real-time bound fails the test); then the round goes on.
    #[test]
    fn writes_go_on_while_a_round_runs() {
        let clock = storage_engine::ManualClock::new();
        let (parked_tx, parked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let collector = Arc::new(Parked { parked: Mutex::new(parked_tx), release: Mutex::new(release_rx), rounds: Default::default() });
        let app = services(clock.clone()).collector(Arc::clone(&collector) as Arc<dyn crate::collector::Collector>).build().unwrap();
        let (_dir, store) = seeded(&app);
        let a = gc_root(&app, &store, "a", line_sink().0, None);
        let host = a.host().cloned().unwrap();
        let b = gc_root(&app, &store, "b", line_sink().0, Some(&host));
        let (fa, fb) = (Arc::clone(&a.fs), Arc::clone(&b.fs));
        let (files, syncs) = std::thread::scope(|sc| {
            let adv = sc.spawn(|| clock.advance(Duration::from_millis(1200)));
            parked_rx.recv_timeout(Duration::from_secs(30)).expect("a round is parked in the collector");
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let files = two_roots_written(&fa, &fb);
                let _ = done_tx.send((files, storage::syncs_on_this_thread()));
            });
            let done = done_rx.recv_timeout(Duration::from_secs(30)).expect("the writes and commits of a and b ended while the round was parked");
            assert_eq!(collector.rounds.load(std::sync::atomic::Ordering::SeqCst), 1, "the round is still parked");
            release_tx.send(()).unwrap();
            adv.join().expect("the advance ended");
            done
        });
        // #909: no disk sync in the work that the bound spans.
        assert_eq!(syncs, 0, "the writes and commits of a and b made no disk sync");
        let [only_a, only_b, same] = files;
        read_back(&a.fs, &[only_a, same.clone()]);
        read_back(&b.fs, &[only_b, same]);
        end_on(&clock, b);
        end_on(&clock, a);
    }

    /// PD-19c: a `ctl/` that the read-only mount cannot use (a file in its
    /// place): no lock, and one note that root list and report do not show
    /// it; the mount goes on.
    #[test]
    fn a_read_only_mount_alone_with_no_ctl_gets_a_note() {
        let app = app();
        let (dir, store) = seeded(&app);
        std::fs::write(store.join("ctl"), b"not a folder").unwrap();
        let (out, kept) = crate::mount::collect_sink();
        assert!(crate::mount::count_read_only_alone(&app, &store, dir.path(), &ctl::MountRecord::sample(), &out).is_none());
        let lines = kept.lock().unwrap().clone();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].stream, ctl::Stream::Err);
        assert_eq!(lines[0].text, crate::mount::alone_note(&format!("{}/ctl is not a directory", store.display())));
    }

    /// A `--read-only` mount beside the private host of a program that
    /// embeds SliceFS (a bare `start()`): the join gets the typed
    /// `NoMoreMounts`, so `run_mount` runs the mount alone as before.
    #[test]
    fn a_join_of_a_private_host_gives_no_more_mounts() {
        let app = app();
        let (dir, store) = seeded(&app);
        let s = start(&app, &store, &StartArgs::default(), None).expect("start");
        let mp = std::fs::canonicalize(dir.path()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (app2, store2) = (app.clone(), store.clone());
        std::thread::spawn(move || {
            let root = MountRoot { read_only: true, branch: Some("a".into()), ..MountRoot::default() };
            let r = ctl::join(&app2, &store2, &mp, root, Vec::new(), |_, _| {}).map(|_| ());
            let _ = tx.send(r.map_err(|e| (e.is::<ctl::NoMoreMounts>(), e.to_string())));
        });
        let err = rx.recv_timeout(Duration::from_secs(30)).expect("the join ended").unwrap_err();
        assert_eq!(err, (true, ctl::no_more_mounts(&store)));
        end(s);
    }

    /// E4 of Phase 61: a joined root of a new branch is a ref right
    /// after its start, with no move of the clock (its commit timer waits
    /// far beyond the test): the ref map has it, a `root commit` request that
    /// names it commits it, and its log has the first commit of the start and
    /// the commit of the request.
    #[test]
    fn a_new_branch_is_a_ref_at_once() {
        let app = app();
        let (_dir, store) = seeded(&app);
        let a = host_with(&app, &store, "a");
        let host = a.host().cloned().unwrap();
        let args = StartArgs { commit_interval_secs: 3600, ..branch("fresh") };
        let f = start_in(&app, &store, &args, None, HostRole::Joined(&host), &crate::mount::print_sink()).expect("the joined root of a new branch");
        let refs = crate::open::ref_map(&app, &store).unwrap();
        assert!(refs.resolve("fresh", |k| k == metadata::names::RefKind::Branch).is_ok(), "fresh is a ref at once");
        write_file(&f.fs, "one.txt", b"1");
        let op = Op::Commit { sel: Some("fresh".into()), message: Some("first-request".into()), snapshot: false, name: None };
        assert!(matches!(send(&app, &store, op), Ok(ctl::Reply::Committed { new: true, .. })), "the commit request of fresh");
        let refs = crate::open::ref_map(&app, &store).unwrap();
        let info = refs.resolve("fresh", |k| k == metadata::names::RefKind::Branch).unwrap();
        let mut messages = Vec::new();
        refs.log(&info, &mut |item| {
            if let metadata::names::LogItem::Commit(_, c) = item {
                messages.push(c.message);
            }
            Ok(true)
        })
        .unwrap();
        assert_eq!(messages, vec![Some("first-request".to_owned()), None], "the commit of the request on the first commit");
        end(f);
        end(a);
    }
}
