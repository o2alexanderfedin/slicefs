//! D-10 (#515, part 1): a commit record holds no pack list. A plain commit
//! names a pack-list object, which is written and read page by page.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackKey, PackName, SharedPacks, SnapName, Space, Values};
use storage_engine::conformance::{TestRefs, blob, node, publish_listed};
use storage_engine::pack_list::{ListBuilder, ListReader, PackListCfg, commit_packs};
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
    let tag = b.publish("t", root, 1, b"").unwrap();
    assert!(tag.snap.is_none() && tag.list.is_some() && tag.list != Some(list));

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
    let old: Vec<SnapName> = heads[..2].iter().flat_map(|h| objects(&s, h.list.unwrap())).collect();
    let live = objects(&s, heads[2].list.unwrap());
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

    // The writer renews on the clock while each round runs.
    let mut snaps = 0;
    for _ in 0..2 {
        let stop = AtomicBool::new(false);
        let ended = AtomicBool::new(false);
        snaps += std::thread::scope(|sc| {
            sc.spawn(|| {
                while !stop.load(Ordering::SeqCst) {
                    s.clock.sleep(Duration::from_secs(5));
                    w.renew().unwrap();
                }
                ended.store(true, Ordering::SeqCst);
            });
            let done = round(&s, &clock);
            stop.store(true, Ordering::SeqCst);
            clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
            done.snaps
        });
    }
    for o in old.iter().chain(&orphan) {
        assert!(!there(&s, *o), "the object {o} that no commit names is gone");
    }
    assert!(snaps >= (old.len() + orphan.len()) as u64, "{snaps} objects deleted");
    for o in &live {
        assert!(there(&s, *o), "the list object {o} of the head is there");
    }
    assert!(there(&s, flight), "the list in flight is there");
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    r.get(&heads[2].root).unwrap();
}

/// The memory backend with a count of the reads of snap/ objects and of
/// pack tables (a read that ends at the end of a pack).
struct Counting {
    m: Arc<MemShared>,
    snap_reads: AtomicUsize,
    table_reads: AtomicUsize,
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if off + buf.len() as u64 >= name.len {
            self.table_reads.fetch_add(1, Ordering::SeqCst);
        }
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        SharedPacks::remove(&*self.m, names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.snap_reads.fetch_add(1, Ordering::SeqCst);
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// D-10: the open of a plain reader reads no list object and no pack
/// table; its first lookup reads the list, and the next ones do not read it
/// again. A reader that reads only its commit reads nothing of the list.
#[test]
fn a_plain_reader_reads_its_list_at_the_first_lookup() {
    let _dog = watchdog("a_plain_reader_reads_its_list_at_the_first_lookup", LIMIT);
    let m = Arc::new(MemShared::new());
    let c = Arc::new(Counting { m: m.clone(), snap_reads: AtomicUsize::new(0), table_reads: AtomicUsize::new(0) });
    let mut s = Store::new(c.clone(), m.clone(), std::env::temp_dir());
    let clock: Arc<dyn Clock> = ManualClock::new();
    s.clock = clock;
    s.t.pack_list = SMALL;
    s.t.small_object_max = 32;
    s.t.large_object_min = 64;
    let w = Writer::open(&s).unwrap();
    let (root, ids) = tree(&w, 1, 300);
    let tag = w.publish("t", root, 1, b"").unwrap();
    w.close().unwrap();
    assert!(objects(&s, tag.list.unwrap()).len() > 2, "an index and its pages");

    let reads = || (c.snap_reads.swap(0, Ordering::SeqCst), c.table_reads.swap(0, Ordering::SeqCst));
    reads();
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.commit(), &tag);
    assert_eq!(reads(), (0, 0), "the open reads no list object and no pack table");
    r.get(&root).unwrap();
    let (snaps, tables) = reads();
    assert!(snaps > 0 && tables > 0, "the first lookup reads the list and the tables: {snaps} {tables}");
    for id in &ids {
        r.get(id).unwrap();
    }
    assert_eq!(reads().0, 0, "the next lookups do not read the list again");
}
