//! Each property fails on a stub with one matching bug, for the right reason.

pub mod common;

use common::{lab, property};
use lab_conformance::{Outcome, all};
use lab_facade::CrashModel::{self, AckDurable, DirtyWindow};
use lab_facade::Op;
use lab_stub::StubBug::{self, *};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

const BOTH: &[CrashModel] = &[DirtyWindow, AckDurable];
const ACK: &[CrashModel] = &[AckDurable];

/// The results so far. More than one test looks at some of them.
type Results = HashMap<(String, String), Arc<OnceLock<Outcome>>>;

fn outcome(name: &str, bug: StubBug, model: CrashModel) -> Outcome {
    static RESULTS: Mutex<Option<Results>> = Mutex::new(Option::None);
    let key = (name.to_string(), format!("{bug:?} {model:?}"));
    let one = {
        let mut all = RESULTS.lock().unwrap();
        let all = all.get_or_insert_default();
        all.entry(key).or_default().clone()
    };
    one.get_or_init(|| (property(name).run)(&lab(bug), model))
        .clone()
}

/// Runs a property on the broken stub. The reason must have each text.
fn fails(name: &str, bug: StubBug, models: &[CrashModel], texts: &[&str]) {
    for model in models {
        let got = outcome(name, bug, *model);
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
    epoch_replay, ReplayIgnoresHead, BOTH, &["crash at", "covers is replayed"];
    gc_pin, GcIgnoresTouched, BOTH, &["put again after gc_begin: object 0 is missing"];
    removed_object_reads, ReaderGivesWrongBytes, BOTH, &["removed: reader 0 gave wrong bytes"];
    list_pages, ScanLosesLastOfPage, BOTH, &["pages of", "ids for"];
    batch_equivalence, BatchDropsLast, BOTH, &["batches of 2: get gave a wrong answer"];
    torn_writes, LogNotChecked, BOTH, &["Log append", "crash at step", "wrong record"];
    ambiguous_outcome, AmbiguousTriedAgain, BOTH, &["Ref cas", "CasConflict, but the head changed"];
    gc_parked_writer, PinEndsWithCall, BOTH, &["object of the parked writer", "missing"];
    fault_matrix, ReadNotChecked, BOTH, &["CorruptRead at Blob get_range", "wrong bytes"];
    sweep_tolerance, SweepTrustsList, BOTH, &["[list of a GC] [ListSkips]", "live: object", "missing"];
    abandoned_uploads, UploadsNotAborted, ACK, &["uploads are there after the open"];
    offload_equivalence, DeviceResultShifted, BOTH, &["verify: the device result is not"];
    offload_refusal, TrustsDevice(Op::Sweep), BOTH, &["Wrong for [Sweep]", "live after a GC", "missing"];
    fencing, EpochNotChecked, BOTH, &["first against second: put of an older epoch worked"];
    old_writer, OldGcGoesOn, BOTH, &["[GcFinish, one host, commit] stopped at call", "object of a newer writer"];
    two_openers, EpochTwice, BOTH, &["one host, 1 openers", "both have the epoch"];
    two_hosts, OneCover, ACK, &["log moves, 0 covered, 20 on host 1", "host 0 replays 0 records, but 4"];
    // Only a copy that is not synced shows this one.
    killed_process, CopyWins, &[DirtyWindow], &["[Gc, then Gc] killed at call", "after the crash: live", "missing"];
    failed_sync, TrustsLostBytes, &[DirtyWindow], &["new session, Blob sync failed, then PutAndCommit", "after the crash: lost"];
    calls_at_once, FsyncJoinsTooLate, BOTH, &["Fsync beside Fsync", "the record is lost after its fsync"];
    damaged_store, CutIsMissing, BOTH, &["[Half] Blob o/", "does not exist, with no error"];
    stale_reads, ReaderIsStale, BOTH, &["[newer head]", "of the newer head: live object 0 does not exist"];
    conditional_faults, ConflictIsLostRace, BOTH, &["Conflict409 at Ref cas", "gave CasConflict"];
}

/// More bugs, for a rule with more than one promise. One test per line.
macro_rules! more {
    ($($test:ident: $name:expr, $bug:expr, $models:expr, $texts:expr;)*) => {
        $(#[test]
        fn $test() {
            fails($name, $bug, $models, $texts);
        })*
    };
}

more! {
    old_writer_epoch_not_checked: "old_writer", EpochNotChecked, BOTH, &["then put of the old writer worked"];
    killed_process_head_before_objects: "killed_process", HeadBeforeObjects, &[DirtyWindow], &["[PutAndCommit, then Nothing]", "[Gc, then Both]", "after the crash"];
    killed_process_moves_with_no_sync: "killed_process", MovesWithNoSync, &[DirtyWindow], &["[Gc, then Nothing]", "after the crash: live"];
    failed_sync_fsync_does_nothing: "failed_sync", FsyncDoesNothing, BOTH, &["Blob sync failed, then Fsync", "records are replayed, fsync kept"];
    failed_sync_barrier_does_nothing: "failed_sync", BarrierDoesNothing, &[DirtyWindow], &["Log sync failed, then PutAndBarrier", "after the crash: lost"];
    failed_sync_head_before_objects: "failed_sync", HeadBeforeObjects, &[DirtyWindow], &["Log sync failed, then PutAndCommit", "after the crash: lost"];
    failed_sync_moves_with_no_sync: "failed_sync", MovesWithNoSync, &[DirtyWindow], &["Log sync failed, then Gc", "after the crash: lost"];
    failed_sync_joins_running_sync: "failed_sync", JoinsRunningSync, &[DirtyWindow], &["two threads, Barrier beside Commit"];
    calls_at_once_joins_running_sync: "calls_at_once", JoinsRunningSync, BOTH, &["[Fsync beside Fsync, writes late true]", "the record is lost after its fsync"];
    calls_at_once_commit_joins_running_sync: "calls_at_once", JoinsRunningSync, &[DirtyWindow], &["[Commit beside Barrier, writes late true]", "lost after its commit"];
    sweep_tolerance_unknown_is_dead: "sweep_tolerance", UnknownIsDead, BOTH, &["ListSkips at an open, then Gc", "committed"];
    old_writer_old_commit_wins: "old_writer", OldCommitWins, BOTH, &["[Commit, one host, commit]", "gave Ok, but its head was never published"];
    old_writer_lost_answer_is_conflict: "old_writer", LostAnswerIsConflict, BOTH, &["[CommitLost, one host", "gave CasConflict, but its head was published"];
    old_writer_late_record_counts: "old_writer", LateRecordCounts, BOTH, &["[Append, one host, commit]", "gave Ok, but the new writer does not replay"];
    old_writer_sync_only_when_changed: "old_writer", SyncOnlyWhenChanged, &[DirtyWindow], &["[Put, one host, commit, no GC]", "object that was staged"];
    old_writer_list_outlives_objects: "old_writer", ListOutlivesObjects, BOTH, &["[Barrier, one host, commit]", "put again and committed, after a crash"];
    stale_reads_old_writer_finds_nothing: "stale_reads", OldWriterFindsNothing, BOTH, &["[old writer] the old writer: live object 0 does not exist"];
    stale_reads_reader_is_stale: "stale_reads", ReaderIsStale, BOTH, &["[open] stopped", "[reads] stopped"];
    two_openers_slow_open_goes_on: "two_openers", SlowOpenGoesOn, BOTH, &["one host", "the fast writer is the newest: gc_finish"];
    two_hosts_append_looks_at_log_only: "two_hosts", AppendLooksAtLogOnly, ACK, &["log_append of the old writer on host 0 worked"];
    two_hosts_one_cover: "two_hosts", OneCover, ACK, &["log moves, 5 covered, 1 on host 1", "host 0 replays"];
    two_hosts_local_list_is_trusted: "two_hosts", LocalListIsTrusted, ACK, &["stale local space", "host 0: put again"];
    failed_sync_syncs_at_once: "failed_sync", SyncsAtOnce, &[DirtyWindow], &["two threads, Barrier beside Barrier", "lost after the barrier of a thread"];
    failed_sync_syncs_at_once_2: "failed_sync", SyncsAtOnce, BOTH, &["two threads, Fsync beside Fsync", "is lost after its fsync"];
    failed_sync_trusts_lost_bytes: "failed_sync", TrustsLostBytes, BOTH, &["new session, Log sync failed, then Fsync", "records are replayed, fsync kept"];
    killed_process_sync_only_when_changed: "killed_process", SyncOnlyWhenChanged, BOTH, &["[AppendAndFsync, then Nothing] killed at call", "records are replayed"];
    killed_process_sync_only_when_changed_2: "killed_process", SyncOnlyWhenChanged, &[DirtyWindow], &["[PutAndCommit, then PutAndCommit] killed at call", "after the crash: put again"];
    killed_process_open_drops_early: "killed_process", OpenDropsEarly, BOTH, &["[Open, then", "the replay of the next writer is wrong"];
    failed_sync_copy_wins: "failed_sync", CopyWins, &[DirtyWindow], &["new session, Blob sync failed, then Gc", "two threads, Commit beside Gc", "live, after a crash"];
    calls_at_once_sync_only_when_changed: "calls_at_once", SyncOnlyWhenChanged, &[DirtyWindow], &["Barrier beside Barrier", "lost after its barrier", "Barrier beside Commit"];
    damaged_store_read_not_checked: "damaged_store", ReadNotChecked, BOTH, &["[FlipLast] Blob o/", "has wrong bytes"];
    damaged_store_local_list_is_all: "damaged_store", LocalListIsAll, BOTH, &["[Half] Local list: Reader: committed object", "does not exist, with no error"];
    damaged_store_bad_head_is_no_head: "damaged_store", BadHeadIsNoHead, BOTH, &["[FlipMiddle] Ref head", "the head is gone with no error"];
    sweep_tolerance_open_trusts_list: "sweep_tolerance", OpenTrustsList, BOTH, &["ListSkips at an open, then Walk", "does not exist"];
    fault_matrix_gone_after_failed_sync: "fault_matrix", GoneAfterFailedSync, BOTH, &["SyncFails", "is gone or wrong in the session"];
    calls_at_once_dropped_gc_goes_on: "calls_at_once", DroppedGcGoesOn, BOTH, &["gc_begin during gc_finish", "kept by the first GC"];
    sweep_tolerance_open_trusts_list_2: "sweep_tolerance", OpenTrustsList, BOTH, &["ListSkips at an open, then BeginThenPut", "committed, after a crash"];
    fault_matrix_read_is_ambiguous: "fault_matrix", ReadIsAmbiguous, BOTH, &["CorruptRead at Blob get_range", "gave Ambiguous"];
    fault_matrix_bad_at_once: "fault_matrix", BadAtOnce, BOTH, &["CorruptRead at Blob get_range", "verify says [Bad] for a good object after one wrong read"];
    fault_matrix_fails_once_more: "fault_matrix", FailsOnceMore, BOTH, &["after the fault ended"];
    damaged_store_after_cut_is_missing: "damaged_store", CutIsMissing, BOTH, &["[after Ended]", "[after Crashed]", "[after InStream]", "[after AfterStreamError]", "[after AfterBarrier]", "does not exist, with no error"];
    damaged_store_gc_drops_damaged: "damaged_store", GcDropsDamaged, BOTH, &["[then a GC, same host]", "after its GCs: live object", "[heals]"];
    damaged_store_gc_drops_damaged_2: "damaged_store", GcDropsDamaged, ACK, &["[then a GC, new host]"];
    damaged_store_bad_record_ends_log: "damaged_store", BadRecordEndsLog, BOTH, &["[records] byte", "replay gave Ok with"];
    failed_sync_later_session: "failed_sync", TrustsLostBytes, &[DirtyWindow], &["[later session, ReadAndCommit]", "lost, read and then committed", "[later session, WrongReadThenPut]", "[later session, ErrorInGet]"];
    failed_sync_wrong_read_is_kept: "failed_sync", WrongReadIsKept, &[DirtyWindow], &["[later session, WrongReadThenGc]", "after the crash: lost, durable before: verify says Bad"];
    failed_sync_wrong_read: "failed_sync", WrongReadIsSkipped, &[DirtyWindow], &["[later session, WrongReadThenPut]", "lost, put again"];
    failed_sync_old_session: "failed_sync", ForgetsOtherSyncs, BOTH, &["[old session, its Fsync fails]", "lost after the fsync of the new writer"];
    failed_sync_old_session_2: "failed_sync", ForgetsOtherSyncs, &[DirtyWindow], &["[old session, its Barrier fails]", "[old session, its Commit fails]", "[old session, its Gc fails]", "[beside a sync, Barrier fails]", "[beside a sync, Commit fails]", "[beside a sync, Gc fails]"];
    failed_sync_beside_open: "failed_sync", ForgetsOtherSyncs, BOTH, &["[beside an open, Fsync fails]", "a record of the old session is lost", "[beside a sync, Fsync fails]"];
    failed_sync_beside_open_2: "failed_sync", ForgetsOtherSyncs, &[DirtyWindow], &["[beside an open, Commit fails]"];
    failed_sync_epoch_names_list: "failed_sync", EpochNamesList, &[DirtyWindow], &["[beside an open, Commit fails]", "committed by the last writer", "[beside an open, Gc fails]"];
    failed_sync_gc: "failed_sync", CopyWins, &[DirtyWindow], &["[a GC that is killed]", "[a GC, then a wrong read]", "live, after the crash"];
    stale_reads_replay: "stale_reads", ReplayKeepsCover, BOTH, &["[replay, commits false]", "[replay, commits true]", "replay gave Ok with"];
    stale_reads_reader_is_stale_2: "stale_reads", ReaderIsStale, BOTH, &["[in head]", "of the newer head: live object 0 does not exist"];
    stale_reads_reader_knows_places: "stale_reads", ReaderKnowsPlaces, BOTH, &["[open, reads first]", "the Reader: live object 0 does not exist", "[scan]"];
    stale_reads_stream_owns_objects: "stale_reads", StreamOwnsObjects, BOTH, &["[stream, ends late false]", "[stream, ends late true]", "after a GC: live object 0 does not exist"];
    calls_at_once_two_gcs: "calls_at_once", OldGcGoesOn, BOTH, &["[two GCs and a new writer]", "committed by the new writer"];
    ambiguous_outcome_gc_trusts_head: "ambiguous_outcome", GcTrustsHead, &[DirtyWindow], &["then 3 GCs", "the head 1 needs it"];
    conditional_faults_conflict_forever: "conditional_faults", ConflictForever, BOTH, &["Conflict409 at Ref cas", "with no end"];
}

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
fn a_late_pin_is_found_by_a_stop() {
    let texts = &["[BeginThenWrite Put] stopped at call", "missing"];
    fails("gc_parked_writer", PinComesLate, BOTH, texts);
}

#[test]
fn a_gc_that_starts_after_the_hit_is_found() {
    let texts = &["[HitThenGc Put", "object of the parked writer", "missing"];
    fails("gc_parked_writer", PinsStartAtBegin, BOTH, texts);
}

#[test]
fn a_put_that_runs_at_gc_begin_is_found() {
    let texts = &["[WriteThenGc Put] stopped at call", "missing"];
    fails("gc_parked_writer", RunningNotPinned, BOTH, texts);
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
