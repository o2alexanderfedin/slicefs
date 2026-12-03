//! The lab of the tests: prototype A over the fault world.

use lab_conformance::{Lab, Outcome, Scale, all};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::World;
use lab_proto_a::{Place, ProtoA};
use lab_world::FaultWorld;
use std::sync::Arc;

pub fn lab(place: Place) -> Lab {
    Lab {
        candidate: Box::new(ProtoA { place }),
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

// Not every test file uses it.
#[allow(dead_code)]
/// Runs a property under each crash model of its rule, prints each outcome,
/// and gives the outcomes.
pub fn run(name: &str, place: Place) -> Vec<(String, Outcome)> {
    let lab = lab(place);
    let p = all().into_iter().find(|p| p.name == name);
    let p = p.expect("the property is in the suite");
    let mut out = Vec::new();
    for model in lab.models(&p) {
        let got = (p.run)(&lab, model);
        println!("{name} FaultWorld {place:?} {model:?} {got:?}");
        out.push((format!("{model:?}"), got));
    }
    out
}
