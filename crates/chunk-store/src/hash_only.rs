//! The hash-only front of the chunk store ([`crate::ChunkStore::hash_only`]):
//! the IDs of a writer front, with no writer, no lease and no write to the
//! store. A seed uses it to compute the tree key of a source before it writes
//! (#623): when a tag of that name has the same tree, nothing is written.
//!
//! A hash-only front keeps some objects readable ([`Keep`]): the metadata
//! maps read their nodes back while they build a tree. The kept objects are
//! files on host scratch, one file per object, in a directory of the front
//! that goes when the front is dropped. There is no index of them in RAM, so
//! the RAM of the front does not grow with the tree.

use crate::{hasher_by_tag, Error, ObjectId, Result};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Which objects a hash-only front keeps readable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Every object: the front of the metadata maps, which read their nodes
    /// back during a build.
    All,
    /// The objects of `put_kind` with a kind other than 0 (the file manifest
    /// nodes), not the plain chunks of `put`.
    Nodes,
    /// No object: each read is `Error::Missing`.
    Nothing,
}

/// What a hash-only front holds: its [`Keep`] and its kept objects.
pub(crate) struct HashOnly {
    keep: Keep,
    kept: Kept,
}

impl HashOnly {
    /// A front that keeps the objects of `keep` in a new directory below
    /// `base`.
    pub(crate) fn new(base: &Path, keep: Keep) -> io::Result<HashOnly> {
        Ok(HashOnly { keep, kept: Kept::new(base)? })
    }

    /// The directory of the front: its scratch directory too.
    pub(crate) fn dir(&self) -> &Path {
        self.kept.dir()
    }

    /// The put of the object `id` of `kind`: it is kept when the [`Keep`] of
    /// the front asks for it.
    pub(crate) fn put(&self, id: &ObjectId, kind: u8, data: &[u8]) -> Result<()> {
        let keep = match self.keep {
            Keep::All => true,
            Keep::Nodes => kind != 0,
            Keep::Nothing => false,
        };
        if keep {
            self.kept.put(id, data)?;
        }
        Ok(())
    }

    /// The bytes of a kept object, or `Error::Missing`.
    pub(crate) fn read(&self, id: &ObjectId) -> Result<Vec<u8>> {
        match self.keep {
            Keep::Nothing => Err(Error::Missing(*id)),
            Keep::All | Keep::Nodes => self.kept.read(id),
        }
    }

    /// True when the object `id` is kept.
    pub(crate) fn contains(&self, id: &ObjectId) -> bool {
        self.keep != Keep::Nothing && self.kept.contains(id)
    }
}

/// The kept objects of one hash-only front: one file per object below a
/// directory of the front.
pub(crate) struct Kept {
    dir: PathBuf,
}

/// The counter of the directory names and of the temporary file names of
/// this process (with the pid, as in `ChunkStore::on_mem_tuned`).
static NEXT: AtomicU64 = AtomicU64::new(0);

/// How many names a new store tries when a directory of the same name is
/// there (a directory of a process that had the same pid and did not end).
const DIR_TRIES: usize = 1024;

impl Kept {
    /// A new, empty store in a directory of its own below `base`. `base` is
    /// made when it is not there.
    pub(crate) fn new(base: &Path) -> io::Result<Kept> {
        std::fs::create_dir_all(base)?;
        let pid = std::process::id();
        for _ in 0..DIR_TRIES {
            let dir = base.join(format!("slicefs-hash-only-{pid}-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Kept { dir }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("no free name for a hash-only scratch directory below {}", base.display())))
    }

    /// The directory of this store.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file of the object `id`: 256 subdirectories by the first byte of
    /// the digest (the first byte of an ID is the hash tag, the same for each
    /// object of a store).
    fn path(&self, id: &ObjectId) -> PathBuf {
        let hex = id.to_hex();
        self.dir.join(&hex[2..4]).join(hex)
    }

    /// Keeps `data` as the object `id`. True when it wrote the file, false
    /// when the object was kept already. Many threads can keep one object at
    /// the same time: each writes a temporary file of its own and renames it
    /// to the name of the object, so a reader sees all bytes or no file.
    pub(crate) fn put(&self, id: &ObjectId, data: &[u8]) -> io::Result<bool> {
        let path = self.path(id);
        if path.exists() {
            return Ok(false);
        }
        let parent = path.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(".tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let written = std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        written.map(|()| true)
    }

    /// The bytes of the kept object `id`, or `Error::Missing`. A file whose
    /// bytes do not give `id` is `Error::Corrupt`.
    pub(crate) fn read(&self, id: &ObjectId) -> Result<Vec<u8>> {
        let hasher = hasher_by_tag(id.tag()).ok_or(Error::UnknownHash(*id))?;
        let bytes = match std::fs::read(self.path(id)) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Error::Missing(*id)),
            Err(e) => return Err(Error::Io(e)),
        };
        match hasher.id(&bytes) == *id {
            true => Ok(bytes),
            false => Err(Error::Corrupt(format!("the kept object {id:?} of a hash-only front does not match its ID"))),
        }
    }

    /// True when the object `id` is kept.
    pub(crate) fn contains(&self, id: &ObjectId) -> bool {
        self.path(id).exists()
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hasher_by_name, ObjectHasher};
    use std::sync::Barrier;

    fn blake3() -> &'static dyn ObjectHasher {
        hasher_by_name("blake3-256").unwrap()
    }

    /// The files below `dir`, at any depth.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    todo.push(p);
                } else {
                    out.push(p);
                }
            }
        }
        out
    }

    #[test]
    fn hash_only_kept_object_put_twice_is_written_once() {
        let base = tempfile::tempdir().unwrap();
        let kept = Kept::new(base.path()).unwrap();
        let data = b"one kept object".to_vec();
        let id = blake3().id(&data);
        assert!(kept.put(&id, &data).unwrap(), "the first put writes the file");
        let written = files(kept.dir());
        assert_eq!(written.len(), 1);
        let before = std::fs::metadata(&written[0]).unwrap().modified().unwrap();
        assert!(!kept.put(&id, &data).unwrap(), "the second put finds the file and writes nothing");
        assert_eq!(files(kept.dir()), written, "no other file");
        assert_eq!(std::fs::metadata(&written[0]).unwrap().modified().unwrap(), before);
        assert_eq!(kept.read(&id).unwrap(), data);
    }

    #[test]
    fn hash_only_kept_object_of_8_threads_at_once_reads_back() {
        let base = tempfile::tempdir().unwrap();
        let kept = Kept::new(base.path()).unwrap();
        let data: Vec<u8> = (0..70_000u32).map(|i| (i * 7) as u8).collect();
        let id = blake3().id(&data);
        let start = Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    start.wait();
                    kept.put(&id, &data).unwrap();
                });
            }
        });
        assert_eq!(kept.read(&id).unwrap(), data);
        assert_eq!(files(kept.dir()).len(), 1, "one file, no temp file left");
    }

    #[test]
    fn hash_only_kept_dir_is_unique_and_gone_after_drop() {
        let base = tempfile::tempdir().unwrap();
        let a = Kept::new(base.path()).unwrap();
        let b = Kept::new(base.path()).unwrap();
        assert_ne!(a.dir(), b.dir(), "each front has its own directory");
        for k in [&a, &b] {
            assert_eq!(k.dir().parent(), Some(base.path()));
            let name = k.dir().file_name().unwrap().to_str().unwrap();
            assert!(name.contains(&std::process::id().to_string()), "{name}: the pid is in the name");
        }
        let data = b"x".to_vec();
        a.put(&blake3().id(&data), &data).unwrap();
        let (da, db) = (a.dir().to_path_buf(), b.dir().to_path_buf());
        drop(a);
        assert!(!da.exists(), "the directory goes with its front");
        assert!(db.exists(), "the other front keeps its directory");
        drop(b);
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0, "nothing is left below the base");
    }

    // ── The front (`ChunkStore::hash_only`) ──────────────────────────────────

    use crate::file::{FileWriter, K_SFM};
    use crate::{ChunkProfile, ChunkStore, Options};
    use std::sync::Arc;
    use storage::mem_shared::MemShared;

    /// `n` xorshift64 bytes from the start state `seed`.
    fn xorshift(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn opts(hasher: &'static dyn ObjectHasher, profile: ChunkProfile, scratch: &Path) -> Options {
        Options { hasher, profile, scratch: Some(scratch.to_path_buf()), ..Options::default() }
    }

    /// A writer front on a store in RAM.
    fn writer(o: Options) -> ChunkStore {
        ChunkStore::on_mem(Arc::new(MemShared::new()), o).unwrap()
    }

    /// A whole file through `FileWriter`: its key.
    fn file_key(s: &ChunkStore, data: &[u8]) -> ObjectId {
        let mut f = FileWriter::new();
        f.write(s, data).unwrap();
        f.finish(s).unwrap()
    }

    /// The IDs of `put`, `put_kind` and of a whole file on a hash-only front
    /// are the IDs of a writer front with the same hasher and profile.
    fn ids_equal(name: &str, profile: ChunkProfile) {
        let hasher = hasher_by_name(name).unwrap();
        let base = tempfile::tempdir().unwrap();
        let w = writer(opts(hasher, profile, &base.path().join("w")));
        let h = ChunkStore::hash_only(opts(hasher, profile, &base.path().join("h")), Keep::Nothing).unwrap();
        assert!(h.is_hash_only() && !w.is_hash_only());
        let data = xorshift(600 * 1024, 0x5301_5eed);

        let chunk = &data[..1000];
        let id = h.put(chunk).unwrap();
        assert_eq!(id, w.put(chunk).unwrap(), "put");
        assert_eq!(id, hasher.id(chunk));
        assert_eq!(id.tag(), hasher.tag());

        let key = file_key(&w, &data);
        assert_eq!(file_key(&h, &data), key, "the key of a whole file");
        let node = w.read(&key).unwrap();
        assert_eq!(h.put_kind(K_SFM, &node).unwrap(), key, "put_kind of a manifest node");
        assert_eq!(w.put_kind(K_SFM, &node).unwrap(), key);
    }

    #[test]
    fn hash_only_ids_equal_a_writer_front_for_blake3_256() {
        ids_equal("blake3-256", ChunkProfile::DEFAULT);
    }

    #[test]
    fn hash_only_ids_equal_a_writer_front_for_sha256() {
        ids_equal("sha256", ChunkProfile::new(16 << 10, 32 << 10, 128 << 10).unwrap());
    }

    /// The big-chunk cut (the shared window, with its wait for a free large
    /// slot) works on a hash-only front: that front has no upload slots, so
    /// the cut does not wait. The key of a file of big chunks equals the key
    /// of a writer front.
    #[test]
    fn a_big_chunk_file_on_a_hash_only_front_gives_the_key_of_a_writer_front() {
        const MIB: u32 = 1 << 20;
        let profile = ChunkProfile::new(MIB, 2 * MIB, 4 * MIB).unwrap();
        let hasher = blake3();
        let base = tempfile::tempdir().unwrap();
        let w = writer(opts(hasher, profile, &base.path().join("w")));
        let h = ChunkStore::hash_only(opts(hasher, profile, &base.path().join("h")), Keep::Nothing).unwrap();
        let data = xorshift(9 * MIB as usize, 0x0b16_c4a7);
        assert_eq!(file_key(&h, &data), file_key(&w, &data), "the key of a file of big chunks");
    }

    /// A chunk (kind 0) and a manifest node (kind `K_SFM`) of one file on a
    /// hash-only front with `keep`.
    fn front_with(keep: Keep, base: &Path) -> (ChunkStore, ObjectId, ObjectId) {
        let h = ChunkStore::hash_only(opts(blake3(), ChunkProfile::DEFAULT, base), keep).unwrap();
        let chunk = xorshift(3000, 7);
        let chunk_id = h.put(&chunk).unwrap();
        let node = file_key(&h, &chunk);
        assert_ne!(node, chunk_id);
        (h, chunk_id, node)
    }

    #[test]
    fn hash_only_keep_all_reads_back_every_object() {
        let base = tempfile::tempdir().unwrap();
        let (h, chunk, node) = front_with(Keep::All, base.path());
        assert_eq!(h.read(&chunk).unwrap(), xorshift(3000, 7));
        assert!(h.read(&node).is_ok());
        assert!(h.contains(&chunk) && h.contains(&node));
        assert!(h.try_contains(&chunk).unwrap());
    }

    #[test]
    fn hash_only_keep_nodes_keeps_only_kinds_other_than_0() {
        let base = tempfile::tempdir().unwrap();
        let (h, chunk, node) = front_with(Keep::Nodes, base.path());
        assert!(matches!(h.read(&chunk), Err(Error::Missing(id)) if id == chunk), "a plain chunk is not kept");
        assert!(!h.contains(&chunk));
        assert!(h.read(&node).is_ok(), "a manifest node is kept");
        assert!(h.contains(&node));
    }

    #[test]
    fn hash_only_keep_nothing_reads_missing() {
        let base = tempfile::tempdir().unwrap();
        let (h, chunk, node) = front_with(Keep::Nothing, base.path());
        for id in [chunk, node] {
            assert!(matches!(h.read(&id), Err(Error::Missing(m)) if m == id));
            assert!(!h.contains(&id));
            assert!(!h.try_contains(&id).unwrap());
        }
    }

    #[test]
    fn hash_only_refuses_an_object_above_max_object_as_a_writer_does() {
        let base = tempfile::tempdir().unwrap();
        let profile = ChunkProfile::new(1 << 20, 2 << 20, 4 << 20).unwrap();
        let w = writer(opts(blake3(), profile, &base.path().join("w")));
        let h = ChunkStore::hash_only(opts(blake3(), profile, &base.path().join("h")), Keep::All).unwrap();
        let max = w.tuning().max_object;
        assert_eq!(h.tuning().max_object, max, "the same limit as a writer of the profile");
        let big = vec![1u8; max + 1];
        assert!(matches!(w.put(&big), Err(Error::TooLarge(n)) if n == max + 1));
        assert!(matches!(h.put(&big), Err(Error::TooLarge(n)) if n == max + 1));
        assert!(matches!(h.put_kind(K_SFM, &big), Err(Error::TooLarge(n)) if n == max + 1));
        assert_eq!(h.put(&big[..max]).unwrap(), w.put(&big[..max]).unwrap(), "an object of max_object fits");
    }

    #[test]
    fn hash_only_sync_and_close_do_nothing_and_publish_is_an_error() {
        let base = tempfile::tempdir().unwrap();
        let (h, chunk, node) = front_with(Keep::All, base.path());
        h.sync().unwrap();
        h.wait_for_upload_slots().unwrap();
        h.renew().unwrap();
        assert_eq!(h.base_counts(), None);
        assert!(!h.is_failed());
        assert!(h.branch_head().is_none());
        let names_front = |e: Error| assert!(e.to_string().contains("hash-only"), "{e}");
        names_front(h.publish_tag("t", node, K_SFM).unwrap_err());
        names_front(h.publish_snapshot_tag("t", node, K_SFM, b"").unwrap_err());
        names_front(h.commit_plain(node, K_SFM, b"").unwrap_err());
        // A batched read is refused too: it reads one kept object at a time.
        let batch = h.read_many_into(&[node], 1 << 20).unwrap_err();
        assert!(batch.to_string().contains("has no batched read"), "{batch}");
        h.close().unwrap();
        h.close().unwrap();
        assert_eq!(h.read(&chunk).unwrap(), xorshift(3000, 7), "a read after close still works");
    }

    #[test]
    fn hash_only_scratch_dir_goes_on_drop_and_nothing_is_made_outside_it() {
        let base = tempfile::tempdir().unwrap();
        let (h, _, _) = front_with(Keep::All, base.path());
        let entries: Vec<_> = std::fs::read_dir(base.path()).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(entries.len(), 1, "one directory of the front below the scratch base: {entries:?}");
        assert!(entries[0].is_dir());
        assert!(!files(&entries[0]).is_empty(), "the kept objects are in it");
        drop(h);
        assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0, "nothing is left");

        let no_scratch = Options { scratch: None, ..opts(blake3(), ChunkProfile::DEFAULT, base.path()) };
        let e = ChunkStore::hash_only(no_scratch, Keep::All).err().expect("a hash-only front needs a scratch base");
        assert!(matches!(&e, Error::Io(io) if io.kind() == io::ErrorKind::InvalidInput), "{e}");
    }

    #[test]
    fn hash_only_kept_object_with_changed_bytes_is_corrupt() {
        let base = tempfile::tempdir().unwrap();
        let kept = Kept::new(base.path()).unwrap();
        let data = b"kept bytes".to_vec();
        let id = blake3().id(&data);
        kept.put(&id, &data).unwrap();
        std::fs::write(kept.path(&id), b"other bytes").unwrap();
        assert!(matches!(kept.read(&id), Err(Error::Corrupt(_))));
    }

    #[test]
    fn hash_only_object_that_was_not_kept_is_missing() {
        let base = tempfile::tempdir().unwrap();
        let kept = Kept::new(base.path()).unwrap();
        let kept_data = b"kept".to_vec();
        kept.put(&blake3().id(&kept_data), &kept_data).unwrap();
        let other = blake3().id(b"never kept");
        assert!(matches!(kept.read(&other), Err(Error::Missing(id)) if id == other));
    }
}
