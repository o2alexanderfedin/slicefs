//! A GC of sealed packs whose `.idx` files are gone: the GC takes the
//! entries of each pack from a scan of the pack (`for_each_pack_entry`,
//! `pack_entry_count`), keeps every live object and drops the dead ones.

use chunk_store::mem::MemIo;
use chunk_store::pack_io::{Kind, PackIo};
use chunk_store::{LegacyStore, ObjectId, LegacyOptions};
use std::collections::HashSet;
use std::sync::Arc;

fn random(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn store(mem: &MemIo) -> LegacyStore {
    LegacyStore::open_with(Arc::new(mem.clone()), LegacyOptions { pack_limit: 256 * 1024, index_background_merge: false, ..LegacyOptions::default() }).unwrap()
}

#[test]
fn gc_scans_packs_with_no_idx() {
    let mem = MemIo::new();
    let s = store(&mem);
    let objs: Vec<(ObjectId, Vec<u8>)> = (0..120).map(|i| { let d = random(8000, 700 + i); (s.put(&d).unwrap(), d) }).collect();
    s.sync().unwrap();
    // Every sealed pack loses its `.idx`.
    let mut removed = 0;
    for num in mem.list().unwrap() {
        if mem.exists(num, Kind::Idx) {
            mem.remove(num, Kind::Idx).unwrap();
            removed += 1;
        }
    }
    assert!(removed >= 2, "the puts sealed packs with an .idx: {removed}");

    let live: HashSet<ObjectId> = objs.iter().step_by(4).map(|(id, _)| *id).collect();
    let b = s.gc_begin().unwrap();
    s.gc_finish(&live, b).expect("a GC with no .idx files");
    for (id, d) in &objs {
        if live.contains(id) {
            assert_eq!(s.get(id).as_deref(), Some(d.as_slice()), "live {id:?}");
        } else {
            assert!(!s.contains(id), "dead {id:?} is gone");
        }
    }
    drop(s);
    let s = store(&mem);
    for (id, d) in objs.iter().filter(|(id, _)| live.contains(id)) {
        assert_eq!(s.get(id).as_deref(), Some(d.as_slice()), "live after a reopen {id:?}");
    }
}
