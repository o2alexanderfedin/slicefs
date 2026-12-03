//! The properties of an S3 server, over a tiny server in this process. The
//! world has no local space here: the host disk is a plain directory. No
//! Docker is needed.

#[allow(dead_code)]
#[path = "../../s3-world/tests/common/mini.rs"]
mod mini;

use lab_conformance::{Backend, Lab, Outcome, Scale, all};
use lab_facade::{Candidate, HeadRecord, OpenMode, S3Target, World};
use lab_proto_a::ProtoA;
use lab_s3_world::{REGION, S3World};
use mini::Mini;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

fn world(mini: &Mini, prefix: &str, dir: &Path) -> Arc<dyn World> {
    let target = S3Target {
        endpoint: mini.url.clone(),
        bucket: "s3-lane".into(),
        prefix: prefix.into(),
        region: REGION.into(),
        access_key: "test".into(),
        secret_key: "test".into(),
        latency: None,
    };
    S3World::new(target, &dir.join(prefix)).unwrap()
}

fn check(name: &str) {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let next = AtomicU64::new(0);
    let root = dir.path().to_path_buf();
    let lab = Lab {
        candidate: Box::new(ProtoA::default()),
        world: Box::new(move |_| {
            let n = next.fetch_add(1, Ordering::SeqCst);
            world(&mini, &format!("w{n}"), &root)
        }),
        scale: Scale::Small,
    };
    let p = all().into_iter().find(|p| p.name == name).unwrap();
    assert!(p.backends.contains(&Backend::S3));
    for model in lab.models(&p) {
        let got = (p.run)(&lab, model);
        println!("{name} S3 {model:?} {got:?}");
        assert_eq!(got, Outcome::Pass, "{model:?}");
    }
}

macro_rules! passes {
    ($($name:ident)*) => {
        $(#[test]
        fn $name() {
            check(stringify!($name));
        })*
    };
}

passes! {
    round_trip_dedup
    root_after_objects
    fsync_promise
    head_cas_race
    epoch_replay
    gc_pin
    removed_object_reads
    list_pages
    batch_equivalence
    fencing
    two_hosts
    stale_reads
}

/// These take more than a minute each, so they run by hand.
macro_rules! long {
    ($($name:ident)*) => {
        $(#[test]
        #[ignore = "long: thousands of requests"]
        fn $name() {
            check(stringify!($name));
        })*
    };
}

long! {
    gc_parked_writer
    old_writer
    two_openers
}

/// The world gives no local space, and the store opens, also on a new host.
#[test]
fn the_store_opens_with_no_local_space() {
    let mini = Mini::start();
    let dir = tempfile::tempdir().unwrap();
    let w = world(&mini, "one", dir.path());
    assert!(w.local().is_none());
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: Vec::new(),
    };
    let s = ProtoA::default().open(&w, OpenMode::Writer).unwrap();
    let mut ids = Vec::new();
    s.put(&[b"x"], &mut ids).unwrap();
    s.log_append(b"r").unwrap();
    s.commit(None, &head).unwrap();
    drop(s);
    let other = tempfile::tempdir().unwrap();
    let w = world(&mini, "one", other.path());
    for mode in [OpenMode::Reader, OpenMode::Writer] {
        let s = ProtoA::default().open(&w, mode).unwrap();
        assert_eq!(s.head().unwrap().unwrap().0, head);
        let mut there = Vec::new();
        s.exists(&ids, lab_facade::Exec::Auto, &mut there).unwrap();
        assert_eq!(there, [true]);
    }
}
