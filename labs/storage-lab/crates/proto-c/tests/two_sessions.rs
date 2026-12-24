//! A failed sync of one session beside another session of the same host. The
//! old session stops or dies after its sync failed and before it can say so.
//! What the new one has an Ok for must survive the crash.

pub mod common;

use common::{small, world};
use lab_facade::{
    BlobLimits, BlobSpace, Candidate, CrashModel, Device, DirMarks, ErrorKind, Fault, FaultRule,
    Faults, HeadRecord, KvSpace, LocalSpace, Location, LogSpace, Lsn, Marks, Meter, ObjId,
    OpenMode, Page, PutCond, RefSpace, Result, Rng, Session, Space, UploadId, Version, World,
    get_all, put_all,
};
use lab_proto_c::ProtoC;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Takes the place of a sync. It gets the real one.
type Hook = Arc<dyn Fn(&dyn Fn() -> Result<()>) -> Result<()> + Send + Sync>;

/// A world whose syncs of one space can go through a hook.
struct Hooked {
    inner: Arc<dyn World>,
    marks: Option<DirMarks>,
    hook: Mutex<Option<(Space, Hook)>>,
}

impl Hooked {
    fn of(inner: &Arc<dyn World>) -> Arc<Hooked> {
        Arc::new(Hooked {
            inner: inner.clone(),
            marks: None,
            hook: Mutex::new(None),
        })
    }

    /// With the marks of a real directory.
    fn on(inner: &Arc<dyn World>, dir: &Path) -> Arc<Hooked> {
        Arc::new(Hooked {
            inner: inner.clone(),
            marks: Some(DirMarks::new(dir)),
            hook: Mutex::new(None),
        })
    }

    fn set(&self, space: Space, hook: Hook) {
        *self.hook.lock().unwrap() = Some((space, hook));
    }

    fn writer(self: &Arc<Self>) -> Result<Arc<dyn Session>> {
        let w: Arc<dyn World> = self.clone();
        let c = ProtoC { tuning: small() };
        c.open(&w, OpenMode::Writer)
    }

    /// The hook of the space runs one time.
    fn synced(&self, space: Space, real: &dyn Fn() -> Result<()>) -> Result<()> {
        let hook = {
            let mut h = self.hook.lock().unwrap();
            h.take_if(|(s, _)| *s == space)
        };
        match hook {
            Some((_, h)) => h(real),
            None => real(),
        }
    }
}

impl World for Hooked {
    fn location(&self) -> Location {
        self.inner.location()
    }
    fn crash_model(&self, s: Space) -> CrashModel {
        self.inner.crash_model(s)
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        Some(self)
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        Some(self)
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        Some(self)
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        self.inner.local()
    }
    fn device(&self) -> Option<&dyn Device> {
        self.inner.device()
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        self.inner.kv()
    }
    fn faults(&self) -> Option<&dyn Faults> {
        self.inner.faults()
    }
    fn marks(&self) -> &dyn Marks {
        match &self.marks {
            Some(m) => m,
            None => self.inner.marks(),
        }
    }
    fn meter(&self) -> &Meter {
        self.inner.meter()
    }
    fn crash(&self) {
        self.inner.crash();
    }
}

macro_rules! pass {
    ($from:ident: $(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(fn $name(&self $(, $arg: $ty)*) -> $ret {
            self.inner.$from().unwrap().$name($($arg),*)
        })*
    };
}

impl BlobSpace for Hooked {
    pass! { blobs:
        fn limits(&self) -> BlobLimits;
        fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version>;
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
        fn uploads(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<(String, UploadId)>>;
    }
    fn sync(&self) -> Result<()> {
        self.synced(Space::Blob, &|| self.inner.blobs().unwrap().sync())
    }
}

impl RefSpace for Hooked {
    pass! { refs:
        fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>>;
        fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version>;
    }
    fn sync(&self) -> Result<()> {
        self.synced(Space::Ref, &|| self.inner.refs().unwrap().sync())
    }
}

impl LogSpace for Hooked {
    pass! { log:
        fn append(&self, rec: &[u8]) -> Result<Lsn>;
        fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
        fn drop_before(&self, l: Lsn) -> Result<()>;
    }
    fn sync(&self) -> Result<()> {
        self.synced(Space::Log, &|| self.inner.log().unwrap().sync())
    }
}

/// A place where a thread stops until the test lets it go.
#[derive(Default)]
struct Stop {
    here: AtomicBool,
    go: AtomicBool,
}

impl Stop {
    fn stop(&self) {
        self.here.store(true, Ordering::SeqCst);
        let mut n = 0;
        while !self.go.load(Ordering::SeqCst) {
            n += 1;
            assert!(n < 5_000, "nobody let it go");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn wait(&self) {
        let mut n = 0;
        while !self.here.load(Ordering::SeqCst) {
            n += 1;
            assert!(n < 5_000, "nobody came here");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn go(&self) {
        self.go.store(true, Ordering::SeqCst);
    }
}

/// What the old session does after its sync failed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    /// It stops, and later it goes on.
    Stops,
    /// It is killed there: it can say nothing.
    Dies,
}

const THENS: [Then; 2] = [Then::Stops, Then::Dies];

/// The sync fails, and then the caller stops.
fn fails(w: &Arc<dyn World>, space: Space, after: &Arc<Stop>, then: Then) -> Hook {
    let (w, after) = (w.clone(), after.clone());
    Arc::new(move |real| {
        let rule = FaultRule {
            space,
            op: "sync",
            fault: Fault::SyncFails,
            skip: 0,
            times: 1,
        };
        w.faults().unwrap().inject(rule).unwrap();
        let r = real();
        assert!(r.is_err(), "the sync fails");
        after.stop();
        if then == Then::Dies {
            std::panic::panic_any("killed");
        }
        r
    })
}

/// The caller stops before the sync.
fn waits(before: &Arc<Stop>) -> Hook {
    let before = before.clone();
    Arc::new(move |real| {
        before.stop();
        real()
    })
}

fn objects(seed: u64, n: usize) -> Vec<Vec<u8>> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|i| {
            let mut d = vec![0; 400 + i];
            rng.fill(&mut d);
            d
        })
        .collect()
}

fn put(s: &dyn Session, all: &[Vec<u8>]) {
    // One by one, so that full packs are written.
    for d in all {
        put_all(s, &[d.as_slice()], &mut Vec::new()).expect("put");
    }
}

fn count(s: &dyn Session, all: &[Vec<u8>]) -> usize {
    let ids: Vec<ObjId> = all.iter().map(|d| ObjId::of(d)).collect();
    let mut n = 0;
    get_all(s, &ids, lab_facade::Exec::Host, &mut |i, d| {
        n += usize::from(d.is_some_and(|d| d == all[i]));
        Ok(())
    })
    .expect("get");
    n
}

fn head(number: u64) -> HeadRecord {
    HeadRecord {
        number,
        root: None,
        payload: Vec::new(),
    }
}

fn commit(s: &dyn Session, number: u64) -> Result<()> {
    let version = s.head()?.map(|(_, v)| v);
    s.commit(version.as_ref(), &head(number)).map(drop)
}

fn records(s: &dyn Session) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    s.replay(&mut |_, r| {
        out.push(r.to_vec());
        Ok(())
    })
    .expect("replay");
    out
}

/// Runs `a` on a thread. A kill ends the thread and drops what it has.
fn run<'s, R: Send + 's>(
    sc: &'s std::thread::Scope<'s, '_>,
    a: impl FnOnce() -> R + Send + 's,
) -> std::thread::ScopedJoinHandle<'s, Option<R>> {
    sc.spawn(|| catch_unwind(AssertUnwindSafe(a)).ok())
}

/// `new` runs while the old session is stopped after its failed sync. When it
/// waits for the old one, the old one goes on.
fn beside<'s, R: Send + 's>(
    sc: &'s std::thread::Scope<'s, '_>,
    after: &Stop,
    new: impl FnOnce() -> R + Send + 's,
) -> R {
    let b = sc.spawn(new);
    let mut n = 0;
    while !b.is_finished() && n < 50 {
        n += 1;
        std::thread::sleep(Duration::from_millis(1));
    }
    after.go();
    b.join().expect("the new session ends")
}

/// After a failed sync that it did not make, a session can only open again.
fn refused(e: &lab_facade::StoreError) {
    assert!(
        matches!(e.kind, ErrorKind::Io | ErrorKind::Ambiguous),
        "{e}"
    );
}

/// The old fsync fails beside the fsync of the new Writer.
#[test]
fn an_old_fsync_fails() {
    for model in lab_conformance::BOTH {
        for then in THENS {
            let w = world(*model);
            let (old_world, after) = (Hooked::of(&w), Arc::new(Stop::default()));
            let old = old_world.writer().unwrap();
            let new = Hooked::of(&w).writer().unwrap();
            new.log_append(b"new").unwrap();
            old_world.set(Space::Log, fails(&w, Space::Log, &after, then));
            let got = std::thread::scope(|sc| {
                let a = run(sc, move || old.fsync());
                after.wait();
                let got = beside(sc, &after, || new.fsync());
                let _ = a.join();
                got
            });
            drop(new);
            w.crash();
            let left = records(&*Hooked::of(&w).writer().unwrap());
            match got {
                Ok(()) => assert_eq!(left, [b"new"], "{model:?} {then:?}"),
                Err(e) => refused(&e),
            }
        }
    }
}

/// The old commit fails in its blob sync, before the new Writer commits.
#[test]
fn an_old_blob_sync_fails() {
    for then in THENS {
        let w = world(CrashModel::DirtyWindow);
        let (old_world, after) = (Hooked::of(&w), Arc::new(Stop::default()));
        let old = old_world.writer().unwrap();
        let version = old.commit(None, &head(1)).unwrap();
        let new = Hooked::of(&w).writer().unwrap();
        let all = objects(1, 12);
        put(&*new, &all);
        old_world.set(Space::Blob, fails(&w, Space::Blob, &after, then));
        let got = std::thread::scope(|sc| {
            let a = run(sc, move || old.commit(Some(&version), &head(2)));
            after.wait();
            let got = beside(sc, &after, || commit(&*new, 3));
            let _ = a.join();
            got
        });
        drop(new);
        w.crash();
        let s = Hooked::of(&w).writer().unwrap();
        match got {
            Ok(()) => assert_eq!(count(&*s, &all), all.len(), "{then:?}"),
            Err(e) => refused(&e),
        }
    }
}

/// The old commit fails in its ref sync. The new one swapped the head before
/// that, and syncs it after that.
#[test]
fn an_old_ref_sync_fails() {
    for then in THENS {
        let w = world(CrashModel::DirtyWindow);
        let (old_world, after) = (Hooked::of(&w), Arc::new(Stop::default()));
        let old = old_world.writer().unwrap();
        let (start, before) = (Arc::new(Stop::default()), Arc::new(Stop::default()));
        // The old commit stops before its ref sync, and then that one fails.
        let fail = fails(&w, Space::Ref, &after, then);
        let wait = start.clone();
        let hook: Hook = Arc::new(move |real| {
            wait.stop();
            fail(real)
        });
        old_world.set(Space::Ref, hook);
        let new_world = Hooked::of(&w);
        let got = std::thread::scope(|sc| {
            let a = run(sc, move || old.commit(None, &head(1)));
            start.wait();
            let new = new_world.writer().unwrap();
            new_world.set(Space::Ref, waits(&before));
            let b = sc.spawn(move || commit(&*new, 3));
            before.wait();
            start.go();
            after.wait();
            let got = beside(sc, &after, || {
                before.go();
                b.join().unwrap()
            });
            let _ = a.join();
            got
        });
        w.crash();
        let s = Hooked::of(&w).writer().unwrap();
        match got {
            Ok(()) => assert_eq!(s.head().unwrap().unwrap().0, head(3), "{then:?}"),
            Err(e) => refused(&e),
        }
    }
}

/// An open takes records of the old session over. A sync that fails beside it
/// must not lose a record that an earlier fsync saved.
#[test]
fn an_old_fsync_fails_beside_an_open() {
    for then in THENS {
        let w = world(CrashModel::DirtyWindow);
        let (old_world, after) = (Hooked::of(&w), Arc::new(Stop::default()));
        let old = old_world.writer().unwrap();
        old.log_append(b"kept").unwrap();
        old.fsync().unwrap();
        let (new_world, before) = (Hooked::of(&w), Arc::new(Stop::default()));
        new_world.set(Space::Log, waits(&before));
        old_world.set(Space::Log, fails(&w, Space::Log, &after, then));
        std::thread::scope(|sc| {
            let b = sc.spawn(|| new_world.writer());
            before.wait();
            let a = run(sc, move || old.fsync());
            after.wait();
            let got = beside(sc, &after, || {
                before.go();
                b.join().unwrap()
            });
            // The power fails before the old session says anything.
            w.crash();
            drop(got);
            let _ = a.join();
        });
        let s = Hooked::of(&w).writer().unwrap();
        assert_eq!(records(&*s), [b"kept"], "{then:?}");
    }
}

/// An open copies what can be lost. A sync that fails beside it loses the
/// copy. No later session may take the copy for durable.
#[test]
fn an_old_blob_sync_fails_beside_an_open() {
    for then in THENS {
        let w = world(CrashModel::DirtyWindow);
        let first = Hooked::of(&w).writer().unwrap();
        let all = objects(1, 12);
        put(&*first, &all);
        drop(first);
        let (old_world, after) = (Hooked::of(&w), Arc::new(Stop::default()));
        let old = old_world.writer().unwrap();
        let version = old.commit(None, &head(1)).unwrap();
        let more = objects(2, 12);
        put(&*old, &more);
        let (new_world, before) = (Hooked::of(&w), Arc::new(Stop::default()));
        new_world.set(Space::Blob, waits(&before));
        old_world.set(Space::Blob, fails(&w, Space::Blob, &after, then));
        let got = std::thread::scope(|sc| {
            let b = sc.spawn(|| new_world.writer());
            before.wait();
            let a = run(sc, move || old.commit(Some(&version), &head(2)));
            after.wait();
            let got = beside(sc, &after, || {
                before.go();
                b.join().unwrap()
            });
            let got = got.and_then(|s| {
                put(&*s, &all);
                commit(&*s, 3)
            });
            let _ = a.join();
            got
        });
        // A session after that, with no crash.
        let s = Hooked::of(&w).writer().unwrap();
        put(&*s, &all);
        let late = objects(2, 12);
        put(&*s, &late);
        commit(&*s, 4).expect("commit of the last session");
        drop(s);
        w.crash();
        let s = Hooked::of(&w).writer().unwrap();
        assert_eq!(count(&*s, &all), all.len(), "{then:?} {got:?}");
        assert_eq!(count(&*s, &late), late.len(), "{then:?} {got:?}");
    }
}

const CHILD: &str = "PROTO_C_CHILD_DIR";

/// The other process of the test below. Alone it does nothing.
#[test]
fn child() {
    let Ok(dir) = std::env::var(CHILD) else {
        return;
    };
    let w = world(CrashModel::DirtyWindow);
    let mine = Hooked::on(&w, &Path::new(&dir).join("marks"));
    let s = mine.writer().unwrap();
    let ready = Path::new(&dir).join("ready");
    let hook: Hook = Arc::new(move |_| {
        // Here the sync has failed.
        std::fs::write(&ready, b"").unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    let go = Path::new(&dir).join("go");
    std::fs::write(Path::new(&dir).join("open"), b"").unwrap();
    while !go.exists() {
        std::thread::sleep(Duration::from_millis(1));
    }
    mine.set(Space::Log, hook);
    let _ = s.fsync();
}

/// A process that is killed after its failed sync says nothing. The session
/// of another process on the same directory must not get an Ok.
#[test]
fn a_process_that_is_killed_after_a_failed_sync() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| dir.path().join(name);
    let w = world(CrashModel::DirtyWindow);
    let s = Hooked::on(&w, &file("marks")).writer().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["child", "--exact"])
        .env(CHILD, dir.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let wait = |name: &str| {
        for _ in 0..20_000 {
            if file(name).exists() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        false
    };
    let open = wait("open");
    s.log_append(b"new").unwrap();
    s.fsync().expect("a process beside it that syncs nothing");
    s.log_append(b"more").unwrap();
    std::fs::write(file("go"), b"").unwrap();
    let ready = wait("ready");
    let got = std::thread::scope(|sc| {
        let b = sc.spawn(|| s.fsync());
        std::thread::sleep(Duration::from_millis(50));
        let early = b.is_finished();
        child.kill().unwrap();
        child.wait().unwrap();
        let got = b.join().unwrap();
        (open && ready, early, got)
    });
    assert!(got.0, "the child did not run");
    assert!(!got.1, "fsync did not wait: {:?}", got.2);
    let e = got.2.expect_err("the sync of the child can have failed");
    refused(&e);
    // The dead process does not stop the next session.
    drop(s);
    let s = Hooked::on(&w, &file("marks")).writer().unwrap();
    s.log_append(b"again").unwrap();
    s.fsync().expect("fsync of the next session");
    // And nothing of it stays when no session is alive.
    drop(s);
    let s = Hooked::on(&w, &file("marks")).writer().unwrap();
    assert_eq!(std::fs::read_dir(file("marks")).unwrap().count(), 1);
    drop(s);
    assert_eq!(std::fs::read_dir(file("marks")).unwrap().count(), 0);
}
