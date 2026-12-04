//! Marks: what each session of a host says to the others of the same host,
//! also in other processes.
//!
//! A mark is a few words that only its owner writes. When the owner ends with
//! no `remove`, also when its process is killed, the mark stays with its last
//! words and is not alive any more. No call syncs: a power loss ends all
//! sessions, so a mark need not survive it.

use crate::error::{ErrorKind, Result, StoreError};
use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// The words of a mark. Each word is written as a whole.
pub type Words = [u64; 3];

/// A mark as others see it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MarkState {
    /// No two marks have the same name.
    pub id: String,
    pub words: Words,
    /// False: the owner is gone, so the words do not change any more.
    pub alive: bool,
}

/// The marks of one host.
pub trait Marks: Send + Sync {
    /// Makes a mark of zeros. Old marks go when nobody alive can need them.
    fn make(&self) -> Result<Box<dyn Mark>>;
    /// All marks, with the ones of the caller. A change that ended before
    /// this call is seen.
    fn all(&self) -> Result<Vec<MarkState>>;
}

/// The owner of a mark. It is alive until this is dropped.
pub trait Mark: Send + Sync {
    fn id(&self) -> &str;
    /// Writes one word.
    fn set(&self, at: usize, word: u64) -> Result<()>;
    /// Takes the mark away, because it says nothing that others need.
    fn remove(&self) -> Result<()>;
}

type Table = BTreeMap<String, (Words, bool)>;

/// Marks in memory, for a host that is one process.
#[derive(Default)]
pub struct MemMarks {
    table: Arc<Mutex<Table>>,
    next: AtomicU64,
}

/// A panic while it was held changed nothing.
fn lock(t: &Mutex<Table>) -> MutexGuard<'_, Table> {
    t.lock().unwrap_or_else(|e| e.into_inner())
}

impl MemMarks {
    /// A power loss: all marks go.
    pub fn clear(&self) {
        lock(&self.table).clear();
    }
}

impl Marks for MemMarks {
    fn make(&self) -> Result<Box<dyn Mark>> {
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        let mut t = lock(&self.table);
        if t.values().all(|(_, alive)| !alive) {
            t.clear();
        }
        t.insert(id.clone(), (Words::default(), true));
        drop(t);
        let table = self.table.clone();
        Ok(Box::new(MemMark { table, id }))
    }

    fn all(&self) -> Result<Vec<MarkState>> {
        let t = lock(&self.table);
        let state = |(id, (words, alive)): (&String, &(Words, bool))| MarkState {
            id: id.clone(),
            words: *words,
            alive: *alive,
        };
        Ok(t.iter().map(state).collect())
    }
}

struct MemMark {
    table: Arc<Mutex<Table>>,
    id: String,
}

impl Mark for MemMark {
    fn id(&self) -> &str {
        &self.id
    }

    fn set(&self, at: usize, word: u64) -> Result<()> {
        match lock(&self.table).get_mut(&self.id) {
            Some((words, _)) => {
                words[at] = word;
                Ok(())
            }
            // It went in a power loss.
            None => Err(StoreError::new(ErrorKind::Crashed, "mark")),
        }
    }

    fn remove(&self) -> Result<()> {
        lock(&self.table).remove(&self.id);
        Ok(())
    }
}

impl Drop for MemMark {
    fn drop(&mut self) {
        if let Some((_, alive)) = lock(&self.table).get_mut(&self.id) {
            *alive = false;
        }
    }
}

/// Marks as small files of a directory. The owner holds the lock of its file,
/// which the system frees when the process ends.
pub struct DirMarks(PathBuf);

fn io_err(e: io::Error) -> StoreError {
    StoreError::with(ErrorKind::Io, "mark", e)
}

fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// False: somebody holds the lock.
fn free(r: std::result::Result<(), TryLockError>) -> Result<bool> {
    match r {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(e)) => Err(io_err(e)),
    }
}

impl DirMarks {
    /// The first mark makes the directory.
    pub fn new(dir: &Path) -> Self {
        DirMarks(dir.to_path_buf())
    }

    /// The files that are there.
    fn files(&self) -> Result<Vec<(PathBuf, File)>> {
        let mut out = Vec::new();
        let dir = match fs::read_dir(&self.0) {
            Err(e) if missing(&e) => return Ok(out),
            r => r.map_err(io_err)?,
        };
        for e in dir {
            let path = e.map_err(io_err)?.path();
            match File::open(&path) {
                Err(e) if missing(&e) => {}
                r => out.push((path, r.map_err(io_err)?)),
            }
        }
        Ok(out)
    }

    /// Removes the marks when nobody is alive.
    fn clean(&self) -> Result<()> {
        let mut old = Vec::new();
        for (path, f) in self.files()? {
            if !free(f.try_lock())? {
                return Ok(());
            }
            // The lock stays until all are removed.
            old.push((path, f));
        }
        for (path, _) in &old {
            match fs::remove_file(path) {
                Err(e) if !missing(&e) => return Err(io_err(e)),
                _ => {}
            }
        }
        Ok(())
    }
}

impl Marks for DirMarks {
    fn make(&self) -> Result<Box<dyn Mark>> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(&self.0).map_err(io_err)?;
        self.clean()?;
        loop {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            let id = format!(
                "{:x}-{:x}-{:x}",
                now.map_or(0, |d| d.as_nanos()),
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            let path = self.0.join(&id);
            let mut how = File::options();
            let file = match how.read(true).write(true).create_new(true).open(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                r => r.map_err(io_err)?,
            };
            file.lock().map_err(io_err)?;
            file.write_all_at(&[0; 24], 0).map_err(io_err)?;
            // Before the lock, another session can take it for an old one.
            let mine = file.metadata().map_err(io_err)?;
            match fs::metadata(&path) {
                Ok(m) if (m.dev(), m.ino()) == (mine.dev(), mine.ino()) => {
                    return Ok(Box::new(DirMark { id, path, file }));
                }
                Err(e) if !missing(&e) => return Err(io_err(e)),
                _ => {}
            }
        }
    }

    fn all(&self) -> Result<Vec<MarkState>> {
        let mut out = Vec::new();
        for (path, f) in self.files()? {
            // The words come after this, so the ones of a dead owner are its
            // last ones.
            let alive = !free(f.try_lock_shared())?;
            let mut b = [0; 24];
            match f.read_exact_at(&mut b, 0) {
                // It is being made.
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => continue,
                r => r.map_err(io_err)?,
            }
            let word = |i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().expect("8"));
            let name = path.file_name().unwrap_or_default();
            out.push(MarkState {
                id: name.to_string_lossy().into_owned(),
                words: [word(0), word(1), word(2)],
                alive,
            });
        }
        Ok(out)
    }
}

struct DirMark {
    id: String,
    path: PathBuf,
    /// Open and locked.
    file: File,
}

impl Mark for DirMark {
    fn id(&self) -> &str {
        &self.id
    }

    fn set(&self, at: usize, word: u64) -> Result<()> {
        let b = word.to_le_bytes();
        self.file.write_all_at(&b, 8 * at as u64).map_err(io_err)
    }

    fn remove(&self) -> Result<()> {
        fs::remove_file(&self.path).map_err(io_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(m: &dyn Marks) {
        let a = m.make().unwrap();
        let b = m.make().unwrap();
        a.set(1, 7).unwrap();
        let of = |id: &str| m.all().unwrap().into_iter().find(|s| s.id == id);
        let id = a.id().to_string();
        let seen = of(&id).unwrap();
        assert_eq!((seen.words, seen.alive), ([0, 7, 0], true));
        assert_eq!(m.all().unwrap().len(), 2);
        // With no remove it stays, also beside a new one.
        drop(a);
        let c = m.make().unwrap();
        let seen = of(&id).unwrap();
        assert_eq!((seen.words, seen.alive), ([0, 7, 0], false));
        c.remove().unwrap();
        drop(c);
        assert_eq!(m.all().unwrap().len(), 2);
        // When nobody is alive, the next one drops all.
        drop(b);
        let d = m.make().unwrap();
        assert!(of(&id).is_none());
        assert_eq!(m.all().unwrap().len(), 1);
        d.remove().unwrap();
        drop(d);
        assert!(m.all().unwrap().is_empty());
    }

    #[test]
    fn marks_in_memory_and_in_a_directory() {
        rules(&MemMarks::default());
        let name = format!("lab-marks-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        rules(&DirMarks::new(&dir));
        fs::remove_dir_all(dir).unwrap();
    }
}
