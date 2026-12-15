//! The engine front (`ChunkStore`): the same test bodies run for each case of
//! hash and chunk profile, and the front has tests of its own (the error map,
//! the lost lease, the read-only front).

use chunk_store::hash::Sha256;
use chunk_store::{Blake3_256, ChunkStore, Compression, Error, ObjectHasher, ObjectId, Options};
use std::path::Path;
use tempfile::TempDir;

/// The bytes of all files below `dir`.
fn dir_bytes(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                dir_bytes(&e.path())
            } else {
                m.len()
            }
        })
        .sum()
}

/// Deterministic bytes that zstd cannot make smaller.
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

#[test]
fn engine_store_round_trip_on_a_directory() {
    let dir = TempDir::new().unwrap();
    let mut want: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    {
        let s = ChunkStore::open(dir.path(), Options::default()).unwrap();
        for i in 0..1000u64 {
            let data = random(64 + (i as usize % 300), i + 1);
            let id = s.put(&data).unwrap();
            assert_eq!(id, Blake3_256.id(&data), "the id is the BLAKE3-256 id of the bytes");
            want.push((id, data));
        }
        let id = s.put(&[]).unwrap();
        assert_eq!(id, Blake3_256.id(&[]));
        want.push((id, Vec::new()));
        s.sync().unwrap();
        s.close().unwrap();
    }
    let s = ChunkStore::open(dir.path(), Options::default()).unwrap();
    for (id, data) in &want {
        assert_eq!(&s.read(id).unwrap(), data);
    }
    s.close().unwrap();
}

#[test]
fn engine_store_round_trip_on_sha256() {
    let dir = TempDir::new().unwrap();
    let opts = || Options { hasher: &Sha256, ..Options::default() };
    let mut want: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    {
        let s = ChunkStore::open(dir.path(), opts()).unwrap();
        assert_eq!(s.hasher().name(), Sha256.name());
        for i in 0..1000u64 {
            let data = random(64 + (i as usize % 300), i + 1);
            let id = s.put(&data).unwrap();
            assert_eq!(id.tag(), 0x12, "object {i} has a SHA-256 id");
            assert_eq!(id, Sha256.id(&data));
            want.push((id, data));
        }
        s.sync().unwrap();
        s.close().unwrap();
    }
    let s = ChunkStore::open(dir.path(), opts()).unwrap();
    for (id, data) in &want {
        assert_eq!(&s.read(id).unwrap(), data);
    }
    s.close().unwrap();
}

/// Each test body below runs on the front for each case of hash and chunk
/// profile. `$open` opens the store of a directory; `$hash` is the hasher of
/// the store; `$limit` is the most bytes of an object that the store takes
/// (the max object of its tuning, which follows the profile).
macro_rules! parity {
    ($m:ident, $hash:expr, $open:expr, $limit:expr) => {
        mod $m {
            use super::*;

            fn open(dir: &Path) -> ChunkStore {
                ($open)(dir)
            }

            #[test]
            fn same_bytes_give_the_same_id() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                for i in 0..100u64 {
                    let data = random(1 + (i as usize * 37) % 5000, i + 7);
                    assert_eq!(s.put(&data).unwrap(), $hash.id(&data), "object {i}");
                }
            }

            #[test]
            fn a_second_put_of_the_same_bytes_is_a_dedup_hit() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(64 * 1024, 3);
                let id = s.put(&data).unwrap();
                s.sync().unwrap();
                let before = dir_bytes(dir.path());
                assert_eq!(s.put(&data).unwrap(), id);
                s.sync().unwrap();
                let grown = dir_bytes(dir.path()) - before;
                assert!(grown < 4096, "the second put grew the store by {grown} bytes");
            }

            #[test]
            fn the_zero_chunk_needs_no_store_read() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let (ids, zeros) = s.zero_chunk();
                assert_eq!(zeros.len(), s.profile().max() as usize);
                assert!(zeros.iter().all(|b| *b == 0));
                // The front has the id of its one hash.
                let zid = $hash.id(zeros);
                assert!(ids.contains(&zid));
                assert_eq!(s.hasher().name(), $hash.name());
                assert!(ids.contains(&s.hasher().id(zeros)));
                // Nothing is stored, and the helper still has the answer.
                assert!(!s.contains(&zid));
                assert_eq!(s.put(zeros).unwrap(), zid);
            }

            #[test]
            fn contains_try_contains_get_and_stored_len_agree() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(3000, 11);
                let id = s.put(&data).unwrap();
                assert!(s.contains(&id));
                assert!(s.try_contains(&id).unwrap());
                assert_eq!(s.get(&id).unwrap(), data);
                assert!(s.stored_len(&id).is_some());
                let unknown = $hash.id(b"nobody put this");
                assert!(!s.contains(&unknown));
                assert!(!s.try_contains(&unknown).unwrap());
                assert!(s.get(&unknown).is_none());
                assert!(s.stored_len(&unknown).is_none());
                assert!(matches!(s.read(&unknown), Err(Error::Missing(m)) if m == unknown));
            }

            #[test]
            fn read_your_writes_before_sync() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let data = random(777, 5);
                let id = s.put(&data).unwrap();
                assert_eq!(s.read(&id).unwrap(), data);
                assert!(s.contains(&id));
            }

            #[test]
            fn an_object_larger_than_the_limit_is_refused() {
                let dir = TempDir::new().unwrap();
                let s = open(dir.path());
                let limit: usize = $limit;
                let big = vec![1u8; limit + 1];
                assert!(matches!(s.put(&big), Err(Error::TooLarge(n)) if n == limit + 1));
                // The refused object is not stored, and one of the limit is.
                assert!(!s.contains(&$hash.id(&big)));
                assert!(s.put(&random_fast(limit, 2)).is_ok());
            }

            #[test]
            fn a_reopen_after_sync_keeps_every_object() {
                let dir = TempDir::new().unwrap();
                let mut want = Vec::new();
                {
                    let s = open(dir.path());
                    for i in 0..200u64 {
                        let data = random(100 + (i as usize * 13) % 4000, 100 + i);
                        want.push((s.put(&data).unwrap(), data));
                    }
                    s.sync().unwrap();
                    s.close().unwrap();
                }
                let s = open(dir.path());
                for (id, data) in &want {
                    assert!(s.contains(id));
                    assert_eq!(&s.read(id).unwrap(), data);
                }
            }
        }
    };
}

/// The front of a hash and a profile.
fn front(d: &Path, hasher: &'static dyn ObjectHasher, profile: ChunkProfile) -> ChunkStore {
    ChunkStore::open(d, Options { hasher, profile, ..Options::default() }).unwrap()
}

/// The most bytes of an object that the front takes for a profile.
fn front_limit(profile: ChunkProfile) -> usize {
    Tuning::for_chunk_max(profile.max()).max_object
}

parity!(
    engine,
    Blake3_256,
    |d: &Path| front(d, &Blake3_256, ChunkProfile::DEFAULT),
    front_limit(ChunkProfile::DEFAULT)
);
parity!(
    engine_sha256,
    Sha256,
    |d: &Path| front(d, &Sha256, ChunkProfile::DEFAULT),
    front_limit(ChunkProfile::DEFAULT)
);
parity!(
    engine_16mib_chunks,
    Blake3_256,
    |d: &Path| front(d, &Blake3_256, big_profile()),
    front_limit(big_profile())
);

#[test]
fn the_front_gives_the_id_of_its_hasher_for_each_hash_and_profile() {
    let cases: [(&'static dyn ObjectHasher, ChunkProfile); 3] =
        [(&Blake3_256, ChunkProfile::DEFAULT), (&Sha256, ChunkProfile::DEFAULT), (&Blake3_256, big_profile())];
    for (hasher, profile) in cases {
        let b = TempDir::new().unwrap();
        let new = front(b.path(), hasher, profile);
        for i in 0..100u64 {
            let data = random((i as usize * 53) % 9000, 900 + i);
            let id = new.put(&data).unwrap();
            assert_eq!(id, hasher.id(&data), "{} {profile}: object {i}", hasher.name());
        }
    }
}

// ── Hash and chunk profile of the front ───────────────────────────────────────

use chunk_store::ChunkProfile;

const MIB: usize = 1 << 20;

/// The profile with chunks up to 16 MiB: 1/4/16 MiB.
fn big_profile() -> ChunkProfile {
    ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap()
}

/// A front in RAM with the hasher and profile of `opts`.
fn front_with(hasher: &'static dyn ObjectHasher, profile: ChunkProfile) -> (ChunkStore, TempDir) {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let store = Store::new(m.clone(), m, tmp.path().join("scratch"));
    let opts = Options { hasher, profile, ..Options::default() };
    (ChunkStore::new(store, opts).unwrap(), tmp)
}

/// `n` bytes of a seeded stream, 8 bytes for each step (fast in a debug build).
fn random_fast(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut v = vec![0u8; n];
    for c in v.chunks_mut(8) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        c.copy_from_slice(&x.to_le_bytes()[..c.len()]);
    }
    v
}

#[test]
fn a_stream_cut_with_a_16mib_profile_round_trips_through_the_front() {
    let profile = big_profile();
    let max = profile.max() as usize;
    let (s, _tmp) = front_with(&Blake3_256, profile);
    assert_eq!(s.tuning().pack_bytes, 64 * MIB, "16 MiB chunks give 64 MiB packs");
    assert!(s.tuning().max_object >= max);
    let data = random_fast(100 * MIB, 42);
    // Cut as a streaming writer does: a window of 2 x max bytes, and all its
    // chunks but the last (the end of the window may have cut it short).
    let mut chunks: Vec<(ObjectId, std::ops::Range<usize>)> = Vec::new();
    let mut pos = 0;
    while pos < data.len() {
        let end = (pos + 2 * max).min(data.len());
        let mut ranges = profile.ranges(&data[pos..end]);
        if end < data.len() {
            ranges.pop();
        }
        let base = pos;
        for r in ranges {
            let r = base + r.start..base + r.end;
            assert!(r.len() <= max, "a chunk of {} bytes", r.len());
            chunks.push((s.put(&data[r.clone()]).unwrap(), r.clone()));
            pos = r.end;
        }
    }
    s.sync().unwrap();
    assert_eq!(pos, data.len());
    assert!(chunks.len() >= 5, "{} chunks", chunks.len());
    assert!(chunks.iter().any(|(_, r)| r.len() > MIB), "the chunks are big");
    for (id, r) in &chunks {
        assert_eq!(&s.read(id).unwrap(), &data[r.clone()]);
    }
    s.close().unwrap();
}

#[test]
fn zero_chunk_follows_the_profile_and_hash() {
    let (s, _tmp) = front_with(&Sha256, big_profile());
    let (ids, zeros) = s.zero_chunk();
    assert_eq!(zeros.len(), 16 * MIB);
    assert!(zeros.iter().all(|b| *b == 0));
    assert_eq!(ids, &[Sha256.id(&vec![0u8; 16 * MIB])]);
    assert_eq!(ids[0].tag(), 0x12);
    assert_eq!(s.profile(), big_profile());
    assert_eq!(s.hasher().name(), Sha256.name());
    // The default front: BLAKE3 and 32 KiB.
    let (d, _tmp) = front_with(&Blake3_256, ChunkProfile::DEFAULT);
    assert_eq!(d.zero_chunk().1.len(), 32 * 1024);
    assert_eq!(d.zero_chunk().0, [Blake3_256.id(&vec![0u8; 32 * 1024])]);
}

#[test]
fn put_limit_follows_the_profile() {
    let (d, _tmp) = front_with(&Blake3_256, ChunkProfile::DEFAULT);
    assert!(matches!(d.put(&vec![1u8; 2 * MIB]), Err(Error::TooLarge(n)) if n == 2 * MIB));
    assert!(d.put(&random_fast(MIB, 1)).is_ok(), "1 MiB is the limit of the default profile");
    let (b, _tmp) = front_with(&Blake3_256, big_profile());
    let two = random_fast(2 * MIB, 2);
    let id = b.put(&two).unwrap();
    assert_eq!(b.read(&id).unwrap(), two);
    let full = random_fast(16 * MIB, 3);
    let id = b.put(&full).unwrap();
    assert_eq!(b.read(&id).unwrap(), full);
    assert!(matches!(b.put(&vec![1u8; 16 * MIB + 1]), Err(Error::TooLarge(n)) if n == 16 * MIB + 1));
}

#[test]
fn a_front_of_one_hash_refuses_the_ids_of_another_in_its_reads() {
    let (s, _tmp) = front_with(&Sha256, ChunkProfile::DEFAULT);
    let blake = Blake3_256.id(b"made with another hash");
    assert!(s.read(&blake).is_err(), "an id that this store did not make");
    assert!(!s.contains(&blake));
}

/// A put and a read on a thread add to the progress count of that thread
/// (`with_progress`); a thread that waits for the call
/// tells a slow call from a stuck one by it.
#[test]
fn the_front_adds_to_the_progress_count() {
    let s = ChunkStore::in_memory().unwrap();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let id = chunk_store::with_progress(&count, || {
        let id = s.put(&random(100, 3)).unwrap();
        s.read(&id).unwrap();
        id
    });
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 2);
    // No count is set outside the call.
    s.read(&id).unwrap();
    assert_eq!(count.load(std::sync::atomic::Ordering::Relaxed), 2);
}

/// `put_counts` counts the puts that the front took (a repeated object too)
/// and their bytes; `gc_state` says that no GC runs or began.
#[test]
fn put_counts_and_the_gc_state() {
    let s = ChunkStore::in_memory().unwrap();
    assert_eq!(s.put_counts(), chunk_store::engine::PutCounts::default());
    s.put(&random(100, 4)).unwrap();
    s.put(&random(100, 4)).unwrap();
    s.put(&random(50, 5)).unwrap();
    assert_eq!(s.put_counts(), chunk_store::engine::PutCounts { puts: 3, bytes: 250 });
    let g = s.gc_state();
    assert_eq!((g.active, g.begun), (false, 0));
}

/// `open`, `read_only_dir` and `open_tuned` on a directory: a writer's objects
/// are read by a read-only front after the sync; the tuning closure changes
/// the pack size.
#[test]
fn open_read_only_dir_and_open_tuned() {
    let tmp = TempDir::new().unwrap();
    let w = ChunkStore::open_tuned(tmp.path(), Options::default(), |t| {
        t.pack_bytes = 1 << 20;
        t.max_object = 1 << 19;
    })
    .unwrap();
    assert_eq!((w.tuning().pack_bytes, w.tuning().max_object), (1 << 20, 1 << 19));
    let id = w.put(&random(1000, 6)).unwrap();
    w.sync().unwrap();
    let r = ChunkStore::read_only_dir(tmp.path(), Options::default()).unwrap();
    assert_eq!(r.read(&id).unwrap(), random(1000, 6));
    assert!(r.put(&random(10, 7)).is_err(), "a read-only front refuses a put");
}

/// A front on a `MemShared` that the test keeps: a second front on the same
/// handle reads what the first one made durable (what a crash test does).
#[test]
fn on_mem_shares_the_store_through_the_handle() {
    let m = std::sync::Arc::new(storage::mem_shared::MemShared::new());
    let a = ChunkStore::on_mem(m.clone(), Options::default()).unwrap();
    let id = a.put(&random(500, 8)).unwrap();
    a.sync().unwrap();
    let b = ChunkStore::on_mem(m, Options::default()).unwrap();
    assert_eq!(b.read(&id).unwrap(), random(500, 8));
}

/// Nothing renews the lease of the front until the mount has a renew thread
/// (plan 41-18). The engine checks the lease only in `renew`, `commit` and
/// `close`, and a tag-less writer has no other writer or collector that
/// takes it, so a writer that is silent for longer than `expire` still syncs,
/// puts and closes.
#[test]
fn a_writer_works_after_its_lease_time_passed_with_no_renew() {
    let tmp = TempDir::new().unwrap();
    let tune = |t: &mut Tuning| {
        t.expire = std::time::Duration::from_millis(40);
        t.renew = std::time::Duration::from_millis(10);
    };
    let w = ChunkStore::open_tuned(tmp.path(), Options::default(), tune).unwrap();
    let a = w.put(&random(700, 21)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(250));
    w.sync().unwrap();
    let b = w.put(&random(800, 22)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(250));
    w.close().unwrap();
    let r = ChunkStore::read_only_dir(tmp.path(), Options::default()).unwrap();
    assert_eq!(r.read(&a).unwrap(), random(700, 21));
    assert_eq!(r.read(&b).unwrap(), random(800, 22));
}

// ── The front only: errors, the lost lease, the read-only front ───────────────

use std::io;
use std::sync::Arc;
use storage::mem_shared::{MemShared, Switch};
use storage::{ErrorKind, PackName, SharedPacks, Space, StoreError, Values};
use storage_engine::{Store, Tuning};

/// A front over a store in RAM that the test keeps a handle to.
fn mem_front(t: impl FnOnce(&mut Tuning)) -> (ChunkStore, Arc<MemShared>, TempDir) {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let mut store = Store::new(m.clone(), m.clone(), tmp.path().join("scratch"));
    t(&mut store.t);
    (ChunkStore::new(store, Options::default()).unwrap(), m, tmp)
}

fn packs_of(m: &MemShared) -> Vec<PackName> {
    let mut all = Vec::new();
    SharedPacks::each(m, &mut |l| {
        all.push(l.name);
        Ok(())
    })
    .unwrap();
    all
}

fn leases_of(m: &MemShared) -> Vec<String> {
    let all = Values::list(m, Space::Lease, "", None, 100).unwrap();
    all.into_iter().map(|(k, _)| k).collect()
}

#[test]
fn a_backend_read_error_is_io_not_corrupt() {
    let (s, m, _tmp) = mem_front(|_| {});
    let id = s.put(&random(2000, 1)).unwrap();
    s.sync().unwrap();
    m.fail_reads(true);
    let e = s.read(&id).unwrap_err();
    assert!(matches!(e, Error::Io(_)), "a backend that fails is Io: {e}");
    assert!(m.fired(Switch::FailReads) > 0);
    // The same for the other calls that read.
    assert!(s.get(&id).is_none());
    m.fail_reads(false);
    assert_eq!(s.read(&id).unwrap(), random(2000, 1));
}

#[test]
fn a_changed_byte_is_corrupt() {
    let (s, m, _tmp) = mem_front(|_| {});
    let id = s.put(&random(2000, 2)).unwrap();
    s.sync().unwrap();
    let packs = packs_of(&m);
    assert_eq!(packs.len(), 1);
    m.damage(packs[0], 10);
    let e = s.read(&id).unwrap_err();
    assert!(matches!(e, Error::Corrupt(_)), "a changed byte is Corrupt: {e}");
    assert!(s.get(&id).is_none());
}

#[test]
fn an_unknown_id_is_missing() {
    let (s, _m, _tmp) = mem_front(|_| {});
    let id = Blake3_256.id(b"never put");
    assert!(matches!(s.read(&id), Err(Error::Missing(m)) if m == id));
    // An id of a hash that this build does not know.
    let other = ObjectId([0x77; chunk_store::ID_LEN]);
    assert!(matches!(s.read(&other), Err(Error::UnknownHash(m)) if m == other));
}

#[test]
fn a_lost_lease_fails_every_later_write() {
    let (s, m, _tmp) = mem_front(|_| {});
    let id = s.put(&random(500, 3)).unwrap();
    s.sync().unwrap();
    s.renew().unwrap();
    assert!(!s.is_failed());
    // Another process takes over: the value of the lease is gone.
    let keys = leases_of(&m);
    assert_eq!(keys.len(), 1);
    Values::remove(&*m, Space::Lease, &keys[0]).unwrap();
    let e = s.renew().unwrap_err();
    assert!(matches!(&e, Error::Io(io) if io.to_string().contains("lease")), "{e}");
    assert!(s.is_failed());
    for e in [s.put(b"more").unwrap_err(), s.sync().unwrap_err(), s.renew().unwrap_err()] {
        assert!(matches!(&e, Error::Io(io) if io.to_string().contains("lease of the store is lost")), "{e}");
    }
    // What is stored can still be read.
    assert_eq!(s.read(&id).unwrap(), random(500, 3));
    // The end of a failed front is an error once, and then it is closed.
    assert!(s.close().is_err());
    s.close().unwrap();
}

#[test]
fn a_full_store_is_io_storage_full() {
    let (s, m, _tmp) = mem_front(|_| {});
    m.set_space_left(Some(0));
    s.put(&random(1000, 4)).unwrap();
    let e = s.sync().unwrap_err();
    assert!(matches!(&e, Error::Io(io) if io.kind() == io::ErrorKind::StorageFull), "{e}");
    assert!(m.fired(Switch::SpaceLeft) > 0);
    // A small pack is sealed by the put itself: the put fails the same way.
    // The pack holds an object of 900 bytes, its table entry and its tail.
    let (s, m, _tmp) = mem_front(|t| {
        t.pack_bytes = 1024;
        t.max_object = 900;
    });
    m.set_space_left(Some(0));
    let e = (0..10).find_map(|i| s.put(&random(900, 50 + i)).err()).expect("a put seals a pack");
    assert!(matches!(&e, Error::Io(io) if io.kind() == io::ErrorKind::StorageFull), "{e}");
}

#[test]
fn the_read_only_front_refuses_writes_and_makes_no_lease() {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let store = Store::new(m.clone(), m.clone(), tmp.path().join("scratch"));
    let id = {
        let w = ChunkStore::new(store.clone(), Options::default()).unwrap();
        let id = w.put(&random(900, 5)).unwrap();
        w.close().unwrap();
        id
    };
    assert!(leases_of(&m).is_empty(), "the writer gave its lease back");
    let r = ChunkStore::read_only(store, chunk_store::DEFAULT_HASHER, chunk_store::ChunkProfile::DEFAULT).unwrap();
    assert!(leases_of(&m).is_empty(), "a reader makes no lease");
    assert_eq!(r.read(&id).unwrap(), random(900, 5));
    assert!(r.contains(&id));
    assert!(r.try_contains(&id).unwrap());
    assert_eq!(r.stored_len(&id), Some(900));
    let unknown = Blake3_256.id(b"unknown");
    assert!(!r.contains(&unknown));
    assert!(r.get(&unknown).is_none());
    for e in [r.put(b"x").unwrap_err(), r.sync().unwrap_err()] {
        assert!(matches!(&e, Error::Io(io) if io.to_string().contains("read-only")), "{e}");
    }
    // A front over a reader with no hold has nothing to renew (a held reader renews its hold).
    r.renew().unwrap();
    r.set_compression(Compression::Zstd(5));
    r.close().unwrap();
    // A backend that fails is Io for a reader too.
    m.fail_reads(true);
    assert!(matches!(r.try_contains(&id), Err(Error::Io(_))));
    assert!(leases_of(&m).is_empty());
}

/// A front over a held reader (a tag or a pin mount) renews its hold, and
/// `close` and the drop give the hold back (the lease record is removed).
#[test]
fn a_front_over_a_held_reader_renews_and_gives_the_hold_back() {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let store = Store::new(m.clone(), m.clone(), tmp.path().join("scratch"));
    let opts = Options { read_only: true, ..Options::default() };
    let id = {
        let w = ChunkStore::new(store.clone(), Options::default()).unwrap();
        let id = w.put(&random(900, 5)).unwrap();
        w.publish_tag("t", id, 0).unwrap();
        w.close().unwrap();
        id
    };
    let held = |store: &Store| ChunkStore::on_reader(store.clone(), storage_engine::Reader::open_tag(store, "t", true).unwrap(), opts.clone()).unwrap();
    let r = held(&store);
    assert_eq!(leases_of(&m).len(), 1, "the reader holds the commit");
    r.renew().unwrap();
    r.renew().unwrap();
    assert_eq!(r.read(&id).unwrap(), random(900, 5));
    r.close().unwrap();
    assert!(leases_of(&m).is_empty(), "close gives the hold back");
    r.close().unwrap();
    assert_eq!(r.read(&id).unwrap(), random(900, 5), "reads go on");
    // The drop of a front that was not closed gives the hold back too.
    let r = held(&store);
    assert_eq!(leases_of(&m).len(), 1);
    drop(r);
    assert!(leases_of(&m).is_empty(), "the drop gives the hold back");
    // A hold that was lost makes the renew fail, and the front is failed.
    let r = held(&store);
    for name in leases_of(&m) {
        Values::remove(&*m, Space::Lease, &name).unwrap();
    }
    assert!(matches!(r.renew(), Err(Error::Io(_))));
    assert!(r.is_failed());
}

/// A read through a reader whose hold was lost, and whose pack the collector
/// freed, is an I/O error that says the hold is lost (plan 41-24, pitfall 6).
/// The same read with the hold alive is damage: the commit needs the object,
/// and it is not there.
#[test]
fn a_lost_hold_reads_as_io_not_corrupt() {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let store = Store::new(m.clone(), m.clone(), tmp.path().join("scratch"));
    let id = {
        let w = ChunkStore::new(store.clone(), Options::default()).unwrap();
        let id = w.put(&random(900, 5)).unwrap();
        w.publish_tag("t", id, 0).unwrap();
        w.close().unwrap();
        id
    };
    let opts = Options { read_only: true, ..Options::default() };
    let held = || ChunkStore::on_reader(store.clone(), storage_engine::Reader::open_tag(&store, "t", true).unwrap(), opts.clone()).unwrap();
    // The pack is gone and the hold is alive: damage.
    let r = held();
    SharedPacks::remove(&*m, &packs_of(&m)).unwrap();
    assert!(matches!(r.read(&id), Err(Error::Corrupt(_))), "a missing object of a live commit is damage");
    // The hold is gone too: the collector may have freed the commit, which is no damage.
    for name in leases_of(&m) {
        Values::remove(&*m, Space::Lease, &name).unwrap();
    }
    match r.read(&id) {
        Err(Error::Io(e)) => assert!(e.to_string().contains("hold"), "{e}"),
        other => panic!("a lost hold must read as Io, got {other:?}"),
    }
    assert!(matches!(r.try_contains(&id), Err(Error::Io(_))));
    assert!(r.get(&id).is_none());
}

#[test]
fn map_err_gives_the_kind_that_a_user_must_see() {
    use storage_engine::Error as E;
    let store = |k| E::Store(StoreError::new(k, "test"));
    for k in [
        ErrorKind::Transient,
        ErrorKind::TimedOut,
        ErrorKind::Ambiguous,
        ErrorKind::Io,
        ErrorKind::Unsupported,
        ErrorKind::NotFound,
        ErrorKind::AlreadyExists,
        ErrorKind::CasConflict,
    ] {
        assert!(matches!(chunk_store::engine::map_err(store(k)), Error::Io(_)), "{k:?} is Io");
    }
    assert!(matches!(chunk_store::engine::map_err(store(ErrorKind::Corrupt)), Error::Corrupt(_)));
    let full = chunk_store::engine::map_err(store(ErrorKind::NoSpace));
    assert!(matches!(&full, Error::Io(io) if io.kind() == io::ErrorKind::StorageFull));
    let unfinished = chunk_store::engine::map_err(E::Unfinished(StoreError::new(ErrorKind::Ambiguous, "test")));
    assert!(matches!(unfinished, Error::Io(_)));
    let io = chunk_store::engine::map_err(E::Io(io::Error::from(io::ErrorKind::BrokenPipe)));
    assert!(matches!(&io, Error::Io(io) if io.kind() == io::ErrorKind::BrokenPipe));
    assert!(matches!(chunk_store::engine::map_err(E::Corrupt("x".into())), Error::Corrupt(s) if s == "x"));
    let id = Blake3_256.id(b"m");
    assert!(matches!(chunk_store::engine::map_err(E::Missing(id)), Error::Missing(m) if m == id));
    for (e, what) in [
        (E::LeaseLost, "lease"),
        (E::BranchBusy, "branch"),
        (E::NameTaken, "name"),
        (E::CollectorBusy, "collector"),
        (E::Stopped, "stopped"),
    ] {
        let m = chunk_store::engine::map_err(e);
        assert!(matches!(&m, Error::Io(io) if io.to_string().contains(what)), "{what}: {m}");
    }
    let nf = chunk_store::engine::map_err(E::NotFound);
    assert!(matches!(&nf, Error::Io(io) if io.kind() == io::ErrorKind::NotFound));
    let bad = chunk_store::engine::map_err(E::BadInput("why".into()));
    assert!(matches!(&bad, Error::Io(io) if io.kind() == io::ErrorKind::InvalidInput));
}

#[test]
fn a_closed_front_gives_an_error_and_a_second_close_is_ok() {
    let s = ChunkStore::in_memory().unwrap();
    let id = s.put(b"before the close").unwrap();
    s.sync().unwrap();
    s.close().unwrap();
    s.close().unwrap();
    for e in [s.put(b"after").unwrap_err(), s.sync().unwrap_err(), s.read(&id).unwrap_err()] {
        assert!(matches!(&e, Error::Io(io) if io.to_string().contains("closed")), "{e}");
    }
}

#[test]
fn close_makes_the_objects_durable_without_a_sync() {
    let tmp = TempDir::new().unwrap();
    let id = {
        let s = ChunkStore::open(tmp.path(), Options::default()).unwrap();
        let id = s.put(b"only closed").unwrap();
        s.close().unwrap();
        id
    };
    let s = ChunkStore::open(tmp.path(), Options::default()).unwrap();
    assert_eq!(s.read(&id).unwrap(), b"only closed");
}

#[test]
fn a_dropped_front_gives_its_lease_back() {
    let (s, m, _tmp) = mem_front(|_| {});
    assert_eq!(leases_of(&m).len(), 1);
    drop(s);
    assert!(leases_of(&m).is_empty());
}

#[test]
fn in_memory_store_works() {
    let s = ChunkStore::in_memory().unwrap();
    let id = s.put(&random(4000, 6)).unwrap();
    assert_eq!(s.read(&id).unwrap(), random(4000, 6));
    s.sync().unwrap();
    assert!(!s.is_failed());
}

#[test]
fn the_gc_sorter_sorts_in_the_scratch_directory() {
    let tmp = TempDir::new().unwrap();
    let scratch = tmp.path().join("my-scratch");
    let opts = Options { scratch: Some(scratch.clone()), ..Options::default() };
    let s = ChunkStore::open(&tmp.path().join("store"), opts).unwrap();
    assert!(scratch.is_dir(), "the scratch option sets the directory");
    let mut sorter = s.gc_sorter::<4>("test").unwrap();
    for n in [9u32, 3, 7, 1, 5] {
        sorter.push(n.to_be_bytes()).unwrap();
    }
    let sorted = sorter.finish().unwrap();
    let mut r = sorted.reader().unwrap();
    let mut got = Vec::new();
    while let Some(rec) = r.next_rec().unwrap() {
        got.push(u32::from_be_bytes(rec));
    }
    assert_eq!(got, [1, 3, 5, 7, 9]);
}

#[test]
fn set_compression_applies_to_the_next_objects_and_a_bad_level_is_ignored() {
    // Words of a small dictionary, in a random order: zstd gains more at level 19.
    let dict: Vec<Vec<u8>> = (0..3000u64).map(|i| random(3 + (i as usize % 7), 5000 + i).into_iter().map(|b| b'a' + b % 26).collect()).collect();
    let order = random(60_000, 77);
    let text: Vec<u8> = order.iter().flat_map(|b| [dict[(*b as usize * 11 + 3) % 3000].clone(), vec![b' ']].concat()).collect();
    let text = text[..200_000.min(text.len())].to_vec();
    let mut other = text.clone();
    other[0] ^= 1;
    let (s, m, _tmp) = mem_front(|_| {});
    let a = s.put(&text).unwrap();
    s.sync().unwrap();
    s.set_compression(Compression::Zstd(19));
    let b = s.put(&other).unwrap();
    s.sync().unwrap();
    s.set_compression(Compression::Zstd(100_000));
    s.set_compression(Compression::Zstd(19));
    let c = s.put(b"still works").unwrap();
    s.sync().unwrap();
    assert_eq!(s.read(&a).unwrap(), text);
    assert_eq!(s.read(&b).unwrap(), other);
    assert_eq!(s.read(&c).unwrap(), b"still works");
    // The pack of an object is the stored form, a table of one entry and a tail.
    let lens: Vec<u64> = packs_of(&m).into_iter().map(|p| p.len).collect();
    let (l1, l19) = (zstd::bulk::compress(&text, 1).unwrap().len() as u64, zstd::bulk::compress(&other, 19).unwrap().len() as u64);
    assert!(l19 + 400 < l1, "the test text must be much smaller at level 19");
    let frame = |stored: u64| lens.iter().any(|l| *l >= stored && *l - stored < 200);
    assert!(frame(l1) && frame(l19), "packs {lens:?} for stored sizes {l1} and {l19}");
}

#[test]
fn a_zstd_level_that_zstd_does_not_know_is_refused_at_open() {
    let tmp = TempDir::new().unwrap();
    let opts = Options { compression: chunk_store::Compression::Zstd(100_000), ..Options::default() };
    let e = ChunkStore::open(tmp.path(), opts).err().expect("an error");
    assert!(matches!(&e, Error::Io(io) if io.kind() == io::ErrorKind::InvalidInput), "{e}");
}

#[test]
fn a_failed_flush_in_close_keeps_the_objects_for_the_next_close() {
    let tmp = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let store = Store::new(m.clone(), m.clone(), tmp.path().join("scratch"));
    let s = ChunkStore::new(store.clone(), Options::default()).unwrap();
    let id = s.put(&random(3000, 8)).unwrap();
    m.fail_writes(true);
    let e = s.close().unwrap_err();
    assert!(matches!(e, Error::Io(_)), "{e}");
    assert!(m.fired(Switch::FailWrites) > 0);
    // The writer is still there: the object is readable and the next close works.
    assert_eq!(s.read(&id).unwrap(), random(3000, 8));
    m.fail_writes(false);
    s.close().unwrap();
    let r = ChunkStore::new(store, Options::default()).unwrap();
    assert_eq!(r.read(&id).unwrap(), random(3000, 8));
}

#[test]
fn the_same_zstd_level_keeps_the_writer_and_a_new_level_makes_a_new_one() {
    let (s, m, _tmp) = mem_front(|_| {});
    let first = leases_of(&m);
    assert_eq!(first.len(), 1);
    s.set_compression(Compression::Zstd(1));
    assert_eq!(leases_of(&m), first, "the level is the same: the same writer");
    s.set_compression(Compression::Zstd(2));
    let now = leases_of(&m);
    assert_eq!(now.len(), 1, "the old lease is given back");
    assert_ne!(now, first, "a new level is a new writer");
    s.set_compression(Compression::None);
    assert_ne!(leases_of(&m), now, "no compression is a new writer too");
}

/// After `set_compression(None)` text goes into the packs as it is.
#[test]
fn set_compression_none_stores_the_next_objects_raw() {
    let text = b"text that zstd makes much shorter. ".repeat(4000);
    let (s, m, _tmp) = mem_front(|_| {});
    s.set_compression(Compression::None);
    let id = s.put(&text).unwrap();
    s.sync().unwrap();
    assert_eq!(s.read(&id).unwrap(), text);
    let lens: Vec<u64> = packs_of(&m).into_iter().map(|p| p.len).collect();
    assert!(lens.iter().any(|l| *l >= text.len() as u64), "packs {lens:?}: the object is raw");
}

/// The old call with a bare level is still there; it gives `Compression::Zstd`.
#[test]
#[allow(deprecated, reason = "the test of the deprecated shim")]
fn set_zstd_level_is_set_compression_with_a_level() {
    let (s, m, _tmp) = mem_front(|_| {});
    let first = leases_of(&m);
    s.set_zstd_level(1);
    assert_eq!(leases_of(&m), first, "Zstd(1) is the level of the open");
    s.set_zstd_level(4);
    assert_ne!(leases_of(&m), first, "a new level is a new writer");
}

/// INT-06: no call into the front runs under a lock of rank Store or higher.
/// The check is on in debug builds only.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "lock rank violation: store call")]
fn a_front_call_under_a_store_lock_panics() {
    let s = ChunkStore::in_memory().unwrap();
    let lock = chunk_store::sync::Mutex::new(chunk_store::sync::Rank::Store, ());
    let _held = lock.lock();
    let _ = s.put(&random(100, 1));
}

#[test]
fn a_front_call_with_no_lock_works() {
    let s = ChunkStore::in_memory().unwrap();
    let id = s.put(&random(100, 1)).unwrap();
    assert_eq!(s.read(&id).unwrap(), random(100, 1));
}

/// A lock of a lower rank than Store is allowed around a front call, as the
/// metadata and the file code do it.
#[test]
fn a_front_call_under_a_lower_rank_lock_works() {
    let s = ChunkStore::in_memory().unwrap();
    let lock = chunk_store::sync::Mutex::new(chunk_store::sync::Rank::Short, ());
    let _held = lock.lock();
    let id = s.put(&random(100, 2)).unwrap();
    assert!(s.contains(&id));
}
