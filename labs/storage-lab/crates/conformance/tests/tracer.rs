//! One property from end to end.

use lab_conformance::{Lab, Outcome, Property, Scale, all};
use lab_facade::{World, WorldSpec};
use lab_stub::{Stub, StubBug};
use lab_world::FaultWorld;
use std::sync::Arc;

fn lab(bug: StubBug) -> Lab {
    Lab {
        candidate: Box::new(Stub { bug }),
        world: Box::new(|model| {
            let spec = WorldSpec {
                model,
                payload_on_disk: false,
                seed: 38,
            };
            let world: Arc<dyn World> = FaultWorld::new(spec, None, None);
            world
        }),
        scale: Scale::Small,
    }
}

fn property() -> Property {
    all()
        .into_iter()
        .find(|p| p.name == "root_after_objects")
        .unwrap()
}

#[test]
fn root_after_objects_passes_on_the_stub() {
    assert_eq!((property().run)(&lab(StubBug::None)), Outcome::Pass);
}

#[test]
fn root_after_objects_finds_a_head_before_its_objects() {
    let Outcome::Fail(why) = (property().run)(&lab(StubBug::HeadBeforeObjects)) else {
        panic!("the broken stub passed");
    };
    assert!(
        why.contains("DirtyWindow") && why.contains("is missing"),
        "{why}"
    );
}
