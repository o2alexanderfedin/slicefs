//! Size classes (#281, format 11, three classes): a writer sends a small object
//! to a small pack, a large object to a pack of its own with one entry, and a
//! tree node or an object of the middle size to an ordinary pack.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::{PackName, SharedPacks};
use storage::mem_shared::MemShared;
use storage_engine::conformance::{TestRefs, node};
use storage_engine::{
    Clock, CollectOptions, Error, Loc, ManualClock, ObjectId, Reader, Store, Table, Tuning, Writer,
    collect, read_table,
};

const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;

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

/// A store on `m`, on the clock `clock`, with the tuning `t`.
fn store(m: &Arc<MemShared>, clock: &Arc<ManualClock>, t: Tuning) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.t = t;
    s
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

/// The name and the table of each pack of the store.
fn tables(m: &MemShared) -> Vec<(PackName, Table)> {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names.into_iter().map(|n| (n, read_table(m, n).unwrap())).collect()
}

/// For each object: the entries of the pack that has it.
fn pack_of(tables: &[(PackName, Table)]) -> HashMap<ObjectId, &[(ObjectId, Loc)]> {
    let mut out = HashMap::new();
    for (_, t) in tables {
        for (id, _) in &t.entries {
            out.insert(*id, t.entries.as_slice());
        }
    }
    out
}

fn tiers() -> Tuning {
    Tuning {
        small_object_max: 4 * KIB,
        large_object_min: MIB,
        small_pack_bytes: 8 * MIB,
        max_object: 2 * MIB,
        pack_bytes: 32 * MIB,
        ..Tuning::default()
    }
}

#[test]
fn each_object_goes_to_its_tier() {
    let _dog = watchdog("each_object_goes_to_its_tier", Duration::from_secs(120));
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, tiers());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();

    let mut objects: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    let mut put = |seed: u64, len: usize| {
        let data = noise(seed, len);
        let id = w.put(&data).unwrap();
        objects.push((id, data));
        id
    };
    let small: Vec<ObjectId> = (0..200).map(|n| put(n, KIB)).collect();
    let middle: Vec<ObjectId> = (0..20).map(|n| put(1000 + n, 64 * KIB)).collect();
    let large: Vec<ObjectId> = (0..3).map(|n| put(2000 + n, MIB + MIB / 2)).collect();
    let mut nodes = Vec::new();
    for n in 0..5 {
        let data = noise(3000 + n, 200);
        let id = w.put_node(&data, &[]).unwrap();
        objects.push((id, data));
        nodes.push(id);
    }
    w.flush().unwrap();
    w.commit(nodes[0], 0, b"").unwrap();
    w.close().unwrap();

    let all = tables(&m);
    let of = pack_of(&all);
    let small_set: BTreeSet<ObjectId> = small.iter().copied().collect();
    for id in &small {
        let entries = of[id];
        assert!(entries.iter().all(|(_, l)| (l.raw as usize) < 4 * KIB), "a small object is in a pack with a bigger one");
    }
    for id in middle.iter().chain(&nodes) {
        let entries = of[id];
        assert!(entries.iter().all(|(o, _)| !small_set.contains(o)), "a middle object or a node is in a small pack");
    }
    for id in &large {
        let entries = of[id];
        assert_eq!(entries.len(), 1, "a large object is the one entry of its pack");
    }
    // The nodes are in a pack with the middle objects, not in one of their own.
    assert!(of[&nodes[0]].iter().any(|(o, _)| middle.contains(o)), "the nodes go to the ordinary pack");

    // A new reader on the branch reads all objects back.
    let again = store(&m, &clock, tiers());
    let r = Reader::open_branch(&again, "b", false).unwrap();
    assert_eq!(objects.len(), 228);
    for (id, data) in &objects {
        assert_eq!(r.get(id).unwrap(), *data);
    }
    r.close().unwrap();
}

/// The first put of a writer refuses a tuning of the classes that breaks a
/// rule.
#[test]
fn a_bad_tier_tuning_is_refused() {
    let _dog = watchdog("a_bad_tier_tuning_is_refused", Duration::from_secs(120));
    let try_put = |t: Tuning| -> storage_engine::Result<ObjectId> {
        let m = Arc::new(MemShared::new());
        let clock = ManualClock::new();
        let s = store(&m, &clock, t);
        let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
        let got = w.put(&noise(1, 100));
        w.close().unwrap();
        got
    };
    let bad = |what: &str, t: Tuning| {
        assert!(matches!(try_put(t), Err(Error::BadInput(_))), "{what} is refused");
    };
    bad("small_object_max above large_object_min", Tuning { small_object_max: 2 * MIB, ..tiers() });
    bad("small_pack_bytes that cannot hold a small object", Tuning { small_pack_bytes: 4 * KIB, ..tiers() });
    // Equal limits: the middle class is empty.
    try_put(Tuning { small_object_max: MIB, ..tiers() }).unwrap();
    try_put(Tuning { small_pack_bytes: 8 * KIB, ..tiers() }).unwrap();
}

/// With the default tuning, 64 MiB of 2 KiB objects fill small packs of about
/// 8 MiB, and each object of 1 MiB is a pack of its own.
#[test]
fn pack_counts_per_class() {
    let _dog = watchdog("pack_counts_per_class", Duration::from_secs(300));
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, Tuning::default());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    for n in 0..(64 * MIB / (2 * KIB)) as u64 {
        w.put(&noise(n, 2 * KIB)).unwrap();
    }
    for n in 0..8 {
        w.put(&noise(1 << 40 | n, MIB)).unwrap();
    }
    w.flush().unwrap();
    w.close().unwrap();

    let all = tables(&m);
    let small = all.iter().filter(|(_, t)| t.entries.iter().all(|(_, l)| (l.raw as usize) < 4 * KIB)).count();
    let one = all.iter().filter(|(_, t)| t.entries.len() == 1 && t.entries[0].1.raw as usize == MIB).count();
    eprintln!("packs: {} small, {} with one entry, {} in all", small, one, all.len());
    assert!(small <= 9, "{small} small packs for 64 MiB");
    assert_eq!(one, 8, "each 1 MiB object has a pack of its own");
    assert_eq!(all.len(), small + one, "no other pack");
}

/// #521: a round of the collector does not merge one-entry packs of large
/// objects because of their size (each is below `pack_bytes / 8`). Both
/// rounds copy nothing and leave the packs, and all objects read back.
#[test]
fn a_second_round_copies_no_large_object() {
    let _dog = watchdog("a_second_round_copies_no_large_object", Duration::from_secs(120));
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, tiers());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let objects: Vec<Vec<u8>> = (0..9).map(|n| noise(4000 + n, MIB + MIB / 2)).collect();
    let ids: Vec<ObjectId> = objects.iter().map(|o| w.put(o).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.flush().unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    let one = tables(&m).iter().filter(|(_, t)| t.entries.len() == 1).count();
    assert!(one >= 9, "{one} one-entry packs");

    let before: BTreeSet<PackName> = tables(&m).into_iter().map(|(n, _)| n).collect();
    let one = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let after_one: BTreeSet<PackName> = tables(&m).into_iter().map(|(n, _)| n).collect();
    assert_eq!(one.copied, 0, "round 1 does not merge the one-entry packs: {one:?}");
    assert_eq!(before, after_one, "round 1 leaves the packs");
    let two = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let after_two: BTreeSet<PackName> = tables(&m).into_iter().map(|(n, _)| n).collect();
    assert_eq!(two.copied, 0, "the second round copies nothing");
    assert_eq!(after_one, after_two, "the second round leaves the packs");

    let r = Reader::open_branch(&s, "b", false).unwrap();
    for (o, id) in objects.iter().zip(&ids) {
        assert_eq!(r.get(id).unwrap(), *o);
    }
    r.close().unwrap();
}

/// #521: when the small class fills packs near `pack_bytes / 8` (as with
/// 64 MiB packs and 8 MiB small packs), a full small pack is not merged
/// because of its size. Small packs that a flush sealed early are still
/// merged, and a second round copies nothing. The sizes are scaled down:
/// 512 KiB packs, 64 KiB small packs.
#[test]
fn full_small_packs_stay_and_early_ones_merge() {
    let _dog = watchdog("full_small_packs_stay_and_early_ones_merge", Duration::from_secs(120));
    let t = Tuning {
        small_object_max: 4 * KIB,
        large_object_min: 128 * KIB,
        small_pack_bytes: 64 * KIB,
        pack_bytes: 512 * KIB,
        max_object: 256 * KIB,
        ..Tuning::default()
    };
    let m = Arc::new(MemShared::new());
    let clock = ManualClock::new();
    let s = store(&m, &clock, t.clone());
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut objects: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    // About ten full small packs of 3 KiB objects.
    for n in 0..200 {
        let data = noise(5000 + n, 3 * KIB);
        objects.push((w.put(&data).unwrap(), data));
    }
    w.flush().unwrap();
    let full: BTreeSet<PackName> = tables(&m)
        .into_iter()
        .filter(|(n, _)| n.len as usize > 32 * KIB)
        .map(|(n, _)| n)
        .collect();
    assert!(full.len() >= 8, "{} full small packs", full.len());
    // Eight small packs that a flush sealed early.
    for n in 0..16 {
        let data = noise(6000 + n, 3 * KIB);
        objects.push((w.put(&data).unwrap(), data));
        if n % 2 == 1 {
            w.flush().unwrap();
        }
    }
    let ids: Vec<ObjectId> = objects.iter().map(|(id, _)| *id).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.flush().unwrap();
    w.commit(root, 1, b"").unwrap();
    w.close().unwrap();
    let early = tables(&m).into_iter().filter(|(n, _)| n.len as usize <= 8 * KIB).count();
    assert!(early >= 8, "{early} early small packs");

    let one = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let after_one: BTreeSet<PackName> = tables(&m).into_iter().map(|(n, _)| n).collect();
    assert!(one.copied > 0, "round 1 merges the early small packs: {one:?}");
    assert!(full.is_subset(&after_one), "round 1 leaves the full small packs");
    let early = tables(&m).into_iter().filter(|(n, _)| n.len as usize <= 8 * KIB).count();
    assert!(early < 8, "{early} early small packs are left");
    let two = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let after_two: BTreeSet<PackName> = tables(&m).into_iter().map(|(n, _)| n).collect();
    assert_eq!(two.copied, 0, "the second round copies nothing");
    assert_eq!(after_one, after_two, "the second round leaves the packs");

    let again = store(&m, &clock, t);
    let r = Reader::open_branch(&again, "b", false).unwrap();
    for (id, data) in &objects {
        assert_eq!(r.get(id).unwrap(), *data);
    }
    r.close().unwrap();
}
