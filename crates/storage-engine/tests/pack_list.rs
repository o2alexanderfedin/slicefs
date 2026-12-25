//! D-10 (#515, parts 1 and 2): a commit record holds no pack list. A plain
//! commit names a pack-list object, which is written and read page by page.
//! Consecutive commits share the pages that did not change, and the writer
//! holds no whole list.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackKey, PackName, SharedPacks, SnapName, Space, Values};
use std::collections::BTreeSet;
use storage_engine::conformance::{Rng, TestRefs, blob, commit_listed, condemn, list_peak, node, publish_listed};
use storage_engine::pack_list::{ListBuilder, ListReader, PackListCfg, commit_pack_vec, commit_packs};
use storage_engine::snapshot::{Origin, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_SNAP, SnapshotReader};
use storage_engine::{Clock, CollectOptions, Collected, ManualClock, ObjectId, Reader, Store, Take, Writer, WriterId, collect};

const LIMIT: Duration = Duration::from_secs(300);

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

/// A memory store on a manual clock, with small list pages.
fn store(cfg: PackListCfg) -> (Store, Arc<MemShared>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let clock: Arc<dyn Clock> = ManualClock::new();
    s.clock = clock;
    s.t.pack_list = cfg;
    (s, m)
}

const SMALL: PackListCfg = PackListCfg { cut_one_in: 64, max_entries: 256 };

/// `n` synthetic pack names (a counter, hashed), sorted. The packs are not
/// written.
fn names(s: &Store, n: u64, salt: u64) -> Vec<PackName> {
    let mut out: Vec<PackName> = (0..n)
        .map(|k| PackName { key: PackKey(s.object_id(&[k.to_le_bytes(), salt.to_le_bytes()].concat()).0), len: 1000 + k })
        .collect();
    out.sort();
    out
}

/// Builds a list of `packs` with origins of `writer`.
fn build(s: &Store, writer: u128, packs: &[PackName]) -> (Option<SnapName>, usize) {
    let mut num = 0u64;
    let origin = Box::new(move || {
        num += 1;
        Origin { writer: WriterId(writer), num }
    });
    let mut b = ListBuilder::new(s, origin).unwrap();
    for p in packs {
        b.push(*p).unwrap();
    }
    let peak = b.peak_entries();
    (b.finish().unwrap(), peak)
}

/// The bounds of the pages of a list (first key and count of each page),
/// and the names of its objects.
fn pages(s: &Store, list: SnapName) -> (Vec<(PackKey, usize)>, Vec<SnapName>) {
    let mut r = ListReader::open(s, list).unwrap();
    let mut bounds = Vec::new();
    while let Some(p) = r.next_page().unwrap() {
        bounds.push((p[0].key, p.len()));
    }
    let mut objects = Vec::new();
    ListReader::open(s, list).unwrap().objects(list, &mut |n| objects.push(n)).unwrap();
    (bounds, objects)
}

/// The role of a stored object.
fn role(s: &Store, name: SnapName) -> u8 {
    let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        s.packs.snap_read(name, off, buf)?;
        Ok(())
    };
    SnapshotReader::open(read, name.len, s.hasher).unwrap().role()
}

/// D-10 tracer: one commit names 500,000 packs (more than the 453,000 that
/// fit in a record of 16 MiB). The record stays small, the list reads back
/// whole and in order, and the builder and the reader hold at most a few
/// pages of entries.
#[test]
fn a_commit_names_more_than_453000_packs() {
    let _dog = watchdog("a_commit_names_more_than_453000_packs", LIMIT);
    let (s, m) = store(SMALL);
    let all = names(&s, 500_000, 0);
    let w = Writer::open(&s).unwrap();
    let root = ObjectId(all[0].key.0);
    let (commit, peak) = publish_listed(&w, "big", root, 0, &mut all.iter().copied()).unwrap();
    w.close().unwrap();
    assert!(commit.snap.is_none());
    let list = commit.list.expect("a list object");
    assert!(peak <= 2 * SMALL.max_entries, "the builder held {peak} entries");

    // The record of the tag stays small.
    let (bytes, _) = m.get(Space::Name, "big").unwrap().expect("the tag");
    assert!(bytes.len() < 1024, "the record has {} bytes", bytes.len());
    let read = s.tag("big").unwrap();
    assert_eq!(read, commit);

    // Every name comes back, in order, once, one page at a time.
    let mut r = ListReader::open(&s, list).unwrap();
    assert_eq!(r.role(), ROLE_LIST_INDEX);
    let mut at = 0usize;
    let mut count = 0usize;
    while let Some(page) = r.next_page().unwrap() {
        assert_eq!(page[..], all[at..at + page.len()]);
        at += page.len();
        count += 1;
    }
    assert_eq!(at, all.len());
    assert!(count > 1000, "{count} pages");
    assert!(r.peak_entries() <= SMALL.max_entries, "the reader held {} entries", r.peak_entries());
    eprintln!(
        "tracer: record {} bytes, {count} pages, builder peak {peak} entries, reader peak {} entries",
        bytes.len(),
        r.peak_entries()
    );
    let mut got = 0usize;
    commit_packs(&s, &read, &mut |page| {
        assert_eq!(page[..], all[got..got + page.len()]);
        got += page.len();
        Ok(())
    })
    .unwrap();
    assert_eq!(got, all.len());
}

/// The cut points of the pages depend only on the pack keys: two lists of
/// the same packs have pages with the same bounds. Their objects have other
/// names, since each object has its own origin.
#[test]
fn cut_points_depend_only_on_keys() {
    let _dog = watchdog("cut_points_depend_only_on_keys", LIMIT);
    let (s, _) = store(SMALL);
    let all = names(&s, 20_000, 1);
    // The second list gets each pack twice: a pack that comes again counts
    // once.
    let twice: Vec<PackName> = all.iter().flat_map(|p| [*p, *p]).collect();
    let (a, peak_a) = build(&s, 1, &all);
    let (b, peak_b) = build(&s, 2, &twice);
    let (bounds_a, objects_a) = pages(&s, a.unwrap());
    let (bounds_b, objects_b) = pages(&s, b.unwrap());
    assert_eq!(bounds_a, bounds_b);
    assert!(bounds_a.len() > 100, "{} pages", bounds_a.len());
    assert_eq!(bounds_a.iter().map(|b| b.1).sum::<usize>(), all.len());
    assert!(bounds_a.iter().all(|b| b.1 <= SMALL.max_entries));
    assert_eq!(objects_a.len(), bounds_a.len() + 1, "the index and its pages");
    assert!(objects_a.iter().all(|o| !objects_b.contains(o)), "no object name is in both lists");
    assert!(peak_a <= 2 * SMALL.max_entries && peak_b <= 2 * SMALL.max_entries);
    // A page ends at a cut key or at the page limit.
    let mut at = 0;
    for (first, n) in &bounds_a {
        assert_eq!(all[at].key, *first);
        at += n;
        assert!(SMALL.cut(&all[at - 1].key) || *n == SMALL.max_entries || at == all.len());
    }
}

/// Each list object reads back with role 1 (an index) or 2 (a page); a
/// snapshot object reads back with role 0. A short list is one page, and an
/// empty list has no object.
#[test]
fn each_object_has_its_role() {
    let _dog = watchdog("each_object_has_its_role", LIMIT);
    let (s, _) = store(SMALL);
    let (big, _) = build(&s, 3, &names(&s, 3_000, 2));
    let big = big.unwrap();
    let (_, objects) = pages(&s, big);
    assert_eq!(role(&s, objects[0]), ROLE_LIST_INDEX);
    assert!(objects[1..].iter().all(|o| role(&s, *o) == ROLE_LIST_PAGE));

    // Keys with no cut point: one page, which is the list.
    let one: Vec<PackName> = names(&s, 400, 3).into_iter().filter(|p| !SMALL.cut(&p.key)).take(100).collect();
    let (short, _) = build(&s, 4, &one);
    let short = short.unwrap();
    assert_eq!(role(&s, short), ROLE_LIST_PAGE);
    let (bounds, objects) = pages(&s, short);
    assert_eq!(bounds, vec![(one[0].key, 100)]);
    assert_eq!(objects, vec![short]);
    assert_eq!(build(&s, 5, &[]).0, None);

    let w = Writer::open(&s).unwrap();
    let data = w.put(&blob(1)).unwrap();
    let root = w.put_node(&node(&[data]), &[(data, 0)]).unwrap();
    let c = w.publish_with_snapshot("snap", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    assert_eq!(role(&s, c.snap.unwrap()), ROLE_SNAP);
}

const STEP: Duration = Duration::from_secs(1);
/// The most virtual time of one collector round.
const ROUND: Duration = Duration::from_secs(3600);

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

/// One collector round, with the clock moved while it waits.
fn round(s: &Store, clock: &ManualClock) -> Collected {
    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(s, &TestRefs, &o).unwrap())
}

/// True when the object is in the store.
fn there(s: &Store, name: SnapName) -> bool {
    let mut b = [0u8; 1];
    s.packs.snap_read(name, 0, &mut b).is_ok()
}

/// The names of the objects of a list.
fn objects(s: &Store, list: SnapName) -> Vec<SnapName> {
    pages(s, list).1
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

/// A node over `n` new objects of `w`, from `seed`.
fn tree(w: &Writer, seed: u64, n: u64) -> (ObjectId, Vec<ObjectId>) {
    let ids: Vec<ObjectId> = (0..n).map(|k| w.put(&noise(seed * 1000 + k, 200)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|i| (*i, 0)).collect();
    (w.put_node(&node(&ids), &refs).unwrap(), ids)
}

/// D-8, D-10: a branch commit, a plain tag, a tag of a held commit and a
/// new branch from a held commit each name a list object (a branch or a tag
/// from a held commit names the one of its source, with no copy); a commit
/// with a snapshot object names only that object. A reader of each reads
/// every object.
#[test]
fn every_commit_names_a_list_or_its_snapshot() {
    let _dog = watchdog("every_commit_names_a_list_or_its_snapshot", LIMIT);
    let (s, _, _) = driven();
    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let (root, ids) = tree(&b, 1, 20);
    let c1 = b.commit(root, 1, b"").unwrap();
    assert!(c1.snap.is_none());
    let list = c1.list.expect("a branch commit names a list");
    let packs = storage_engine::pack_list::commit_pack_vec(&s, &c1).unwrap();
    assert!(packs.len() > 20, "{} packs", packs.len());
    // No pack changed since the commit: the tag names the list of the head
    // (D-10, shared pages).
    let tag = b.publish("t", root, 1, b"").unwrap();
    assert!(tag.snap.is_none());
    assert_eq!(tag.list, Some(list));

    // From a held commit: the list of the source.
    let held = Reader::open_branch(&s, "b", true).unwrap();
    let w = Writer::open(&s).unwrap();
    let adopted = w.publish_from("adopted", &held, root, 1, b"").unwrap();
    assert_eq!((adopted.list, adopted.snap), (Some(list), None));
    let nb = Writer::open_branch_from(&s, "nb", &held, root, 1, b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    assert_eq!(nb.head().unwrap().list, Some(list));
    nb.close().unwrap();
    held.close().unwrap();

    // A snapshot commit names only its snapshot object; a tag of it as a
    // held commit names that object as its list.
    let snap = b.commit_with_snapshot(root, 1, b"", &TestRefs).unwrap();
    assert!(snap.snap.is_some() && snap.list.is_none());
    let seed = b.publish_with_snapshot("s", root, 1, b"", &TestRefs).unwrap();
    assert!(seed.snap.is_some() && seed.list.is_none());
    let held = Reader::open_tag(&s, "s", true).unwrap();
    let from_snap = w.publish_from("from-snap", &held, root, 1, b"").unwrap();
    assert_eq!((from_snap.list, from_snap.snap), (seed.snap, None));
    held.close().unwrap();
    w.close().unwrap();
    b.close().unwrap();

    for name in ["t", "adopted", "s", "from-snap"] {
        let r = Reader::open_tag(&s, name, false).unwrap();
        for id in ids.iter().chain([&root]) {
            r.get(id).unwrap();
        }
    }
    for name in ["b", "nb"] {
        let r = Reader::open_branch(&s, name, false).unwrap();
        for id in ids.iter().chain([&root]) {
            r.get(id).unwrap();
        }
    }
}

/// D-10, T-49-11: a tag whose record has no inline pack and whose list
/// names 300 real packs, and a branch with three commits. Collector rounds
/// delete no list object that a live commit or a hold names, and no pack of
/// such a list: the collector reads the list, not the record.
#[test]
fn a_round_keeps_the_lists_of_live_commits() {
    let _dog = watchdog("a_round_keeps_the_lists_of_live_commits", LIMIT);
    let (s, m, clock) = driven();
    let w = Writer::open(&s).unwrap();
    let (root, ids) = tree(&w, 1, 300);
    w.flush().unwrap();
    let mut packs = Vec::new();
    m.each(&mut |l| {
        packs.push(l.name);
        Ok(())
    })
    .unwrap();
    packs.sort();
    assert!(packs.len() >= 300, "{} packs", packs.len());
    let (tag, _) = publish_listed(&w, "t", root, 1, &mut packs.iter().copied()).unwrap();
    w.close().unwrap();
    let tag_objects = objects(&s, tag.list.unwrap());
    assert!(tag_objects.len() > 2, "an index and its pages");

    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut heads = Vec::new();
    for k in 0..3 {
        let (r, _) = tree(&b, 10 + k, 5);
        heads.push(b.commit(r, 1, b"").unwrap());
    }
    b.close().unwrap();
    let held = Reader::open_tag(&s, "t", true).unwrap();

    for _ in 0..3 {
        round(&s, &clock);
    }
    for o in &tag_objects {
        assert!(there(&s, *o), "the list object {o} of the tag is there");
    }
    let head = heads.last().unwrap();
    for o in objects(&s, head.list.unwrap()) {
        assert!(there(&s, o), "the list object {o} of the branch head is there");
    }
    let mut now = Vec::new();
    m.each(&mut |l| {
        now.push(l.name);
        Ok(())
    })
    .unwrap();
    for p in &packs {
        assert!(now.contains(p), "the pack {p} of the list is there");
    }
    held.close().unwrap();
    let r = Reader::open_tag(&s, "t", false).unwrap();
    for id in ids.iter().chain([&root]) {
        r.get(id).unwrap();
    }
}

/// D-10: the list objects that no commit names go through condemn, doom
/// and delete; a list object that a live writer writes now (its origin is
/// at the floor of the writer or above) stays.
#[test]
fn a_round_frees_a_list_that_no_commit_names() {
    let _dog = watchdog("a_round_frees_a_list_that_no_commit_names", LIMIT);
    let (s, _, clock) = driven();
    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut heads = Vec::new();
    for k in 0..3 {
        let (r, _) = tree(&b, 10 + k, 300);
        heads.push(b.commit(r, 1, b"").unwrap());
    }
    b.close().unwrap();
    let live = objects(&s, heads[2].list.unwrap());
    // A page that the head shares with an older list stays (D-10). A page
    // that heads 0 and 1 share and head 2 does not is one object: it is
    // deleted once, so it counts once (#578). Thus a set, not a list.
    let old: BTreeSet<SnapName> =
        heads[..2].iter().flat_map(|h| objects(&s, h.list.unwrap())).filter(|o| !live.contains(o)).collect();
    assert!(old.len() > 4 && live.len() > 2, "{} old objects, {} live", old.len(), live.len());

    // A list that a live writer has in flight, and one of no writer.
    let w = Writer::open(&s).unwrap();
    let all = names(&s, 1000, 9);
    let id = w.id();
    let mut b = ListBuilder::new(&s, Box::new(move || Origin { writer: id, num: 1 << 40 })).unwrap();
    for p in all.iter().filter(|p| !SMALL.cut(&p.key)).take(50) {
        b.push(*p).unwrap();
    }
    let flight = b.finish().unwrap().unwrap();
    let (orphan, _) = build(&s, 999, &all);
    let orphan = objects(&s, orphan.unwrap());

    // The writer renews on the clock while each round runs. The renew thread
    // is a tracked loop (#600, as #581): after its sleep ends, the clock does
    // not move until the thread sleeps again or ends. With no track, a late
    // thread could see the clock pass the whole limit before it sees the
    // stop flag, or pass the lease time before it renews. The track starts
    // before the clock moves.
    let mut snaps = 0;
    for _ in 0..2 {
        let stop = AtomicBool::new(false);
        let ended = AtomicBool::new(false);
        let (ready, started) = mpsc::channel();
        snaps += std::thread::scope(|sc| {
            sc.spawn(|| {
                let _track = s.clock.track("renewer");
                ready.send(()).unwrap();
                while !stop.load(Ordering::SeqCst) {
                    s.clock.sleep(Duration::from_secs(5));
                    w.renew().unwrap();
                }
                // Before the track ends: when the clock is settled, `ended` is set.
                ended.store(true, Ordering::SeqCst);
            });
            started.recv().unwrap();
            let done = round(&s, &clock);
            stop.store(true, Ordering::SeqCst);
            clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
            done.snaps
        });
    }
    for o in old.iter().chain(&orphan) {
        assert!(!there(&s, *o), "the object {o} that no commit names is gone");
    }
    // Each object that no commit names is deleted once: count the distinct
    // ones. The orphan list has packs of its own, so no object of it is in
    // `old`.
    let gone: BTreeSet<SnapName> = old.iter().chain(&orphan).copied().collect();
    assert!(snaps >= gone.len() as u64, "{snaps} objects deleted, {} expected", gone.len());
    for o in &live {
        assert!(there(&s, *o), "the list object {o} of the head is there");
    }
    assert!(there(&s, flight), "the list in flight is there");
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    r.get(&heads[2].root).unwrap();
}

/// The names of the list objects (pages and indexes) in the store.
fn list_objects(s: &Store) -> BTreeSet<SnapName> {
    let mut out = BTreeSet::new();
    s.packs
        .snap_each(&mut |n| {
            out.insert(n);
            Ok(())
        })
        .unwrap();
    out.retain(|n| role(s, *n) != ROLE_SNAP);
    out
}

/// The list objects that `list` names and `before` does not have, and
/// those that it names and `before` has.
fn new_and_shared(s: &Store, list: SnapName, before: &BTreeSet<SnapName>) -> (Vec<SnapName>, Vec<SnapName>) {
    objects(s, list).into_iter().partition(|o| !before.contains(o))
}

/// The pages of `new` whose packs are not a page of `old`. A merge from
/// `old` writes these and the index, and names each other page again (D-10).
/// How many there are depends on where the change falls: a new cut key splits
/// a page, and next to a page that ends at `max_entries` the end moves.
fn fresh_pages(s: &Store, old: SnapName, new: SnapName) -> usize {
    let read = |list| {
        let mut r = ListReader::open(s, list).unwrap();
        let mut out = Vec::new();
        while let Some(p) = r.next_page().unwrap() {
            out.push(p);
        }
        out
    };
    let old: BTreeSet<Vec<PackName>> = read(old).into_iter().collect();
    read(new).iter().filter(|p| !old.contains(*p)).count()
}

/// D-10 tracer: a branch commit whose list has 20,000 packs, then a commit
/// with one new pack. The second commit writes only the pages whose packs
/// changed and the index; each other page of its list is a page of the first
/// list. The second list is the first one and the new pack. (The count of
/// changed pages depends on the random key of the new pack: see
/// `a_page_that_ends_at_max_entries_moves_its_end`.)
#[test]
fn a_commit_with_one_new_pack_writes_only_its_changed_pages() {
    let _dog = watchdog("a_commit_with_one_new_pack_writes_only_its_changed_pages", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 20_000, 7);
    let c1 = commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let l1 = c1.list.expect("a list");
    let p1 = commit_pack_vec(&s, &c1).unwrap();
    assert_eq!(p1.len(), 20_001);
    let before = list_objects(&s);

    let root = w.put(&noise(2, 200)).unwrap();
    let c2 = w.commit(root, 1, b"").unwrap();
    let l2 = c2.list.expect("a list");
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, l1, l2) + 1, "the commit wrote a page that did not change");
    let (new, shared) = new_and_shared(&s, l2, &before);
    assert_eq!(new.len(), written);
    let first = objects(&s, l1);
    for o in &shared {
        assert!(first.contains(o), "the page {o} is not of the first list");
    }
    assert!(shared.len() > 250, "{} shared pages", shared.len());

    let p2 = commit_pack_vec(&s, &c2).unwrap();
    let added: Vec<&PackName> = p2.iter().filter(|p| p1.binary_search(p).is_err()).collect();
    assert_eq!(added.len(), 1, "one new pack");
    assert_eq!(p2.len(), p1.len() + 1, "no pack is lost");
    eprintln!("one new pack: {written} list objects written, {} pages shared", shared.len());
    w.close().unwrap();
}

/// D-10: a commit that drops a pack (the collector named it, and it is gone)
/// writes only the pages whose packs changed and the index.
#[test]
fn a_removed_pack_changes_one_page() {
    let _dog = watchdog("a_removed_pack_changes_one_page", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 20_000, 8);
    let c1 = commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let p1 = commit_pack_vec(&s, &c1).unwrap();
    let gone = big[10_000];
    condemn(&s, &[gone]).unwrap();
    w.refresh().unwrap();
    let before = list_objects(&s);

    let c2 = w.commit(root, 1, b"").unwrap();
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, c1.list.unwrap(), c2.list.unwrap()) + 1);
    let p2 = commit_pack_vec(&s, &c2).unwrap();
    let want: Vec<PackName> = p1.iter().filter(|p| **p != gone).copied().collect();
    assert_eq!(p2, want);
    eprintln!("one removed pack: {written} list objects written");
    w.close().unwrap();
}

/// T-49-22: a merge gives the same set of packs as a new build, with no pack
/// lost or repeated, and the same pages (the cut rule depends only on the
/// keys). A merge with no change, or with added packs that the base has,
/// writes nothing and gives the base.
#[test]
fn a_merge_gives_the_pages_of_a_new_build() {
    let _dog = watchdog("a_merge_gives_the_pages_of_a_new_build", LIMIT);
    let (s, _) = store(SMALL);
    let all = names(&s, 6_000, 9);
    let mut rng = Rng::new(3);
    let mut cur: Vec<PackName> = all.iter().filter(|_| rng.below(10) < 6).copied().collect();
    let (mut list, _) = build(&s, 1, &cur);
    for round in 0..30u64 {
        let (added, removed): (Vec<PackName>, Vec<PackName>) = match round % 5 {
            // No change, and packs that the base has.
            0 => (Vec::new(), Vec::new()),
            1 => (cur.iter().filter(|_| rng.below(100) == 0).copied().collect(), Vec::new()),
            _ => {
                let n = 1 + rng.below(if round % 5 == 4 { 400 } else { 6 });
                let mut add = BTreeSet::new();
                let mut rem = BTreeSet::new();
                for _ in 0..n {
                    let p = all[rng.below(all.len() as u64) as usize];
                    match cur.binary_search(&p).is_ok() {
                        true => rem.insert(p),
                        false => add.insert(p),
                    };
                }
                (add.into_iter().collect(), rem.into_iter().collect())
            }
        };
        let writer = WriterId(100 + round as u128);
        let mut num = 0u64;
        let origin = Box::new(move || {
            num += 1;
            Origin { writer, num }
        });
        let m = ListBuilder::merge(&s, origin, list, &added, &removed).unwrap();
        let mut want: BTreeSet<PackName> = cur.iter().copied().collect();
        want.extend(&added);
        for p in &removed {
            want.remove(p);
        }
        cur = want.into_iter().collect();
        let got = match m.list {
            Some(l) => {
                let mut got = Vec::new();
                let mut r = ListReader::open(&s, l).unwrap();
                while let Some(page) = r.next_page().unwrap() {
                    got.extend(page);
                }
                got
            }
            None => Vec::new(),
        };
        assert_eq!(got, cur, "round {round}");
        let (fresh, _) = build(&s, 9_000 + round as u128, &cur);
        assert_eq!(pages(&s, m.list.unwrap()).0, pages(&s, fresh.unwrap()).0, "round {round}: the pages of a new build");
        if round % 5 < 2 {
            assert_eq!((m.list, m.written), (list, 0), "round {round}: no change");
        }
        assert!(m.peak <= 2 * SMALL.max_entries + 64, "round {round}: peak {}", m.peak);
        list = m.list;
    }
}

/// D-10: the writer holds no whole list. A branch whose head list has 50,000
/// packs makes ten commits with a few new packs each; the most list entries
/// that a commit held (pages of the merge, the open page, the index buffer,
/// and the added and removed packs) does not grow with the list.
#[test]
fn the_writer_holds_no_whole_list() {
    let _dog = watchdog("the_writer_holds_no_whole_list", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 50_000, 11);
    commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let mut last = None;
    for k in 0..10u64 {
        for j in 0..3u64 {
            w.put(&noise(100 + k * 10 + j, 200)).unwrap();
        }
        let root = w.put(&noise(100 + k * 10 + 9, 200)).unwrap();
        last = Some(w.commit(root, 1, b"").unwrap());
    }
    let peak = list_peak(&w);
    assert!(peak < 2 * SMALL.max_entries + 64, "the writer held {peak} list entries");
    let packs = commit_pack_vec(&s, &last.unwrap()).unwrap();
    assert_eq!(packs.len(), 50_000 + 1 + 40);
    eprintln!("ten commits on a list of 50,000 packs: list peak {peak} entries");
    w.close().unwrap();
    // A new writer of the branch does not read the list at its open.
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    assert_eq!(list_peak(&w), 0);
    w.close().unwrap();
}

/// D-10, D-8: the first commit after a snapshot commit writes its list in one
/// pass from the dictionary of the snapshot object (all pages new); the
/// next commit shares pages with it.
#[test]
fn the_first_commit_after_a_snapshot_head() {
    let _dog = watchdog("the_first_commit_after_a_snapshot_head", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let (root, _) = tree(&w, 1, 5_000);
    let c1 = w.commit_with_snapshot(root, 1, b"", &TestRefs).unwrap();
    assert!(c1.snap.is_some() && c1.list.is_none());
    let dict = commit_pack_vec(&s, &c1).unwrap();
    assert!(dict.len() > 5_000, "{} packs", dict.len());

    let before = list_objects(&s);
    let r2 = w.put(&noise(9_000_001, 200)).unwrap();
    let c2 = w.commit(r2, 1, b"").unwrap();
    let l2 = c2.list.expect("a list");
    let (new, shared) = new_and_shared(&s, l2, &before);
    assert!(shared.is_empty(), "a page of a snapshot object has no name");
    assert!(new.len() > 20, "{} objects", new.len());
    let p2 = commit_pack_vec(&s, &c2).unwrap();
    assert_eq!(p2.len(), dict.len() + 1);

    let before = list_objects(&s);
    let r3 = w.put(&noise(9_000_002, 200)).unwrap();
    let c3 = w.commit(r3, 1, b"").unwrap();
    let l3 = c3.list.unwrap();
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, l2, l3) + 1);
    let (_, shared) = new_and_shared(&s, l3, &before);
    let second = objects(&s, l2);
    // The objects of the second list that the third does not name: its index
    // and its pages whose packs changed.
    assert!(shared.iter().all(|o| second.contains(o)));
    assert_eq!(second.len() - shared.len(), fresh_pages(&s, l3, l2) + 1);
    eprintln!("after a snapshot head: {} objects in one pass, then {written} written", new.len());
    w.close().unwrap();
}

/// A key at place `at` of the key order (with the tag of the store hash); a
/// cut key when `cut`.
fn key_at(s: &Store, at: u64, cut: bool) -> PackName {
    let mut key = [0u8; storage::PACK_KEY];
    key[0] = s.object_id(b"").0[0];
    key[1..9].copy_from_slice(&at.to_be_bytes());
    key[storage::PACK_KEY - 4..].copy_from_slice(&u32::from(!cut).to_le_bytes());
    PackName { key: PackKey(key), len: at }
}

/// D-10: the end of a page at `max_entries` is not set by a key, so one new
/// pack in or just before such a page moves that end, and the merge writes
/// pages up to the next page start that the two lists have in common. A page
/// that keeps its packs is named again (also when a new pack comes after its
/// last pack, #836). Each merge gives the packs and the pages of a new build;
/// the counts of written objects are exact. (`c` = a cut key.)
#[test]
fn a_page_that_ends_at_max_entries_moves_its_end() {
    let _dog = watchdog("a_page_that_ends_at_max_entries_moves_its_end", LIMIT);
    let (s, _) = store(PackListCfg { cut_one_in: 64, max_entries: 4 });
    let at = |k: u64, cut: bool| key_at(&s, k, cut);
    let keys = |ks: &[(u64, bool)]| ks.iter().map(|&(k, c)| at(k, c)).collect::<Vec<PackName>>();
    let mut writer = 1u128;
    // The merge of `base` with `added` and `removed`: it gives the packs and
    // the page bounds of a new build of the result. Gives the merge and the
    // base list.
    let mut merge = |base: &[PackName], added: &[PackName], removed: &[PackName]| {
        writer += 2;
        let (list, _) = build(&s, writer, base);
        let w = WriterId(writer + 1);
        let mut num = 0u64;
        let origin = Box::new(move || {
            num += 1;
            Origin { writer: w, num }
        });
        let m = ListBuilder::merge(&s, origin, list, added, removed).unwrap();
        let want: BTreeSet<PackName> = base.iter().chain(added).filter(|p| !removed.contains(p)).copied().collect();
        let want: Vec<PackName> = want.into_iter().collect();
        let mut got = Vec::new();
        let mut r = ListReader::open(&s, m.list.unwrap()).unwrap();
        while let Some(page) = r.next_page().unwrap() {
            got.extend(page);
        }
        assert_eq!(got, want, "the packs of the merge");
        let (fresh, _) = build(&s, writer + 100_000, &want);
        assert_eq!(pages(&s, m.list.unwrap()).0, pages(&s, fresh.unwrap()).0, "the pages of a new build");
        (m, list.unwrap())
    };
    let page = |l: SnapName, i: usize| objects(&s, l)[1 + i];
    let counts = |l: SnapName| pages(&s, l).0.iter().map(|b| b.1).collect::<Vec<usize>>();

    // Pages: [10 20c] [30 40 50 60] (ends at max_entries) [70 75 80c] [90c].
    let base = keys(&[(10, false), (20, true), (30, false), (40, false), (50, false), (60, false), (70, false), (75, false), (80, true), (90, true)]);
    // Pages that end at cut keys: a plain key changes one page; a cut key
    // splits one page; and the index.
    assert_eq!(merge(&base, &[at(72, false)], &[]).0.written, 2);
    assert_eq!(merge(&base, &[at(15, true)], &[]).0.written, 3);
    // A plain key after the cut key 20, in the key range [10, 30) of the first
    // page: that page is named again, the end of [30 .. 60] moves by one, and
    // [60 70 75 80c] is new.
    let (m, l) = merge(&base, &[at(25, false)], &[]);
    assert_eq!(m.written, 3);
    assert_eq!(page(m.list.unwrap(), 0), page(l, 0), "the first page is named again");
    // A cut key after the cut key 20: one new page [25c], and both pages
    // next to it are named again.
    let (m, l) = merge(&base, &[at(25, true)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!((page(m.list.unwrap(), 0), page(m.list.unwrap(), 2)), (page(l, 0), page(l, 1)));
    // A plain key after the page that ends at max_entries: that page is named
    // again, [65 70 75 80c] is new.
    let (m, l) = merge(&base, &[at(65, false)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!(page(m.list.unwrap(), 1), page(l, 1), "the page at max_entries is named again");
    // A cut key in the page that ends at max_entries: [30 40 45c], then
    // [50 60 70 75] ends at max_entries, then [80c]; the index.
    let (m, _) = merge(&base, &[at(45, true)], &[]);
    assert_eq!(m.written, 4);
    assert_eq!(counts(m.list.unwrap()), vec![2, 3, 4, 1, 1]);
    // A removed pack in a page and a new pack after its last pack: that page
    // and the next one change.
    assert_eq!(merge(&base, &[at(85, false)], &[at(75, false)]).0.written, 3);
    // An open last page [90] (no cut key, under max_entries): a key after it
    // goes into that page, which is written again.
    let open = keys(&[(10, false), (20, true), (30, false), (40, false), (50, false), (60, false), (70, false), (75, false), (80, true), (90, false)]);
    let (m, _) = merge(&open, &[at(95, false)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!(counts(m.list.unwrap()), vec![2, 4, 3, 2]);
}
