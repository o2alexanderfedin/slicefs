//! The conformance suite with very small sizes, so that each put fills packs,
//! the index is in scratch files, and a GC writes many packs. bounded_memory
//! is not here: it has its meaning with the normal sizes only.

mod common;

use common::{lab, small};
use lab_conformance::{Outcome, all};

#[test]
fn suite_with_small_sizes() {
    let lab = lab(small());
    let mut bad = Vec::new();
    let mut lines = 0;
    for p in all() {
        if p.name == "bounded_memory" {
            continue;
        }
        for model in lab.models(&p) {
            let start = std::time::Instant::now();
            let got = (p.run)(&lab, model);
            let took = start.elapsed().as_secs_f32();
            let line = format!("{} FaultWorld {model:?} {got:?}", p.name);
            println!("{line} ({took:.1} s)");
            lines += 1;
            if got != Outcome::Pass {
                bad.push(line);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    assert_eq!(lines, 35);
}
