//! The lab of the tests: the stub over the fault world.

use lab_conformance::{Lab, Property, Scale, all};
use lab_facade::World;
use lab_stub::{Stub, StubBug};
use lab_world::FaultWorld;
use std::sync::Arc;

pub fn lab(bug: StubBug) -> Lab {
    Lab {
        candidate: Box::new(Stub { bug }),
        world: Box::new(|spec| {
            let world: Arc<dyn World> = FaultWorld::new(spec.clone(), None, None);
            world
        }),
        scale: Scale::Small,
    }
}

pub fn property(name: &str) -> Property {
    all()
        .into_iter()
        .find(|p| p.name == name)
        .expect("the property is in the suite")
}
