//! For tests: a store with faults, and a model with a checker.

pub mod counting;
pub mod log_home;
pub mod model;
pub mod sim;

pub use log_home::{MemHome, VirtualClock};

use crate::error::Result;
use crate::record::Commit;
use crate::{ObjectId, Reader, Refs, Writer};
use storage::PackName;
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};

/// Publishes a tag whose pack list has `packs` (in rising order of the
/// key) and whose record has no inline pack, through the steps of a tag of
/// `w`. It does not check that the packs are there (D-10 tests: a list of
/// synthetic names). Gives the commit and the most entries that the list
/// builder held.
pub fn publish_listed(
    w: &Writer,
    tag: &str,
    root: ObjectId,
    kind: u8,
    packs: &mut dyn Iterator<Item = PackName>,
) -> Result<(Commit, usize)> {
    w.publish_list(tag, root, kind, b"", packs)
}

/// A branch commit of `w` whose list is a list of `packs` (in rising order
/// of the key) with the packs of the commit, through the steps of a commit
/// of `w`. It does not check that the packs are there (D-10 tests: a big
/// head of synthetic names).
pub fn commit_listed(w: &Writer, root: ObjectId, kind: u8, packs: &mut dyn Iterator<Item = PackName>) -> Result<Commit> {
    w.commit_listed(root, kind, packs)
}

/// The most entries of pack lists that a commit or a tag of `w` held at one
/// time (D-10).
pub fn list_peak(w: &Writer) -> usize {
    w.list_peak()
}

/// One collector round, and the most names of named packs that it held in
/// RAM at one time (D-10).
pub fn collect_peak(store: &crate::Store, refs: &dyn Refs, o: &crate::CollectOptions) -> Result<(crate::Collected, usize)> {
    crate::collect::collect_peak(store, refs, o)
}

/// Writes a state of the collector that names `packs` as condemned, as a
/// round does at its step 6 (D-10 tests: a commit drops a pack that the
/// collector named).
pub fn condemn(store: &crate::Store, packs: &[PackName]) -> Result<()> {
    let old = store.get(storage::Space::Gc, crate::store::GC_KEY)?.map(|(_, v)| v);
    let gc = crate::record::Gc { owner: 77, seq: 1, round: 1, condemned: packs.to_vec(), ..crate::record::Gc::default() };
    storage::swap_sure(&*store.values, storage::Space::Gc, crate::store::GC_KEY, old.as_ref(), &gc.to_bytes())?;
    Ok(())
}

/// The packs that the state of the collector names as condemned now: a
/// round is between its condemn (step 6) and its doom (step 10). Empty when
/// no collector ran.
pub fn condemned(store: &crate::Store) -> Result<Vec<PackName>> {
    Ok(store.gc_state()?.map(|(g, _)| g.condemned).unwrap_or_default())
}

/// Random numbers from a seed.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    pub fn number(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.number() % n.max(1)
    }

    pub fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len.div_ceil(8))
            .flat_map(|_| self.number().to_le_bytes())
            .take(len)
            .collect()
    }
}

/// Objects of the tests: kind 0 has bytes, kind `n` has ids of kind `n - 1`.
pub struct TestRefs;

impl Refs for TestRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
        if kind == 0 {
            return Ok(Vec::new());
        }
        let (ids, rest) = data.as_chunks::<33>();
        assert!(rest.is_empty(), "a node has whole ids");
        Ok(ids.iter().map(|id| (ObjectId(*id), kind - 1)).collect())
    }
}

/// The bytes of a small object that many trees have.
pub fn blob(n: u64) -> Vec<u8> {
    Rng::new(n).bytes(40 + (n % 5) as usize * 17)
}

/// The bytes of a node.
pub fn node(ids: &[ObjectId]) -> Vec<u8> {
    ids.iter().flat_map(|id| id.0).collect()
}

/// The numbers of the blobs of a tree, in two levels.
pub type Shape = Vec<Vec<u64>>;

pub fn shape(rng: &mut Rng, pool: u64) -> Shape {
    (0..1 + rng.below(3))
        .map(|_| (0..1 + rng.below(4)).map(|_| rng.below(pool)).collect())
        .collect()
}

/// The root of a shape, under the default hash (BLAKE3).
pub fn root_of(shape: &Shape) -> ObjectId {
    root_of_with(DEFAULT_HASHER, shape)
}

/// The root of a shape, under this hash.
pub fn root_of_with(hasher: &dyn ObjectHasher, shape: &Shape) -> ObjectId {
    let nodes: Vec<ObjectId> = shape
        .iter()
        .map(|g| {
            let ids: Vec<ObjectId> = g.iter().map(|n| hasher.id(&blob(*n))).collect();
            hasher.id(&node(&ids))
        })
        .collect();
    hasher.id(&node(&nodes))
}

/// Puts a tree. `step` runs between the puts. The root has the kind 2.
pub fn put_tree(
    w: &Writer,
    shape: &Shape,
    step: &mut dyn FnMut() -> Result<()>,
) -> Result<ObjectId> {
    let mut nodes = Vec::new();
    for group in shape {
        let mut ids = Vec::new();
        for n in group {
            ids.push(w.put(&blob(*n))?);
            step()?;
        }
        let refs: Vec<_> = ids.iter().map(|id| (*id, 0)).collect();
        nodes.push(w.put_node(&node(&ids), &refs)?);
        step()?;
    }
    let refs: Vec<_> = nodes.iter().map(|id| (*id, 1)).collect();
    w.put_node(&node(&nodes), &refs)
}

/// Reads all of a commit. The bytes are checked by their ids.
pub fn read_all(r: &Reader) -> Result<usize> {
    let mut n = 0;
    crate::walk(r, &TestRefs, &mut |_, _, _| {
        n += 1;
        Ok(())
    })?;
    Ok(n)
}

/// A test seam: moves the pack `from` as a round of the format 10 rules does.
/// It writes a copy with the same objects at the same places under another
/// origin (thus another key), a `moved/` record from `from` to the copy, and
/// then removes `from`. It gives the name of the copy.
pub fn move_pack(store: &crate::Store, from: storage::PackName, origin: crate::Origin) -> Result<storage::PackName> {
    let mut data = vec![0; from.len as usize];
    let n = store.again(|| store.packs.read(from, 0, &mut data))?;
    if n != data.len() {
        return Err(crate::error::corrupt("a short pack"));
    }
    crate::pack::set_origin(&mut data, origin);
    let key = storage::PackKey(crate::pack::key_of(store.hasher, &data).0);
    let to = storage::PackName { key, len: data.len() as u64 };
    store.again(|| store.packs.write(to, &data))?;
    let record = crate::record::moved_to_bytes(&[to]);
    let key = from.key.to_string();
    storage::swap_sure(&*store.values, storage::Space::Moved, &key, None, &record)?;
    store.again(|| store.packs.remove(&[from]))?;
    Ok(to)
}
