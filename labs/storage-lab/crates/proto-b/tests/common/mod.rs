//! What the test files share.

// Not every test file uses all of it.
#![allow(dead_code)]

use lab_conformance::{Lab, Outcome, Property, Scale, all};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::{CrashModel, World, WorldSpec};
use lab_proto_b::ProtoB;
use lab_world::FaultWorld;
use std::sync::Arc;
use std::time::Instant;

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

fn lab(candidate: ProtoB) -> Lab {
    Lab {
        candidate: Box::new(candidate),
        world: Box::new(world),
        scale: Scale::Small,
    }
}

/// Runs properties and prints one line for each crash model. A line that is
/// not Pass fails, so a NotRun is never a pass. The variable `B_ONLY` picks
/// the names that hold it.
pub fn run(candidate: ProtoB, wanted: impl Fn(&Property) -> bool) {
    let lab = lab(candidate);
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
