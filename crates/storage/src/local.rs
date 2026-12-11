//! Packs and roots in a directory.
//!
//! - A pack is a file that gets its name with a hard link, after its bytes are
//!   synced. So it is never seen in part, and a taken name is never written
//!   over. The barrier syncs the directory.
//! - A part file is locked while its writer lives. An open removes part files
//!   with no lock: their process is dead.
//! - A root is a file that a rename replaces, under a lock of the directory
//!   that also holds between processes.

use crate::error::io_err;
use crate::{
    check_write, ErrorKind, PackId, PackLimits, Packs, PartWriter, Result, RootKey, Roots,
    StoreError, Version, MAX_ROOT,
};
use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The bytes of a version, before the value of a root.
const VERSION: usize = 24;

const LIMITS: PackLimits = PackLimits {
    max_write: 64 << 20,
    min_part: 1,
    max_parts: 10_000,
    durable_on_return: false,
};

/// Random bytes. No two calls give the same.
pub(crate) fn random() -> io::Result<[u8; VERSION]> {
    let mut b = [0; VERSION];
    File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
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

impl FileSync {
    /// Syncs the data and the metadata of `f` (a file or a directory).
    pub fn all(self, f: &File) -> io::Result<()> {
        match self {
            FileSync::Full => f.sync_all(),
            FileSync::Skip => Ok(()),
        }
    }

    /// Syncs the data of `f`.
    pub fn data(self, f: &File) -> io::Result<()> {
        match self {
            FileSync::Full => f.sync_data(),
            FileSync::Skip => Ok(()),
        }
    }

    /// [`FileSync::all`] as a function.
    pub(crate) fn all_fn(self) -> fn(&File) -> io::Result<()> {
        match self {
            FileSync::Full => File::sync_all,
            FileSync::Skip => |_| Ok(()),
        }
    }
}

/// Makes a directory and those above it, and syncs the new names.
pub(crate) fn make_dir(path: &Path) -> io::Result<()> {
    make_dir_with(path, File::sync_all)
}

/// [`make_dir`] with the sync `sync`.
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

/// Syncs whose failure is never forgotten. The kernel tells of a failure only
/// once, so after a failure each later sync fails too.
#[derive(Default)]
pub(crate) struct Sticky(Mutex<bool>);

impl Sticky {
    pub fn run(&self, sync: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut failed = self.0.lock().unwrap();
        if *failed {
            return Err(io::Error::other("an earlier sync failed"));
        }
        let done = sync();
        *failed = done.is_err();
        done
    }
}

/// Packs as files.
pub struct LocalPacks {
    packs: PathBuf,
    parts: PathBuf,
    /// The part files of this handle, open and locked.
    open: Mutex<HashMap<String, File>>,
    synced: Sticky,
}

impl LocalPacks {
    /// Opens or makes the packs of a directory.
    pub fn open(dir: &Path) -> Result<Self> {
        let p = LocalPacks {
            packs: dir.join("packs"),
            parts: dir.join("parts"),
            open: Mutex::default(),
            synced: Sticky::default(),
        };
        make_dir(&p.packs).map_err(io_err("open"))?;
        make_dir(&p.parts).map_err(io_err("open"))?;
        remove_dead(&p.parts, "").map_err(io_err("open"))?;
        Ok(p)
    }

    /// A new file for the bytes of a pack.
    fn temp(&self, id: PackId) -> io::Result<(String, File)> {
        let name = format!("{}.{}", id.name(), hex(&random()?));
        let file = new_locked(&self.parts.join(&name))?;
        Ok((name, file))
    }

    /// Gives the file the name of the pack.
    fn publish(&self, op: &'static str, id: PackId, temp: &str, file: &File) -> Result<()> {
        let temp = self.parts.join(temp);
        file.sync_all().map_err(io_err(op))?;
        fs::hard_link(&temp, self.packs.join(id.name())).map_err(io_err(op))?;
        // The pack is there. The next open drops the other name.
        let _ = fs::remove_file(temp);
        Ok(())
    }

    fn drop_temp(&self, op: &'static str, temp: &str) -> Result<()> {
        match fs::remove_file(self.parts.join(temp)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r.map_err(io_err(op)),
        }
    }
}

impl Packs for LocalPacks {
    fn limits(&self) -> PackLimits {
        LIMITS
    }

    fn write(&self, id: PackId, data: &[u8]) -> Result<()> {
        let op = "write";
        check_write(&LIMITS, id, data)?;
        let (temp, file) = self.temp(id).map_err(io_err(op))?;
        let done = file
            .write_all_at(data, 0)
            .map_err(io_err(op))
            .and_then(|()| self.publish(op, id, &temp, &file));
        if done.is_err() {
            let _ = self.drop_temp(op, &temp);
        }
        done
    }

    fn begin(&self, id: PackId) -> Result<PartWriter> {
        // The id is checked before there is a file.
        let mut w = PartWriter::start(id, String::new())?;
        let (name, file) = self.temp(id).map_err(io_err("begin"))?;
        self.open.lock().unwrap().insert(name.clone(), file);
        w.upload = name;
        Ok(w)
    }

    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()> {
        let op = "part";
        w.next(&LIMITS, data.len())?;
        let mut how = File::options();
        let file = how.write(true).open(self.parts.join(&w.upload));
        file.and_then(|f| f.write_all_at(data, w.bytes))
            .map_err(io_err(op))?;
        w.stored(String::new(), data.len());
        Ok(())
    }

    fn finish(&self, w: &PartWriter) -> Result<()> {
        let op = "finish";
        w.check_finish()?;
        let mut how = File::options();
        let file = how
            .write(true)
            .open(self.parts.join(&w.upload))
            .map_err(io_err(op))?;
        // A part that failed can have left bytes.
        file.set_len(w.bytes).map_err(io_err(op))?;
        self.publish(op, w.id, &w.upload, &file)?;
        self.open.lock().unwrap().remove(&w.upload);
        Ok(())
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        self.drop_temp("abort", &w.upload)?;
        self.open.lock().unwrap().remove(&w.upload);
        Ok(())
    }

    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let file = File::open(self.packs.join(id.name())).map_err(io_err(op))?;
        let mut n = 0;
        while n < buf.len() {
            match file.read_at(&mut buf[n..], off.saturating_add(n as u64)) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(io_err(op)(e)),
            }
        }
        Ok(n)
    }

    fn remove(&self, ids: &[PackId]) -> Result<()> {
        for id in ids {
            match fs::remove_file(self.packs.join(id.name())) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                r => r.map_err(io_err("remove"))?,
            }
        }
        Ok(())
    }

    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()> {
        let op = "each";
        for entry in fs::read_dir(&self.packs).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let Some(id) = entry.file_name().to_str().and_then(PackId::parse) else {
                continue;
            };
            match entry.metadata() {
                // It went during the list.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                m => f(id, m.map_err(io_err(op))?.len())?,
            }
        }
        Ok(())
    }

    fn barrier(&self) -> Result<()> {
        self.synced
            .run(|| File::open(&self.packs)?.sync_all())
            .map_err(io_err("barrier"))
    }
}

/// Roots as files.
pub struct LocalRoots {
    dir: PathBuf,
    synced: Sticky,
}

impl LocalRoots {
    /// Opens or makes the roots of a directory.
    pub fn open(dir: &Path) -> Result<Self> {
        let dir = dir.join("roots");
        make_dir(&dir).map_err(io_err("open"))?;
        Ok(LocalRoots {
            dir,
            synced: Sticky::default(),
        })
    }
}

impl Roots for LocalRoots {
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        let file = match File::open(self.dir.join(key.name())) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            f => f.map_err(io_err(op))?,
        };
        let mut data = Vec::new();
        file.take((VERSION + MAX_ROOT) as u64 + 1)
            .read_to_end(&mut data)
            .map_err(io_err(op))?;
        if data.len() < VERSION || data.len() > VERSION + MAX_ROOT {
            return Err(StoreError::with(ErrorKind::Corrupt, op, "a wrong length"));
        }
        let value = data.split_off(VERSION);
        Ok(Some((value, Version(data))))
    }

    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "swap";
        if new.len() > MAX_ROOT {
            return Err(StoreError::unsupported(op, "the value is too long"));
        }
        // Each call has its own open file, so the lock also holds between the
        // threads of a process.
        let lock = File::create(self.dir.join("lock")).map_err(io_err(op))?;
        lock.lock().map_err(io_err(op))?;
        if self.get(key)?.map(|(_, v)| v).as_ref() != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, op));
        }
        let version = random().map_err(io_err(op))?;
        let temp = self.dir.join("new");
        let file = File::create(&temp).map_err(io_err(op))?;
        file.write_all_at(&version, 0)
            .and_then(|()| file.write_all_at(new, VERSION as u64))
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&temp, self.dir.join(key.name())))
            .map_err(io_err(op))?;
        Ok(Version(version.to_vec()))
    }

    fn barrier(&self) -> Result<()> {
        self.synced
            .run(|| File::open(&self.dir)?.sync_all())
            .map_err(io_err("barrier"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_sync_is_never_forgotten() {
        let s = Sticky::default();
        s.run(|| Ok(())).unwrap();
        s.run(|| Err(io::Error::other("no"))).unwrap_err();
        s.run(|| panic!("a later sync can say Ok")).unwrap_err();
    }

    #[test]
    fn a_failed_barrier_stays_failed_also_when_the_directory_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = LocalPacks::open(dir.path()).unwrap();
        let r = LocalRoots::open(dir.path()).unwrap();
        for d in [&p.packs, &r.dir] {
            fs::remove_dir(d).unwrap();
        }
        assert!(p.barrier().is_err() && r.barrier().is_err());
        for d in [&p.packs, &r.dir] {
            fs::create_dir(d).unwrap();
        }
        assert!(p.barrier().is_err() && r.barrier().is_err());
    }

    #[test]
    fn files_of_others_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = LocalPacks::open(dir.path()).unwrap();
        fs::write(p.packs.join("note"), b"x").unwrap();
        p.each(&mut |id, _| panic!("{id:?}")).unwrap();
    }

    #[test]
    fn an_open_removes_the_parts_of_dead_processes_only() {
        let dir = tempfile::tempdir().unwrap();
        let p = LocalPacks::open(dir.path()).unwrap();
        let mut w = p.begin(PackId { num: 1, len: 0 }).unwrap();
        let left = p.begin(PackId { num: 2, len: 0 }).unwrap();
        // The end of a process frees its locks.
        p.open.lock().unwrap().remove(&left.upload);
        let other = LocalPacks::open(dir.path()).unwrap();
        assert_eq!(fs::read_dir(&p.parts).unwrap().count(), 1);
        p.part(&mut w, b"abc").unwrap();
        p.finish(&w).unwrap();
        assert_eq!(
            p.finish(&left).err().map(|e| e.kind),
            Some(ErrorKind::Unsupported)
        );
        assert_eq!(other.read(w.id, 0, &mut [0; 9]).unwrap(), 3);
    }

    #[test]
    fn a_failed_publish_leaves_no_part() {
        let dir = tempfile::tempdir().unwrap();
        let p = LocalPacks::open(dir.path()).unwrap();
        let id = PackId { num: 1, len: 1 };
        p.write(id, b"a").unwrap();
        let e = p.write(id, b"b").unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        assert_eq!(fs::read_dir(&p.parts).unwrap().count(), 0);
    }

    #[test]
    fn a_cut_root_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let r = LocalRoots::open(dir.path()).unwrap();
        fs::write(r.dir.join("head"), b"short").unwrap();
        let e = r.get(RootKey::Head).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_relative_directory_works() {
        assert!(make_dir(Path::new("src")).is_ok());
        let file = Path::new("Cargo.toml/x");
        assert!(make_dir(file).is_err());
    }
}
