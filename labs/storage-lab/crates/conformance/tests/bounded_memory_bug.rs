//! Bounded memory fails on a stub that holds the stream. The peak RSS is of
//! the whole process, so this file has no other test.

pub mod common;

use common::property;
use lab_conformance::Outcome;
use lab_facade::CrashModel;
use lab_stub::StubBug;

#[test]
fn bounded_memory_finds_a_whole_stream_in_ram() {
    let lab = common::lab(StubBug::HoldsWholeStream);
    let got = (property("bounded_memory").run)(&lab, CrashModel::AckDurable);
    let Outcome::Fail(why) = got else {
        panic!("the broken stub gave {got:?}");
    };
    println!("{why}");
    assert!(why.contains("the peak RSS rose by"), "{why}");
}
