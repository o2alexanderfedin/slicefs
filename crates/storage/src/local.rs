//! Helpers for the files of a local disk: random bytes, syncs, directories
//! and lock files.

use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// The bytes of a version, before the value of a root.
const VERSION: usize = 24;

/// Random bytes. No two calls give the same.
pub(crate) fn random() -> io::Result<[u8; VERSION]> {
    let mut b = [0; VERSION];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

/// How a store makes its files and directories durable.
///
/// `Full` is the default and the only value of a program: on macOS a sync is
/// `F_FULLFSYNC`, which writes the cache of the disk too. `Skip` makes no sync
/// call: after a power loss or a crash of the system the data can be lost. It
/// is for a test whose store is in a temporary folder and whose process does
/// not crash the system (the in-process crash suite, #490): there a full sync
/// costs about 20-35 ms on macOS and proves nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileSync {
    #[default]
    Full,
    Skip,
}

thread_local! {
    /// The sync calls of `FileSync::Full` that this thread made.
    static SYNCS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The sync calls of [`FileSync::Full`] that the calling thread made so far.
/// A test reads it before and after its work on a thread: work on a store in
/// a temporary folder with [`FileSync::Skip`] must make none (a disk sync
/// would make the real time of the test follow the disk of the host).
pub fn syncs_on_this_thread() -> u64 {
    SYNCS.with(std::cell::Cell::get)
}

/// One sync call of `FileSync::Full` on this thread.
fn count_sync() {
    SYNCS.with(|n| n.set(n.get() + 1));
}

impl FileSync {
    /// Syncs the data and the metadata of `f` (a file or a directory).
    pub fn all(self, f: &File) -> io::Result<()> {
        match self {
            FileSync::Full => {
                count_sync();
                f.sync_all()
            }
            FileSync::Skip => Ok(()),
        }
    }

    /// Syncs the data of `f`.
    pub fn data(self, f: &File) -> io::Result<()> {
        match self {
            FileSync::Full => {
                count_sync();
                f.sync_data()
            }
            FileSync::Skip => Ok(()),
        }
    }

    /// [`FileSync::all`] as a function.
    pub(crate) fn all_fn(self) -> fn(&File) -> io::Result<()> {
        match self {
            FileSync::Full => |f| FileSync::Full.all(f),
            FileSync::Skip => |_| Ok(()),
        }
    }
}

/// Makes a directory and those above it, and syncs the new names with
/// `sync`.
pub(crate) fn make_dir_with(path: &Path, sync: fn(&File) -> io::Result<()>) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    let above = match path.parent() {
        Some(p) if p != Path::new("") => p,
        _ => Path::new("."),
    };
    make_dir_with(above, sync)?;
    match fs::create_dir(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
        r => r?,
    }
    sync(&File::open(above)?)
}

/// A new file that others see as one of a live process.
pub(crate) fn new_locked(path: &Path) -> io::Result<File> {
    loop {
        let file = File::create_new(path)?;
        file.lock()?;
        // Before the lock, another process can take it for a dead one.
        let mine = file.metadata()?;
        match fs::metadata(path) {
            Ok(m) if (m.dev(), m.ino()) == (mine.dev(), mine.ino()) => return Ok(file),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
}

/// Removes the files with this end of their name whose process is dead: the
/// system frees the lock of a file when its process ends.
pub(crate) fn remove_dead(dir: &Path, end: &str) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !path.to_string_lossy().ends_with(end) {
            continue;
        }
        let file = match File::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            f => f?,
        };
        match file.try_lock() {
            Ok(()) => match fs::remove_file(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                r => r?,
            },
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each sync of `Full` counts on the thread that makes it, in each of
    /// the three forms; `Skip` counts nothing; another thread does not see
    /// the count.
    #[test]
    fn a_full_sync_counts_on_its_thread_and_a_skipped_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let f = File::create(dir.path().join("f")).unwrap();
        let before = syncs_on_this_thread();
        FileSync::Skip.all(&f).unwrap();
        FileSync::Skip.data(&f).unwrap();
        (FileSync::Skip.all_fn())(&f).unwrap();
        assert_eq!(syncs_on_this_thread(), before, "a skipped sync counts nothing");
        FileSync::Full.all(&f).unwrap();
        FileSync::Full.data(&f).unwrap();
        (FileSync::Full.all_fn())(&f).unwrap();
        assert_eq!(syncs_on_this_thread(), before + 3, "each full sync counts one");
        assert_eq!(std::thread::spawn(syncs_on_this_thread).join().unwrap(), 0, "another thread has its own count");
    }

    #[test]
    fn a_relative_directory_works() {
        assert!(make_dir_with(Path::new("src"), File::sync_all).is_ok());
        let file = Path::new("Cargo.toml/x");
        assert!(make_dir_with(file, File::sync_all).is_err());
    }
}
