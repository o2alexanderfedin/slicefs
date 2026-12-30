//! The public shape of `Store` (plan 71-18). A program that embeds SliceFS
//! can build a `Store` with a struct expression that names each field. This
//! test is such a program (an integration test is a crate of its own): it
//! stops to build when `Store` gets a new field, public or private. The
//! give-up mark of plan 71-18 lives in the own part of `Store::stop`, so
//! `Store` keeps its fields.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use storage::mem_shared::MemShared;
use storage_engine::Store;

/// Each field of `Store` by name, as a program that embeds SliceFS writes
/// it. Do not change this to `..base`: the point is the full list.
fn rebuilt(base: Store) -> Store {
    Store {
        packs: base.packs,
        values: base.values,
        scratch: base.scratch,
        clock: base.clock,
        ids: base.ids,
        t: base.t,
        hasher: base.hasher,
        lease_home: base.lease_home,
        holds: base.holds,
        bad: base.bad,
        codecs: base.codecs,
        buffers: base.buffers,
        busy: base.busy,
        progress: base.progress,
        stop: base.stop,
        siblings: base.siblings,
    }
}

#[test]
fn a_store_builds_with_a_struct_expression_of_all_its_fields() {
    let m = Arc::new(MemShared::new());
    let s = rebuilt(Store::new(m.clone(), m, std::env::temp_dir()));
    // The give-up rule works on such a store.
    assert!(!s.in_give_up_at(0), "a new store is not in the state of a give-up");
    s.note_give_up(0);
    assert!(s.in_give_up_at(0), "a give-up at the count 0, and the count is still 0");
    assert!(s.clone().in_give_up_at(0), "the clones of a store share the mark");
    s.progress.fetch_add(1, Ordering::Release);
    assert!(!s.in_give_up_at(1), "an upload end ends the state");
}

/// The mark never matches the count of another progress counter: two
/// stores that share the stop flag (so the mark) but not the counter.
#[test]
fn the_give_up_mark_of_one_counter_does_not_match_another_counter() {
    let m = Arc::new(MemShared::new());
    let a = Store::new(m.clone(), m, std::env::temp_dir());
    let b = Store { progress: Arc::new(AtomicU64::new(0)), ..a.clone() };
    a.note_give_up(0);
    assert!(a.in_give_up_at(0));
    assert!(!b.in_give_up_at(0), "the give-up of store a matched the count of store b");
}

/// The read order of the mark (count, mark, count again): a wait that read
/// the count 5 before an upload end (the count is 6 now) is not in the
/// state of a give-up at 5, also when that give-up is noted after its read
/// of the count. Without the second read of the count it would end busy at
/// once although the store made progress.
#[test]
fn a_give_up_does_not_pair_with_a_count_that_changed_since_its_read() {
    let m = Arc::new(MemShared::new());
    let s = Store::new(m.clone(), m, std::env::temp_dir());
    s.progress.store(5, Ordering::Release);
    let seen = s.progress.load(Ordering::Acquire);
    s.progress.fetch_add(1, Ordering::Release);
    s.note_give_up(5);
    assert!(!s.in_give_up_at(seen), "a stale count paired with the give-up mark");
    assert!(!s.in_give_up_at(6), "a give-up at 5 matched the count 6");
}

/// Two give-ups keep the higher count: a give-up noted late with an older
/// count does not end the state of a later give-up.
#[test]
fn a_late_give_up_with_an_older_count_keeps_the_newer_one() {
    let m = Arc::new(MemShared::new());
    let s = Store::new(m.clone(), m, std::env::temp_dir());
    s.progress.store(6, Ordering::Release);
    s.note_give_up(6);
    s.note_give_up(5);
    assert!(s.in_give_up_at(6), "the late give-up at 5 ended the state of the give-up at 6");
}
