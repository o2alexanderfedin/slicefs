//! A candidate that makes no call of the world it was given: no fault can
//! reach it, so no fault property may say Pass.

pub mod common;

use common::property;
use lab_conformance::{Lab, Outcome};
use lab_facade::{Candidate, CrashModel, OpenMode, Result, Session, World, WorldSpec};
use lab_stub::{Stub, StubBug};
use lab_world::FaultWorld;
use std::sync::{Arc, Mutex};

type Pair = (Arc<dyn World>, Arc<dyn World>);

/// The stub on a hidden world of its own. It keeps the world that it was given
/// too, so that the address stays in use.
#[derive(Default)]
struct Elsewhere {
    worlds: Mutex<Vec<Pair>>,
}

impl Candidate for Elsewhere {
    fn name(&self) -> &'static str {
        "elsewhere"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        let mut worlds = self.worlds.lock().unwrap();
        let found = worlds.iter().find(|(w, _)| Arc::ptr_eq(w, world));
        let hidden = match found {
            Some((_, hidden)) => hidden.clone(),
            None => {
                let spec = WorldSpec {
                    model: CrashModel::AckDurable,
                    payload_on_disk: false,
                    seed: 1,
                };
                let hidden: Arc<dyn World> = FaultWorld::new(spec, None, None);
                worlds.push((world.clone(), hidden.clone()));
                hidden
            }
        };
        Stub::default().open(&hidden, mode)
    }
}

#[test]
fn a_fault_property_never_passes_when_no_fault_can_reach_the_candidate() {
    for name in [
        "torn_writes",
        "ambiguous_outcome",
        "gc_parked_writer",
        "fault_matrix",
        "sweep_tolerance",
        "abandoned_uploads",
        "old_writer",
        "two_openers",
        "two_hosts",
        "killed_process",
        "failed_sync",
        "calls_at_once",
        "damaged_store",
        "stale_reads",
        "conditional_faults",
    ] {
        let lab = Lab {
            candidate: Box::new(Elsewhere::default()),
            ..common::lab(StubBug::None)
        };
        let p = property(name);
        for model in lab.models(&p) {
            let got = (p.run)(&lab, model);
            assert_ne!(got, Outcome::Pass, "{name} {model:?}");
        }
    }
}
