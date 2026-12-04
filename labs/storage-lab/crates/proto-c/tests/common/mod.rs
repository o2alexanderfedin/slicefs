//! The lab of the tests: this design over the fault world with both device
//! mocks.

// Not every test file uses all of it.
#![allow(dead_code)]

use lab_conformance::{Lab, Outcome, Scale, all};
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

/// In these a session waits for the sync of another one that the suite holds.
/// They take long and use no processor, so they run beside the rest.
const WAITS: [&str; 3] = ["old_writer", "two_openers", "failed_sync"];

/// A line of a run, and if it is a Pass.
pub type Line = (bool, String);

/// Runs one property with each crash model.
pub fn property(tuning: Tuning, name: &str) -> Vec<Line> {
    let lab = lab(tuning);
    let mut out = Vec::new();
    for p in all().into_iter().filter(|p| p.name == name) {
        for model in lab.models(&p) {
            let start = std::time::Instant::now();
            let got = (p.run)(&lab, model);
            let took = start.elapsed().as_secs_f32();
            let line = format!("{name} FaultWorld {model:?} {got:?}");
            println!("{line} ({took:.1} s)");
            out.push((got == Outcome::Pass, line));
        }
    }
    out
}

/// Runs the properties that `want` takes, but not bounded_memory.
pub fn suite(tuning: Tuning, want: &dyn Fn(&str) -> bool) -> Vec<Line> {
    let names = all().into_iter().map(|p| p.name);
    let names = names.filter(|n| *n != "bounded_memory" && want(n));
    let (waits, rest): (Vec<&str>, Vec<&str>) = names.partition(|n| WAITS.contains(n));
    std::thread::scope(|sc| {
        let run = |n| property(tuning, n);
        let beside: Vec<_> = waits
            .into_iter()
            .map(|n| sc.spawn(move || run(n)))
            .collect();
        let mut lines: Vec<Line> = rest.into_iter().flat_map(run).collect();
        for b in beside {
            lines.extend(b.join().expect("a property ends"));
        }
        lines
    })
}

/// Fails when a line is not a Pass. Gives the number of the lines.
pub fn passed(lines: &[Line]) -> usize {
    let bad: Vec<&String> = lines.iter().filter(|l| !l.0).map(|l| &l.1).collect();
    assert!(bad.is_empty(), "{bad:#?}");
    lines.len()
}
