//! The lab of the tests: the stub over the fault world with both device mocks.

use lab_conformance::{Lab, Property, Scale, all};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::World;
use lab_stub::{Stub, StubBug};
use lab_world::FaultWorld;
use std::sync::Arc;

pub fn lab(bug: StubBug) -> Lab {
    Lab {
        candidate: Box::new(Stub { bug }),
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
pub fn property(name: &str) -> Property {
    all()
        .into_iter()
        .find(|p| p.name == name)
        .expect("the property is in the suite")
}
