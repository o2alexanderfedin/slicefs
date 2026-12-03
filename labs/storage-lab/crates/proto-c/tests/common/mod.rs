//! The lab of the tests: this design over the fault world with both device
//! mocks.

// Not every test file uses all of it.
#![allow(dead_code)]

use lab_conformance::{Lab, Scale};
use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::{Candidate, CrashModel, OpenMode, Session, World, WorldSpec};
use lab_proto_c::{ProtoC, Tuning};
use lab_world::FaultWorld;
use std::sync::Arc;

pub fn lab(tuning: Tuning) -> Lab {
    Lab {
        candidate: Box::new(ProtoC { tuning }),
        world: Box::new(new_world),
        scale: Scale::Small,
    }
}

fn new_world(spec: &WorldSpec) -> Arc<dyn World> {
    let device = DeviceMock::new(DEVICE_INFO, spec.seed);
    let kv = KvLowerMock::new(KV_INFO, spec.seed);
    FaultWorld::new(spec.clone(), Some(Arc::new(device)), Some(Arc::new(kv)))
}

/// A world with no sync at a put.
pub fn world(model: CrashModel) -> Arc<dyn World> {
    new_world(&WorldSpec {
        model,
        payload_on_disk: false,
        seed: 7,
    })
}

/// Very small sizes.
pub fn small() -> Tuning {
    Tuning {
        pack_bytes: 3000,
        pack_objects: 7,
        gc_pack_bytes: 4000,
        part_bytes: 1,
        index_in_ram: 5,
        read_gap: 100,
        read_bytes: 1500,
        ..Tuning::default()
    }
}

pub fn writer(world: &Arc<dyn World>, tuning: Tuning) -> Arc<dyn Session> {
    ProtoC { tuning }
        .open(world, OpenMode::Writer)
        .expect("open as Writer")
}
