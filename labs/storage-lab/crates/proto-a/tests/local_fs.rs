//! The properties of a local file system, on a real directory. A crash is
//! the end of the session; nothing is injected.

use lab_conformance::{Backend, Lab, Outcome, Scale, all};
use lab_facade::{
    BlobSpace, CrashModel, Device, Faults, KvSpace, LocalSpace, Location, LogSpace, Meter,
    RefSpace, Space, World,
};
use lab_proto_a::ProtoA;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A directory that goes away with its value.
struct DirWorld {
    dir: PathBuf,
    meter: Meter,
}

impl DirWorld {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let name = format!("lab-proto-a-{}-{n}", std::process::id());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        DirWorld {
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
    fn meter(&self) -> &Meter {
        &self.meter
    }
    fn crash(&self) {}
}

fn check(name: &str) {
    let lab = Lab {
        candidate: Box::new(ProtoA::default()),
        world: Box::new(|_| Arc::new(DirWorld::new())),
        scale: Scale::Small,
    };
    let p = all().into_iter().find(|p| p.name == name).unwrap();
    assert!(p.backends.contains(&Backend::LocalFs));
    for model in lab.models(&p) {
        let got = (p.run)(&lab, model);
        println!("{name} LocalFs {model:?} {got:?}");
        assert_eq!(got, Outcome::Pass, "{model:?}");
    }
}

macro_rules! passes {
    ($($name:ident)*) => {
        $(#[test]
        fn $name() {
            check(stringify!($name));
        })*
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
