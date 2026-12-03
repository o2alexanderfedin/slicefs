//! Every method of the stub on the host path.

use lab_facade::stream::{FAN, LEAF};
use lab_facade::*;
use lab_stub::Stub;
use lab_world::FaultWorld;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn world(model: CrashModel) -> Arc<dyn World> {
    let spec = WorldSpec {
        model,
        payload_on_disk: false,
        seed: 1,
    };
    FaultWorld::new(spec, None, None)
}

fn open(w: &Arc<dyn World>, mode: OpenMode) -> Arc<dyn Session> {
    Stub::default().open(w, mode).unwrap()
}

fn fresh() -> (Arc<dyn World>, Arc<dyn Session>) {
    let w = world(CrashModel::DirtyWindow);
    let s = open(&w, OpenMode::Writer);
    (w, s)
}

fn kind<T>(r: Result<T>) -> ErrorKind {
    match r {
        Ok(_) => panic!("the call must fail"),
        Err(e) => e.kind,
    }
}

fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut d = vec![0; len];
    Rng::new(seed).fill(&mut d);
    d
}

fn put(s: &dyn Session, seeds: std::ops::Range<u64>) -> Vec<ObjId> {
    let items: Vec<Vec<u8>> = seeds.map(|i| data(i, 100 + i as usize)).collect();
    let items: Vec<&[u8]> = items.iter().map(|d| d.as_slice()).collect();
    let mut ids = Vec::new();
    put_all(s, &items, &mut ids).unwrap();
    ids
}

fn scan(s: &dyn Session, limit: usize) -> Vec<ObjId> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let p = s.scan(after.as_deref(), limit).unwrap();
        assert!(p.items.len() <= limit);
        out.extend(p.items);
        match p.next {
            Some(t) => after = Some(t),
            None => return out,
        }
    }
}

fn exists(s: &dyn Session, ids: &[ObjId]) -> Vec<bool> {
    let mut out = Vec::new();
    exists_all(s, ids, Exec::Auto, &mut out).unwrap();
    out
}

fn bytes(s: &dyn Session, id: ObjId) -> Option<Vec<u8>> {
    let mut out = None;
    s.get(&[id], Exec::Host, &mut |_, d| {
        out = d.map(<[u8]>::to_vec);
        Ok(())
    })
    .unwrap();
    out
}

/// Ends the pins of all puts so far.
fn commit(s: &dyn Session) {
    let version = s.head().unwrap().map(|(_, v)| v);
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: Vec::new(),
    };
    s.commit(version.as_ref(), &head).unwrap();
}

/// A whole GC with this live set.
fn gc(s: &dyn Session, live: &[ObjId]) -> GcReport {
    commit(s);
    let mut live = live.to_vec();
    live.sort();
    let t = s.gc_begin().unwrap();
    for part in live.chunks(7) {
        s.gc_feed(t, part).unwrap();
    }
    s.gc_finish(t, Exec::Auto).unwrap()
}

#[test]
fn put_get_exists_and_dedup() {
    let (w, s) = fresh();
    let ids = put(&*s, 0..20);
    assert_eq!(put(&*s, 0..20), ids);
    assert_eq!(w.faults().unwrap().names(Space::Blob).len(), 20);
    assert_eq!(bytes(&*s, ids[3]), Some(data(3, 103)));
    let none = ObjId::of(b"not there");
    assert_eq!(bytes(&*s, none), None);
    assert_eq!(exists(&*s, &[ids[0], none]), [true, false]);
    let mut empty = Vec::new();
    s.put(&[b""], &mut empty).unwrap();
    assert_eq!(bytes(&*s, empty[0]), Some(Vec::new()));
}

#[test]
fn scan_pages_give_each_id_once() {
    let (_w, s) = fresh();
    assert!(scan(&*s, 10).is_empty());
    let mut ids = put(&*s, 0..25);
    ids.sort();
    for limit in [1, 2, 3, 4, 5, 6, 7, 25, 1000] {
        let mut got = scan(&*s, limit);
        got.sort();
        assert_eq!(got, ids, "limit {limit}");
    }
}

#[test]
fn verify_gives_good_bad_and_missing() {
    let (w, s) = fresh();
    let ids = put(&*s, 0..2);
    let name = format!("o/{}", ids[1]);
    w.faults().unwrap().damage(Space::Blob, &name, 60).unwrap();
    let mut out = Vec::new();
    let all = [ids[0], ids[1], ObjId::of(b"no")];
    verify_all(&*s, &all, Exec::Auto, &mut out).unwrap();
    assert_eq!(out, [Verdict::Good, Verdict::Bad, Verdict::Missing]);
    let got = s.get(&ids[1..], Exec::Host, &mut |_, _| Ok(()));
    assert_eq!(kind(got), ErrorKind::Corrupt);
}

#[test]
fn chunks_cover_the_data_and_have_the_right_ids() {
    let (_w, s) = fresh();
    let d = data(5, 300_000);
    let p = ChunkParams {
        min: 4096,
        avg: 8192,
        max: 32768,
    };
    let mut out = Vec::new();
    s.chunk(&d, p, Exec::Auto, &mut out).unwrap();
    let mut off = 0;
    for c in &out {
        assert_eq!(c.off, off);
        assert!(c.len <= p.max);
        let part = &d[off as usize..off as usize + c.len as usize];
        assert_eq!(c.id, ObjId::of(part));
        off += u64::from(c.len);
    }
    assert_eq!(off, d.len() as u64);
    assert!(out.len() > 9);
    s.chunk(&[], p, Exec::Host, &mut out).unwrap();
    assert!(out.is_empty());
    for (min, avg, max) in [(0, 8192, 32768), (8192, 4096, 32768), (4096, 8192, 1)] {
        let p = ChunkParams { min, avg, max };
        let r = s.chunk(&d, p, Exec::Auto, &mut out);
        assert_eq!(kind(r), ErrorKind::Unsupported);
    }
}

#[test]
fn a_stream_reads_back_in_random_ranges() {
    let (w, s) = fresh();
    let len = (3 << 20) + 1;
    let r = s.write_stream(&mut SeededSource::new(9, len)).unwrap();
    assert_eq!(r.len, len);
    let mut rng = Rng::new(4);
    for _ in 0..60 {
        let off = rng.below(len + 10);
        let mut buf = vec![0xAA; rng.below(200_000) as usize];
        let n = s.read_stream(&r, off, &mut buf).unwrap();
        assert_eq!(n as u64, len.saturating_sub(off).min(buf.len() as u64));
        let mut want = vec![0; n];
        SeededSource::new(9, len)
            .read_at(off.min(len), &mut want)
            .unwrap();
        assert!(buf[..n] == want && buf[n..].iter().all(|b| *b == 0xAA));
    }
    let m = w.meter().snapshot();
    assert!(m[names::MAX_CALL_BYTES] <= 64 << 10);
}

#[test]
fn a_stream_of_each_tree_height_reads_back_and_survives_a_gc() {
    let leaf = LEAF as u64;
    let two = leaf * FAN as u64;
    for len in [0, 1, leaf, leaf + 1, two - 1, two, two + 1, two + 3 * leaf] {
        let (_w, s) = fresh();
        let r = s.write_stream(&mut SeededSource::new(2, len)).unwrap();
        let mut ids = BTreeSet::new();
        s.stream_objects(&r, &mut |id| {
            ids.insert(*id);
            Ok(())
        })
        .unwrap();
        assert!(ids.contains(&r.root));
        let ids: Vec<ObjId> = ids.into_iter().collect();
        let dead = put(&*s, 0..5);
        assert_eq!(gc(&*s, &ids).removed_objects, 5);
        assert_eq!(exists(&*s, &dead), [false; 5]);
        let mut all = scan(&*s, 100);
        all.sort();
        assert_eq!(all, ids, "length {len}");
        // Both ends, and a range over the border of two nodes.
        for off in [0, two.saturating_sub(10), len.saturating_sub(40)] {
            let mut buf = vec![0; 100_000];
            let n = s.read_stream(&r, off, &mut buf).unwrap();
            let mut want = vec![0; n];
            SeededSource::new(2, len)
                .read_at(off.min(len), &mut want)
                .unwrap();
            assert!(buf[..n] == want, "length {len} offset {off}");
        }
    }
}

#[test]
fn a_stream_with_a_lost_object_gives_not_found() {
    let (w, s) = fresh();
    let len = 10 * LEAF as u64;
    let r = s.write_stream(&mut SeededSource::new(2, len)).unwrap();
    let mut leaf = vec![0; LEAF];
    SeededSource::new(2, len).read_at(0, &mut leaf).unwrap();
    let name = format!("o/{}", ObjId::of(&leaf));
    w.blobs().unwrap().delete(&[&name]).unwrap();
    let got = s.read_stream(&r, 0, &mut [0; 10]);
    assert_eq!(kind(got), ErrorKind::NotFound);
    assert_eq!(s.read_stream(&r, LEAF as u64, &mut [0; 10]).unwrap(), 10);
}

#[test]
fn a_gc_removes_only_dead_objects() {
    let (w, s) = fresh();
    let ids = put(&*s, 0..1500);
    let mut live = ids[..700].to_vec();
    // An id of the live set that is not stored does no harm.
    live.push(ObjId::of(b"never put"));
    let report = gc(&*s, &live);
    assert_eq!(report.removed_objects, 800);
    // The stored bytes: each object has a header and a frame.
    let bytes: u64 = (700..1500).map(|i| 100 + i).sum();
    assert!((bytes..bytes + 800 * 64).contains(&report.removed_bytes));
    assert!(exists(&*s, &ids[..700]).iter().all(|e| *e));
    assert!(exists(&*s, &ids[700..]).iter().all(|e| !e));
    let names = w.faults().unwrap().names(Space::Blob);
    assert!(names.iter().all(|n| n.starts_with("o/")), "no rest of a GC");
    // The two counts together: 1500 objects need more than one page, and
    // this live set is over one batch.
    assert_eq!(gc(&*s, &[]).removed_objects, 700);
}

#[test]
fn objects_put_or_read_after_gc_begin_survive() {
    let (_w, s) = fresh();
    let ids = put(&*s, 0..6);
    commit(&*s);
    let mut reader = s.open_reader(&ids[3]).unwrap().unwrap();
    let t = s.gc_begin().unwrap();
    let new = put(&*s, 100..101);
    put(&*s, 0..1); // a dedup hit
    assert!(bytes(&*s, ids[1]).is_some());
    assert!(s.open_reader(&ids[2]).unwrap().is_some());
    reader.read_at(0, &mut [0; 5]).unwrap();
    exists(&*s, &ids); // this pins nothing
    let report = s.gc_finish(t, Exec::Host).unwrap();
    assert_eq!(
        exists(&*s, &ids),
        [true, true, true, true, false, false],
        "put again, read, opened, read by an open reader"
    );
    assert_eq!(exists(&*s, &new), [true]);
    assert_eq!(report.removed_objects, 2);
    // The next GC starts with no pins.
    assert_eq!(gc(&*s, &[]).removed_objects, 5);
}

#[test]
fn the_rules_of_a_gc_ticket() {
    let (_w, s) = fresh();
    let mut ids = put(&*s, 0..4);
    ids.sort();
    commit(&*s);
    let old = s.gc_begin().unwrap();
    s.gc_feed(old, &ids[..1]).unwrap();
    let t = s.gc_begin().unwrap();
    assert_eq!(kind(s.gc_feed(old, &ids)), ErrorKind::NotFound);
    assert_eq!(kind(s.gc_finish(old, Exec::Auto)), ErrorKind::NotFound);
    s.gc_feed(t, &ids[1..3]).unwrap();
    s.gc_feed(t, &ids[2..3]).unwrap();
    s.gc_feed(t, &[]).unwrap();
    assert_eq!(kind(s.gc_feed(t, &ids[..1])), ErrorKind::Unsupported);
    let down = [ids[3], ids[2]];
    assert_eq!(kind(s.gc_feed(t, &down)), ErrorKind::Unsupported);
    let too_many = vec![ids[3]; s.info().max_batch_items + 1];
    assert_eq!(kind(s.gc_feed(t, &too_many)), ErrorKind::Unsupported);
    assert_eq!(kind(s.gc_finish(t, Exec::Device)), ErrorKind::Unsupported);
    assert_eq!(s.gc_finish(t, Exec::Auto).unwrap().removed_objects, 2);
    assert_eq!(exists(&*s, &ids), [false, true, true, false]);
    assert_eq!(kind(s.gc_finish(t, Exec::Auto)), ErrorKind::NotFound);
}

#[test]
fn a_crash_in_a_gc_loses_no_live_object_and_leaves_no_rest() {
    let mut n = 0;
    loop {
        let (w, s) = fresh();
        let ids = put(&*s, 0..30);
        commit(&*s);
        let f = w.faults().unwrap();
        f.crash_at_step(Some(f.steps() + n));
        let mut live = ids[..20].to_vec();
        live.sort();
        let run = || -> Result<GcReport> {
            let t = s.gc_begin()?;
            for part in live.chunks(7) {
                s.gc_feed(t, part)?;
            }
            s.gc_finish(t, Exec::Auto)
        };
        let done = run();
        w.crash();
        let s = open(&w, OpenMode::Writer);
        assert!(exists(&*s, &live).iter().all(|e| *e), "step {n}");
        let names = f.names(Space::Blob);
        assert!(names.iter().all(|n| n.starts_with("o/")), "step {n}");
        let there = scan(&*s, 100).len() as u64;
        assert_eq!(gc(&*s, &live).removed_objects, there - 20);
        if done.is_ok() {
            break;
        }
        n += 1;
    }
    assert!(n > 4, "the GC had only {n} steps");
}

#[test]
fn a_writer_beside_a_gc_loses_nothing() {
    let (_w, s) = fresh();
    let stop = AtomicBool::new(false);
    std::thread::scope(|sc| {
        let h = sc.spawn(|| {
            let mut i = 0;
            // The first round always runs, also on a busy host.
            loop {
                let t = s.gc_begin().unwrap();
                // Put (new or a dedup hit) after the begin, then finish.
                let ids = put(&*s, i % 50..i % 50 + 10);
                s.gc_finish(t, Exec::Auto).unwrap();
                assert!(exists(&*s, &ids).iter().all(|e| *e));
                i += 1;
                if stop.load(Ordering::SeqCst) {
                    return;
                }
            }
        });
        // This writer knows nothing of the GC: an object that it put can go
        // later, but a get gives the right bytes or nothing.
        for i in 0..400u64 {
            let ids = put(&*s, i % 60..i % 60 + 1);
            let want = data(i % 60, 100 + (i % 60) as usize);
            if let Some(got) = bytes(&*s, ids[0]) {
                assert_eq!(got, want);
            }
        }
        stop.store(true, Ordering::SeqCst);
        h.join().unwrap();
    });
}

#[test]
fn an_open_reader_gives_the_bytes_or_not_found() {
    let (_w, s) = fresh();
    let ids = put(&*s, 0..1);
    assert!(s.open_reader(&ObjId::of(b"no")).unwrap().is_none());
    let mut r = s.open_reader(&ids[0]).unwrap().unwrap();
    assert_eq!(r.len(), 100);
    let mut buf = [0; 30];
    r.read_at(70, &mut buf).unwrap();
    assert_eq!(buf, data(0, 100)[70..]);
    assert_eq!(kind(r.read_at(71, &mut buf)), ErrorKind::Io);
    assert_eq!(gc(&*s, &[]).removed_objects, 1);
    assert_eq!(kind(r.read_at(0, &mut buf)), ErrorKind::NotFound);
}

#[test]
fn a_put_is_pinned_until_a_later_commit_works() {
    let (_w, s) = fresh();
    let ids = put(&*s, 0..4);
    commit(&*s);
    // A dedup hit, and then a GC that starts after it.
    put(&*s, 0..1);
    let t = s.gc_begin().unwrap();
    assert_eq!(s.gc_finish(t, Exec::Host).unwrap().removed_objects, 3);
    assert_eq!(exists(&*s, &ids), [true, false, false, false]);
    // A commit that does not work ends no pin.
    let head = HeadRecord {
        number: 9,
        root: None,
        payload: Vec::new(),
    };
    assert_eq!(kind(s.commit(None, &head)), ErrorKind::CasConflict);
    let t = s.gc_begin().unwrap();
    assert_eq!(s.gc_finish(t, Exec::Host).unwrap().removed_objects, 0);
    assert_eq!(gc(&*s, &[]).removed_objects, 1);
}

/// Everything that is stored.
fn stored(w: &dyn World) -> (Vec<String>, Vec<u8>, usize) {
    let mut records = 0;
    w.log()
        .unwrap()
        .read(Lsn(0), &mut |_, _| {
            records += 1;
            Ok(true)
        })
        .unwrap();
    let head = w.refs().unwrap().get("head").unwrap().unwrap().0;
    (w.faults().unwrap().names(Space::Blob), head, records)
}

/// Every changing call, with its error kind.
fn changing(s: &dyn Session, v: &Version, t: GcTicket) -> Vec<ErrorKind> {
    let head = HeadRecord {
        number: 99,
        root: None,
        payload: Vec::new(),
    };
    vec![
        kind(s.put(&[b"new"], &mut Vec::new())),
        kind(s.write_stream(&mut SeededSource::new(1, 10))),
        kind(s.log_append(b"new")),
        kind(s.commit(Some(v), &head)),
        kind(s.gc_begin()),
        kind(s.gc_feed(t, &[ObjId::of(b"x")])),
        kind(s.gc_finish(t, Exec::Auto)),
    ]
}

#[test]
fn an_older_writer_and_a_reader_can_change_nothing() {
    let (w, old) = fresh();
    put(&*old, 0..3);
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: b"p".to_vec(),
    };
    old.commit(None, &head).unwrap();
    old.log_append(b"rec").unwrap();
    let t = old.gc_begin().unwrap();
    let new = open(&w, OpenMode::Writer);
    assert_eq!(new.epoch(), Epoch(old.epoch().0 + 1));
    let reader = open(&w, OpenMode::Reader);
    assert_eq!(reader.epoch(), new.epoch());
    let before = stored(&*w);
    // The newest version does not help an older epoch.
    let (seen, v) = new.head().unwrap().unwrap();
    assert_eq!(seen, head);
    assert_eq!(changing(&*old, &v, t), [ErrorKind::CasConflict; 7]);
    assert_eq!(changing(&*reader, &v, t), [ErrorKind::Unsupported; 7]);
    assert_eq!(stored(&*w), before);
    assert_eq!(scan(&*reader, 10).len(), 3);
    new.commit(Some(&v), &head).unwrap();
}

#[test]
fn a_commit_needs_the_right_version_and_covers_the_log() {
    let (w, s) = fresh();
    let head = |number| HeadRecord {
        number,
        root: Some(ObjId::of(b"root")),
        payload: vec![7; 800_000],
    };
    let replay = |s: &dyn Session| {
        let mut out = Vec::new();
        s.replay(&mut |_, r| {
            out.push(r.to_vec());
            Ok(())
        })
        .unwrap();
        out
    };
    assert!(s.head().unwrap().is_none());
    s.log_append(b"1").unwrap();
    let v1 = s.commit(None, &head(1)).unwrap();
    assert_eq!(kind(s.commit(None, &head(9))), ErrorKind::CasConflict);
    s.log_append(b"2").unwrap();
    s.fsync().unwrap();
    assert_eq!(replay(&*s), [b"2".to_vec()]);
    s.log_append(b"3").unwrap();
    let v2 = s.commit(Some(&v1), &head(2)).unwrap();
    assert_ne!(v1, v2);
    assert_eq!(kind(s.commit(Some(&v1), &head(9))), ErrorKind::CasConflict);
    s.log_append(b"4").unwrap();
    s.fsync().unwrap();
    s.log_append(b"lost").unwrap();
    w.crash();
    let s = open(&w, OpenMode::Writer);
    assert_eq!(s.head().unwrap().unwrap().0, head(2));
    assert_eq!(replay(&*s), [b"4".to_vec()]);
    // A position that the crash made free is not taken as covered.
    s.log_append(b"5").unwrap();
    assert_eq!(replay(&*s), [b"4".to_vec(), b"5".to_vec()]);
}

#[test]
fn a_covered_record_that_was_never_synced_hides_no_later_one() {
    let (w, s) = fresh();
    s.log_append(b"1").unwrap();
    s.log_append(b"2").unwrap();
    let f = w.faults().unwrap();
    // The steps of a commit: blob sync, cas, ref sync, drop. Crash at the
    // drop.
    f.crash_at_step(Some(f.steps() + 3));
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: Vec::new(),
    };
    s.commit(None, &head).unwrap();
    w.crash();
    let s = open(&w, OpenMode::Writer);
    s.log_append(b"3").unwrap();
    let mut out = Vec::new();
    s.replay(&mut |_, r| {
        out.push(r.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(out, [b"3".to_vec()]);
}

#[test]
fn a_device_path_is_unsupported_and_auto_uses_the_host() {
    let (_w, s) = fresh();
    let ids = put(&*s, 0..1);
    let p = ChunkParams {
        min: 4096,
        avg: 8192,
        max: 32768,
    };
    let via = Exec::Device;
    let calls = [
        kind(s.get(&ids, via, &mut |_, _| Ok(()))),
        kind(s.exists(&ids, via, &mut Vec::new())),
        kind(s.verify(&ids, via, &mut Vec::new())),
        kind(s.chunk(b"data", p, via, &mut Vec::new())),
    ];
    assert_eq!(calls, [ErrorKind::Unsupported; 4]);
    assert!(s.info().ops.iter().next().is_none());
    s.get(&ids, Exec::Auto, &mut |_, _| Ok(())).unwrap();
}

#[test]
fn a_batch_over_a_limit_changes_nothing_and_the_helpers_split() {
    let (w, s) = fresh();
    let info = s.info();
    let big = vec![1; info.max_object_bytes + 1];
    let many: Vec<[u8; 8]> = (0..info.max_batch_items as u64 + 1)
        .map(u64::to_le_bytes)
        .collect();
    let many: Vec<&[u8]> = many.iter().map(|d| d.as_slice()).collect();
    let wide = vec![0; info.max_object_bytes];
    let wide = vec![wide.as_slice(); info.max_batch_bytes / info.max_object_bytes + 1];
    let mut ids = Vec::new();
    for items in [&[big.as_slice()][..], &many, &wide] {
        assert_eq!(kind(s.put(items, &mut ids)), ErrorKind::Unsupported);
    }
    assert!(w.faults().unwrap().names(Space::Blob).is_empty());
    put_all(&*s, &wide, &mut ids).unwrap();
    put_all(&*s, &many, &mut ids).unwrap();
    assert_eq!(ids.len(), many.len());
    let via = Exec::Auto;
    let calls = [
        kind(s.get(&ids, via, &mut |_, _| Ok(()))),
        kind(s.exists(&ids, via, &mut Vec::new())),
        kind(s.verify(&ids, via, &mut Vec::new())),
    ];
    assert_eq!(calls, [ErrorKind::Unsupported; 3]);
    let mut at = Vec::new();
    get_all(&*s, &ids, via, &mut |i, d| {
        assert_eq!(d, Some(many[i]));
        at.push(i);
        Ok(())
    })
    .unwrap();
    assert!(at.into_iter().eq(0..many.len()));
    assert!(exists(&*s, &ids).iter().all(|e| *e));
    let mut good = Vec::new();
    verify_all(&*s, &ids, via, &mut good).unwrap();
    assert_eq!(good, vec![Verdict::Good; ids.len()]);
}
