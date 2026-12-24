//! Findings of the review that no property of the suite shows.

pub mod common;

use common::{DirWorld, Dirs, NoPlace, new_world, wait_parked, world};
use lab_facade::{
    Candidate, CrashModel, ErrorKind, Exec, Fault, FaultRule, HeadRecord, ObjId, OpenMode, PutCond,
    Rng, SeededSource, Session, Source, Space, Version, World, WorldSpec, put_all,
};
use lab_proto_b::{ProtoB, Sizes};
use std::sync::{Arc, Barrier};

const MODELS: [CrashModel; 2] = [CrashModel::DirtyWindow, CrashModel::AckDurable];

fn objects(seed: u64, n: usize) -> Vec<Vec<u8>> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|i| {
            let mut d = vec![0; 700 + i];
            rng.fill(&mut d);
            d
        })
        .collect()
}

fn ids(objects: &[Vec<u8>]) -> Vec<ObjId> {
    let mut ids: Vec<ObjId> = objects.iter().map(|d| ObjId::of(d)).collect();
    ids.sort();
    ids
}

fn open(world: &Arc<dyn World>) -> Arc<dyn Session> {
    ProtoB::default().open(world, OpenMode::Writer).unwrap()
}

fn put(s: &dyn Session, objects: &[Vec<u8>]) {
    let items: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
    put_all(s, &items, &mut Vec::new()).unwrap();
}

fn found(s: &dyn Session, objects: &[Vec<u8>]) -> usize {
    let ids: Vec<ObjId> = objects.iter().map(|d| ObjId::of(d)).collect();
    let mut n = 0;
    s.get(&ids, Exec::Auto, &mut |i, d| {
        if let Some(d) = d {
            assert_eq!(d, objects[i]);
            n += 1;
        }
        Ok(())
    })
    .unwrap();
    n
}

fn version(s: &dyn Session) -> Option<Version> {
    s.head().unwrap().map(|(_, v)| v)
}

fn head(number: u64) -> HeadRecord {
    HeadRecord {
        number,
        root: None,
        payload: Vec::new(),
    }
}

fn commit(s: &dyn Session, number: u64) {
    s.commit(version(s).as_ref(), &head(number)).unwrap();
}

fn gc(s: &dyn Session, live: &[Vec<u8>]) {
    let t = s.gc_begin().unwrap();
    s.gc_feed(t, &ids(live)).unwrap();
    s.gc_finish(t, Exec::Auto).unwrap();
}

fn fails(world: &Arc<dyn World>, space: Space, op: &'static str, fault: Fault, times: u32) {
    let rule = FaultRule {
        space,
        op,
        fault,
        skip: 0,
        times,
    };
    world.faults().unwrap().inject(rule).unwrap();
}

/// B6. A late pack has no sync. A GC makes it known, and then a put hits it.
#[test]
fn a_hit_on_a_late_pack_is_durable_after_the_commit() {
    for model in MODELS {
        let world = new_world(model);
        let late = objects(3, 4);
        let old = open(&world);
        put(&*old, &late);
        let f = world.faults().unwrap();
        f.hold(Space::Blob, "put", true).unwrap();
        let new = std::thread::scope(|sc| {
            let b = sc.spawn(|| old.barrier());
            wait_parked(f, Space::Blob, "put", 1);
            let new = open(&world);
            commit(&*new, 1);
            // Its own sync fails, so the pack is lost at the crash. The fault
            // is there before the put goes on.
            if model == CrashModel::DirtyWindow {
                fails(&world, Space::Blob, "sync", Fault::SyncFails, 1);
            }
            f.hold(Space::Blob, "put", false).unwrap();
            let _ = b.join().unwrap();
            f.clear();
            new
        });
        new.gc_begin().unwrap();
        assert_eq!(found(&*new, &late), 4, "the GC found the late pack");
        put(&*new, &late);
        // The note of the failed sync stops this session, so nothing counts as
        // saved. The caller opens again.
        let r = new.commit(version(&*new).as_ref(), &head(2));
        drop(new);
        if model == CrashModel::DirtyWindow {
            assert_eq!(r.unwrap_err().kind, ErrorKind::Io);
            let s = open(&world);
            put(&*s, &late);
            commit(&*s, 2);
        } else {
            r.unwrap();
        }
        world.crash();
        assert_eq!(found(&*open(&world), &late), 4, "{model:?}");
    }
}

/// The same, when the next session finds the late pack at its open and the
/// session before it committed.
#[test]
fn a_late_pack_of_an_older_epoch_gives_no_hit_to_the_session_after() {
    let world = new_world(CrashModel::DirtyWindow);
    let late = objects(3, 4);
    let old = open(&world);
    put(&*old, &late);
    let f = world.faults().unwrap();
    f.hold(Space::Blob, "put", true).unwrap();
    std::thread::scope(|sc| {
        let b = sc.spawn(|| old.barrier());
        wait_parked(f, Space::Blob, "put", 1);
        let new = open(&world);
        commit(&*new, 1);
        fails(&world, Space::Blob, "sync", Fault::SyncFails, 1);
        f.hold(Space::Blob, "put", false).unwrap();
        b.join().unwrap().unwrap_err();
        f.clear();
    });
    let s = open(&world);
    put(&*s, &late);
    commit(&*s, 2);
    drop(s);
    world.crash();
    assert_eq!(found(&*open(&world), &late), 4);
}

/// W1 and B7. A damaged pack stops no open and no GC. What it held is
/// Corrupt and not "does not exist". When nobody needs it, a GC removes it.
#[test]
fn a_damaged_pack_stops_nothing() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    let (first, second, new) = (objects(1, 3), objects(2, 3), objects(3, 3));
    put(&*s, &first);
    commit(&*s, 1);
    put(&*s, &second);
    commit(&*s, 2);
    drop(s);
    let f = world.faults().unwrap();
    let pack = f.names(Space::Blob).remove(0);
    let blobs = world.blobs().unwrap();
    let (len, _) = blobs.head(&pack).unwrap().unwrap();
    f.damage(Space::Blob, &pack, len - 1).unwrap();
    let s = open(&world);
    assert_eq!(found(&*s, &second), 3);
    let one = [ObjId::of(&first[0])];
    let e = s.get(&one, Exec::Auto, &mut |_, _| Ok(())).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Corrupt);
    put(&*s, &new);
    commit(&*s, 3);
    gc(&*s, &[first.clone(), second.clone(), new.clone()].concat());
    assert!(f.names(Space::Blob).contains(&pack), "it is needed");
    put(&*s, &first);
    commit(&*s, 4);
    gc(&*s, &[first.clone(), second.clone(), new.clone()].concat());
    assert!(!f.names(Space::Blob).contains(&pack), "nobody needs it");
    assert_eq!(found(&*s, &[first, second, new].concat()), 9);
    assert_eq!(found(&*s, &objects(9, 1)), 0);
}

/// W1. The read of a table gives Transient a few times.
#[test]
fn a_short_fault_does_not_stop_the_open() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    put(&*s, &objects(1, 3));
    commit(&*s, 1);
    drop(s);
    for op in ["get_range", "list"] {
        fails(&world, Space::Blob, op, Fault::Transient, 2);
        assert_eq!(found(&*open(&world), &objects(1, 3)), 3);
    }
}

/// W1. An open that fails for a damaged log does not stop the live writer.
#[test]
fn an_open_that_fails_early_leaves_the_writer_alone() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    s.log_append(b"record").unwrap();
    let f = world.faults().unwrap();
    let name = f.names(Space::Log).remove(0);
    f.damage(Space::Log, &name, 3).unwrap();
    let e = ProtoB::default().open(&world, OpenMode::Writer).err();
    assert_eq!(e.unwrap().kind, ErrorKind::Corrupt);
    put(&*s, &objects(1, 1));
    commit(&*s, 1);
}

/// W3. After Ambiguous the caller reads the head. What it sees stays.
#[test]
fn the_head_that_is_seen_after_ambiguous_survives_a_crash() {
    let world = new_world(CrashModel::DirtyWindow);
    let s = open(&world);
    put(&*s, &objects(1, 3));
    fails(&world, Space::Ref, "sync", Fault::Transient, 1);
    let e = s.commit(None, &head(1)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Ambiguous);
    assert_eq!(s.head().unwrap().unwrap().0, head(1));
    drop(s);
    world.crash();
    let s = open(&world);
    assert_eq!(s.head().unwrap().unwrap().0, head(1));
    assert_eq!(found(&*s, &objects(1, 3)), 3);
}

/// W7. An upload that could not be dropped goes at the next GC.
#[test]
fn a_gc_drops_the_uploads_that_stayed() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    fails(&world, Space::Blob, "upload_part", Fault::NoSpace, 1);
    fails(&world, Space::Blob, "upload_abort", Fault::Transient, 1);
    let e = s.write_stream(&mut SeededSource::new(1, 1 << 20));
    assert_eq!(e.unwrap_err().kind, ErrorKind::NoSpace);
    let count = || {
        let blobs = world.blobs().unwrap();
        blobs.uploads(None, 10).unwrap().items.len()
    };
    assert_eq!(count(), 1);
    gc(&*s, &[]);
    assert_eq!(count(), 0);
}

/// W8. A `gc_feed` that failed can be made again with the same ids.
#[test]
fn a_gc_feed_can_be_made_again() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    let (live, dead) = (objects(1, 4), objects(2, 4));
    put(&*s, &live);
    put(&*s, &dead);
    commit(&*s, 1);
    let mut feed: Vec<ObjId> = (0..6000u32).map(|i| ObjId::of(&i.to_le_bytes())).collect();
    feed.extend(ids(&live));
    feed.sort();
    let t = s.gc_begin().unwrap();
    fails(&world, Space::Local, "write_at", Fault::NoSpace, 1);
    let mut failed = 0;
    for part in feed.chunks(1000) {
        if s.gc_feed(t, part).is_err() {
            failed += 1;
            s.gc_feed(t, part).unwrap();
        }
    }
    assert_eq!(failed, 1);
    s.gc_finish(t, Exec::Auto).unwrap();
    assert_eq!((found(&*s, &live), found(&*s, &dead)), (4, 0));
}

/// A pin ends only at a commit that started after the call. The GC that runs
/// keeps what was pinned at its start.
#[test]
fn a_commit_beside_a_gc_takes_no_pin_from_it() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    let (put_before, live) = (objects(1, 4), objects(2, 4));
    put(&*s, &live);
    commit(&*s, 1);
    put(&*s, &put_before);
    let t = s.gc_begin().unwrap();
    // This head needs the objects, and the live set is of the head before.
    commit(&*s, 2);
    s.gc_feed(t, &ids(&live)).unwrap();
    s.gc_finish(t, Exec::Auto).unwrap();
    assert_eq!(found(&*s, &put_before), 4);
    gc(&*s, &live);
    assert_eq!(found(&*s, &put_before), 0, "the pin ended");
}

/// Many commits, GCs and failed commits: the pins still end.
#[test]
fn the_rounds_of_pins_have_a_limit() {
    let sizes = Sizes {
        pin_entries: 16,
        ..Sizes::default()
    };
    let world = new_world(CrashModel::AckDurable);
    let s = ProtoB { sizes }.open(&world, OpenMode::Writer).unwrap();
    commit(&*s, 1);
    let old = version(&*s);
    commit(&*s, 2);
    for i in 0..40 {
        put(&*s, &objects(100 + i, 3));
        s.commit(old.as_ref(), &head(9)).unwrap_err();
        gc(&*s, &[]);
        assert_eq!(found(&*s, &objects(100, 3)), 3);
    }
    commit(&*s, 3);
    commit(&*s, 4);
    gc(&*s, &[]);
    for i in 0..40 {
        assert_eq!(found(&*s, &objects(100 + i, 3)), 0);
    }
}

/// A host with no local space and no directory opens too.
#[test]
fn a_store_opens_with_no_local_space() {
    let spec = WorldSpec {
        model: CrashModel::AckDurable,
        payload_on_disk: false,
        seed: 5,
    };
    let dirs = Dirs::new("no-local");
    let in_dir = DirWorld::over(world(&spec), dirs.next());
    let nowhere: Arc<dyn World> = Arc::new(NoPlace(in_dir.clone()));
    for w in [in_dir, nowhere] {
        let s = open(&w);
        put(&*s, &objects(1, 4));
        s.log_append(b"record").unwrap();
        commit(&*s, version(&*s).map_or(1, |_| 2));
        gc(&*s, &objects(1, 4));
        assert_eq!(found(&*s, &objects(1, 4)), 4);
    }
}

/// B5. The older one of two openers does not get a session that cannot work.
#[test]
fn an_open_that_a_newer_one_overtook_gives_a_conflict() {
    let world = new_world(CrashModel::AckDurable);
    drop(open(&world));
    let f = world.faults().unwrap();
    f.hold(Space::Log, "append", true).unwrap();
    let opened: Vec<_> = std::thread::scope(|sc| {
        let start = |n| {
            let t = sc.spawn(|| ProtoB::default().open(&world, OpenMode::Writer));
            wait_parked(f, Space::Log, "append", n);
            t
        };
        let both = [start(1), start(2)];
        f.hold(Space::Log, "append", false).unwrap();
        both.map(|t| t.join().unwrap()).into_iter().collect()
    });
    let old = opened[0].as_ref().err().map(|e| e.kind);
    assert_eq!(old, Some(ErrorKind::CasConflict));
    let new = opened[1].as_ref().unwrap();
    new.log_append(b"record").unwrap();
    commit(&**new, 1);
}

/// A source that stops in the middle until the test goes on.
struct Stops<'a>(SeededSource, &'a Barrier);

impl Source for Stops<'_> {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> lab_facade::Result<()> {
        if off == 1 << 20 {
            self.1.wait();
            self.1.wait();
        }
        self.0.read_at(off, buf)
    }
}

/// A commit that started while a stream was running does not end its pins.
#[test]
fn a_commit_beside_a_stream_does_not_end_its_pins() {
    const LEN: u64 = 2 << 20;
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    let first = s.write_stream(&mut SeededSource::new(7, LEN)).unwrap();
    commit(&*s, 1);
    let at = Barrier::new(2);
    let again = std::thread::scope(|sc| {
        let t = sc.spawn(|| s.write_stream(&mut Stops(SeededSource::new(7, LEN), &at)));
        at.wait();
        // It has hit the first leaves.
        commit(&*s, 2);
        at.wait();
        t.join().unwrap().unwrap()
    });
    assert_eq!(again, first);
    gc(&*s, &[]);
    let mut buf = vec![0; LEN as usize];
    assert_eq!(s.read_stream(&again, 0, &mut buf).unwrap(), LEN as usize);
    // The next commit ends them.
    commit(&*s, 3);
    gc(&*s, &[]);
    assert!(s.read_stream(&again, 0, &mut buf).is_err());
}

/// A stream ends after a commit. The mark of that commit is not for its pack.
#[test]
fn a_commit_says_nothing_of_a_stream_that_ends_later() {
    let world = new_world(CrashModel::DirtyWindow);
    let source = || SeededSource::new(7, 1 << 20);
    let s = open(&world);
    let f = world.faults().unwrap();
    f.hold(Space::Blob, "upload_complete", true).unwrap();
    std::thread::scope(|sc| {
        let t = sc.spawn(|| s.write_stream(&mut source()));
        wait_parked(f, Space::Blob, "upload_complete", 1);
        put(&*s, &objects(1, 3));
        commit(&*s, 1);
        f.hold(Space::Blob, "upload_complete", false).unwrap();
        t.join().unwrap().unwrap();
    });
    fails(&world, Space::Blob, "sync", Fault::SyncFails, 1);
    s.barrier().unwrap_err();
    f.clear();
    drop(s);
    let s = open(&world);
    let stream = s.write_stream(&mut source()).unwrap();
    commit(&*s, 2);
    drop(s);
    world.crash();
    let mut buf = vec![0; 1 << 20];
    let n = open(&world).read_stream(&stream, 0, &mut buf).unwrap();
    assert_eq!(n, 1 << 20);
}

/// Keeps the first half of each pack.
fn cut_packs(world: &Arc<dyn World>) {
    let blobs = world.blobs().unwrap();
    for name in world.faults().unwrap().names(Space::Blob) {
        let (len, _) = blobs.head(&name).unwrap().unwrap();
        let mut half = vec![0; len as usize / 2];
        blobs.get_range(&name, 0, &mut half).unwrap();
        blobs.put(&name, &half, PutCond::Always).unwrap();
    }
    blobs.sync().unwrap();
}

/// N1, and a bit more: no head needs the object yet, only a log record.
#[test]
fn a_pack_that_a_barrier_saved_is_never_dropped() {
    for model in MODELS {
        let world = new_world(model);
        let s = open(&world);
        put(&*s, &objects(1, 3));
        s.barrier().unwrap();
        s.log_append(b"names the objects").unwrap();
        s.fsync().unwrap();
        drop(s);
        world.crash();
        cut_packs(&world);
        // The open after the next one has the mark from the head.
        for _ in 0..2 {
            let s = open(&world);
            let one = [ObjId::of(&objects(1, 1)[0])];
            let e = s.get(&one, Exec::Auto, &mut |_, _| Ok(())).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Corrupt, "{model:?}");
        }
    }
}

/// N8. TimedOut changed nothing, so it stops no open.
#[test]
fn a_timeout_at_a_removal_does_not_stop_the_open() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world);
    put(&*s, &objects(1, 3));
    put(&*s, &objects(2, 3));
    commit(&*s, 1);
    let t = s.gc_begin().unwrap();
    s.gc_feed(t, &ids(&objects(1, 3))).unwrap();
    fails(&world, Space::Blob, "delete", Fault::TimedOut, 2);
    assert!(s.gc_finish(t, Exec::Auto).is_err());
    drop(s);
    let s = open(&world);
    assert_eq!(found(&*s, &objects(1, 3)), 3);
    for op in ["get_range", "list"] {
        fails(&world, Space::Blob, op, Fault::TimedOut, 1);
        assert_eq!(found(&*open(&world), &objects(1, 3)), 3);
    }
}

/// N9. An old writer does not give an old list.
#[test]
fn a_scan_of_an_old_writer_gives_a_conflict() {
    let world = new_world(CrashModel::AckDurable);
    let old = open(&world);
    assert!(old.scan(None, 10).unwrap().items.is_empty());
    let new = open(&world);
    put(&*new, &objects(1, 4));
    commit(&*new, 1);
    let e = old.scan(None, 10).unwrap_err();
    assert_eq!(e.kind, ErrorKind::CasConflict);
}

/// N5. Also when the next session asks for nothing.
#[test]
fn a_commit_saves_what_a_failed_sync_lost() {
    let world = new_world(CrashModel::DirtyWindow);
    let s = open(&world);
    put(&*s, &objects(1, 4));
    fails(&world, Space::Blob, "sync", Fault::SyncFails, 1);
    s.barrier().unwrap_err();
    drop(s);
    let s = open(&world);
    commit(&*s, 1);
    // The copies are sound, and the old pack goes at a GC.
    gc(&*s, &objects(1, 4));
    assert_eq!(world.faults().unwrap().names(Space::Blob).len(), 1);
    drop(s);
    world.crash();
    assert_eq!(found(&*open(&world), &objects(1, 4)), 4);
}

/// A failed sync of an older session stops the new one. The next one is good.
#[test]
fn a_note_of_a_failed_sync_stops_the_other_session() {
    let world = new_world(CrashModel::DirtyWindow);
    let old = open(&world);
    put(&*old, &objects(1, 4));
    let f = world.faults().unwrap();
    f.hold(Space::Blob, "sync", true).unwrap();
    let new = std::thread::scope(|sc| {
        let b = sc.spawn(|| old.barrier());
        wait_parked(f, Space::Blob, "sync", 1);
        let new = open(&world);
        put(&*new, &objects(2, 4));
        fails(&world, Space::Blob, "sync", Fault::SyncFails, 1);
        f.hold(Space::Blob, "sync", false).unwrap();
        b.join().unwrap().unwrap_err();
        f.clear();
        new
    });
    assert_eq!(new.barrier().unwrap_err().kind, ErrorKind::Io);
    assert_eq!(new.commit(None, &head(1)).unwrap_err().kind, ErrorKind::Io);
    drop(new);
    let s = open(&world);
    put(&*s, &objects(2, 4));
    commit(&*s, 1);
    drop(s);
    world.crash();
    assert_eq!(found(&*open(&world), &objects(2, 4)), 4);
}
