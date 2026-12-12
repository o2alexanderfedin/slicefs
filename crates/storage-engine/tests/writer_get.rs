//! A writer reads its own writes, and a reader of every pack reads the store.

use std::sync::Arc;
use std::time::{Duration, Instant};
use storage::mem_shared::{MemShared, Switch};
use storage::{ErrorKind, PackName, SharedPacks};
use storage_engine::{Error, ObjectId, Reader, Store, Writer, object_id};

fn mem_store(m: &Arc<MemShared>) -> Store {
    Store::new(m.clone(), m.clone(), std::env::temp_dir())
}

fn branch(s: &Store, name: &str) -> Writer {
    Writer::open_branch(s, name, &mut |_, _| Ok(())).unwrap()
}

/// Bytes that do not compress, so the stored bytes differ from the object.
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

fn packs_of(m: &MemShared) -> Vec<PackName> {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names
}

fn unknown() -> ObjectId {
    object_id(b"no writer put this")
}

#[test]
fn get_reads_an_object_before_and_after_the_seal() {
    let dir = tempfile::tempdir().unwrap();
    let d = Arc::new(storage::SharedDir::open(&dir.path().join("store")).unwrap());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let s = Store::new(d.clone(), d, scratch);
    let w = branch(&s, "b");
    let data = noise(1, 3000);
    let id = w.put(&data).unwrap();
    assert_eq!(w.get(&id).unwrap(), data, "from the open pack");
    w.flush().unwrap();
    assert_eq!(w.get(&id).unwrap(), data, "from the sealed pack");
}

#[test]
fn get_many_keeps_the_order_and_mixes_open_and_sealed() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    let sealed: Vec<Vec<u8>> = (0..5).map(|n| noise(n, 500 + n as usize)).collect();
    let ids: Vec<ObjectId> = sealed.iter().map(|d| w.put(d).unwrap()).collect();
    w.flush().unwrap();
    // Compressible bytes, so the open pack holds stored bytes of kind 1.
    let open = b"abc".repeat(1000);
    let open_id = w.put(&open).unwrap();
    let ask = [ids[3], open_id, ids[0], ids[3], ids[4]];
    let got = w.get_many(&ask).unwrap();
    let want = [&sealed[3], &open, &sealed[0], &sealed[3], &sealed[4]];
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(want) {
        assert_eq!(g, w);
    }
    assert!(w.get_many(&[]).unwrap().is_empty());
}

/// A get finds each object of an open pack with many objects by its id
/// (#514: the open pack keeps the place of each id), also an id asked twice.
#[test]
fn get_many_finds_each_object_of_a_large_open_pack() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    let data: Vec<Vec<u8>> = (0..2000).map(|n| noise(n, 64 + (n % 7) as usize)).collect();
    let ids: Vec<ObjectId> = data.iter().map(|d| w.put(d).unwrap()).collect();
    // Each object again: a hit, so no second entry.
    for d in &data {
        w.put(d).unwrap();
    }
    let mut ask: Vec<usize> = (0..data.len()).rev().step_by(3).collect();
    ask.push(1999);
    ask.push(0);
    ask.push(0);
    let asked: Vec<ObjectId> = ask.iter().map(|i| ids[*i]).collect();
    let got = w.get_many(&asked).unwrap();
    assert_eq!(got.len(), ask.len());
    for (g, i) in got.iter().zip(&ask) {
        assert_eq!(g, &data[*i], "object {i}");
    }
    assert!(matches!(w.get(&unknown()), Err(Error::Missing(_))));
}

#[test]
fn contains_sees_open_sealed_and_hit_objects() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m);
    let other = branch(&s, "other");
    let hit = other.put(&noise(9, 400)).unwrap();
    other.flush().unwrap();

    let w = branch(&s, "b");
    let sealed = w.put(&noise(1, 400)).unwrap();
    w.flush().unwrap();
    let open = w.put(&noise(2, 400)).unwrap();
    assert!(w.contains(&open).unwrap(), "open pack");
    assert!(w.contains(&sealed).unwrap(), "own sealed pack");
    assert!(w.contains(&hit).unwrap(), "pack of another writer");
    assert!(!w.contains(&unknown()).unwrap());
}

#[test]
fn get_reads_a_hit_of_another_writer() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m);
    let w = branch(&s, "b");
    let other = branch(&s, "other");
    let data = noise(5, 700);
    let id = other.put(&data).unwrap();
    other.flush().unwrap();
    // The index of `w` is from before the pack was there.
    assert!(matches!(w.get(&id), Err(Error::Missing(i)) if i == id));
    w.refresh().unwrap();
    assert_eq!(w.get(&id).unwrap(), data);
}

#[test]
fn get_of_an_unknown_id_is_missing() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    w.put(&noise(1, 100)).unwrap();
    let id = unknown();
    assert!(matches!(w.get(&id), Err(Error::Missing(i)) if i == id));
    w.flush().unwrap();
    assert!(matches!(w.get(&id), Err(Error::Missing(i)) if i == id));
    assert!(matches!(w.get_many(&[id]), Err(Error::Missing(_))));
}

#[test]
fn a_read_error_stays_an_io_error() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    let id = w.put(&noise(1, 600)).unwrap();
    w.flush().unwrap();
    m.fail_reads(true);
    let e = w.get(&id).unwrap_err();
    m.fail_reads(false);
    assert!(m.fired(Switch::FailReads) > 0);
    assert!(!matches!(e, Error::Corrupt(_) | Error::Missing(_)), "{e}");
    assert_eq!(e.kind(), Some(ErrorKind::Io), "{e}");
    // The error was no damage: the object reads again.
    assert_eq!(w.get(&id).unwrap(), noise(1, 600));
}

#[test]
fn a_changed_byte_is_corrupt() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    let id = w.put(&noise(1, 600)).unwrap();
    w.flush().unwrap();
    // The first bytes of a pack are the bytes of its first object.
    for name in packs_of(&m) {
        m.damage(name, 0);
    }
    assert!(m.fired(Switch::Damage) > 0);
    let e = w.get(&id).unwrap_err();
    assert!(matches!(e, Error::Corrupt(_)), "{e}");
}

#[test]
fn a_pack_that_is_gone_is_missing() {
    let m = Arc::new(MemShared::new());
    let w = branch(&mem_store(&m), "b");
    let id = w.put(&noise(1, 600)).unwrap();
    w.flush().unwrap();
    let names = packs_of(&m);
    m.remove(&names).unwrap();
    // The read finds no pack, and the list shows no new one.
    assert!(matches!(w.get(&id), Err(Error::Missing(i)) if i == id));
}

#[test]
fn put_passes_a_held_read() {
    let m = Arc::new(MemShared::new());
    let w = Arc::new(branch(&mem_store(&m), "b"));
    let first = noise(1, 600);
    let id = w.put(&first).unwrap();
    w.flush().unwrap();
    m.hold_reads(true);
    let reader = {
        let w = w.clone();
        std::thread::spawn(move || w.get(&id))
    };
    let end = Instant::now() + Duration::from_secs(20);
    while m.held_reads() == 0 {
        assert!(Instant::now() < end, "the read never reached the backend");
        // real time: event poll: the held count of the test backend (no event; storage is out of Phase 45 scope)
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(m.fired(Switch::HoldReads) > 0);
    // The read waits in the backend. A put, a contains and a second get of an
    // object that is in RAM must not wait for it.
    let (done, got) = std::sync::mpsc::channel();
    let putter = {
        let w = w.clone();
        std::thread::spawn(move || {
            let data = noise(2, 600);
            let id = w.put(&data).unwrap();
            let there = w.contains(&id).unwrap();
            let again = w.get(&id).unwrap();
            let _ = done.send((there, again == data));
        })
    };
    let answer = got.recv_timeout(Duration::from_secs(3));
    m.hold_reads(false);
    assert_eq!(answer, Ok((true, true)), "a put waited for a backend read");
    putter.join().unwrap();
    assert_eq!(reader.join().unwrap().unwrap(), first);
}

#[test]
fn open_all_reads_every_flushed_object() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m);
    let (a, b) = (branch(&s, "a"), branch(&s, "b"));
    let mut put = Vec::new();
    for n in 0..4 {
        for w in [&a, &b] {
            let data = noise(100 * n + w.id().0 as u64 % 97, 300 + n as usize);
            put.push((w.put(&data).unwrap(), data));
        }
    }
    a.flush().unwrap();
    b.flush().unwrap();
    let r = Reader::open_all(&s).unwrap();
    for (id, data) in &put {
        assert_eq!(&r.get(id).unwrap(), data);
    }
    let ids: Vec<ObjectId> = put.iter().map(|p| p.0).collect();
    let got = r.get_many(&ids).unwrap();
    assert!(got.iter().zip(&put).all(|(g, p)| *g == p.1));
    let id = unknown();
    assert!(matches!(r.get(&id), Err(Error::Missing(i)) if i == id));
    r.close().unwrap();
}

#[test]
fn open_all_of_an_empty_store_has_no_object() {
    let m = Arc::new(MemShared::new());
    let r = Reader::open_all(&mem_store(&m)).unwrap();
    assert!(matches!(r.get(&unknown()), Err(Error::Missing(_))));
}

/// A reader tells the length of an object from the table of its pack, with no
/// read of the data: a read that fails does not change the answer. An object
/// that no pack of the commit has gives `None`.
#[test]
fn a_reader_tells_the_length_of_an_object_without_a_read() {
    let m = Arc::new(MemShared::new());
    let s = mem_store(&m);
    let w = branch(&s, "b");
    let data = noise(3, 5000);
    let id = w.put(&data).unwrap();
    let root = w.put(b"root").unwrap();
    w.commit(root, 0, b"").unwrap();
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    m.fail_reads(true);
    assert_eq!(r.len_of(&id).unwrap(), Some(5000), "the length before compression");
    assert_eq!(r.len_of(&unknown()).unwrap(), None);
    m.fail_reads(false);
    assert_eq!(r.get(&id).unwrap(), data);
}
