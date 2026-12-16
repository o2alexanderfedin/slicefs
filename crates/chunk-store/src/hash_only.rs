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
