//! Calls that run at the same time.

pub mod common;

use common::{new_world, wait_parked};
use lab_facade::{
    Candidate, CrashModel, Exec, HeadRecord, ObjId, OpenMode, Rng, SeededSource, Session, Source,
    Space, put_all,
};
use lab_proto_b::{ProtoB, Sizes};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Very small packs, so that a put seals.
const SMALL: ProtoB = ProtoB {
    sizes: Sizes {
        pack_bytes: 2 << 10,
        index_entries: 20,
        pin_entries: 10,
        part_bytes: 8 << 20,
        stream_pack_bytes: 100 << 10,
        small_stream: 20 << 10,
    },
};

/// The length of the stream that stays.
const LEN: usize = 150_000;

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
    objects.iter().map(|d| ObjId::of(d)).collect()
}

fn put(s: &dyn Session, objects: &[Vec<u8>]) {
    let items: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
    put_all(s, &items, &mut Vec::new()).unwrap();
}

/// Every object must be there with its bytes.
fn all_there(s: &dyn Session, objects: &[Vec<u8>]) {
    s.get(&ids(objects), Exec::Auto, &mut |i, d| {
        assert!(d == Some(&objects[i][..]), "object {i}");
        Ok(())
    })
    .unwrap();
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

/// A put found an object before `gc_begin`, and it still runs. `gc_begin`
/// waits for it, because the put pinned nothing.
#[test]
fn gc_begin_waits_for_a_put_that_runs() {
    let world = new_world(CrashModel::AckDurable);
    let s = SMALL.open(&world, OpenMode::Writer).unwrap();
    let hit = objects(1, 2);
    put(&*s, &hit);
    commit(&*s, 1);
    let f = world.faults().unwrap();
    f.hold(Space::Blob, "put", true).unwrap();
    let begun = AtomicBool::new(false);
    std::thread::scope(|sc| {
        // The new objects fill packs, so the put parks after it found the hit.
        let p = sc.spawn(|| put(&*s, &[hit.clone(), objects(2, 6)].concat()));
        wait_parked(f, Space::Blob, "put", 1);
        let g = sc.spawn(|| {
            s.gc_begin().unwrap();
            begun.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(100));
        let early = begun.load(Ordering::SeqCst);
        f.hold(Space::Blob, "put", false).unwrap();
        p.join().unwrap();
        g.join().unwrap();
        assert!(!early, "gc_begin did not wait");
    });
}

/// Puts, streams, commits, reads and GCs at one time. No live object goes and
/// nothing stops for good.
#[test]
fn everything_at_one_time_loses_no_live_object() {
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        let world = new_world(model);
        let s = SMALL.open(&world, OpenMode::Writer).unwrap();
        let live = objects(1, 30);
        put(&*s, &live);
        let source = |seed, len| SeededSource::new(seed, len);
        let stream = s.write_stream(&mut source(7, LEN as u64)).unwrap();
        let mut keep = ids(&live);
        s.stream_objects(&stream, &mut |id| {
            keep.push(*id);
            Ok(())
        })
        .unwrap();
        keep.sort();
        commit(&*s, 1);
        let stop = AtomicBool::new(false);
        std::thread::scope(|sc| {
            let (s, live, stop) = (&*s, &live, &stop);
            for t in 0..3u64 {
                sc.spawn(move || {
                    let mut n = 0;
                    while !stop.load(Ordering::SeqCst) {
                        n += 1;
                        // Garbage, and live objects again.
                        put(s, &objects(100_000 * (t + 1) + n, 3));
                        put(s, &live[(n as usize % 20)..][..5]);
                        all_there(s, live);
                    }
                });
            }
            sc.spawn(move || {
                let mut n = 1;
                while !stop.load(Ordering::SeqCst) {
                    n += 1;
                    commit(s, n);
                    let again = s.write_stream(&mut source(7, LEN as u64)).unwrap();
                    assert_eq!(again, stream);
                    // It ends beside a GC. No commit came after it, so it is there.
                    let new = s.write_stream(&mut source(100 + n, 40_000)).unwrap();
                    let (mut got, mut want) = (vec![0; 40_000], vec![0; 40_000]);
                    std::thread::sleep(Duration::from_millis(3));
                    assert_eq!(s.read_stream(&new, 0, &mut got).unwrap(), 40_000);
                    source(100 + n, 40_000).read_at(0, &mut want).unwrap();
                    assert!(got == want);
                }
            });
            for _ in 0..15 {
                let t = s.gc_begin().unwrap();
                for part in keep.chunks(7) {
                    s.gc_feed(t, part).unwrap();
                }
                s.gc_finish(t, Exec::Auto).unwrap();
            }
            stop.store(true, Ordering::SeqCst);
        });
        commit(&*s, 5000);
        drop(s);
        world.crash();
        let s = SMALL.open(&world, OpenMode::Writer).unwrap();
        all_there(&*s, &live);
        let (mut got, mut want) = (vec![0; LEN], vec![0; LEN]);
        assert_eq!(s.read_stream(&stream, 0, &mut got).unwrap(), LEN);
        source(7, LEN as u64).read_at(0, &mut want).unwrap();
        assert!(got == want);
    }
}
