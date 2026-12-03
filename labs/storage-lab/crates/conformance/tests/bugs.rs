//! Each property fails on a stub with one matching bug, for the right reason.

mod common;

use common::{lab, property};
use lab_conformance::{Outcome, all};
use lab_facade::CrashModel::{self, AckDurable, DirtyWindow};
use lab_facade::Op;
use lab_stub::StubBug::{self, *};
use std::collections::BTreeSet;

const BOTH: &[CrashModel] = &[DirtyWindow, AckDurable];
const ACK: &[CrashModel] = &[AckDurable];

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
    ($($name:ident, $bug:expr, $models:expr, $texts:expr;)*) => {
        $(#[test]
        fn $name() {
            fails(stringify!($name), $bug, $models, $texts);
        })*
        const NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

bugs! {
    round_trip_dedup, DoubleStore, BOTH, &["second put: ", "that are there wrote"];
    // Under AckDurable the objects need no sync, so this bug does no harm.
    root_after_objects, HeadBeforeObjects, &[DirtyWindow], &["crash at", "is missing"];
    // The log is DirtyWindow in both models.
    fsync_promise, FsyncDoesNothing, BOTH, &["records are there, but fsync kept"];
    head_cas_race, CasIgnoresVersion, BOTH, &["8 of 8 threads won"];
    epoch_replay, ReplayIgnoresHead, BOTH, &["crash at step", "covers is replayed"];
    gc_pin, GcIgnoresTouched, BOTH, &["put again after gc_begin: object 0 is missing"];
    removed_object_reads, ReaderGivesWrongBytes, BOTH, &["removed: reader 0 gave wrong bytes"];
    list_pages, ScanLosesLastOfPage, BOTH, &["pages of", "ids for"];
    batch_equivalence, BatchDropsLast, BOTH, &["batches of 2: get gave a wrong answer"];
    torn_writes, LogNotChecked, BOTH, &["Log append", "crash at step", "wrong record"];
    ambiguous_outcome, AmbiguousTriedAgain, BOTH, &["Ref cas", "CasConflict, but the head changed"];
    gc_parked_writer, PinEndsWithCall, BOTH, &["object of the parked writer", "missing"];
    fault_matrix, ReadNotChecked, BOTH, &["CorruptRead at Blob get_range", "wrong bytes"];
    sweep_tolerance, SweepTrustsList, BOTH, &["[ListSkips]", "live: object", "missing"];
    abandoned_uploads, UploadsNotAborted, ACK, &["uploads are there after the open"];
    offload_equivalence, DeviceResultShifted, BOTH, &["verify: the device result is not"];
    offload_refusal, TrustsDevice(Op::Sweep), BOTH, &["Wrong for [Sweep]", "live after a GC", "missing"];
    fencing, EpochNotChecked, BOTH, &["first against second: put of an older epoch worked"];
}

/// A second bug for a rule with more than one promise.
#[test]
fn a_dedup_hit_on_a_cut_blob_is_found() {
    let texts = &["Blob put", "put again after the crash", "missing"];
    fails(
        "torn_writes",
        StubBug::DedupTrustsBlob,
        &[DirtyWindow],
        texts,
    );
}

/// The sweep is in the table above. The other operations are here.
#[test]
fn a_host_that_trusts_the_device_is_found_for_each_operation() {
    for (op, texts) in [
        (
            Op::Verify,
            ["Wrong for [Verify]", "verify of one gave a wrong"],
        ),
        (
            Op::Exists,
            ["Wrong for [Exists]", "exists of one gave a wrong"],
        ),
        (
            Op::Decompress,
            ["Wrong for [Decompress]", "get gave a wrong"],
        ),
        (
            Op::Chunk,
            ["Wrong for [Chunk]", "chunk of one gave a wrong"],
        ),
    ] {
        fails("offload_refusal", TrustsDevice(op), BOTH, &texts);
    }
}

/// Only a writer that is parked inside its put shows this one.
#[test]
fn a_late_pin_is_found_by_a_hold() {
    let texts = &["BeginThenPut, parked at Blob get_range", "missing"];
    fails("gc_parked_writer", PinComesLate, BOTH, texts);
}

#[test]
fn a_second_sync_after_a_failed_one_is_found() {
    let texts = &["SyncFails", "lost"];
    fails(
        "fault_matrix",
        StubBug::SyncTriedAgain,
        &[DirtyWindow],
        texts,
    );
}

#[test]
fn each_property_has_a_bug_test() {
    let mut names: BTreeSet<&str> = all().iter().map(|p| p.name).collect();
    // It has a test file of its own.
    assert!(names.remove("bounded_memory"));
    assert_eq!(names, NAMES.iter().copied().collect());
}
