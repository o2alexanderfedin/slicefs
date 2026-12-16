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

use crate::{Error, ObjectId, Result};
use std::io;
use std::path::{Path, PathBuf};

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

/// The kept objects of one hash-only front: one file per object below a
/// directory of the front.
pub(crate) struct Kept {
    dir: PathBuf,
}

impl Kept {
    /// A new, empty store in a directory of its own below `base`.
    pub(crate) fn new(base: &Path) -> io::Result<Kept> {
        let _ = base;
        todo!()
    }

    /// The directory of this store.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Keeps `data` as the object `id`. True when it wrote the file, false
    /// when the object was kept already.
    pub(crate) fn put(&self, id: &ObjectId, data: &[u8]) -> io::Result<bool> {
        let _ = (id, data);
        todo!()
    }

    /// The bytes of the kept object `id`, or `Error::Missing`.
    pub(crate) fn read(&self, id: &ObjectId) -> Result<Vec<u8>> {
        let _ = id;
        Err(Error::Missing(*id))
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
