//! The properties of an S3 store on the tiny server of `lab-s3-world`, in this
//! process. The world has no local space: the log and the scratch files are in
//! a directory of the host. This is no real S3 server.

mod common;
#[allow(dead_code)]
#[path = "../../s3-world/tests/common/mini.rs"]
mod mini;

use common::Dirs;
use lab_conformance::{Backend, Lab, Outcome, Scale, all};
use lab_facade::{S3Target, World};
use lab_proto_b::ProtoB;
use lab_s3_world::{REGION, S3World};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn some_properties_on_a_tiny_server() {
    let some = [
        "round_trip_dedup",
        "root_after_objects",
        "list_pages",
        "fencing",
    ];
    run(|name| some.contains(&name));
}

/// `abandoned_uploads` cannot run here: only a fault leaves an upload behind.
/// `bounded_memory` moves 64 MiB, and the server of the test holds them in
/// RAM.
#[test]
#[cfg(feature = "extended-tests")]
fn all_properties_on_a_tiny_server() {
    run(|name| !["abandoned_uploads", "bounded_memory"].contains(&name));
}

fn run(wanted: impl Fn(&str) -> bool) {
    let dirs = Dirs::new("s3");
    let only = std::env::var("B_ONLY").unwrap_or_default();
    let mut bad = Vec::new();
    for p in all() {
        let here = p.backends.contains(&Backend::S3);
        if !here || !wanted(p.name) || !p.name.contains(&only) {
            continue;
        }
        let server = mini::Mini::start();
        let (url, dirs, next) = (server.url.clone(), dirs.clone(), AtomicU64::new(0));
        let lab = Lab {
            candidate: Box::new(ProtoB::default()),
            world: Box::new(move |_| -> Arc<dyn World> {
                let target = S3Target {
                    endpoint: url.clone(),
                    bucket: "s3-lane".into(),
                    prefix: format!("w{}", next.fetch_add(1, Ordering::SeqCst)),
                    region: REGION.into(),
                    access_key: "test".into(),
                    secret_key: "test".into(),
                    latency: None,
                };
                S3World::new(target, &dirs.next().keep()).unwrap()
            }),
            scale: Scale::Small,
        };
        for model in lab.models(&p) {
            let got = (p.run)(&lab, model);
            println!("{} S3World {model:?} {got:?}", p.name);
            if got != Outcome::Pass {
                bad.push(format!("{} {model:?} {got:?}", p.name));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
