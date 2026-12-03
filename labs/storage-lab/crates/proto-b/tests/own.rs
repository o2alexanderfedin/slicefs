//! Tests of what design B says of itself and the suite does not check.

mod common;

use common::new_world;
use lab_facade::{
    Candidate, CrashModel, ErrorKind, Exec, Fault, FaultRule, Faults, HeadRecord, ObjId, OpenMode,
    Rng, SeededSource, Session, Space, World, put_all,
};
use lab_proto_b::ProtoB;
use std::sync::Arc;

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

fn open(world: &Arc<dyn World>, mode: OpenMode) -> Arc<dyn Session> {
    ProtoB::default().open(world, mode).unwrap()
}

fn put(s: &dyn Session, objects: &[Vec<u8>]) {
    let items: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
    put_all(s, &items, &mut Vec::new()).unwrap();
}

/// How many of the objects are there, with the right bytes.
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

fn commit(s: &dyn Session, number: u64) {
    let version = s.head().unwrap().map(|(_, v)| v);
    let head = HeadRecord {
        number,
        root: None,
        payload: Vec::new(),
    };
    s.commit(version.as_ref(), &head).unwrap();
}

fn gc(s: &dyn Session, live: &[Vec<u8>]) -> lab_facade::Result<()> {
    let t = s.gc_begin()?;
    s.gc_feed(t, &ids(live))?;
    s.gc_finish(t, Exec::Auto).map(drop)
}

fn faults(world: &Arc<dyn World>) -> &dyn Faults {
    world.faults().unwrap()
}

fn wait_parked(f: &dyn Faults, space: Space, op: &'static str) {
    while f.parked(space, op) == 0 {
        std::thread::yield_now();
    }
}

/// An older writer is about to remove a pack. A new writer opens, and it puts
/// an object that is in this pack. The object must not go.
#[test]
fn a_gc_of_an_older_writer_takes_nothing_from_the_new_one() {
    for model in MODELS {
        let world = new_world(model);
        let (live, dead) = (objects(1, 5), objects(2, 5));
        let old = open(&world, OpenMode::Writer);
        put(&*old, &live);
        put(&*old, &dead);
        commit(&*old, 1);
        let f = faults(&world);
        f.hold(Space::Blob, "delete", true).unwrap();
        let new = std::thread::scope(|sc| {
            let g = sc.spawn(|| gc(&*old, &live));
            wait_parked(f, Space::Blob, "delete");
            // The new writer removes the doomed pack too, so it parks there.
            let o = sc.spawn(|| open(&world, OpenMode::Writer));
            while f.parked(Space::Blob, "delete") < 2 {
                std::thread::yield_now();
            }
            f.hold(Space::Blob, "delete", false).unwrap();
            let new = o.join().unwrap();
            // The old one removed what the durable head names. That is fine.
            g.join().unwrap().unwrap();
            new
        });
        assert_eq!(found(&*new, &dead), 0);
        assert_eq!(found(&*new, &live), 5);
        put(&*new, &dead);
        commit(&*new, 2);
        drop(new);
        world.crash();
        let s = open(&world, OpenMode::Writer);
        assert_eq!(found(&*s, &dead), 5, "{model:?}");
        assert_eq!(found(&*s, &live), 5, "{model:?}");
    }
}

/// The older writer is stopped before the head names the pack. Then the new
/// writer owns the store, and the older GC removes nothing.
#[test]
fn a_gc_that_lost_its_epoch_removes_nothing() {
    for model in MODELS {
        let world = new_world(model);
        let (live, dead) = (objects(1, 5), objects(2, 5));
        let old = open(&world, OpenMode::Writer);
        put(&*old, &live);
        put(&*old, &dead);
        commit(&*old, 1);
        let f = faults(&world);
        // The copies of the live objects go out with this call.
        f.hold(Space::Blob, "put", true).unwrap();
        let new = std::thread::scope(|sc| {
            let g = sc.spawn(|| gc(&*old, &live));
            wait_parked(f, Space::Blob, "put");
            let new = open(&world, OpenMode::Writer);
            assert_eq!(found(&*new, &dead), 5, "they are not doomed yet");
            f.hold(Space::Blob, "put", false).unwrap();
            let e = g.join().unwrap().unwrap_err();
            assert_eq!(e.kind, ErrorKind::CasConflict);
            new
        });
        assert_eq!(found(&*new, &dead), 5);
        assert_eq!(found(&*new, &live), 5);
        // The copies came late. The next GC finds them and leaves one of each.
        gc(&*new, &live).unwrap();
        assert_eq!(found(&*new, &dead), 0);
        drop(new);
        world.crash();
        let s = open(&world, OpenMode::Writer);
        assert_eq!(found(&*s, &live), 5);
        assert_eq!(found(&*s, &dead), 0);
    }
}

/// A pack of an older writer comes after the new writer opened.
#[test]
fn a_late_pack_changes_nothing_and_the_next_gc_removes_it() {
    for model in MODELS {
        let world = new_world(model);
        let late = objects(3, 4);
        let old = open(&world, OpenMode::Writer);
        put(&*old, &late);
        let f = faults(&world);
        f.hold(Space::Blob, "put", true).unwrap();
        let new = std::thread::scope(|sc| {
            let b = sc.spawn(|| old.barrier());
            wait_parked(f, Space::Blob, "put");
            let new = open(&world, OpenMode::Writer);
            f.hold(Space::Blob, "put", false).unwrap();
            b.join().unwrap().unwrap();
            new
        });
        assert_eq!(found(&*new, &late), 0);
        assert_eq!(f.names(Space::Blob).len(), 1);
        gc(&*new, &[]).unwrap();
        assert_eq!(f.names(Space::Blob).len(), 0);
    }
}

/// A crash comes after the head names the pack and before the blob goes.
#[test]
fn the_next_open_removes_a_doomed_pack() {
    for model in MODELS {
        let world = new_world(model);
        let (live, dead) = (objects(1, 5), objects(2, 5));
        let s = open(&world, OpenMode::Writer);
        put(&*s, &live);
        put(&*s, &dead);
        commit(&*s, 1);
        let f = faults(&world);
        let rule = FaultRule {
            space: Space::Blob,
            op: "delete",
            fault: Fault::Transient,
            skip: 0,
            times: 1,
        };
        f.inject(rule).unwrap();
        gc(&*s, &live).unwrap_err();
        drop(s);
        world.crash();
        assert_eq!(f.names(Space::Blob).len(), 2);
        let r = open(&world, OpenMode::Reader);
        assert_eq!((found(&*r, &live), found(&*r, &dead)), (5, 0));
        assert_eq!(f.names(Space::Blob).len(), 2, "a Reader removes nothing");
        let s = open(&world, OpenMode::Writer);
        assert_eq!((found(&*s, &live), found(&*s, &dead)), (5, 0));
        assert_eq!(f.names(Space::Blob).len(), 1);
    }
}

/// A Reader sees the objects of a new head, and objects that a GC moved.
#[test]
fn a_reader_follows_the_writer() {
    for model in MODELS {
        let world = new_world(model);
        let (first, dead, second) = (objects(1, 5), objects(2, 5), objects(3, 5));
        let w = open(&world, OpenMode::Writer);
        put(&*w, &first);
        put(&*w, &dead);
        commit(&*w, 1);
        let r = open(&world, OpenMode::Reader);
        assert_eq!(found(&*r, &first), 5);
        put(&*w, &second);
        commit(&*w, 2);
        assert_eq!(r.head().unwrap().unwrap().0.number, 2);
        assert_eq!(found(&*r, &second), 5);
        let live = [first.clone(), second.clone()].concat();
        gc(&*w, &live).unwrap();
        assert_eq!(found(&*r, &first), 5);
        assert_eq!(found(&*r, &second), 5);
        assert_eq!(found(&*r, &dead), 0);
        let e = r.put(&[b"x"], &mut Vec::new()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
    }
}

/// Each commit makes a small pack. A GC makes few packs of them.
#[test]
fn a_gc_merges_small_packs() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world, OpenMode::Writer);
    let all = objects(4, 40);
    for (i, d) in all.iter().enumerate() {
        put(&*s, std::slice::from_ref(d));
        commit(&*s, i as u64 + 1);
    }
    let f = faults(&world);
    assert_eq!(f.names(Space::Blob).len(), 40);
    gc(&*s, &all).unwrap();
    assert_eq!(f.names(Space::Blob).len(), 1);
    assert_eq!(found(&*s, &all), 40);
    drop(s);
    world.crash();
    assert_eq!(found(&*open(&world, OpenMode::Writer), &all), 40);
}

/// A wrong record stops no GC, and it is never copied.
#[test]
fn a_gc_keeps_the_pack_of_a_wrong_record() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world, OpenMode::Writer);
    let (live, dead) = (objects(1, 3), objects(2, 3));
    put(&*s, &live);
    put(&*s, &dead);
    commit(&*s, 1);
    let f = faults(&world);
    let pack = f.names(Space::Blob).remove(0);
    // A byte of the first record.
    f.damage(Space::Blob, &pack, 100).unwrap();
    gc(&*s, &live).unwrap();
    assert!(f.names(Space::Blob).contains(&pack));
    assert_eq!(found(&*s, &live[1..]), 2);
    assert_eq!(found(&*s, &dead), 0);
    let e = s
        .get(&[ObjId::of(&live[0])], Exec::Auto, &mut |_, _| Ok(()))
        .unwrap_err();
    assert_eq!(e.kind, ErrorKind::Corrupt);
}

/// A long stream goes out as parts and leaves no scratch file and no upload.
/// `seq` numbers of packs are never used two times.
#[test]
fn a_stream_is_one_upload_for_each_pack() {
    let world = new_world(CrashModel::AckDurable);
    let s = open(&world, OpenMode::Writer);
    let r = s.write_stream(&mut SeededSource::new(1, 20 << 20)).unwrap();
    let seen = world.faults().unwrap().ops_seen();
    let count = |op| {
        let found = seen
            .iter()
            .find(|(space, o, _)| (*space, *o) == (Space::Blob, op));
        found.map_or(0, |(_, _, n)| *n)
    };
    assert_eq!(count("upload_begin"), 1);
    assert_eq!(count("upload_part"), 3);
    assert_eq!(count("put"), 0);
    let mut buf = vec![0; 1000];
    assert_eq!(s.read_stream(&r, (20 << 20) - 500, &mut buf).unwrap(), 500);
    let blobs = world.blobs().unwrap();
    assert!(blobs.uploads(None, 10).unwrap().items.is_empty());
}
