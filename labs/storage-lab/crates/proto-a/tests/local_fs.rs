//! The properties of a local file system, on a real directory. A crash is
//! the end of the session; nothing is injected.
//!
//! Two worlds. `DirWorld` has no spaces, so the store makes its own files and
//! nothing can stop a call. `LocalWorld` has spaces on real files, so the
//! properties that stop a call run there.

use lab_conformance::{Backend, Lab, Outcome, Scale, all};
use lab_facade::{
    BlobSpace, CrashModel, Device, DirMarks, Faults, KvSpace, LocalSpace, Location, LogSpace,
    Marks, Meter, RefSpace, Space, World,
};
use lab_local_world::LocalWorld;
use lab_proto_a::ProtoA;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A directory that goes away with its value.
struct DirWorld {
    dir: PathBuf,
    meter: Meter,
    marks: DirMarks,
}

impl DirWorld {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("lab-proto-a-{}-{n}", std::process::id());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        DirWorld {
            marks: DirMarks::new(&dir.join("marks")),
            dir,
            meter: Meter::default(),
        }
    }
}

impl Drop for DirWorld {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl World for DirWorld {
    fn location(&self) -> Location {
        Location::Dir(self.dir.clone())
    }
    fn crash_model(&self, _: Space) -> CrashModel {
        CrashModel::DirtyWindow
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        None
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        None
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        None
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        None
    }
    fn device(&self) -> Option<&dyn Device> {
        None
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        None
    }
    fn faults(&self) -> Option<&dyn Faults> {
        None
    }
    fn marks(&self) -> &dyn Marks {
        &self.marks
    }
    fn meter(&self) -> &Meter {
        &self.meter
    }
    fn crash(&self) {}
}

/// These stop a call of a space, and `DirWorld` has no space. That is never a
/// pass.
const STOPS: &[&str] = &[
    "gc_parked_writer",
    "old_writer",
    "two_openers",
    "calls_at_once",
    "stale_reads",
];

fn check(name: &str, world: impl Fn() -> Arc<dyn World> + Send + Sync + 'static, stops: bool) {
    let lab = Lab {
        candidate: Box::new(ProtoA::default()),
        world: Box::new(move |_| world()),
        scale: Scale::Small,
    };
    let p = all().into_iter().find(|p| p.name == name).unwrap();
    assert!(p.backends.contains(&Backend::LocalFs));
    for model in lab.models(&p) {
        let got = (p.run)(&lab, model);
        println!("{name} LocalFs, spaces {stops}, {model:?} {got:?}");
        if !stops && STOPS.contains(&name) {
            assert!(matches!(got, Outcome::NotRun(_)), "{model:?}: {got:?}");
        } else {
            assert_eq!(got, Outcome::Pass, "{model:?}");
        }
    }
}

macro_rules! passes {
    ($($name:ident)*) => {
        mod dir {
            $(#[test]
            fn $name() {
                let world = || -> super::Arc<dyn super::World> {
                    super::Arc::new(super::DirWorld::new())
                };
                super::check(stringify!($name), world, false);
            })*
        }
        mod spaces {
            $(#[test]
            fn $name() {
                let dir = tempfile::tempdir().unwrap();
                let next = super::AtomicU64::new(0);
                let root = dir.path().to_path_buf();
                let world = move || -> super::Arc<dyn super::World> {
                    let n = next.fetch_add(1, super::Ordering::SeqCst);
                    let one = root.join(n.to_string());
                    std::fs::create_dir_all(&one).unwrap();
                    super::LocalWorld::open_unsynced(&one).unwrap()
                };
                super::check(stringify!($name), world, true);
            })*
        }
        const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

passes! {
    round_trip_dedup
    root_after_objects
    fsync_promise
    head_cas_race
    epoch_replay
    gc_pin
    gc_parked_writer
    removed_object_reads
    list_pages
    batch_equivalence
    fencing
    old_writer
    two_openers
    calls_at_once
    stale_reads
}

#[test]
fn each_property_of_a_local_file_system_has_a_test() {
    let here = all().into_iter();
    let here = here.filter(|p| p.backends.contains(&Backend::LocalFs));
    let names: Vec<&str> = here.map(|p| p.name).collect();
    // bounded_memory needs a process of its own: see LONG-TESTS.md.
    assert_eq!(names, [&["bounded_memory"], NAMES].concat());
}
