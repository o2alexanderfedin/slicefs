//! Builds and journals on a real directory.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::{SharedDir, Space};
use storage_engine::build::{BuildRefs, DIR, FILE, get_dir, keep_alive, put_dir, put_stream, read_stream};
use storage_engine::conformance::Rng;
use storage_engine::{
    BranchLog, Clock, CollectOptions, Error, ManualClock, Reader, Store, Tuning, Writer, collect,
    read_aside,
};

/// Time that only sleeps move, so no test waits. Each sleep gives the live
/// ones the time to renew.
#[derive(Default)]
struct TestClock {
    now: Mutex<Duration>,
    #[allow(clippy::type_complexity, reason = "a hook of a test")]
    live: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    fn sleep(&self, d: Duration) {
        *self.now.lock().unwrap() += d;
        let live = self.live.lock().unwrap().clone();
        if let Some(renew) = live {
            renew();
        }
    }
}

impl TestClock {
    /// Runs `f` while these renew.
    fn beside<T>(&self, renew: impl Fn() + Send + Sync + 'static, f: impl FnOnce() -> T) -> T {
        *self.live.lock().unwrap() = Some(Arc::new(renew));
        let out = f();
        *self.live.lock().unwrap() = None;
        out
    }
}

fn store(dir: &Path) -> Store {
    timed(dir).0
}

fn timed(dir: &Path) -> (Store, Arc<TestClock>) {
    let d = Arc::new(SharedDir::open(&dir.join("store")).unwrap());
    let mut s = Store::new(d.clone(), d, dir.join("scratch"));
    let clock = Arc::new(TestClock::default());
    s.clock = clock.clone();
    s.t = Tuning {
        pack_bytes: 1 << 20,
        // A pack holds the biggest object, its table entry and its tail.
        max_object: 512 << 10,
        ..Tuning::default()
    };
    (s, clock)
}

/// The paths, modes and bytes of a directory.
fn tree(dir: &Path) -> Vec<(String, u32, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let path = e.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let data = if meta.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
                    .into_bytes()
            } else if meta.is_dir() {
                todo.push(path.clone());
                b"<dir>".to_vec()
            } else {
                fs::read(&path).unwrap()
            };
            let name = path
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let mode = if meta.is_symlink() {
                0
            } else {
                meta.permissions().mode() & 0o7777
            };
            out.push((name, mode, data));
        }
    }
    out.sort();
    out
}

fn make(dir: &Path, seed: u64) {
    let mut rng = Rng::new(seed);
    let big = rng.bytes(3_000_000);
    fs::create_dir_all(dir.join("a/b/empty")).unwrap();
    fs::write(dir.join("a/big"), &big).unwrap();
    fs::write(dir.join("a/copy"), &big).unwrap();
    fs::write(dir.join("zero"), vec![0; 500_000]).unwrap();
    fs::write(dir.join("empty"), b"").unwrap();
    fs::write(dir.join("a/b/tool"), b"#!/bin/sh\n").unwrap();
    fs::set_permissions(dir.join("a/b/tool"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("../a/big", dir.join("a/link")).unwrap();
    std::os::unix::fs::symlink("nowhere", dir.join("broken")).unwrap();
    // More than a page of entries.
    for i in 0..1200 {
        fs::write(dir.join(format!("file-{i:05}")), format!("{seed} {i}")).unwrap();
    }
}

#[test]
fn a_directory_comes_back_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    make(&dir.path().join("in"), 1);
    let w = Writer::open(&s).unwrap();
    let root = put_dir(&w, &dir.path().join("in")).unwrap();
    // The same content has the same root, and stores nothing new.
    assert_eq!(put_dir(&w, &dir.path().join("in")).unwrap(), root);
    w.publish("builds/1", root, DIR, b"note").unwrap();
    w.close().unwrap();
    let r = Reader::open_tag(&s, "builds/1", true).unwrap();
    assert_eq!(r.commit().note, b"note");
    let out = dir.path().join("out");
    get_dir(&r, &root, &out, 4).unwrap();
    assert_eq!(tree(&out), tree(&dir.path().join("in")));
    // Nothing is written over.
    assert!(matches!(
        get_dir(&r, &root, &out, 4),
        Err(Error::BadInput(_))
    ));
    r.close().unwrap();
    let stored: u64 = walk_len(&dir.path().join("store/pack"));
    assert!(
        stored < 4_000_000,
        "two big copies are stored one time: {stored}"
    );
}

fn walk_len(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let m = e.as_ref().unwrap().metadata().unwrap();
            match m.is_dir() {
                true => walk_len(&e.unwrap().path()),
                false => m.len(),
            }
        })
        .sum()
}

#[test]
fn streams_of_all_sizes_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    let w = Writer::open(&s).unwrap();
    for len in [
        0,
        1,
        4096,
        32 << 10,
        (1 << 20) - 1,
        1 << 20,
        5_000_001,
        12_000_000,
    ] {
        let data = Rng::new(len as u64).bytes(len);
        let (root, size) = put_stream(&w, &mut &data[..]).unwrap();
        assert_eq!(size, len as u64);
        // As the product cuts it.
        let name = format!("s{len}");
        w.publish(&name, root, FILE, b"").unwrap();
        let r = Reader::open_tag(&s, &name, false).unwrap();
        let mut got = Vec::new();
        let n = read_stream(&r, &root, &mut |p| {
            got.extend_from_slice(p);
            Ok(())
        });
        assert_eq!(n.unwrap(), size);
        assert!(got == data, "{len}");
    }
    let mut names = s.list_tags("s", None, 3).unwrap();
    names.extend(s.list_tags("s", Some(&names[2]), 100).unwrap());
    assert_eq!(names.len(), 8);
}

#[test]
fn things_that_cannot_be_put() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    let w = Writer::open(&s).unwrap();
    let input = dir.path().join("in");
    fs::create_dir(&input).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(input.join("socket")).unwrap();
    assert!(matches!(put_dir(&w, &input), Err(Error::BadInput(_))));
    assert!(put_dir(&w, &dir.path().join("none")).is_err());
    assert!(
        w.publish("", storage_engine::object_id(b""), 0, b"")
            .is_err()
    );
    let long = "x".repeat(300);
    assert!(matches!(s.tag(&long), Err(Error::BadInput(_))));
    let e = w.publish("x", storage_engine::object_id(b"none"), 0, b"");
    assert!(matches!(e, Err(Error::Missing(_))), "{e:?}");
    let e = w.put_node(b"", &[(storage_engine::object_id(b"none"), 0)]);
    assert!(matches!(e, Err(Error::Missing(_))), "{e:?}");
    assert!(w.put(&vec![0; 2 << 20]).is_err());
    assert!(w.commit(w.put(b"x").unwrap(), 0, b"").is_err(), "no branch");
}

#[test]
fn a_deleted_tag_gives_its_data_back_but_not_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    for (n, seed) in [("x", 1), ("y", 2)] {
        let input = dir.path().join(n);
        make(&input, seed);
        let w = Writer::open(&s).unwrap();
        let root = put_dir(&w, &input).unwrap();
        w.publish(n, root, DIR, b"").unwrap();
        w.close().unwrap();
    }
    let before = walk_len(&dir.path().join("store/pack"));
    s.delete_tag("x").unwrap();
    assert!(matches!(s.delete_tag("x"), Err(Error::NotFound)));
    let c = collect(&s, &BuildRefs, &CollectOptions::default()).unwrap();
    assert!(c.packs > 0 && c.bytes > 0);
    let after = walk_len(&dir.path().join("store/pack"));
    assert!(after < before * 2 / 3, "{after} of {before}");
    let r = Reader::open_tag(&s, "y", false).unwrap();
    let out = dir.path().join("out");
    get_dir(&r, &r.commit().root, &out, 2).unwrap();
    assert_eq!(tree(&out), tree(&dir.path().join("y")));
    let w = Writer::open(&s).unwrap();
    let root = w.put(b"new").unwrap();
    assert!(matches!(
        w.publish("x", root, 0, b""),
        Err(Error::NameTaken)
    ));
    assert_eq!(s.list_tags("", None, 9).unwrap(), ["y"]);
}

#[test]
fn a_damaged_pack_is_corrupt_and_not_empty() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    let w = Writer::open(&s).unwrap();
    make(&dir.path().join("in"), 1);
    let root = put_dir(&w, &dir.path().join("in")).unwrap();
    w.publish("x", root, DIR, b"").unwrap();
    w.close().unwrap();
    let packs = |dir: &Path| -> Vec<std::path::PathBuf> {
        let writers = fs::read_dir(dir.join("store/pack")).unwrap();
        writers
            .flat_map(|w| fs::read_dir(w.unwrap().path()).unwrap())
            .map(|e| e.unwrap().path())
            .collect()
    };
    let all = packs(dir.path());
    assert!(all.len() > 2);
    for (n, p) in all.iter().enumerate() {
        // A new handle for each case: an open handle keeps a pack file that
        // someone deleted behind its back, and then reads the good bytes.
        let s = store(dir.path());
        let good = fs::read(p).unwrap();
        match n % 3 {
            0 => fs::remove_file(p).unwrap(),
            1 => fs::write(p, &good[..good.len() / 2]).unwrap(),
            _ => {
                let mut bad = good.clone();
                bad[good.len() / 2] ^= 1;
                fs::write(p, bad).unwrap();
            }
        }
        let out = dir.path().join(format!("out{n}"));
        let r = Reader::open_tag(&s, "x", false).unwrap();
        let e = get_dir(&r, &root, &out, 2);
        assert!(matches!(e, Err(Error::Corrupt(_))), "{n}: {e:?}");
        // A collector deletes nothing that a tag needs.
        let _ = collect(&s, &BuildRefs, &CollectOptions::default());
        fs::write(p, good).unwrap();
        let r = Reader::open_tag(&s, "x", false).unwrap();
        get_dir(&r, &root, &dir.path().join(format!("good{n}")), 2).unwrap();
    }
}

fn records(log: &BranchLog) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    log.replay(&mut |_, r| {
        out.push(r.to_vec());
        Ok(())
    })
    .unwrap();
    out
}

#[test]
fn a_journal_of_a_machine_is_replayed_or_set_aside() {
    let dir = tempfile::tempdir().unwrap();
    let (s, clock) = timed(dir.path());
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    // Machine 1 commits a record, and has two more that are not committed.
    let (w, log) = BranchLog::open(&s, "main", &one).unwrap();
    assert!(records(&log).is_empty() && log.set_aside().is_none());
    let a = log.append(b"a").unwrap();
    let root = w.put(b"has a").unwrap();
    log.commit(&w, root, 0, b"", Some(a)).unwrap();
    log.append(b"b").unwrap();
    log.sync().unwrap();
    // Another process of this machine, and another machine.
    assert!(matches!(
        BranchLog::open(&s, "main", &one),
        Err(Error::BranchBusy)
    ));
    let w = Arc::new(w);
    let renew = {
        let w = w.clone();
        move || w.renew().unwrap()
    };
    let other = clock.beside(renew, || BranchLog::open(&s, "main", &two));
    assert!(matches!(other, Err(Error::BranchBusy)));
    // It is killed, and comes back. Also when it dies after it took the branch.
    drop((w, log));
    for _ in 0..3 {
        let (w, log) = BranchLog::open(&s, "main", &one).unwrap();
        assert_eq!(records(&log), [b"b"]);
        drop((w, log));
    }
    // It is killed after its note and before the swap.
    let (w, log) = BranchLog::open(&s, "main", &one).unwrap();
    let c = log.append(b"c").unwrap();
    let root = w.put(b"has a b").unwrap();
    log.commit(&w, root, 0, b"", Some(storage::Lsn(c.0 - 1)))
        .unwrap();
    assert_eq!(records(&log), [b"c"]);
    w.close().unwrap();
    drop(log);
    // Machine 2 takes the branch from the last commit.
    let (w, log2) = BranchLog::open(&s, "main", &two).unwrap();
    assert!(records(&log2).is_empty());
    assert_eq!(w.head().unwrap().root, root);
    let d = log2.append(b"d").unwrap();
    let root = w.put(b"of machine 2").unwrap();
    log2.commit(&w, root, 0, b"", Some(d)).unwrap();
    w.close().unwrap();
    drop(log2);
    // Machine 1 comes back: its record must not go onto the branch.
    let (w, log) = BranchLog::open(&s, "main", &one).unwrap();
    assert!(records(&log).is_empty());
    let aside = log.set_aside().unwrap().to_path_buf();
    let mut kept = Vec::new();
    read_aside(&aside, &mut |r| {
        kept.push(r.to_vec());
        Ok(())
    })
    .unwrap();
    assert!(kept.contains(&b"c".to_vec()));
    assert_eq!(w.head().unwrap().root, root);
    // From here on it is the journal of the branch again.
    log.append(b"e").unwrap();
    log.sync().unwrap();
    drop((w, log));
    let (_w, log) = BranchLog::open(&s, "main", &one).unwrap();
    assert_eq!(records(&log), [b"e"]);
    assert!(log.set_aside().is_none());
}

#[test]
fn branches() {
    let dir = tempfile::tempdir().unwrap();
    let (s, clock) = timed(dir.path());
    let open = |name: &str| Writer::open_branch(&s, name, &mut |_, _| Ok(()));
    let (a, b) = (open("a").unwrap(), open("b").unwrap());
    assert!(matches!(s.branch("a"), Err(Error::NotFound)));
    for n in 1..4u8 {
        for w in [&a, &b] {
            let root = w.put(&[n]).unwrap();
            assert_eq!(w.commit(root, 0, &[n]).unwrap().number, u64::from(n));
        }
    }
    assert!(matches!(s.delete_branch("a"), Err(Error::BranchBusy)));
    // A reader stays at its commit.
    let r = Arc::new(Reader::open_branch(&s, "a", true).unwrap());
    let root = a.put(b"next").unwrap();
    a.commit(root, 0, b"").unwrap();
    let (a, b) = (Arc::new(a), Arc::new(b));
    for _ in 0..2 {
        let (a, b, r) = (a.clone(), b.clone(), r.clone());
        let renew = move || a.renew().and(b.renew()).and(r.renew()).unwrap();
        clock.beside(renew, || {
            collect(&s, &BuildRefs, &CollectOptions::default()).unwrap()
        });
    }
    assert_eq!(r.get(&r.commit().root).unwrap(), [3]);
    Arc::into_inner(r).unwrap().close().unwrap();
    // A takeover after the set time: the old one can do nothing.
    let c = open("a").unwrap();
    assert!(matches!(a.commit(root, 0, b""), Err(Error::LeaseLost)));
    assert!(matches!(a.renew(), Err(Error::LeaseLost)));
    assert_eq!(c.head().unwrap().number, 4);
    c.close().unwrap();
    s.delete_branch("a").unwrap();
    assert!(matches!(open("a"), Err(Error::NameTaken)));
    assert_eq!(s.list_branches("", None, 9).unwrap(), ["b"]);
    assert!(s.values.list(Space::Branch, "", None, 9).unwrap().len() == 2);
}

/// The process is killed after its commit and before the journal drops what
/// the commit has. Nothing is replayed twice.
#[test]
fn a_commit_hides_its_records_also_when_they_stay() {
    let dir = tempfile::tempdir().unwrap();
    let s = store(dir.path());
    let one = dir.path().join("one");
    let (w, log) = BranchLog::open(&s, "main", &one).unwrap();
    let a = log.append(b"a").unwrap();
    log.append(b"b").unwrap();
    log.sync().unwrap();
    let file = one.join("main.journal/journal");
    let before = fs::read(&file).unwrap();
    let root = w.put(b"has a").unwrap();
    log.commit(&w, root, 0, b"", Some(a)).unwrap();
    drop((w, log));
    fs::write(&file, before).unwrap();
    let (_w, log) = BranchLog::open(&s, "main", &one).unwrap();
    assert_eq!(records(&log), [b"b"]);
}

/// `keep_alive` renews on the clock that its caller gives: each `every` of
/// that clock gives one renewal, and a lost lease ends the renewals.
#[test]
fn keep_alive_renews_on_the_clock() {
    let manual = ManualClock::new();
    let every = Duration::from_secs(60);
    let count = AtomicUsize::new(0);
    let renew = || {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    let seen = keep_alive(&*manual, every, &renew, || {
        // The renewer is tracked: advance waits for each renewal.
        manual.advance(Duration::from_secs(300));
        count.load(Ordering::SeqCst)
    });
    assert_eq!(seen, 5, "one renewal for each period");
    assert_eq!(count.load(Ordering::SeqCst), 5, "no renewal after f");

    // A lost lease: the renewer stops at once.
    let lost = AtomicUsize::new(0);
    let renew = || {
        lost.fetch_add(1, Ordering::SeqCst);
        Err(Error::LeaseLost)
    };
    keep_alive(&*manual, every, &renew, || manual.advance(Duration::from_secs(300)));
    assert_eq!(lost.load(Ordering::SeqCst), 1, "no renewal after LeaseLost");
}
