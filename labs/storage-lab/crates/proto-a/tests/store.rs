//! What the small data of the suite does not reach: many runs, many pages,
//! both ways to clean a pack, a lost host disk, a Reader beside a GC, and
//! the rules R1 to R10 that a test can show.

mod common;

use lab_facade::{
    CrashModel, ErrorKind, Exec, Fault, FaultRule, Faults, HeadRecord, ObjId, OpenMode, Result,
    Rng, Session, Space, Verdict, World, WorldSpec, exists_all, get_all, names, put_all,
    verify_all,
};
use lab_proto_a::{Place, ProtoA};
use std::sync::Arc;

type AnyWorld = Arc<dyn World>;

fn world(model: CrashModel) -> AnyWorld {
    (common::lab(Place::Auto).world)(&WorldSpec {
        model,
        payload_on_disk: false,
        seed: 5,
    })
}

const BOTH: [CrashModel; 2] = [CrashModel::DirtyWindow, CrashModel::AckDurable];

fn open(w: &AnyWorld, mode: OpenMode) -> Arc<dyn Session> {
    use lab_facade::Candidate;
    ProtoA::default().open(w, mode).unwrap()
}

fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut d = vec![0; len];
    Rng::new(seed).fill(&mut d);
    d
}

fn objects(seed: u64, n: usize, len: usize) -> Vec<Vec<u8>> {
    (0..n as u64)
        .map(|i| data(seed * 1_000_000 + i, len))
        .collect()
}

fn ids(objects: &[Vec<u8>]) -> Vec<ObjId> {
    objects.iter().map(|d| ObjId::of(d)).collect()
}

fn put(s: &dyn Session, objects: &[Vec<u8>]) {
    let items: Vec<&[u8]> = objects.iter().map(Vec::as_slice).collect();
    put_all(s, &items, &mut Vec::new()).unwrap();
}

fn all_there(s: &dyn Session, objects: &[Vec<u8>]) {
    let ids = ids(objects);
    let mut n = 0;
    get_all(s, &ids, Exec::Auto, &mut |i, d| {
        assert_eq!(d, Some(objects[i].as_slice()), "object {i}");
        n += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(n, ids.len());
    let mut good = Vec::new();
    verify_all(s, &ids, Exec::Auto, &mut good).unwrap();
    assert_eq!(good, vec![Verdict::Good; ids.len()]);
}

fn none_there(s: &dyn Session, objects: &[Vec<u8>]) {
    let mut there = Vec::new();
    exists_all(s, &ids(objects), Exec::Auto, &mut there).unwrap();
    assert_eq!(there, vec![false; objects.len()]);
}

fn head(number: u64) -> HeadRecord {
    HeadRecord {
        number,
        root: None,
        payload: Vec::new(),
    }
}

/// Without a commit a put is pinned (S3-04).
fn commit(s: &dyn Session, number: u64) {
    let version = s.head().unwrap().map(|(_, v)| v);
    s.commit(version.as_ref(), &head(number)).unwrap();
}

fn gc(s: &dyn Session, live: &[Vec<u8>]) -> Result<lab_facade::GcReport> {
    let mut ids = ids(live);
    ids.sort();
    let t = s.gc_begin()?;
    for part in ids.chunks(500) {
        s.gc_feed(t, part)?;
    }
    s.gc_finish(t, Exec::Auto)
}

fn scanned(s: &dyn Session) -> Vec<ObjId> {
    let mut out = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let p = s.scan(after.as_deref(), 300).unwrap();
        out.extend(p.items);
        match p.next {
            Some(t) => after = Some(t),
            None => return out,
        }
    }
}

fn exactly(s: &dyn Session, objects: &[Vec<u8>]) {
    let mut want = ids(objects);
    want.sort();
    assert_eq!(scanned(s), want);
}

fn files(w: &AnyWorld, space: Space, part: &str) -> usize {
    let f: &dyn Faults = w.faults().unwrap();
    let all = f.names(space);
    all.iter().filter(|n| n.contains(part)).count()
}

/// Each GC seals a pack, so there are many packs and many runs.
#[test]
fn many_packs_and_runs_merge_and_come_back() {
    for model in BOTH {
        let w = world(model);
        let s = open(&w, OpenMode::Writer);
        let mut all = Vec::new();
        for round in 0..30 {
            let new = objects(round + 1, 40, 60);
            put(&*s, &new);
            all.extend(new);
            s.barrier().unwrap();
            if round % 10 == 9 {
                gc(&*s, &all).unwrap();
            }
        }
        all_there(&*s, &all);
        exactly(&*s, &all);
        s.commit(None, &head(1)).unwrap();
        drop(s);
        w.crash();
        for mode in [OpenMode::Reader, OpenMode::Writer] {
            let s = open(&w, mode);
            all_there(&*s, &all);
            exactly(&*s, &all);
            none_there(&*s, &objects(99, 50, 60));
        }
        assert!(files(&w, Space::Local, "run-") <= 12);
    }
}

/// A run of many pages: every id is found, and no other one.
#[test]
fn a_large_index_finds_each_id() {
    let w = world(CrashModel::DirtyWindow);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 9000, 24);
    put(&*s, &all);
    gc(&*s, &all).unwrap();
    let mut there = Vec::new();
    exists_all(&*s, &ids(&all), Exec::Host, &mut there).unwrap();
    assert!(there.iter().all(|t| *t));
    none_there(&*s, &objects(2, 2000, 24));
    exactly(&*s, &all);
    // Start in the middle.
    let all = scanned(&*s);
    let p = s.scan(Some(&all[4000].0), 5).unwrap();
    assert_eq!(p.items, all[4001..4006]);
}

/// More than half dead: the pack is copied and goes.
#[test]
fn a_half_dead_pack_is_copied() {
    for model in BOTH {
        let w = world(model);
        let s = open(&w, OpenMode::Writer);
        let live = objects(1, 20, 5000);
        let dead = objects(2, 40, 5000);
        for (i, d) in dead.iter().enumerate() {
            put(&*s, std::slice::from_ref(d));
            if let Some(l) = live.get(i) {
                put(&*s, std::slice::from_ref(l));
            }
        }
        commit(&*s, 1);
        let mut readers: Vec<_> = ids(&live)
            .iter()
            .map(|id| s.open_reader(id).unwrap().unwrap())
            .collect();
        let r = gc(&*s, &live).unwrap();
        assert_eq!(r.removed_objects, 40);
        assert!(r.removed_bytes >= 40 * 5000 && r.copied_bytes >= 20 * 5000);
        assert_eq!(
            w.meter().snapshot()[names::GC_COPY_BYTES],
            r.copied_bytes,
            "the meter has the copied bytes"
        );
        all_there(&*s, &live);
        none_there(&*s, &dead);
        for (r, d) in readers.iter_mut().zip(&live) {
            let mut buf = vec![0; d.len()];
            r.read_at(0, &mut buf).unwrap();
            assert_eq!(&buf, d);
        }
        drop(readers);
        drop(s);
        w.crash();
        let s = open(&w, OpenMode::Writer);
        all_there(&*s, &live);
        exactly(&*s, &live);
        // The dead bytes are really gone: a second GC finds nothing.
        assert_eq!(gc(&*s, &live).unwrap().removed_objects, 0);
        let space = match model {
            CrashModel::DirtyWindow => Space::Local,
            CrashModel::AckDurable => Space::Blob,
        };
        assert_eq!(files(&w, space, "pack"), 1);
    }
}

/// Less than half dead: the pack stays, and where it can the holes are
/// punched. No dead object comes back after a crash.
#[test]
fn a_mostly_live_pack_stays() {
    for model in BOTH {
        let w = world(model);
        let s = open(&w, OpenMode::Writer);
        let live = objects(1, 40, 20_000);
        let dead = objects(2, 10, 20_000);
        for (i, l) in live.iter().enumerate() {
            put(&*s, std::slice::from_ref(l));
            if let Some(d) = dead.get(i) {
                put(&*s, std::slice::from_ref(d));
            }
        }
        commit(&*s, 1);
        let r = gc(&*s, &live).unwrap();
        assert_eq!((r.removed_objects, r.copied_bytes), (10, 0));
        let seen = w.faults().unwrap().ops_seen();
        let punched = seen.iter().any(|(_, op, _)| *op == "punch");
        assert_eq!(punched, model == CrashModel::DirtyWindow);
        all_there(&*s, &live);
        none_there(&*s, &dead);
        // A dead object can be put again.
        put(&*s, &dead[..3]);
        all_there(&*s, &dead[..3]);
        s.barrier().unwrap();
        drop(s);
        w.crash();
        let s = open(&w, OpenMode::Writer);
        all_there(&*s, &live);
        all_there(&*s, &dead[..3]);
        none_there(&*s, &dead[3..]);
        let mut all = live.clone();
        all.extend_from_slice(&dead[..3]);
        exactly(&*s, &all);
    }
}

/// Only Pack, Idx, Dead and the head are remote, and they are enough.
#[test]
fn the_store_comes_back_when_the_host_disk_is_lost() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 300, 700);
    put(&*s, &all);
    commit(&*s, 1);
    gc(&*s, &all[..200]).unwrap();
    s.log_append(b"covered").unwrap();
    commit(&*s, 7);
    s.log_append(b"host only").unwrap();
    s.fsync().unwrap();
    drop(s);
    let local = w.local().unwrap();
    for name in w.faults().unwrap().names(Space::Local) {
        local.remove(&name).unwrap();
    }
    let s = open(&w, OpenMode::Writer);
    all_there(&*s, &all[..200]);
    exactly(&*s, &all[..200]);
    assert_eq!(s.head().unwrap().unwrap().0, head(7));
    s.replay(&mut |_, _| panic!("the log was on the host disk"))
        .unwrap();
}

/// A remote file belongs to one of the three remote namespaces.
#[test]
fn local_only_files_never_reach_the_remote_store() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 100, 900);
    put(&*s, &all);
    s.log_append(b"x").unwrap();
    s.fsync().unwrap();
    commit(&*s, 1);
    gc(&*s, &all[..10]).unwrap();
    commit(&*s, 2);
    let f = w.faults().unwrap();
    for name in f.names(Space::Blob) {
        let remote = ["a/pack/", "a/idx/", "a/dead/"];
        assert!(remote.iter().any(|p| name.starts_with(p)), "{name}");
    }
    for name in f.names(Space::Local) {
        let local = ["run-", "manifest-", "segment-", "spool-", "stage-"];
        assert!(local.iter().any(|p| name.starts_with(p)), "{name}");
    }
}

/// A Reader that was open before a Writer moved an object reads it.
#[test]
fn a_reader_session_follows_a_gc() {
    for model in BOTH {
        let w = world(model);
        let s = open(&w, OpenMode::Writer);
        let live = objects(1, 10, 3000);
        let dead = objects(2, 30, 3000);
        put(&*s, &live);
        put(&*s, &dead);
        s.commit(None, &head(1)).unwrap();
        let r = open(&w, OpenMode::Reader);
        all_there(&*r, &live);
        gc(&*s, &live).unwrap();
        s.barrier().unwrap();
        all_there(&*r, &live);
        exactly(&*r, &live);
        let mut got = vec![true; dead.len()];
        r.get(&ids(&dead), Exec::Auto, &mut |i, d| {
            got[i] = d.is_some();
            Ok(())
        })
        .unwrap();
        assert!(got.iter().all(|g| !g));
        let e = r.put(&[b"x"], &mut Vec::new()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
    }
}

/// R1: a batch of neighbours is one read of the storage.
#[test]
fn r1_a_batch_is_not_one_request_per_item() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 200, 100);
    put(&*s, &all);
    s.barrier().unwrap();
    all_there(&*s, &all);
    let reads = || w.meter().snapshot()[names::REQ_GET];
    let before = reads();
    let mut n = 0;
    s.get(&ids(&all), Exec::Auto, &mut |_, _| {
        n += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(n, 200);
    assert!(reads() - before <= 2, "{} reads", reads() - before);
}

/// R7: the ids ascend, over all calls too.
#[test]
fn r7_the_live_set_ascends() {
    let w = world(CrashModel::DirtyWindow);
    let s = open(&w, OpenMode::Writer);
    let mut ids = ids(&objects(1, 4, 10));
    ids.sort();
    let t = s.gc_begin().unwrap();
    s.gc_feed(t, &ids[2..]).unwrap();
    let e = s.gc_feed(t, &ids[..1]).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Unsupported);
    s.gc_feed(t, &ids[3..]).unwrap();
    let old = s.gc_begin().unwrap();
    assert_eq!(s.gc_feed(t, &ids).unwrap_err().kind, ErrorKind::NotFound);
    s.gc_finish(old, Exec::Auto).unwrap();
    assert_eq!(
        s.gc_finish(old, Exec::Auto).unwrap_err().kind,
        ErrorKind::NotFound
    );
}

/// R10: a batch over a limit of `info` changes nothing.
#[test]
fn r10_the_limits_hold() {
    let w = world(CrashModel::DirtyWindow);
    let s = open(&w, OpenMode::Writer);
    let info = s.info();
    let large = vec![0; info.max_object_bytes + 1];
    let many: Vec<&[u8]> = vec![b"x"; info.max_batch_items + 1];
    let mut out = Vec::new();
    for items in [&[large.as_slice()][..], &many] {
        let e = s.put(items, &mut out).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
    }
    assert_eq!(scanned(&*s), []);
    let max = data(1, info.max_object_bytes);
    put(&*s, std::slice::from_ref(&max));
    all_there(&*s, &[max]);
}

/// A10: after a lost host disk there is one Idx file for each pack. The open
/// makes a few runs of them, and it does not read them all at once.
#[test]
fn many_idx_files_become_a_few_runs() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 300, 50);
    for one in all.chunks(1) {
        put(&*s, one);
        s.barrier().unwrap();
    }
    commit(&*s, 1);
    drop(s);
    let local = w.local().unwrap();
    for name in w.faults().unwrap().names(Space::Local) {
        local.remove(&name).unwrap();
    }
    assert_eq!(files(&w, Space::Blob, "idx"), 300);
    let s = open(&w, OpenMode::Writer);
    exactly(&*s, &all);
    all_there(&*s, &all);
    assert!(files(&w, Space::Local, "run-") <= 12);
}

/// A12: a server that answers 409 to the end of an upload did not compare
/// anything. The caller gets Transient, and the next try works.
#[test]
fn a_409_at_the_end_of_an_upload_is_no_lost_race() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 8, 100_000);
    put(&*s, &all);
    let f = w.faults().unwrap();
    let rule = f
        .inject(FaultRule {
            space: Space::Blob,
            op: "upload_complete",
            fault: Fault::Conflict409,
            skip: 0,
            times: u32::MAX,
        })
        .unwrap();
    let e = s.commit(None, &head(1)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
    assert!((1..10).contains(&f.fired(rule)), "the retry has an end");
    f.clear();
    commit(&*s, 1);
    drop(s);
    w.crash();
    all_there(&*open(&w, OpenMode::Writer), &all);
}

/// A12: the upload is gone. It starts again.
#[test]
fn an_upload_that_is_gone_starts_again() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let all = objects(1, 8, 100_000);
    put(&*s, &all);
    let blobs = w.blobs().unwrap();
    for (_, u) in blobs.uploads(None, 10).unwrap().items {
        blobs.upload_abort(&u).unwrap();
    }
    let e = s.commit(None, &head(1)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
    commit(&*s, 1);
    drop(s);
    w.crash();
    all_there(&*open(&w, OpenMode::Writer), &all);
}

/// A4: the disk of host 0 is from before any GC. Host 1 ran GCs until no place
/// is dead any more. What host 0 has must not be trusted.
#[test]
fn a_manifest_from_before_many_gcs_is_not_trusted() {
    let w = world(CrashModel::AckDurable);
    let s = open(&w, OpenMode::Writer);
    let live = objects(1, 10, 500);
    let gone = objects(2, 10, 500);
    put(&*s, &live);
    s.barrier().unwrap();
    put(&*s, &gone);
    commit(&*s, 1);
    // Nothing is dead, so this only makes a local copy of the whole index.
    gc(&*s, &[live.clone(), gone.clone()].concat()).unwrap();
    drop(s);
    let local = w.local().unwrap();
    let names = || w.faults().unwrap().names(Space::Local);
    let mut disk = Vec::new();
    for name in names() {
        let mut d = vec![0; local.len(&name).unwrap() as usize];
        local.read_at(&name, 0, &mut d).unwrap();
        local.remove(&name).unwrap();
        disk.push((name, d));
    }
    // Host 1 has an empty disk.
    let s = open(&w, OpenMode::Writer);
    for _ in 0..4 {
        gc(&*s, &live).unwrap();
    }
    none_there(&*s, &gone);
    commit(&*s, 2);
    drop(s);
    for name in names() {
        local.remove(&name).unwrap();
    }
    for (name, d) in disk {
        local.create(&name).unwrap();
        local.write_at(&name, 0, &d).unwrap();
    }
    let s = open(&w, OpenMode::Writer);
    none_there(&*s, &gone);
    put(&*s, &gone);
    commit(&*s, 3);
    all_there(&*s, &gone);
    all_there(&*s, &live);
}

/// The one local file whose name starts like this.
fn the_file(w: &AnyWorld, prefix: &str) -> String {
    let names = w.faults().unwrap().names(Space::Local);
    let mut of = names.into_iter().filter(|n| n.starts_with(prefix));
    let name = of.next().unwrap();
    assert_eq!(of.next(), None);
    name
}

/// N1: a wrong byte in a committed pack that was not sealed stops the open,
/// and no byte of the pack goes. When the byte is right again, all is there.
#[test]
fn a_damaged_open_pack_is_corrupt_and_stays() {
    use lab_facade::Candidate;
    let w = world(CrashModel::DirtyWindow);
    let set = objects(1, 10, 500);
    let s = open(&w, OpenMode::Writer);
    put(&*s, &set);
    commit(&*s, 1);
    drop(s);
    let pack = the_file(&w, "pack-");
    let len = w.local().unwrap().len(&pack).unwrap();
    for at in [0, len / 2, len - 1] {
        let f = w.faults().unwrap();
        f.damage(Space::Local, &pack, at).unwrap();
        for mode in [OpenMode::Reader, OpenMode::Writer] {
            let e = ProtoA::default().open(&w, mode).err().unwrap();
            assert_eq!(e.kind, ErrorKind::Corrupt, "{mode:?} {at}: {e}");
        }
        assert_eq!(the_file(&w, "pack-"), pack);
        assert_eq!(w.local().unwrap().len(&pack).unwrap(), len);
        f.damage(Space::Local, &pack, at).unwrap();
    }
    all_there(&*open(&w, OpenMode::Writer), &set);
}

/// N1: a damaged header, and a damaged record that a commit covers, hide no
/// other record. Any other damage with a good record after it is Corrupt, and
/// the segment stays: when the byte is right again, all records are given.
#[test]
fn damage_in_the_log_hides_no_record() {
    use lab_facade::Candidate;
    let want: Vec<Vec<u8>> = (0..4).map(|n| vec![n; 100]).collect();
    let replay = |s: &dyn Session| -> Result<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        s.replay(&mut |_, r| {
            out.push(r.to_vec());
            Ok(())
        })?;
        Ok(out)
    };
    // The header has 29 bytes, and a record here has 137.
    for (at, hit) in [(5, false), (60, false), (180, true), (400, true)] {
        for model in BOTH {
            let w = world(model);
            let s = open(&w, OpenMode::Writer);
            s.log_append(&[7; 100]).unwrap();
            commit(&*s, 1);
            for rec in &want {
                s.log_append(rec).unwrap();
            }
            s.fsync().unwrap();
            drop(s);
            w.crash();
            let f = w.faults().unwrap();
            f.damage(Space::Local, &the_file(&w, "segment-"), at)
                .unwrap();
            let got = replay(&*open(&w, OpenMode::Reader));
            if !hit {
                assert_eq!(got.unwrap(), want, "{at}");
                assert_eq!(replay(&*open(&w, OpenMode::Writer)).unwrap(), want);
                continue;
            }
            assert_eq!(got.unwrap_err().kind, ErrorKind::Corrupt, "{at}");
            let e = ProtoA::default().open(&w, OpenMode::Writer).err().unwrap();
            assert_eq!(e.kind, ErrorKind::Corrupt, "{at}: {e}");
            // The open took the segment over and started a new one.
            let names = f.names(Space::Local);
            let mut old = names.iter().filter(|n| {
                n.starts_with("segment-") && w.local().unwrap().len(n).unwrap() > 600
            });
            f.damage(Space::Local, old.next().unwrap(), at).unwrap();
            assert_eq!(replay(&*open(&w, OpenMode::Writer)).unwrap(), want, "{at}");
        }
    }
}

/// N4: a failed sync of one session stops the next sync of another one, and a
/// new open works.
#[test]
fn a_failed_sync_is_told_to_the_other_sessions() {
    for model in BOTH {
        let w = world(model);
        let a = open(&w, OpenMode::Writer);
        a.log_append(b"a").unwrap();
        let b = open(&w, OpenMode::Writer);
        b.log_append(b"b").unwrap();
        let f = w.faults().unwrap();
        f.inject(FaultRule {
            space: Space::Local,
            op: "sync_dir",
            fault: Fault::SyncFails,
            skip: 0,
            times: 1,
        })
        .unwrap();
        a.barrier().and_then(|()| a.fsync()).unwrap_err();
        f.clear();
        for _ in 0..2 {
            assert_eq!(b.fsync().unwrap_err().kind, ErrorKind::Io);
        }
        let c = open(&w, OpenMode::Writer);
        c.log_append(b"c").unwrap();
        c.fsync().unwrap();
        drop(c);
        w.crash();
        let mut got = Vec::new();
        open(&w, OpenMode::Writer)
            .replay(&mut |_, r| {
                got.push(r.to_vec());
                Ok(())
            })
            .unwrap();
        assert_eq!(got, [b"a", b"b", b"c"].map(|r| r.to_vec()));
    }
}
