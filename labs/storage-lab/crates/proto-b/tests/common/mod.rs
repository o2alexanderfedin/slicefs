//! What the test files share.

// Not every test file uses all of it.
#![allow(dead_code)]

use lab_conformance::{Lab, Outcome, Property, Scale, all};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::{
    BlobSpace, CrashModel, Device, Faults, KvSpace, LocalSpace, Location, LogSpace, Marks, Meter,
    RefSpace, Space, World, WorldSpec,
};
use lab_proto_b::ProtoB;
use lab_world::FaultWorld;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A fault world with both device mocks.
pub fn world(spec: &WorldSpec) -> Arc<dyn World> {
    let device = DeviceMock::new(DEVICE_INFO, spec.seed);
    let kv = KvLowerMock::new(KV_INFO, spec.seed);
    FaultWorld::new(spec.clone(), Some(Arc::new(device)), Some(Arc::new(kv)))
}

/// The same, for a test of this crate.
pub fn new_world(model: CrashModel) -> Arc<dyn World> {
    world(&WorldSpec {
        model,
        payload_on_disk: false,
        seed: 5,
    })
}

/// Waits until `n` callers are parked at an op. It fails after 5 s.
pub fn wait_parked(f: &dyn Faults, space: Space, op: &'static str, n: usize) {
    let start = Instant::now();
    while f.parked(space, op) < n {
        if start.elapsed() > Duration::from_secs(5) {
            // The scope of the test must end, so the callers must go on.
            f.clear();
            panic!("less than {n} callers came to {op}");
        }
        std::thread::yield_now();
    }
}

/// Runs properties at the small scale. See [`run_at`].
pub fn run(
    candidate: ProtoB,
    world: impl Fn(&WorldSpec) -> Arc<dyn World> + Send + Sync + 'static,
    wanted: impl Fn(&Property) -> bool,
) {
    run_at(Scale::Small, candidate, world, wanted);
}

/// Runs properties and prints one line for each crash model. A line that is
/// not Pass fails, so a NotRun is never a pass. The variable `B_ONLY` picks
/// the names that hold it.
pub fn run_at(
    scale: Scale,
    candidate: ProtoB,
    world: impl Fn(&WorldSpec) -> Arc<dyn World> + Send + Sync + 'static,
    wanted: impl Fn(&Property) -> bool,
) {
    let lab = Lab {
        candidate: Box::new(candidate),
        world: Box::new(world),
        scale,
    };
    let only = std::env::var("B_ONLY").unwrap_or_default();
    let mut bad = Vec::new();
    for p in all() {
        if !wanted(&p) || !p.name.contains(&only) {
            continue;
        }
        for model in lab.models(&p) {
            let start = Instant::now();
            let got = (p.run)(&lab, model);
            let line = format!("{} FaultWorld {model:?} {got:?}", p.name);
            println!("{line} ({:.1} s)", start.elapsed().as_secs_f32());
            if got != Outcome::Pass {
                bad.push(line);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// New directories below one that goes at the end.
pub struct Dirs {
    top: PathBuf,
    next: AtomicU64,
}

impl Dirs {
    pub fn new(name: &str) -> Arc<Self> {
        let top = std::env::temp_dir().join(format!("lab-proto-b-{name}-{}", std::process::id()));
        Arc::new(Dirs {
            top,
            next: AtomicU64::new(0),
        })
    }

    pub fn next(self: &Arc<Self>) -> Dir {
        let n = self.next.fetch_add(1, Ordering::SeqCst);
        Dir {
            path: self.top.join(n.to_string()),
            _dirs: self.clone(),
        }
    }
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

pub struct Dir {
    path: PathBuf,
    _dirs: Arc<Dirs>,
}

impl Dir {
    /// The path of a directory that goes with the top one.
    pub fn keep(self) -> PathBuf {
        self.path.clone()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A world with a real directory in the place of its local space.
pub struct DirWorld {
    under: Arc<dyn World>,
    dir: Dir,
}

impl DirWorld {
    pub fn over(under: Arc<dyn World>, dir: Dir) -> Arc<dyn World> {
        Arc::new(DirWorld { under, dir })
    }

    pub fn path(&self) -> &Path {
        &self.dir.path
    }
}

impl World for DirWorld {
    fn location(&self) -> Location {
        Location::Dir(self.dir.path.clone())
    }
    fn crash_model(&self, s: Space) -> CrashModel {
        self.under.crash_model(s)
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        self.under.blobs()
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        self.under.refs()
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        self.under.log()
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        None
    }
    fn device(&self) -> Option<&dyn Device> {
        self.under.device()
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        self.under.kv()
    }
    fn faults(&self) -> Option<&dyn Faults> {
        self.under.faults()
    }
    fn marks(&self) -> &dyn Marks {
        self.under.marks()
    }
    fn meter(&self) -> &Meter {
        self.under.meter()
    }
    fn crash(&self) {
        self.under.crash();
    }
}

/// The same world, and it has no directory either.
pub struct NoPlace(pub Arc<dyn World>);

impl World for NoPlace {
    fn location(&self) -> Location {
        Location::Memory
    }
    fn crash_model(&self, s: Space) -> CrashModel {
        self.0.crash_model(s)
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        self.0.blobs()
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        self.0.refs()
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        self.0.log()
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        None
    }
    fn device(&self) -> Option<&dyn Device> {
        self.0.device()
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        self.0.kv()
    }
    fn faults(&self) -> Option<&dyn Faults> {
        self.0.faults()
    }
    fn marks(&self) -> &dyn Marks {
        self.0.marks()
    }
    fn meter(&self) -> &Meter {
        self.0.meter()
    }
    fn crash(&self) {
        self.0.crash();
    }
}
