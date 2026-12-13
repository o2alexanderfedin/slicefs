//! D-10 (#515, part 1): a commit record holds no pack list. A plain commit
//! names a pack-list object, which is written and read page by page.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{PackKey, PackName, SnapName, Space, Values};
use storage_engine::conformance::{TestRefs, blob, node, publish_listed};
use storage_engine::pack_list::{ListBuilder, ListReader, PackListCfg, commit_packs};
use storage_engine::snapshot::{Origin, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_SNAP, SnapshotReader};
use storage_engine::{Clock, ManualClock, ObjectId, Store, Writer, WriterId};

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
    assert!(commit.packs.is_empty(), "the record has no inline pack");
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
