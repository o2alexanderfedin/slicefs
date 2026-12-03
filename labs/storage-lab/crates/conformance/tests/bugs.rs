//! Each property fails on a stub with one matching bug, for the right reason.

mod common;

use common::{lab, property};
use lab_conformance::{Outcome, all};
use lab_facade::CrashModel::{self, AckDurable, DirtyWindow};
use lab_stub::StubBug;
use std::collections::BTreeSet;

const BOTH: &[CrashModel] = &[DirtyWindow, AckDurable];

/// Runs a property on the broken stub. The reason must have each text.
fn fails(name: &str, bug: StubBug, models: &[CrashModel], texts: &[&str]) {
    let lab = lab(bug);
    for model in models {
        let got = (property(name).run)(&lab, *model);
        let Outcome::Fail(why) = got else {
            panic!("{bug:?}, {model:?}: {name} gave {got:?}");
        };
        println!("{name} {bug:?} {model:?}: {why}");
        assert!(texts.iter().all(|t| why.contains(t)), "{model:?}: {why}");
    }
}

/// One test per line: property, bug, crash models, texts of the reason.
macro_rules! bugs {
    ($($name:ident, $bug:ident, $models:expr, $texts:expr;)*) => {
        $(#[test]
        fn $name() {
            fails(stringify!($name), StubBug::$bug, $models, $texts);
        })*
        const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

bugs! {
    round_trip_dedup, DoubleStore, BOTH, &["second put: ", "that are there wrote"];
    // Under AckDurable the objects need no sync, so this bug does no harm.
    root_after_objects, HeadBeforeObjects, &[DirtyWindow], &["crash at", "is missing"];
    // The log is DirtyWindow in both models.
    fsync_promise, FsyncDoesNothing, BOTH, &["0 records are there, but fsync kept 4"];
    head_cas_race, CasIgnoresVersion, BOTH, &["8 of 8 threads won"];
    epoch_replay, ReplayIgnoresHead, BOTH, &["crash at step", "covers is replayed"];
    gc_pin, GcIgnoresTouched, BOTH, &["put again after gc_begin: object 0 is missing"];
    removed_object_reads, ReaderGivesWrongBytes, BOTH, &["removed: reader 0 gave wrong bytes"];
    list_pages, ScanLosesLastOfPage, BOTH, &["pages of", "ids for"];
    batch_equivalence, BatchDropsLast, BOTH, &["batches of 2: get gave a wrong answer"];
    fencing, EpochNotChecked, BOTH, &["first against second: put of an older epoch worked"];
}

#[test]
fn each_property_has_a_bug_test() {
    let names: BTreeSet<&str> = all().iter().map(|p| p.name).collect();
    assert_eq!(names, NAMES.iter().copied().collect());
}
