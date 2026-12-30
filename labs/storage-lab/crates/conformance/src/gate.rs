//! The view that one process has of the storage. It passes each call on, and
//! it can do three things that a world cannot:
//!
//! - It stops one thread at its n-th call of a space, whatever the call is.
//!   Calls of other threads and of other views go on. A hold of the fault
//!   world stops every caller of one kind of call.
//! - It ends the process: each call after that gives Crashed. The storage
//!   does not crash.
//! - It takes the blobs and the refs from one world and the rest from
//!   another one. Two such views are two hosts that share a store.
//!
//! A stopped thread goes on by itself after [`MAX`], so a test always ends.

use lab_facade::{
    BlobLimits, BlobSpace, CmdId, CmdStatus, Completion, CrashModel, DevOp, Device, DeviceCounters,
    DeviceInfo, ErrorKind, Faults, Knob, KvCond, KvInfo, KvSpace, LocalSpace, Location, LogSpace,
    Lsn, Marks, Meter, Page, PutCond, RangeSet, RefSpace, Result, SlmRange, Space, StoreError,
    UploadId, Version, World,
};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// The longest stop.
const MAX: Duration = Duration::from_secs(5);
/// What runs beside a stopped thread of the same session has this long to
/// end. After that it waits for the stopped thread, so the thread goes on.
pub const SAME: Duration = Duration::from_millis(100);
/// The same for another session, which never has to wait.
pub const OTHER: Duration = Duration::from_secs(3);

#[derive(Default)]
struct State {
    /// The thread that is watched.
    thread: Option<ThreadId>,
    /// It stops at this call.
    at: u64,
    /// Or at its first call with one of these names.
    ops: &'static [&'static str],
    /// Its calls.
    calls: Vec<(Space, &'static str)>,
    stopped: bool,
    released: bool,
    ended: bool,
}

/// One in-memory event journal for both sides of a writer race.
/// No extra storage calls: a trace records only the calls already made.
pub(crate) struct RaceTrace {
    start: Instant,
    events: Mutex<Vec<String>>,
}

impl RaceTrace {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            events: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn note(&self, role: &str, event: String) {
        let mut events = self.events.lock().unwrap();
        events.push(format!(
            "{}ms {role}: {event}",
            self.start.elapsed().as_millis()
        ));
    }

    pub(crate) fn report(&self) -> String {
        self.events.lock().unwrap().join(" | ")
    }
}

/// See the top of this file.
pub struct View {
    shared: Arc<dyn World>,
    own: Arc<dyn World>,
    state: Mutex<State>,
    changed: Condvar,
    trace: Option<(Arc<RaceTrace>, &'static str)>,
}

impl View {
    /// The view of one process on one world.
    pub fn of(world: &Arc<dyn World>) -> Arc<View> {
        View::of_host(world, world)
    }

    /// The view of a host that has its own log and local space.
    pub fn of_host(shared: &Arc<dyn World>, own: &Arc<dyn World>) -> Arc<View> {
        Self::with_trace(shared, own, None)
    }

    pub(crate) fn of_host_traced(
        shared: &Arc<dyn World>,
        own: &Arc<dyn World>,
        trace: Arc<RaceTrace>,
        role: &'static str,
    ) -> Arc<View> {
        Self::with_trace(shared, own, Some((trace, role)))
    }

    fn with_trace(
        shared: &Arc<dyn World>,
        own: &Arc<dyn World>,
        trace: Option<(Arc<RaceTrace>, &'static str)>,
    ) -> Arc<View> {
        Arc::new(View {
            shared: shared.clone(),
            own: own.clone(),
            state: Mutex::default(),
            changed: Condvar::new(),
            trace,
        })
    }

    fn note(&self, event: impl FnOnce() -> String) {
        if let Some((trace, role)) = &self.trace {
            trace.note(role, event());
        }
    }

    pub fn world(self: &Arc<Self>) -> Arc<dyn World> {
        self.clone()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// From now on this thread is watched. It stops at its call number `at`
    /// (the first one is 0). `None`: it only counts.
    pub fn watch(&self, at: Option<u64>) {
        let mut s = self.lock();
        s.thread = Some(std::thread::current().id());
        s.at = at.unwrap_or(u64::MAX);
        s.ops = &[];
        s.calls.clear();
        s.stopped = false;
        s.released = false;
    }

    /// The same, and it stops at its first call with one of these names.
    ///
    /// A view of a view watches another thread, or stops the same one again.
    pub fn watch_ops(&self, ops: &'static [&'static str]) {
        self.watch(None);
        self.lock().ops = ops;
    }

    /// The calls of the watched thread so far.
    pub fn calls(&self) -> Vec<(Space, &'static str)> {
        self.lock().calls.clone()
    }

    /// Waits until the watched thread is stopped, or until `ended`. True when
    /// it is stopped.
    pub fn wait(&self, ended: &dyn Fn() -> bool) -> bool {
        let mut s = self.lock();
        loop {
            if s.stopped || ended() {
                return s.stopped;
            }
            let wait = Duration::from_micros(200);
            s = self.changed.wait_timeout(s, wait).unwrap().0;
        }
    }

    /// The stopped thread goes on.
    pub fn release(&self) {
        self.lock().released = true;
        self.note(|| "gate released".into());
        self.changed.notify_all();
    }

    /// The process ends now.
    pub fn end(&self) {
        let mut s = self.lock();
        s.ended = true;
        s.released = true;
        drop(s);
        self.changed.notify_all();
    }

    fn enter(&self, space: Space, op: &'static str) -> Result<()> {
        let gone = || {
            Err(StoreError::with(
                ErrorKind::Crashed,
                op,
                "the process ended",
            ))
        };
        let mut s = self.lock();
        if s.ended {
            return gone();
        }
        if s.thread != Some(std::thread::current().id()) {
            return Ok(());
        }
        let n = s.calls.len() as u64;
        s.calls.push((space, op));
        let here = n == s.at || s.ops.contains(&op);
        if !here || s.released || s.stopped {
            return Ok(());
        }
        s.stopped = true;
        self.note(|| format!("gate stopped at {n}: {space:?}.{op}"));
        self.changed.notify_all();
        let (mut s, _) = self
            .changed
            .wait_timeout_while(s, MAX, |s| !s.released)
            .unwrap();
        s.stopped = false;
        self.note(|| format!("gate resumed at {n}: released={}", s.released));
        if s.ended { gone() } else { Ok(()) }
    }
}

/// How a run beside a stopped thread went.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Beside {
    /// The thread was not stopped: it has less calls.
    NotStopped,
    /// The other side ended while the thread was stopped.
    Whole,
    /// The other side waited for the thread.
    Waited,
}

/// Runs `a` on a watched thread that stops at call `at`, and `b` beside it.
/// When the thread does not stop, `b` runs after it. When `b` takes longer
/// than `limit`, the thread goes on.
pub fn beside<A: Send, B: Send>(
    view: &View,
    at: u64,
    limit: Duration,
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B, Beside) {
    std::thread::scope(|sc| {
        let a = sc.spawn(|| {
            view.watch(Some(at));
            a()
        });
        let stopped = view.wait(&|| a.is_finished());
        let start = Instant::now();
        let b = sc.spawn(b);
        // Both a and b are short when nobody waits.
        while stopped && !b.is_finished() && start.elapsed() < limit {
            std::thread::sleep(Duration::from_micros(200));
        }
        let how = match (stopped, b.is_finished()) {
            (false, _) => Beside::NotStopped,
            (true, true) => Beside::Whole,
            (true, false) => Beside::Waited,
        };
        view.release();
        let a = a.join().expect("the stopped side ends");
        let b = b.join().expect("the other side ends");
        (a, b, how)
    })
}

/// The calls to stop at: all, or some of them when they are many.
pub fn stops(count: usize, most: usize) -> Vec<u64> {
    let step = count.div_ceil(most).max(1);
    // The first and the last calls count most.
    (0..count)
        .filter(|n| n % step == 0 || n + 4 > count)
        .map(|n| n as u64)
        .collect()
}

impl World for View {
    fn location(&self) -> Location {
        self.own.location()
    }
    fn crash_model(&self, s: Space) -> CrashModel {
        match s {
            Space::Blob | Space::Ref => self.shared.crash_model(s),
            _ => self.own.crash_model(s),
        }
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        self.shared.blobs().map(|_| self as &dyn BlobSpace)
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        self.shared.refs().map(|_| self as &dyn RefSpace)
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        self.own.log().map(|_| self as &dyn LogSpace)
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        self.own.local().map(|_| self as &dyn LocalSpace)
    }
    fn device(&self) -> Option<&dyn Device> {
        self.own.device().map(|_| self as &dyn Device)
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        self.own.kv().map(|_| self as &dyn KvSpace)
    }
    fn faults(&self) -> Option<&dyn Faults> {
        self.shared.faults()
    }
    fn marks(&self) -> &dyn Marks {
        self.own.marks()
    }
    fn meter(&self) -> &Meter {
        self.shared.meter()
    }
    fn crash(&self) {
        self.shared.crash();
        self.own.crash();
    }
}

/// Passes the calls of one space on, after [`View::enter`].
macro_rules! pass {
    ($tr:ident, $space:ident, $from:ident . $get:ident:
     $(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(fn $name(&self $(, $arg: $ty)*) -> $ret {
            self.enter(Space::$space, stringify!($name))?;
            let inner: &dyn $tr = self.$from.$get().expect("the space is there");
            inner.$name($($arg),*)
        })*
    };
}

impl BlobSpace for View {
    fn limits(&self) -> BlobLimits {
        self.shared.blobs().expect("the space is there").limits()
    }
    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        self.enter(Space::Blob, "put")?;
        let conditional = !matches!(cond, PutCond::Always);
        if conditional {
            self.note(|| format!("blob.put {key} {cond:?} begin"));
        }
        let got = self
            .shared
            .blobs()
            .expect("the space is there")
            .put(key, data, cond);
        if conditional {
            self.note(|| format!("blob.put {key} {got:?}"));
        }
        got
    }
    pass! { BlobSpace, Blob, shared.blobs:
        fn head(&self, key: &str) -> Result<Option<(u64, Version)>>;
        fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize>;
        fn delete(&self, keys: &[&str]) -> Result<()>;
        fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize)
            -> Result<Page<(String, u64)>>;
        fn upload_begin(&self, key: &str) -> Result<UploadId>;
        fn upload_part(&self, u: &UploadId, number: u32, data: &[u8]) -> Result<Version>;
        fn upload_copy_part(&self, u: &UploadId, number: u32, src: &str, off: u64, len: u64)
            -> Result<Version>;
        fn upload_complete(&self, u: &UploadId, parts: &[(u32, Version)], cond: PutCond<'_>)
            -> Result<Version>;
        fn upload_abort(&self, u: &UploadId) -> Result<()>;
        fn uploads(&self, after: Option<&[u8]>, limit: usize)
            -> Result<Page<(String, UploadId)>>;
        fn sync(&self) -> Result<()>;
    }
}

impl RefSpace for View {
    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        self.enter(Space::Ref, "cas")?;
        self.note(|| format!("ref.cas {key} expected={expected:?} begin"));
        let got = self
            .shared
            .refs()
            .expect("the space is there")
            .cas(key, expected, new);
        self.note(|| format!("ref.cas {key} {got:?}"));
        got
    }
    pass! { RefSpace, Ref, shared.refs:
        fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>>;
        fn sync(&self) -> Result<()>;
    }
}

impl LogSpace for View {
    pass! { LogSpace, Log, own.log:
        fn append(&self, rec: &[u8]) -> Result<Lsn>;
        fn sync(&self) -> Result<()>;
        fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
        fn drop_before(&self, l: Lsn) -> Result<()>;
    }
}

impl LocalSpace for View {
    pass! { LocalSpace, Local, own.local:
        fn create(&self, name: &str) -> Result<()>;
        fn write_at(&self, name: &str, off: u64, data: &[u8]) -> Result<()>;
        fn read_at(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<usize>;
        fn len(&self, name: &str) -> Result<u64>;
        fn set_len(&self, name: &str, len: u64) -> Result<()>;
        fn sync(&self, name: &str) -> Result<()>;
        fn rename(&self, from: &str, to: &str) -> Result<()>;
        fn remove(&self, name: &str) -> Result<()>;
        fn punch(&self, name: &str, off: u64, len: u64) -> Result<()>;
        fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize) -> Result<Page<String>>;
        fn sync_dir(&self) -> Result<()>;
    }
}

impl View {
    fn inner_kv(&self) -> &dyn KvSpace {
        self.own.kv().expect("the space is there")
    }
    fn inner_device(&self) -> &dyn Device {
        self.own.device().expect("the device is there")
    }
}

impl KvSpace for View {
    fn info(&self) -> KvInfo {
        self.inner_kv().info()
    }
    pass! { KvSpace, Kv, own.kv:
        fn store(&self, key: &[u8], value: &[u8], cond: KvCond) -> Result<()>;
        fn retrieve(&self, key: &[u8], buf: &mut [u8]) -> Result<u64>;
        fn exist(&self, key: &[u8]) -> Result<bool>;
        fn delete(&self, key: &[u8]) -> Result<()>;
        fn list(&self, start: Option<&[u8]>, max: usize) -> Result<Vec<Vec<u8>>>;
        fn flush(&self) -> Result<()>;
    }
    fn power_loss(&self) {
        self.inner_kv().power_loss();
    }
}

impl Device for View {
    fn info(&self) -> DeviceInfo {
        self.inner_device().info()
    }
    fn programs(&self) -> Vec<DevOp> {
        self.inner_device().programs()
    }
    pass! { Device, Device, own.device:
        fn activate(&self, op: DevOp, on: bool) -> Result<CmdStatus>;
        fn zone_append(&self, zone: u32, data: &[u8]) -> Result<u64>;
        fn zone_read(&self, zone: u32, off: u64, buf: &mut [u8]) -> Result<()>;
        fn zone_reset(&self, zone: u32) -> Result<()>;
        fn flush(&self) -> Result<()>;
        fn slm_write(&self, off: u64, data: &[u8]) -> Result<()>;
        fn slm_read(&self, off: u64, buf: &mut [u8]) -> Result<()>;
        fn copy_zone_to_slm(&self, zone: u32, off: u64, to: SlmRange) -> Result<()>;
        fn copy_slm_to_zone(&self, from: SlmRange, zone: u32) -> Result<u64>;
        fn make_range_set(&self, ranges: &[SlmRange]) -> Result<RangeSet>;
        fn drop_range_set(&self, set: RangeSet) -> Result<CmdStatus>;
        fn submit(&self, op: DevOp, set: RangeSet, params: &[u8]) -> Result<CmdId>;
    }
    fn poll(&self) -> Option<Completion> {
        self.inner_device().poll()
    }
    fn counters(&self) -> DeviceCounters {
        self.inner_device().counters()
    }
    fn set_knob(&self, op: DevOp, k: Knob) {
        self.inner_device().set_knob(op, k);
    }
    fn power_loss(&self) {
        self.inner_device().power_loss();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::WorldSpec;
    use lab_world::FaultWorld;

    fn world() -> Arc<dyn World> {
        FaultWorld::new(
            WorldSpec {
                model: CrashModel::AckDurable,
                payload_on_disk: false,
                seed: 1,
            },
            None,
            None,
        )
    }

    fn put(w: &dyn World, key: &str) -> Result<()> {
        let blobs = w.blobs().unwrap();
        blobs.put(key, b"x", PutCond::Always).map(drop)
    }

    #[test]
    fn only_the_watched_thread_stops_and_only_at_its_call() {
        let (w, other) = (world(), world());
        let view = View::of_host(&w, &other);
        let (a, b, how) = beside(
            &view,
            1,
            OTHER,
            || put(&*view, "a").and_then(|()| put(&*view, "b")).is_ok(),
            || {
                put(&*view, "c").unwrap();
                w.faults().unwrap().names(Space::Blob)
            },
        );
        assert!(a);
        assert_eq!((b, how), (vec!["a".into(), "c".into()], Beside::Whole));
        assert_eq!(view.calls(), [(Space::Blob, "put"); 2]);
        assert_eq!(w.faults().unwrap().names(Space::Blob), ["a", "b", "c"]);
        // The log is the one of the other world.
        view.log().unwrap().append(b"r").unwrap();
        assert_eq!(w.faults().unwrap().names(Space::Log).len(), 0);
        assert_eq!(other.faults().unwrap().names(Space::Log).len(), 1);
        let (_, _, how) = beside(&view, 5, OTHER, || put(&*view, "d"), || ());
        assert_eq!(how, Beside::NotStopped);
    }

    #[test]
    fn a_view_of_a_view_stops_another_thread_at_a_name() {
        let w = world();
        let first = View::of(&w);
        let second = View::of(&first.world());
        std::thread::scope(|sc| {
            let a = sc.spawn(|| {
                first.watch(Some(0));
                put(&*second, "a")
            });
            assert!(first.wait(&|| a.is_finished()));
            let b = sc.spawn(|| {
                second.watch_ops(&["delete"]);
                put(&*second, "b").unwrap();
                BlobSpace::delete(&*second, &["b"])
            });
            assert!(second.wait(&|| b.is_finished()));
            assert_eq!(w.faults().unwrap().names(Space::Blob), ["b"]);
            first.release();
            second.release();
            a.join().unwrap().unwrap();
            b.join().unwrap().unwrap();
        });
        assert_eq!(w.faults().unwrap().names(Space::Blob), ["a"]);
    }

    #[test]
    fn a_stopped_call_does_not_happen_when_the_process_ends() {
        let w = world();
        let view = View::of(&w);
        let (a, (), _) = beside(&view, 0, OTHER, || put(&*view, "a"), || view.end());
        assert_eq!(a.unwrap_err().kind, ErrorKind::Crashed);
        assert_eq!(put(&*view, "b").unwrap_err().kind, ErrorKind::Crashed);
        assert!(w.faults().unwrap().names(Space::Blob).is_empty());
    }

    #[test]
    fn the_stops_hold_the_first_and_the_last_calls() {
        assert_eq!(stops(3, 10), [0, 1, 2]);
        assert_eq!(stops(20, 5), [0, 4, 8, 12, 16, 17, 18, 19]);
        assert!(stops(0, 5).is_empty());
    }
}
