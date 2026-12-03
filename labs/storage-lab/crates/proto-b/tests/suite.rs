//! The conformance suite on prototype B, in the fault world with both device
//! mocks. A line that is not Pass fails, so a NotRun is never a pass.
//!
//! This file has no test that runs beside `whole_suite` for long, so the peak
//! RSS that `bounded_memory` reads is the one of the suite.

use lab_conformance::{Lab, Outcome, Scale, all};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::World;
use lab_proto_b::ProtoB;
use lab_world::FaultWorld;
use std::sync::Arc;
use std::time::Instant;

fn lab(candidate: ProtoB) -> Lab {
    Lab {
        candidate: Box::new(candidate),
        world: Box::new(|spec| {
            let device = DeviceMock::new(DEVICE_INFO, spec.seed);
            let kv = KvLowerMock::new(KV_INFO, spec.seed);
            let world: Arc<dyn World> =
                FaultWorld::new(spec.clone(), Some(Arc::new(device)), Some(Arc::new(kv)));
            world
        }),
        scale: Scale::Small,
    }
}

/// Runs the properties that `B_ONLY` names (a part of the name), or all.
#[test]
fn whole_suite() {
    let lab = lab(ProtoB::default());
    let only = std::env::var("B_ONLY").unwrap_or_default();
    let mut bad = Vec::new();
    for p in all().iter().filter(|p| p.name.contains(&only)) {
        for model in lab.models(p) {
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
