//! #719: a copy of an object that fails its check gives no dedup hit, and a
//! read then tries another copy. A copy is one object in one pack; each new
//! `Store` value here is a new process, with no known bad copy.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks, SnapName};
use storage_engine::conformance::{TestRefs, node};
use storage_engine::{CollectOptions, Error, ObjectId, Reader, Store, Writer, collect, object_id};

/// The memory backend, with a count of the pack reads.
struct Counting {
    m: Arc<MemShared>,
    reads: AtomicU64,
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.m.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

fn counting() -> Arc<Counting> {
    Arc::new(Counting { m: Arc::new(MemShared::new()), reads: AtomicU64::new(0) })
}

/// A new process on the backend: a new `Store` value. `parallel` 1: the
/// tables come in the order of the list (the order of the pack keys), and
/// the place added last wins.
fn process(c: &Arc<Counting>) -> Store {
    let mut s = Store::new(c.clone(), c.m.clone(), std::env::temp_dir());
    s.t.parallel = 1;
    s
}

/// Bytes that do not compress: stored as they are (kind 0), so offset 0 of
/// a pack of one object is a byte of that object.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn packs(c: &Counting) -> Vec<PackName> {
    let mut names = Vec::new();
    c.m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names
}

fn branch(s: &Store) -> Writer {
    Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap()
}

fn is_corrupt(e: &Error) -> bool {
    match e {
        Error::Corrupt(_) => true,
        Error::Store(s) => s.kind == storage::ErrorKind::Corrupt,
        _ => false,
    }
}

/// Stores `x` alone in a pack P on branch "b" with tags "t" (plain) and
/// "ts" (with a snapshot object), and damages its first byte. Gives P.
fn damaged_x(c: &Arc<Counting>, x: &[u8]) -> PackName {
    let s = process(c);
    let w = branch(&s);
    let id = w.put(x).unwrap();
    w.commit(id, 0, b"").unwrap();
    w.publish("t", id, 0, b"").unwrap();
    w.publish_with_snapshot("ts", id, 0, b"", &TestRefs).unwrap();
    w.close().unwrap();
    let p = packs(c).into_iter().find(|p| p.len < 4096 && p.len as usize > x.len()).unwrap();
    c.m.damage(p, 0);
    p
}

/// Test 1: a read gives Corrupt; a put then stores a new copy, a read gives
/// the bytes, and a second put stores nothing.
#[test]
fn a_put_after_a_failed_read_stores_a_new_copy() {
    let c = counting();
    let x = noise(600, 1);
    let id = object_id(&x);
    let p = damaged_x(&c, &x);
    let s = process(&c);
    let w = branch(&s);
    let e = w.get(&id).unwrap_err();
    assert!(is_corrupt(&e), "{e}");
    assert!(s.bad.has(&id, &p.key), "the read noted the bad copy");
    let before = packs(&c).len();
    assert_eq!(w.put(&x).unwrap(), id);
    w.flush().unwrap();
    assert_eq!(packs(&c).len(), before + 1, "a new copy");
    assert_eq!(w.get(&id).unwrap(), x);
    w.put(&x).unwrap();
    w.flush().unwrap();
    assert_eq!(packs(&c).len(), before + 1, "no third copy");
    w.commit(id, 0, b"").unwrap();
    w.close().unwrap();
}

/// Test 2 and 3: after the new copy, a new process reads X in each order of
/// the two packs: when the bad copy is the place in its index, the read
/// tries the good copy. Tag readers of a plain commit and of a snapshot
/// commit name only P, and also read X.
#[test]
fn a_new_process_reads_the_good_copy_in_each_order() {
    let mut orders = std::collections::BTreeSet::new();
    for seed in 1..40 {
        let c = counting();
        let x = noise(600, seed);
        let id = object_id(&x);
        let p = damaged_x(&c, &x);
        let s = process(&c);
        let w = branch(&s);
        assert!(w.get(&id).is_err());
        w.put(&x).unwrap();
        w.commit(id, 0, b"").unwrap();
        w.close().unwrap();
        let q = packs(&c).into_iter().find(|n| *n != p && n.len < 4096 && n.len as usize > x.len()).unwrap();
        // The place added last wins: with P after Q, P is the place.
        orders.insert(p.key > q.key);
        // A writer, remount one and two.
        for _ in 0..2 {
            let s = process(&c);
            let w = branch(&s);
            assert_eq!(w.get(&id).unwrap(), x, "seed {seed}: writer");
            assert_eq!(s.bad.has(&id, &p.key), p.key > q.key, "seed {seed}: read P only when it is the place");
            w.close().unwrap();
        }
        for tag in ["t", "ts"] {
            let s = process(&c);
            let r = Reader::open_tag(&s, tag, false).unwrap();
            assert_eq!(r.get(&id).unwrap(), x, "seed {seed}: tag {tag}");
            // The second read goes to the place found.
            assert_eq!(r.get(&id).unwrap(), x, "seed {seed}: tag {tag}, again");
            r.close().unwrap();
        }
        if orders.len() == 2 {
            return;
        }
    }
    panic!("both orders of P and Q: {orders:?}");
}

/// Test 4: a pin takes a bad copy, so `put_node` with a reference to an
/// object that has only a bad copy works.
#[test]
fn put_node_takes_a_reference_to_a_bad_copy() {
    let c = counting();
    let x = noise(600, 7);
    let id = object_id(&x);
    damaged_x(&c, &x);
    let s = process(&c);
    let w = branch(&s);
    assert!(w.get(&id).is_err());
    assert!(!s.bad.is_empty());
    let n = w.put_node(&node(&[id]), &[(id, 0)]).unwrap();
    w.commit(n, 1, b"").unwrap();
    w.close().unwrap();
}

/// Test 5: a metadata node. Its copy is damaged; `put_node` with the same
/// bytes stores a new copy, and the mark of a collector completes.
#[test]
fn a_damaged_node_is_stored_again_and_the_collector_ends() {
    let c = counting();
    let child = noise(300, 9);
    let s = process(&c);
    let w = branch(&s);
    let cid = w.put(&child).unwrap();
    w.flush().unwrap();
    let before: Vec<PackName> = packs(&c);
    let bytes = node(&[cid]);
    let n = w.put_node(&bytes, &[(cid, 0)]).unwrap();
    w.commit(n, 1, b"").unwrap();
    w.close().unwrap();
    // The pack of the node: the new pack that has its bytes first.
    let p = packs(&c).into_iter().find(|p| !before.contains(p) && {
        let mut b = vec![0; bytes.len()];
        c.m.read(*p, 0, &mut b).is_ok() && b == bytes
    });
    let p = p.expect("the pack of the node");
    c.m.damage(p, 0);
    let s = process(&c);
    let o = CollectOptions::default();
    assert!(collect(&s, &TestRefs, &o).is_err(), "no good copy: the mark stops");
    let w = branch(&s);
    assert!(w.get(&n).is_err());
    let count = packs(&c).len();
    assert_eq!(w.put_node(&bytes, &[(cid, 0)]).unwrap(), n);
    w.flush().unwrap();
    assert_eq!(packs(&c).len(), count + 1, "a new copy of the node");
    w.commit(n, 1, b"").unwrap();
    w.close().unwrap();
    // The same process and a new one: the mark completes.
    collect(&s, &TestRefs, &o).unwrap();
    collect(&process(&c), &TestRefs, &o).unwrap();
    let r = Reader::open_branch(&process(&c), "b", false).unwrap();
    assert_eq!(r.get(&n).unwrap(), bytes);
    assert_eq!(r.get(&cid).unwrap(), child);
}

/// Test 6, cost: duplicate puts read nothing of the backend, with no known
/// bad copy and with one (of another object).
#[test]
fn a_duplicate_put_reads_nothing() {
    let c = counting();
    let x = noise(600, 11);
    damaged_x(&c, &x);
    let s = process(&c);
    let w = branch(&s);
    let objs: Vec<Vec<u8>> = (0..10).map(|n| noise(200 + n, 100 + n as u64)).collect();
    for o in &objs {
        w.put(o).unwrap();
    }
    w.flush().unwrap();
    for known_bad in [false, true] {
        if known_bad {
            assert!(w.get(&object_id(&x)).is_err());
            assert_eq!(s.bad.len(), 1);
        }
        let before = c.reads.load(Ordering::SeqCst);
        for n in 0..10_000 {
            w.put(&objs[n % objs.len()]).unwrap();
        }
        assert_eq!(c.reads.load(Ordering::SeqCst), before, "known_bad {known_bad}");
    }
    w.close().unwrap();
}

/// A read of a damaged object with no other copy is Corrupt, as before, in
/// a writer and in readers of a plain and of a snapshot commit.
#[test]
fn with_no_good_copy_a_read_is_corrupt() {
    let c = counting();
    let x = noise(600, 13);
    let id = object_id(&x);
    damaged_x(&c, &x);
    let s = process(&c);
    for tag in ["t", "ts"] {
        let r = Reader::open_tag(&s, tag, false).unwrap();
        let e = r.get(&id).unwrap_err();
        assert!(is_corrupt(&e), "{tag}: {e}");
        let e = r.get(&id).unwrap_err();
        assert!(is_corrupt(&e), "{tag} again: {e}");
    }
    let w = branch(&s);
    let e = w.get(&id).unwrap_err();
    assert!(is_corrupt(&e), "{e}");
    w.close().unwrap();
    let other = ObjectId([1; object_core::ID_LEN]);
    assert!(!s.bad.has(&other, &packs(&c)[0].key));
}

/// A snapshot build of a process that knows the bad copy names the good one:
/// a reader of the new tag in a new process reads X with no failed read.
#[test]
fn a_snapshot_build_names_the_good_copy() {
    let c = counting();
    let x = noise(600, 17);
    let id = object_id(&x);
    let p = damaged_x(&c, &x);
    let s = process(&c);
    let w = branch(&s);
    assert!(w.get(&id).is_err());
    w.put(&x).unwrap();
    w.flush().unwrap();
    w.publish_with_snapshot("ts2", id, 0, b"", &TestRefs).unwrap();
    w.close().unwrap();
    let s = process(&c);
    let r = Reader::open_tag(&s, "ts2", false).unwrap();
    assert_eq!(r.get(&id).unwrap(), x);
    assert!(!s.bad.has(&id, &p.key), "no read of the bad copy");
    r.close().unwrap();
}

/// #719, option B: scrub writes a record of each bad copy that its process
/// found; a writer of another process reads the records at its open, so its
/// put of X stores a new copy with no read before it.
#[test]
fn a_record_reaches_a_put_of_another_process() {
    let c = counting();
    let x = noise(600, 19);
    let id = object_id(&x);
    let p = damaged_x(&c, &x);
    let scrub = process(&c);
    assert_eq!(scrub.record_bad_copies().unwrap(), 0, "no bad copy known yet");
    let r = Reader::open_tag(&scrub, "t", false).unwrap();
    assert!(r.get(&id).is_err());
    assert_eq!(scrub.record_bad_copies().unwrap(), 1);
    assert_eq!(scrub.record_bad_copies().unwrap(), 0, "the record is there already");
    let s = process(&c);
    let w = branch(&s);
    assert!(s.bad.has(&id, &p.key), "the open read the record");
    let before = packs(&c).len();
    w.put(&x).unwrap();
    w.flush().unwrap();
    assert_eq!(packs(&c).len(), before + 1, "a new copy, with no read before");
    assert_eq!(w.get(&id).unwrap(), x);
    w.commit(id, 0, b"").unwrap();
    w.close().unwrap();
    // A refresh reads the records that came after the open.
    let s = process(&c);
    let w = Writer::open(&s).unwrap();
    let late = storage::PackKey([9; storage::PACK_KEY]);
    let late_key = storage_engine::bad_copies::record_key(&id, &late);
    storage::Values::swap(&*c.m, storage::Space::BadCopy, &late_key, None, b"").unwrap();
    assert!(!s.bad.has(&id, &late));
    w.refresh().unwrap();
    assert!(s.bad.has(&id, &late));
    w.close().unwrap();
}

/// #719, option B: the collector removes the record of a pack that is gone,
/// keeps the record of a pack that is there (and knows that copy as bad), and
/// leaves a key of another form alone.
#[test]
fn the_collector_removes_the_record_of_a_pack_that_is_gone() {
    use storage::{PackKey, Space, Values};
    let c = counting();
    let x = noise(600, 23);
    let id = object_id(&x);
    let p = damaged_x(&c, &x);
    let gone = PackKey([7; storage::PACK_KEY]);
    let key = |pack: &PackKey| storage_engine::bad_copies::record_key(&id, pack);
    for k in [key(&p.key), key(&gone), "not-a-record".to_string()] {
        c.m.swap(Space::BadCopy, &k, None, b"").unwrap();
    }
    let s = process(&c);
    collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let left: Vec<String> = c.m.list(Space::BadCopy, "", None, 10).unwrap().into_iter().map(|(k, _)| k).collect();
    let mut want = vec![key(&p.key), "not-a-record".to_string()];
    want.sort();
    assert_eq!(left, want);
    assert!(s.bad.has(&id, &p.key), "the round knows the copy as bad");
    assert_eq!(storage_engine::bad_copies::parse_record(&key(&p.key)), Some((id, p.key)));
    assert_eq!(storage_engine::bad_copies::parse_record("x-y"), None);
}
