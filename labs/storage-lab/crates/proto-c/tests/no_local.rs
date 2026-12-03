//! The store opens with no local space, as on S3: in the fault world, and on
//! the tiny S3 server of `lab-s3-world`.
//!
//! `PROTO_C_ONLY=name` runs one property, also a slow one.

mod common;

// Not every part of the server is used here.
#[allow(dead_code)]
#[path = "../../s3-world/tests/common/mini.rs"]
mod mini;

use lab_conformance::{Backend, Lab, Outcome, Scale, all};
use lab_facade::{
    BlobSpace, CrashModel, Device, Faults, KvSpace, LocalSpace, Location, LogSpace, Marks, Meter,
    RefSpace, S3Target, Space, World,
};
use lab_proto_c::{ProtoC, Tuning};
use lab_s3_world::{REGION, S3World};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

struct NoLocal(Arc<dyn World>);

impl World for NoLocal {
    fn location(&self) -> Location {
        self.0.location()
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

/// These take long here. The suite runs them with a local space.
const SLOW: [&str; 8] = [
    "bounded_memory",
    "failed_sync",
    "calls_at_once",
    "fault_matrix",
    "gc_parked_writer",
    "old_writer",
    "torn_writes",
    "two_openers",
];

fn run(lab: &Lab, backend: Backend) {
    let only = std::env::var("PROTO_C_ONLY").ok();
    let mut bad = Vec::new();
    for p in all() {
        if !p.backends.contains(&backend) {
            continue;
        }
        match &only {
            Some(o) if o != p.name => continue,
            None if SLOW.contains(&p.name) => continue,
            _ => {}
        }
        for model in lab.models(&p) {
            let start = std::time::Instant::now();
            let got = (p.run)(lab, model);
            let took = start.elapsed().as_secs_f32();
            println!("{} {backend:?} {model:?} {got:?} ({took:.1} s)", p.name);
            // A crash between two calls leaves no upload of this design. Only
            // the fault world crashes inside a call. This is no pass.
            let no_crash = backend == Backend::S3 && p.name == "abandoned_uploads";
            if no_crash && matches!(got, Outcome::NotRun(_)) {
                continue;
            }
            if got != Outcome::Pass {
                bad.push((p.name, model, got));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn fault_world_with_no_local_space() {
    for tuning in [Tuning::default(), common::small()] {
        let mut lab = common::lab(tuning);
        let make = lab.world;
        lab.world = Box::new(move |spec| Arc::new(NoLocal(make(spec))));
        run(&lab, Backend::FaultWorld);
    }
}

#[test]
fn tiny_s3_server() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let server = mini::Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let (url, local) = (server.url.clone(), dir.path().to_path_buf());
    let lab = Lab {
        candidate: Box::new(ProtoC::default()),
        world: Box::new(move |_| {
            let prefix = format!("c{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let target = S3Target {
                endpoint: url.clone(),
                bucket: "s3-lane".into(),
                prefix: prefix.clone(),
                region: REGION.into(),
                access_key: "test".into(),
                secret_key: "test".into(),
                latency: None,
            };
            S3World::new(target, &local.join(prefix)).unwrap()
        }),
        scale: Scale::Small,
    };
    run(&lab, Backend::S3);
    // No scratch file has a name.
    for d in std::fs::read_dir(dir.path()).unwrap() {
        for f in std::fs::read_dir(d.unwrap().path()).unwrap() {
            let name = f.unwrap().file_name().into_string().unwrap();
            assert!(!name.starts_with(".lab-c"), "{name}");
        }
    }
}
