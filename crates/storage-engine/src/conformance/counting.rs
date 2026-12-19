//! For tests: a backend that counts its requests, and a store of many packs.
//!
//! [`CountingStore`] holds the packs and the values of one store and passes
//! each call on. While it is armed, it counts what a request costs on S3: GET
//! of a pack, GET of a snapshot object, GET of a value, LIST calls and the
//! items that they give. Each kind has its own counter, so a test can tell a
//! cost that grows with the packs from a cost that does not.

use crate::store::Clock;
use crate::{ObjectId, Store, Tuning, Writer};
use std::fs::File;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use storage::mem_shared::MemShared;
use storage::{Listed, PackName, SharedPacks, SnapName, Space, Values, Version};

/// What a [`CountingStore`] counted since it was armed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Calls of `SharedPacks::read` (one GET with a range each).
    pub pack_gets: u64,
    /// The calls of `read` whose range ends at the end of the pack: the read of
    /// a pack table (the tail of the pack).
    pub table_reads: u64,
    /// Calls of `snap_read`, and one for each call of `snap_copy` (one GET).
    pub snap_gets: u64,
    /// The bytes that `snap_read` asked for, and the bytes of the pieces of
    /// `snap_copy`.
    pub snap_bytes: u64,
    /// Calls of `Values::get`.
    pub value_gets: u64,
    /// Calls of `SharedPacks::each` (LIST of packs).
    pub pack_lists: u64,
    /// The packs that those calls gave.
    pub packs_listed: u64,
    /// Calls of `snap_each` (LIST of snapshot objects).
    pub snap_lists: u64,
    /// The snapshot objects that those calls gave.
    pub snaps_listed: u64,
    /// Calls of `Values::list`.
    pub value_lists: u64,
    /// The calls of `Values::list` of the records of bad copies (#719), also
    /// counted in `value_lists`: a writer lists them at its open and at each
    /// full refresh.
    pub badcopy_lists: u64,
    /// The pairs that those calls gave.
    pub values_listed: u64,
    /// Calls of `write`, `write_shared` and `snap_write`.
    pub puts: u64,
    /// Calls of `Values::swap`.
    pub value_swaps: u64,
}

impl Counts {
    /// The requests that a branch open pays for, in one number: GETs, LIST
    /// calls and listed items of packs, snapshot objects and values.
    pub fn requests(&self) -> u64 {
        self.pack_gets + self.snap_gets + self.value_gets + self.pack_lists + self.snap_lists + self.value_lists
    }
}

#[derive(Default)]
struct Atoms {
    pack_gets: AtomicU64,
    table_reads: AtomicU64,
    snap_gets: AtomicU64,
    snap_bytes: AtomicU64,
    value_gets: AtomicU64,
    pack_lists: AtomicU64,
    packs_listed: AtomicU64,
    snap_lists: AtomicU64,
    snaps_listed: AtomicU64,
    value_lists: AtomicU64,
    badcopy_lists: AtomicU64,
    values_listed: AtomicU64,
    puts: AtomicU64,
    value_swaps: AtomicU64,
}

/// The packs and the values of one store, with counts of the requests. Make
/// the store of a test on it, `arm` it before the step to measure, and read
/// `counts` after the step.
pub struct CountingStore {
    packs: Arc<dyn SharedPacks>,
    values: Arc<dyn Values>,
    armed: AtomicBool,
    n: Atoms,
}

impl CountingStore {
    /// A counting store over `packs` and `values`. It is not armed.
    pub fn new(packs: Arc<dyn SharedPacks>, values: Arc<dyn Values>) -> Arc<CountingStore> {
        Arc::new(CountingStore { packs, values, armed: AtomicBool::new(false), n: Atoms::default() })
    }

    /// A counting store over a new memory backend.
    pub fn memory() -> Arc<CountingStore> {
        let m = Arc::new(MemShared::new());
        CountingStore::new(m.clone(), m)
    }

    /// Sets all counts to 0 and starts to count.
    pub fn arm(&self) {
        self.reset();
        self.armed.store(true, Ordering::SeqCst);
    }

    /// Stops the count. The counts stay.
    pub fn disarm(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }

    /// The counts since `arm`.
    pub fn counts(&self) -> Counts {
        let g = |a: &AtomicU64| a.load(Ordering::SeqCst);
        let n = &self.n;
        Counts {
            pack_gets: g(&n.pack_gets),
            table_reads: g(&n.table_reads),
            snap_gets: g(&n.snap_gets),
            snap_bytes: g(&n.snap_bytes),
            value_gets: g(&n.value_gets),
            pack_lists: g(&n.pack_lists),
            packs_listed: g(&n.packs_listed),
            snap_lists: g(&n.snap_lists),
            snaps_listed: g(&n.snaps_listed),
            value_lists: g(&n.value_lists),
            badcopy_lists: g(&n.badcopy_lists),
            values_listed: g(&n.values_listed),
            puts: g(&n.puts),
            value_swaps: g(&n.value_swaps),
        }
    }

    /// Arms, runs `f`, disarms, and gives the result with the counts of `f`.
    pub fn count<T>(&self, f: impl FnOnce() -> T) -> (T, Counts) {
        self.arm();
        let out = f();
        self.disarm();
        (out, self.counts())
    }

    fn reset(&self) {
        let n = &self.n;
        for a in [
            &n.pack_gets,
            &n.table_reads,
            &n.snap_gets,
            &n.snap_bytes,
            &n.value_gets,
            &n.pack_lists,
            &n.packs_listed,
            &n.snap_lists,
            &n.snaps_listed,
            &n.value_lists,
            &n.badcopy_lists,
            &n.values_listed,
            &n.puts,
            &n.value_swaps,
        ] {
            a.store(0, Ordering::SeqCst);
        }
    }

    fn bump(&self, a: &AtomicU64, by: u64) {
        if self.armed.load(Ordering::SeqCst) {
            a.fetch_add(by, Ordering::SeqCst);
        }
    }

    /// The number of packs in the store, counted with no effect on the counts.
    pub fn pack_count(&self) -> storage::Result<u64> {
        let mut n = 0;
        self.packs.each(&mut |_| {
            n += 1;
            Ok(())
        })?;
        Ok(n)
    }
}

impl SharedPacks for CountingStore {
    fn max_pack(&self) -> u64 {
        self.packs.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.bump(&self.n.puts, 1);
        self.packs.write(name, data)
    }
    fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.bump(&self.n.puts, 1);
        self.packs.write_shared(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.bump(&self.n.pack_gets, 1);
        if off + buf.len() as u64 >= name.len {
            self.bump(&self.n.table_reads, 1);
        }
        self.packs.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.packs.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.bump(&self.n.pack_lists, 1);
        self.packs.each(&mut |l| {
            self.bump(&self.n.packs_listed, 1);
            f(l)
        })
    }
    fn snap_write(&self, name: SnapName, from: &File) -> storage::Result<()> {
        self.bump(&self.n.puts, 1);
        self.packs.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.bump(&self.n.snap_gets, 1);
        self.bump(&self.n.snap_bytes, buf.len() as u64);
        self.packs.snap_read(name, off, buf)
    }
    /// One copy is one GET, so this passes the call on and does not loop over
    /// `snap_read` as the default does.
    fn snap_copy(&self, name: SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        self.bump(&self.n.snap_gets, 1);
        self.packs.snap_copy(name, &mut |off, piece| {
            self.bump(&self.n.snap_bytes, piece.len() as u64);
            to(off, piece)
        })
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.bump(&self.n.snap_lists, 1);
        self.packs.snap_each(&mut |s| {
            self.bump(&self.n.snaps_listed, 1);
            f(s)
        })
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.packs.snap_remove(names)
    }
}

impl Values for CountingStore {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.bump(&self.n.value_gets, 1);
        self.values.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        self.bump(&self.n.value_swaps, 1);
        self.values.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.values.remove(space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.values.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.bump(&self.n.value_lists, 1);
        if space == Space::BadCopy {
            self.bump(&self.n.badcopy_lists, 1);
        }
        let got = self.values.list(space, prefix, after, limit)?;
        self.bump(&self.n.values_listed, got.len() as u64);
        Ok(got)
    }
}

/// A store of one-entry packs that a tag keeps alive.
pub struct Packed {
    /// The store, on `counting` and the clock that the caller gave.
    pub store: Store,
    /// The backend of `store`. It is not armed.
    pub counting: Arc<CountingStore>,
    /// The name of the tag.
    pub tag: String,
    /// The objects of the tag: one for each pack, and then the node.
    pub ids: Vec<ObjectId>,
}

/// The tuning of [`store_with_packs`]: an object of 2 KiB goes to a pack of its
/// own.
pub fn one_entry_tuning() -> Tuning {
    Tuning { small_object_max: 1 << 10, large_object_min: 2 << 10, ..Tuning::default() }
}

/// A store on a new memory backend (through a [`CountingStore`]) and `clock`,
/// with `n` blobs of 2 KiB that do not compress. Each is in a pack of its own.
/// A node links them, and the tag `tag` keeps the node: no round of the
/// collector may delete a pack. The store has `n + 1` packs or more (the node
/// has an ordinary pack, and the tag may have more objects).
pub fn store_with_packs(n: u64, clock: Arc<dyn Clock>) -> Packed {
    let counting = CountingStore::memory();
    let mut store = Store::new(counting.clone(), counting.clone(), std::env::temp_dir());
    store.clock = clock;
    store.t = one_entry_tuning();
    let w = Writer::open(&store).expect("open a writer");
    let mut ids: Vec<ObjectId> = (0..n)
        .map(|k| w.put(&blob_bytes(k, 2 << 10)).expect("put a blob"))
        .collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&super::node(&ids), &refs).expect("put the node");
    w.publish_with_snapshot("keep", root, 1, b"", &super::TestRefs).expect("publish the tag");
    w.close().expect("close the writer");
    ids.push(root);
    Packed { store, counting, tag: "keep".to_string(), ids }
}

/// `len` bytes that do not compress, from `seed`. The blob `k` of
/// [`store_with_packs`] is `blob_bytes(k, 2 << 10)`.
pub fn blob_bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// An index that a test builds with no pack: `2^bits` shards with
/// `per_shard` ids each (the ids of `id_of(k)` that fall in each shard, in
/// rising order), each entry in a pack name that no pack has (the lookup of
/// the index reads no pack), and a filter object for each shard sized for
/// `filter_ids` ids per shard (an upper bound gives more pages). The
/// manifest is written as build `number`. Gives the entries.
pub fn synthetic_index(
    store: &Store,
    bits: u8,
    per_shard: usize,
    filter_ids: u64,
    number: u64,
) -> crate::Result<Vec<(ObjectId, storage::PackName)>> {
    use crate::store_index::{RunWriter, shard_of};
    let shards = 1usize << bits;
    let mut found: Vec<Vec<ObjectId>> = vec![Vec::new(); shards];
    let mut k = 0u64;
    while found.iter().any(|f| f.len() < per_shard) {
        let id = store.hasher.id(format!("synthetic {k}").as_bytes());
        k += 1;
        let s = shard_of(&id, bits);
        if found[s].len() < per_shard {
            found[s].push(id);
        }
    }
    let mut all: Vec<ObjectId> = found.into_iter().flatten().collect();
    all.sort();
    let entries: Vec<(ObjectId, storage::PackName)> = all
        .iter()
        .enumerate()
        .map(|(n, id)| {
            let mut key = [0u8; 33];
            key[0] = store.hasher.tag();
            key[1..9].copy_from_slice(&(n as u64).to_be_bytes());
            (*id, storage::PackName { key: storage::PackKey(key), len: 4096 })
        })
        .collect();
    let num = AtomicU64::new(1 << 32);
    let mut origin = || Ok(crate::snapshot::Origin { writer: storage::WriterId(0x51e7), num: num.fetch_add(1, Ordering::Relaxed) });
    let mut w = RunWriter::new(store, bits, &mut origin)?.with_filters(filter_ids << bits);
    for (id, pack) in &entries {
        w.push(*id, *pack, crate::Loc { pack: 0, off: 0, stored: 100, raw: 100, kind: 0 })?;
    }
    let manifest = w.finish()?;
    crate::store_index::publish(store, number, &manifest)?;
    Ok(entries)
}
