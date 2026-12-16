//! The check of an object where it lies: a stored object with one changed
//! byte never reads as other bytes, for both kinds (as it is, one zstd frame).

use std::sync::Arc;
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::{Error, Loc, ObjectId, Reader, Store, Writer, check_into, read_table};

fn mem_store(m: &Arc<MemShared>) -> Store {
    Store::new(m.clone(), m.clone(), std::env::temp_dir())
}

/// Bytes that do not compress: stored as they are (kind 0).
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Bytes that compress by a good factor: stored as one zstd frame (kind 1).
fn text(n: usize) -> Vec<u8> {
    (0..n).map(|i| b"abcdefgh"[(i / 7 + i % 3) % 8]).collect()
}

/// A store with one object of each kind, committed to branch "b". The writer
/// stays open: its reads of the sealed packs go to the backend.
fn store_of_both_kinds(m: &Arc<MemShared>) -> (Store, Writer, Vec<(ObjectId, Vec<u8>)>) {
    let s = mem_store(m);
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let objects: Vec<(ObjectId, Vec<u8>)> = [noise(8 << 10, 7), text(8 << 10)]
        .into_iter()
        .map(|data| (w.put(&data).unwrap(), data))
        .collect();
    let root = w.put(b"root").unwrap();
    w.commit(root, 0, b"").unwrap();
    (s, w, objects)
}

/// The pack and the place of an object.
fn place_of(m: &MemShared, id: &ObjectId) -> (PackName, Loc) {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    for name in names {
        let table = read_table(m, name).unwrap();
        if let Some((_, loc)) = table.entries.iter().find(|(i, _)| i == id) {
            return (name, *loc);
        }
    }
    panic!("no pack has the object");
}

/// The first byte, a middle byte and the last byte of the stored range.
fn offsets(loc: &Loc) -> [u64; 3] {
    let first = u64::from(loc.off);
    [first, first + u64::from(loc.stored) / 2, loc.end() - 1]
}

#[test]
fn one_changed_byte_fails_the_read_for_both_kinds() {
    let m = Arc::new(MemShared::new());
    let (s, w, objects) = store_of_both_kinds(&m);
    let mut kinds = Vec::new();
    for (id, data) in &objects {
        // Before the damage the object reads, through a reader and the writer.
        let r = Reader::open_branch(&s, "b", false).unwrap();
        assert_eq!(&r.get(id).unwrap(), data);
        assert_eq!(&w.get(id).unwrap(), data, "the writer reads the sealed pack");
        let (name, loc) = place_of(&m, id);
        kinds.push(loc.kind);
        for off in offsets(&loc) {
            m.damage(name, off);
            // A new reader, with no hold: Corrupt, never other bytes.
            let r = Reader::open_branch(&s, "b", false).unwrap();
            let e = r.get(id).unwrap_err();
            assert!(matches!(e, Error::Corrupt(_)), "reader, kind {}, byte {off}: {e}", loc.kind);
            let e = w.get(id).unwrap_err();
            assert!(matches!(e, Error::Corrupt(_)), "writer, kind {}, byte {off}: {e}", loc.kind);
            // The same damage again undoes it.
            m.damage(name, off);
            assert_eq!(&w.get(id).unwrap(), data);
        }
    }
    assert_eq!(kinds, [0, 1], "one object of each kind");
}

#[test]
fn check_into_rejects_one_changed_byte_of_real_pack_bytes() {
    let m = Arc::new(MemShared::new());
    let (s, _w, objects) = store_of_both_kinds(&m);
    for (id, data) in &objects {
        let (name, loc) = place_of(&m, id);
        let mut stored = vec![0; loc.stored as usize];
        assert_eq!(m.read(name, u64::from(loc.off), &mut stored).unwrap(), stored.len());
        let mut out = vec![0; loc.raw as usize];
        let got = check_into(&s.codecs, s.hasher, id, &loc, &stored, &mut out);
        assert_eq!(got, Some(&data[..]), "kind {}", loc.kind);
        let n = stored.len();
        for at in [0, 1, n / 3, n / 2, n - 2, n - 1] {
            let mut bad = stored.clone();
            bad[at] ^= 0x01;
            let got = check_into(&s.codecs, s.hasher, id, &loc, &bad, &mut out);
            assert_eq!(got, None, "kind {}, byte {at}", loc.kind);
        }
    }
}
