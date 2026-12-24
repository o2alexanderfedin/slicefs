//! Bounded memory on real files. The peak RSS is of the whole process, so this
//! file has only this test.

pub mod common;

use common::{TempWorld, lab, property};
use lab_conformance::Outcome;
use lab_facade::CrashModel;
use lab_stub::StubBug;

#[test]
fn bounded_memory_64mib() {
    let lab = lab(StubBug::None, TempWorld::unsynced);
    let got = (property("bounded_memory").run)(&lab, CrashModel::DirtyWindow);
    assert_eq!(got, Outcome::Pass);
}
