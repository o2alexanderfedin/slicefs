//! The write log on the journal of a branch (phase 41, plan 41-17).
//!
//! Every test runs on the engine in RAM: the objects are a `MemShared`, and the
//! journal of the branch is a `MemHome` (a `MemStore` for each branch, which a
//! test crashes or makes fail). A "machine" is a `MemHome`; a crash is the end of
//! the process (the front, the store and the journal are dropped) and
//! `MemStore::crash(true)`, which drops what no sync made durable and keeps the
//! first half of a part that was written and not synced (a torn tail).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::head::read_head;
use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, replay, FlushOnFsyncWal, PerOpWal, PeriodicWal, Record, WalConfig, WalEntry, WalStrategy, BUFFER_CAP_BYTES};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::mem::Op;
use storage::mem_shared::MemShared;
use storage::ErrorKind;
use storage_engine::conformance::MemHome;
use storage_engine::{BranchLog, OpenOptions, Store};

const BRANCH: &str = "b";

/// One shared object store, and the scratch directory of the fronts.
struct World {
    mem: Arc<MemShared>,
    dir: tempfile::TempDir,
}

/// A branch that a test opened: the front, the journal, and the store on it.
struct Open {
    cs: Arc<ChunkStore>,
    log: Arc<BranchLog>,
    meta: DictMetadataStore,
}

impl World {
    fn new() -> World {
        World { mem: Arc::new(MemShared::new()), dir: tempfile::tempdir().unwrap() }
    }

    fn scratch(&self) -> PathBuf {
        self.dir.path().join("scratch")
    }

    /// The front and the journal of the branch on `home`, with no store yet.
    fn front(&self, home: &MemHome) -> (Arc<ChunkStore>, Arc<BranchLog>) {
        let opts = metadata::refs::options();
        let store = ChunkStore::prepare(Store::new(self.mem.clone(), self.mem.clone(), self.scratch()), &opts).unwrap();
        let (writer, log) = BranchLog::open_with(&store, BRANCH, home, &OpenOptions::default()).unwrap();
        (Arc::new(ChunkStore::on_branch(store, writer, opts).unwrap()), Arc::new(log))
    }

    /// What a mount does: open the branch on `home`, read the head record, and
    /// attach a write log of the kind `config`. The ref records of the journal
    /// are not applied (a test calls [`registry_of`]).
    fn open(&self, home: &MemHome, config: WalConfig) -> Open {
        let (cs, log) = self.front(home);
        let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&cs))));
        let owner = RefId::new_v7(1, [1; 10]);
        let mut meta = match cs.branch_head() {
            Some(commit) => {
                let record = read_head(&cs, &commit).unwrap();
                let head = record.head().expect("a head commit");
                let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
                meta.attach_refs(RefsInit { owner: head.owner, node_id: [7; 16], head: Some((head.commit, head.root)), registry: record.registry().unwrap() });
                meta
            }
            None => {
                let meta = DictMetadataStore::new(io);
                meta.attach_refs(RefsInit { owner, node_id: [7; 16], head: None, registry: Registry::new() });
                meta
            }
        };
        meta.set_wal(create_wal(config, Arc::clone(&log)).unwrap());
        Open { cs, log, meta }
    }
}

impl Open {
    /// The end of the process: every handle is dropped. The lease of the branch
    /// is given back, as a clean close does; what a crash loses is in the
    /// journal, and a test makes it lose that with `MemStore::crash`.
    fn end(self) {
        drop(self.meta);
        drop(self.log);
        let _ = self.cs.close();
    }
}

/// The requests of the journal that no commit covers, in order.
fn ops_of(log: &BranchLog) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    replay(log, &mut |r| {
        if let Record::Op(bytes) = r {
            out.push(bytes.to_vec());
        }
        Ok(())
    })
    .unwrap();
    out
}

/// The journal position of the last record that no commit covers.
fn last_lsn(log: &BranchLog) -> storage::Lsn {
    let mut last = None;
    replay(log, &mut |_| Ok(())).map(|l| last = l).unwrap();
    last.expect("a record")
}

/// The registry of the head record, with the ref records of the journal
/// applied in order (what a mount reads).
fn registry_of(cs: &ChunkStore, log: &BranchLog) -> Registry {
    let mut registry = match cs.branch_head() {
        Some(commit) => read_head(cs, &commit).unwrap().registry().unwrap(),
        None => Registry::new(),
    };
    replay(log, &mut |r| {
        match r {
            Record::RefPut(bytes) => registry.apply_put(RefEntry::decode(bytes).unwrap()),
            Record::RefDel(id) => {
                registry.apply_del(&id);
            }
            Record::Op(_) => {}
        }
        Ok(())
    })
    .unwrap();
    registry
}

/// A file in the root directory, so that a commit has a tree to keep.
fn add_file(meta: &DictMetadataStore, name: &str) {
    let ino = meta.create_inode(&InodeMeta::new_file(0, 1, 1, 0o100_644)).unwrap();
    meta.link(1, name, ino).unwrap();
}

fn names(meta: &DictMetadataStore) -> Vec<String> {
    let mut v: Vec<String> = meta.list_directory(1).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
    v.sort();
    v
}

fn configs() -> [WalConfig; 3] {
    [WalConfig::PerOp, WalConfig::FlushOnFsync, WalConfig::Periodic { interval_secs: 0 }]
}

#[test]
fn a_synced_mutation_replays_after_a_crash() {
    for config in configs() {
        let (w, home) = (World::new(), MemHome::new(1));
        let o = w.open(&home, config.clone());
        add_file(&o.meta, "kept");
        o.meta.commit().unwrap();
        o.meta.log_op(b"one".to_vec());
        o.meta.log_op(b"two".to_vec());
        // The fsync makes both durable.
        o.meta.flush_wal().unwrap();
        o.end();
        home.mem(BRANCH).crash(true);

        let o = w.open(&home, config.clone());
        assert_eq!(ops_of(&o.log), [b"one".to_vec(), b"two".to_vec()], "{config:?}");
        assert_eq!(names(&o.meta), ["kept"], "the tree of the last commit");
        o.end();
    }
}

#[test]
fn an_unsynced_mutation_is_lost_but_the_tree_is_consistent() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync] {
        let (w, home) = (World::new(), MemHome::new(1));
        let o = w.open(&home, config.clone());
        add_file(&o.meta, "kept");
        o.meta.commit().unwrap();
        o.meta.log_op(b"synced".to_vec());
        o.meta.flush_wal().unwrap();
        // A request after the fsync: PerOp wrote it to the journal with no
        // sync, so the torn tail has half of it; the buffered strategy still
        // holds it in RAM. Neither is there after the crash.
        o.meta.log_op(vec![9; 4096]);
        add_file(&o.meta, "lost");
        o.end();
        home.mem(BRANCH).crash(true);

        let o = w.open(&home, config.clone());
        assert_eq!(ops_of(&o.log), [b"synced".to_vec()], "{config:?}: the record after the last sync is lost, and nothing is torn");
        assert_eq!(names(&o.meta), ["kept"], "{config:?}: the head is the last commit");
        // The journal takes new records after the torn tail.
        o.meta.log_op(b"after".to_vec());
        o.meta.flush_wal().unwrap();
        assert_eq!(ops_of(&o.log), [b"synced".to_vec(), b"after".to_vec()]);
        o.end();
    }
}

#[test]
fn a_commit_covers_the_log_up_to_the_cut() {
    for config in configs() {
        let (w, home) = (World::new(), MemHome::new(1));
        let o = w.open(&home, config.clone());
        add_file(&o.meta, "f");
        o.meta.log_op(b"before 1".to_vec());
        o.meta.log_op(b"before 2".to_vec());
        // The cut: the two records are in the commit. One that comes after the
        // cut, and before the head is written, is not.
        let prepared = o.meta.begin_commit().unwrap();
        o.meta.log_op(b"after the cut".to_vec());
        o.meta.finish_commit(prepared).unwrap();
        o.meta.flush_wal().unwrap();
        assert_eq!(ops_of(&o.log), [b"after the cut".to_vec()], "{config:?}: the live journal");
        o.end();
        home.mem(BRANCH).crash(true);

        let o = w.open(&home, config.clone());
        assert_eq!(ops_of(&o.log), [b"after the cut".to_vec()], "{config:?}: records before the cut do not replay, the one after it does");
        assert_eq!(names(&o.meta), ["f"]);
        // A later commit covers it too (the caller replayed it: here, as a mount
        // that applied the record would say).
        o.meta.note_replayed(Some(last_lsn(&o.log)));
        o.meta.commit().map_err(|e| e.to_string()).unwrap();
        assert!(ops_of(&o.log).is_empty(), "{config:?}");
        o.end();
    }
}

#[test]
fn ref_put_and_ref_del_replay_above_the_covered_lsn() {
    let (w, home) = (World::new(), MemHome::new(1));
    let o = w.open(&home, WalConfig::PerOp);
    add_file(&o.meta, "f");
    o.meta.commit().unwrap();
    let commit = o.meta.head_commit().expect("a head commit");
    let entry = |n: u8| RefEntry {
        id: RefId::new_v7(1_000 + u64::from(n), [n; 10]),
        kind: RefKind::Branch,
        target: commit,
        created_at: u64::from(n),
        parent: None,
        props: Default::default(),
    };
    let (a, b) = (entry(1), entry(2));
    // A ref that a commit has, and two changes after the last commit: one new
    // ref, and the delete of the first.
    o.meta.put_ref(a.clone()).unwrap();
    o.meta.commit().unwrap();
    o.meta.put_ref(b.clone()).unwrap();
    assert!(o.meta.del_ref(&a.id).unwrap());
    o.end();
    // No fsync was made: a ref record is synced before the call returns.
    home.mem(BRANCH).crash(true);

    let o = w.open(&home, WalConfig::PerOp);
    let registry = registry_of(&o.cs, &o.log);
    assert!(registry.get(&b.id).is_some(), "the RefPut after the last commit is back");
    assert!(registry.get(&a.id).is_none(), "the RefDel after the last commit is back");
    // The head record has the registry of the last commit: the first ref.
    let in_head = read_head(&o.cs, &o.cs.branch_head().unwrap()).unwrap().registry().unwrap();
    assert!(in_head.get(&a.id).is_some() && in_head.get(&b.id).is_none());
    o.end();
}

#[test]
fn a_superseded_journal_is_set_aside_and_not_replayed() {
    let w = World::new();
    let (h1, h2) = (MemHome::new(1), MemHome::new(2));
    let o = w.open(&h1, WalConfig::PerOp);
    add_file(&o.meta, "of machine 1");
    o.meta.commit().unwrap();
    // A request that no commit has; the machine is lost.
    o.meta.log_op(b"unreplayed".to_vec());
    o.meta.flush_wal().unwrap();
    o.end();

    // Machine 2 takes the branch from the last commit, and commits.
    let o2 = w.open(&h2, WalConfig::PerOp);
    assert!(o2.log.set_aside().is_none() && ops_of(&o2.log).is_empty());
    add_file(&o2.meta, "of machine 2");
    o2.meta.commit().unwrap();
    o2.end();

    // Machine 1 comes back: its record must not go onto the branch.
    let o = w.open(&h1, WalConfig::PerOp);
    assert!(o.log.set_aside().is_some(), "the journal of machine 1 was set aside");
    assert!(ops_of(&o.log).is_empty(), "no record of machine 1 replays");
    assert_eq!(names(&o.meta), ["of machine 1", "of machine 2"], "the head is the commit of machine 2");
    o.end();
}

#[test]
fn a_failed_journal_sync_stops_writes_until_a_remount() {
    for config in configs() {
        let (w, home) = (World::new(), MemHome::new(1));
        let o = w.open(&home, config.clone());
        add_file(&o.meta, "kept");
        o.meta.commit().unwrap();
        o.meta.log_op(b"synced".to_vec());
        o.meta.flush_wal().unwrap();
        // The next sync of the journal fails, and its work is not done.
        home.mem(BRANCH).fail(Op::JournalSync, ErrorKind::Io, false);
        o.meta.log_op(b"lost".to_vec());
        assert!(o.meta.flush_wal().is_err(), "{config:?}: the fsync fails");
        // Every later write fails; a commit is no way back for the journal.
        o.meta.log_op(b"also lost".to_vec());
        assert!(o.meta.flush_wal().is_err(), "{config:?}: and it goes on failing");
        add_file(&o.meta, "after");
        let _ = o.meta.commit();
        assert!(o.meta.flush_wal().is_err(), "{config:?}: a commit does not clear a broken journal");
        o.end();
        home.mem(BRANCH).crash(false);

        // The mount again: what was synced is there, and writes work.
        let o = w.open(&home, config.clone());
        assert_eq!(ops_of(&o.log), [b"synced".to_vec()], "{config:?}");
        o.meta.log_op(b"new".to_vec());
        o.meta.flush_wal().unwrap();
        assert_eq!(ops_of(&o.log), [b"synced".to_vec(), b"new".to_vec()], "{config:?}");
        o.end();
    }
}

// ── The rules of the strategies that the journal does not change ────────────

/// The held records of a buffered strategy stay at most `BUFFER_CAP_BYTES`
/// with no fsync, no disk sync is made, and the records that left RAM are in
/// the journal, in order (#98).
#[test]
fn ram_stays_at_most_the_cap_with_no_fsync() {
    let (w, home) = (World::new(), MemHome::new(1));
    let (_cs, log) = w.front(&home);
    let wal = FlushOnFsyncWal::new(Arc::clone(&log));
    let record = 64 * 1024;
    let count = (BUFFER_CAP_BYTES / record) * 5 / 4; // about 5 MiB
    for i in 0..count {
        wal.log_mutation(&WalEntry::Op { bytes: vec![i as u8; record] }).unwrap();
        assert!(wal.held_bytes() <= BUFFER_CAP_BYTES, "after record {i}: {} bytes held in RAM", wal.held_bytes());
    }
    let on_disk = ops_of(&log);
    assert!(!on_disk.is_empty() && on_disk.len() < count, "the records over the cap are written, the rest is held");
    for (i, rec) in on_disk.iter().enumerate() {
        assert!(rec.len() == record && rec[0] == i as u8, "record {i} of the journal is the record logged in place {i}");
    }
    // An fsync writes the rest, in order.
    wal.flush_and_sync().unwrap();
    assert_eq!(wal.held_bytes(), 0);
    assert_eq!(ops_of(&log).len(), count);
}

/// D1: a ref record is in the journal and durable when `log_durable` returns,
/// under every strategy (the buffered ones hold requests, not these).
#[test]
fn log_durable_syncs_a_ref_put() {
    for make in [
        (|log| Box::new(PerOpWal::new(log)) as Box<dyn WalStrategy>) as fn(Arc<BranchLog>) -> Box<dyn WalStrategy>,
        |log| Box::new(FlushOnFsyncWal::new(log)),
        |log| Box::new(PeriodicWal::new(log)),
    ] {
        let (w, home) = (World::new(), MemHome::new(1));
        let (cs, log) = w.front(&home);
        let wal = make(Arc::clone(&log));
        let entry = RefEntry { id: RefId::new_v7(5, [5; 10]), kind: RefKind::Branch, target: slicefs_traits::key::ObjectKey::example(5), created_at: 5, parent: None, props: Default::default() };
        wal.log_durable(&WalEntry::RefPut(entry.encode())).unwrap();
        drop((wal, log, cs));
        home.mem(BRANCH).crash(true);
        let (_cs, log) = w.front(&home);
        assert!(registry_of(&_cs, &log).get(&entry.id).is_some(), "the synced RefPut survives a torn tail");
    }
}

/// No-wal: an `Op` record queues nothing; a ref record is written and synced.
#[test]
fn without_ops_drops_ops_and_keeps_ref_records() {
    let (w, home) = (World::new(), MemHome::new(1));
    let (cs, log) = w.front(&home);
    let wal = PerOpWal::without_ops(Arc::clone(&log));
    wal.log_mutation(&WalEntry::Op { bytes: b"dropped".to_vec() }).unwrap();
    wal.flush_and_sync().unwrap();
    assert!(ops_of(&log).is_empty(), "an Op record queues nothing");
    let entry = RefEntry { id: RefId::new_v7(6, [6; 10]), kind: RefKind::Tag, target: slicefs_traits::key::ObjectKey::example(6), created_at: 6, parent: None, props: Default::default() };
    wal.log_durable(&WalEntry::RefPut(entry.encode())).unwrap();
    assert!(registry_of(&cs, &log).get(&entry.id).is_some());
}

/// A request logs in two steps (LOCK-04): `append` is a memory copy, so it
/// writes nothing, and `write_out` writes in LSN order.
#[test]
fn append_writes_nothing_and_write_out_writes_in_order() {
    let (w, home) = (World::new(), MemHome::new(1));
    let (_cs, log) = w.front(&home);
    let wal = PerOpWal::new(Arc::clone(&log));
    let a = wal.append(&WalEntry::Op { bytes: b"a".to_vec() }).unwrap();
    let b = wal.append(&WalEntry::Op { bytes: b"b".to_vec() }).unwrap();
    assert!(b > a);
    assert!(ops_of(&log).is_empty(), "append is memory only");
    wal.write_out(b).unwrap();
    wal.write_out(a).unwrap();
    wal.write_out(b).unwrap();
    assert_eq!(ops_of(&log), [b"a".to_vec(), b"b".to_vec()], "each record once, in LSN order");
}

/// Four threads log requests and write them out at once: the journal holds
/// every record once, and the records of one thread are in its own order.
#[test]
fn threads_that_log_at_once_write_every_record_once() {
    let (w, home) = (World::new(), MemHome::new(1));
    let (_cs, log) = w.front(&home);
    let wal = Arc::new(PerOpWal::new(Arc::clone(&log)));
    let threads: Vec<_> = (0..4u8)
        .map(|t| {
            let wal = Arc::clone(&wal);
            std::thread::spawn(move || {
                for i in 0..100u32 {
                    let mut bytes = vec![t];
                    bytes.extend_from_slice(&i.to_le_bytes());
                    wal.log_mutation(&WalEntry::Op { bytes }).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let got = ops_of(&log);
    assert_eq!(got.len(), 400);
    for t in 0..4u8 {
        let mine: Vec<u32> = got.iter().filter(|r| r[0] == t).map(|r| u32::from_le_bytes(r[1..5].try_into().unwrap())).collect();
        assert_eq!(mine, (0..100).collect::<Vec<_>>(), "thread {t}");
    }
}

/// PerOp: an operation record is in the journal right after `log_mutation`,
/// with no sync (a second reader of the journal sees it while the log is open,
/// as after a kill -9 of the daemon). A power loss takes it, as POSIX allows.
#[test]
fn an_op_record_reaches_the_journal_without_a_sync() {
    let (w, home) = (World::new(), MemHome::new(1));
    let (_cs, log) = w.front(&home);
    let wal = PerOpWal::new(Arc::clone(&log));
    wal.log_mutation(&WalEntry::Op { bytes: vec![7; 40] }).unwrap();
    assert_eq!(ops_of(&log), [vec![7; 40]], "the record is in the journal before any sync");
    drop((wal, log, _cs));
    home.mem(BRANCH).crash(true);
    let (_cs, log) = w.front(&home);
    assert!(ops_of(&log).is_empty(), "no sync made it durable, so a power loss takes it");
}

/// A failed write of a record fails the fsync until the next commit, which has
/// the state of that request in its tree (the cut is the way back), and then
/// both work again. A journal that is not broken goes on.
#[test]
fn a_failed_record_write_fails_the_fsync_until_a_commit() {
    let (w, home) = (World::new(), MemHome::new(1));
    let o = w.open(&home, WalConfig::PerOp);
    add_file(&o.meta, "kept");
    o.meta.commit().unwrap();
    home.mem(BRANCH).fail(Op::Append, ErrorKind::Io, false);
    o.meta.log_op(b"lost".to_vec());
    assert!(o.meta.flush_wal().is_err(), "the fsync fails after a failed record write");
    assert!(o.meta.flush_wal().is_err(), "and it goes on failing");
    add_file(&o.meta, "in the tree");
    o.meta.commit().unwrap();
    o.meta.flush_wal().expect("after the commit, fsync works again");
    o.meta.log_op(b"after".to_vec());
    o.meta.flush_wal().unwrap();
    assert_eq!(ops_of(&o.log), [b"after".to_vec()]);
    o.end();
}

/// One lock order in every path: append and write-out, fsync, and cut run at
/// once on one strategy. A watchdog fails the test if they do not end in 5 s.
#[test]
fn no_deadlock_between_append_cut_and_sync() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    type Job = Box<dyn Fn(&dyn WalStrategy, u32) + Send>;
    for config in configs() {
        let (w, home) = (World::new(), MemHome::new(1));
        let (_cs, log) = w.front(&home);
        let wal: Arc<dyn WalStrategy> = Arc::from(create_wal(config.clone(), log).unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let (done, finished) = std::sync::mpsc::channel::<&'static str>();
        let spawn = |name: &'static str, f: Job| {
            let (wal, stop, done) = (Arc::clone(&wal), Arc::clone(&stop), done.clone());
            std::thread::spawn(move || {
                let mut n = 0;
                while !stop.load(Ordering::Relaxed) {
                    f(&*wal, n);
                    n += 1;
                }
                let _ = done.send(name);
            })
        };
        let threads = vec![
            spawn("append", Box::new(|w, n| w.log_mutation(&WalEntry::Op { bytes: vec![n as u8; 16 * 1024] }).unwrap())),
            spawn("sync", Box::new(|w, _| w.flush_and_sync().unwrap())),
            spawn("cut", Box::new(|w, _| {
                w.cut().unwrap().unwrap();
            })),
        ];
        std::thread::sleep(Duration::from_millis(300));
        stop.store(true, Ordering::Relaxed);
        for _ in 0..threads.len() {
            finished.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("{config:?}: a WAL thread did not finish within 5 s (deadlock)"));
        }
        for t in threads {
            t.join().unwrap();
        }
    }
}

/// The timer of the periodic strategy writes and syncs the held records with
/// no fsync from the caller, and a drop stops the thread.
#[test]
fn timer_syncs_and_drop_stops_it() {
    use std::time::{Duration, Instant};
    let (w, home) = (World::new(), MemHome::new(1));
    let (cs, log) = w.front(&home);
    let wal = PeriodicWal::with_interval(Arc::clone(&log), Duration::from_millis(100)).unwrap();
    wal.log_mutation(&WalEntry::Op { bytes: vec![9; 100] }).unwrap();
    assert!(ops_of(&log).is_empty(), "a buffered strategy holds the record in RAM");
    let deadline = Instant::now() + Duration::from_secs(5);
    while ops_of(&log).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(ops_of(&log), [vec![9; 100]], "the timer wrote the record");
    // The thread holds the log, and a drop of the strategy ends it: the log is
    // then held by no thread but this one.
    drop(wal);
    assert_eq!(Arc::strong_count(&log), 1, "the timer thread ended with the strategy");
    // The record was synced, not only written.
    drop((log, cs));
    home.mem(BRANCH).crash(true);
    let (_cs, log) = w.front(&home);
    assert_eq!(ops_of(&log), [vec![9; 100]], "the timer synced the record");
}

/// The collector follows the head record: the head commit, the tree, and the
/// commit of each ref of the registry stay, also when the head moved on; an
/// object that no head names goes.
#[test]
fn a_head_keeps_its_commit_tree_and_ref_targets_through_collect() {
    use metadata::refs::SliceRefs;
    use storage_engine::{collect, CollectOptions};
    let (w, home) = (World::new(), MemHome::new(1));
    let o = w.open(&home, WalConfig::PerOp);
    add_file(&o.meta, "first");
    o.meta.commit().unwrap();
    let first = o.meta.head_commit().unwrap();
    let id = RefId::new_v7(1_000, [4; 10]);
    o.meta
        .put_ref(RefEntry { id, kind: RefKind::Tag, target: first, created_at: 1, parent: None, props: Default::default() })
        .unwrap();
    add_file(&o.meta, "second");
    o.meta.commit().unwrap();
    let second = o.meta.head_commit().unwrap();
    assert_ne!(first, second);
    // An object that no head names.
    let loose = o.cs.put(&[0xAB; 3000]).unwrap();
    o.cs.sync().unwrap();
    o.end();

    let store = Store::new(w.mem.clone(), w.mem.clone(), w.scratch());
    let opts = CollectOptions { grace: std::time::Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
    collect(&store, &SliceRefs, &opts).unwrap();

    let o = w.open(&home, WalConfig::PerOp);
    assert!(o.cs.read(&loose).is_err(), "an object that no head names is collected");
    // The head commit and the commit of the ref read, with their trees.
    for (commit, files) in [(second, vec!["first", "second"]), (first, vec!["first"])] {
        let tree = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&o.cs)), &commit).unwrap().tree;
        let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&o.cs))));
        let meta = DictMetadataStore::load_from_root(io, &tree).unwrap();
        assert_eq!(names(&meta), files);
    }
    o.end();
}

/// INT-06: a call of the journal runs with no `Rank::Store` lock held. A
/// request that logs under a store lock is a bug, and the debug build says so.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "lock rank violation")]
fn a_journal_call_under_a_store_lock_panics() {
    use chunk_store::sync::{Mutex as RankedMutex, Rank};
    let (w, home) = (World::new(), MemHome::new(1));
    let (_cs, log) = w.front(&home);
    let wal = PerOpWal::new(log);
    let store_lock = RankedMutex::new(Rank::Store, ());
    let _held = store_lock.lock();
    let _ = wal.log_mutation(&WalEntry::Op { bytes: vec![1] });
}
