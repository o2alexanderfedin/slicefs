//! D-10 (#515, part 3): the collector reads the pack list of each live commit
//! page by page and keeps the packs that the lists name in sorted runs on
//! disk, not in a set in RAM. Pack-list objects follow the lifecycle of the
//! other objects of the snapshot space: named, in flight, condemned, doomed,
//! deleted.
//!
//! Each test runs on the memory backend, on a `ManualClock` or in the
//! simulator, and has a real-time watchdog.

use std::collections::BTreeSet;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::conformance::{TestRefs, collect_peak, node};
use storage_engine::pack_list::{PackListCfg, commit_objects, commit_pack_vec};
use storage_engine::{Clock, CollectOptions, Collected, ManualClock, ObjectId, Reader, Store, Writer};

const LIMIT: Duration = Duration::from_secs(300);
const STEP: Duration = Duration::from_secs(1);
/// The most virtual time of one collector round.
const ROUND: Duration = Duration::from_secs(3600);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

const SMALL: PackListCfg = PackListCfg { cut_one_in: 64, max_entries: 256 };

/// A memory store on a manual clock that the caller drives, with small list
/// pages. An object of 64 bytes or more has a pack of its own.
fn driven() -> (Store, Arc<MemShared>, Arc<ManualClock>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.t.pack_list = SMALL;
    s.t.small_object_max = 32;
    s.t.large_object_min = 64;
    (s, m, clock)
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// A node over `n` new objects of `w`, from `seed`. Each object has a pack
/// of its own.
fn tree(w: &Writer, seed: u64, n: u64) -> (ObjectId, Vec<ObjectId>) {
    let ids: Vec<ObjectId> = (0..n).map(|k| w.put(&noise(seed * 100_000 + k, 200)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|i| (*i, 0)).collect();
    (w.put_node(&node(&ids), &refs).unwrap(), ids)
}

/// All packs in the store.
fn stored(m: &MemShared) -> BTreeSet<PackName> {
    let mut out = BTreeSet::new();
    m.each(&mut |l| {
        out.insert(l.name);
        Ok(())
    })
    .unwrap();
    out
}

/// What one round over long lists did.
struct Scene {
    done: Collected,
    peak: usize,
    /// Packs that the lists of the live commits name.
    named: usize,
    /// Packs of the snapshot tag.
    tag_packs: usize,
    /// The list objects of the dead tag.
    dead_lists: u64,
}

/// Two branches and a snapshot tag whose lists name 20,000 real packs and
/// their nodes, and 501 dead packs (a deleted tag of 500 objects). One round
/// with this sort budget. It checks that no named pack is gone and that each
/// live object reads.
fn scene(sort_bytes: usize) -> Scene {
    let (s, m, clock) = driven();
    let mut live: Vec<(String, Vec<ObjectId>)> = Vec::new();
    for (k, branch) in ["b0", "b1"].iter().enumerate() {
        let w = Writer::open_branch(&s, branch, &mut |_, _| Ok(())).unwrap();
        let (root, ids) = tree(&w, k as u64 + 1, 8_000);
        w.commit(root, 1, b"").unwrap();
        w.close().unwrap();
        live.push((branch.to_string(), ids.into_iter().chain([root]).collect()));
    }
    let w = Writer::open(&s).unwrap();
    let (root, ids) = tree(&w, 3, 4_000);
    let tag = w.publish_with_snapshot("v1", root, 1, b"", &TestRefs).unwrap();
    live.push(("v1".to_string(), ids.into_iter().chain([root]).collect()));
    let (dead, _) = tree(&w, 4, 500);
    let gone = w.publish("dead", dead, 1, b"").unwrap();
    w.close().unwrap();
    let mut dead_lists = 0;
    commit_objects(&s, &gone, &mut |_| dead_lists += 1).unwrap();
    s.delete_tag("dead").unwrap();

    let tag_packs = commit_pack_vec(&s, &tag).unwrap().len();
    let mut named = BTreeSet::new();
    for b in ["b0", "b1"] {
        named.extend(commit_pack_vec(&s, &s.branch(b).unwrap()).unwrap());
    }
    named.extend(commit_pack_vec(&s, &tag).unwrap());
    assert!(named.len() >= 20_000, "{} named packs", named.len());

    let o = CollectOptions { grace: Duration::from_secs(30), sort_bytes, ..CollectOptions::default() };
    let (done, peak) = clock.drive(STEP, ROUND, || collect_peak(&s, &TestRefs, &o).unwrap());

    let after = stored(&m);
    let gone: Vec<&PackName> = named.iter().filter(|p| !after.contains(p)).collect();
    assert!(gone.is_empty(), "{} named packs are gone, first {:?}", gone.len(), gone.first());
    for (name, ids) in &live {
        let r = match name.starts_with('b') {
            true => Reader::open_branch(&s, name, false).unwrap(),
            false => Reader::open_tag(&s, name, false).unwrap(),
        };
        for id in ids {
            r.get(id).unwrap();
        }
    }
    Scene { done, peak, named: named.len(), tag_packs, dead_lists }
}

/// D-10 tracer: a round over lists that name 20,000 packs holds at most one
/// sort buffer of pack names in RAM, deletes no named pack and only the dead
/// ones, and counts the same as a round with the default budget.
#[test]
fn a_round_over_long_lists_keeps_its_named_set_on_disk() {
    let _dog = watchdog("a_round_over_long_lists_keeps_its_named_set_on_disk", LIMIT);
    // 100 records of a pack name and a flag (42 bytes) in a sort buffer.
    let budget = 100;
    let small = scene(budget * 42);
    assert!(small.peak > 0, "the round held no pack name");
    assert!(
        small.peak <= budget,
        "the round held {} pack names in RAM, the budget is {budget} ({} named)",
        small.peak,
        small.named
    );
    // The dead tag: 500 objects and their node, each in a pack of its own.
    assert_eq!(small.done.packs, 501, "{:?}", small.done);
    assert_eq!(small.done.frozen, small.tag_packs as u64, "the packs of the snapshot tag stay whole");
    assert_eq!(small.done.missing, 0);
    assert!(small.dead_lists > 1, "an index and its pages");
    assert_eq!(small.done.snaps, small.dead_lists, "the list objects of the dead tag go");
    let big = scene(CollectOptions::default().sort_bytes);
    assert_eq!(big.done.snaps, big.dead_lists);
    // The pack keys hold the writer, so the pages of the lists are not the
    // same in two stores: all other counts are.
    let other = |c: Collected| Collected { snaps: 0, snap_bytes: 0, ..c };
    assert_eq!(other(small.done), other(big.done), "the same round with the default budget");
    eprintln!(
        "tracer: {} named packs, peak {} names in RAM with a budget of {budget}, {} with the default; {:?}",
        small.named, small.peak, big.peak, small.done
    );
}
