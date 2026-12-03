//! The lab of the tests: this design over the fault world with both device
//! mocks.

use lab_conformance::{Lab, Scale};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::World;
use lab_proto_c::{ProtoC, Tuning};
use lab_world::FaultWorld;
use std::sync::Arc;

pub fn lab(tuning: Tuning) -> Lab {
    Lab {
        candidate: Box::new(ProtoC { tuning }),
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
