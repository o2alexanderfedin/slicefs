//! Packs and roots in a directory.
//!
//! - A pack is a file that gets its name with a hard link, after its bytes are
//!   synced. So it is never seen in part, and a taken name is never written
//!   over. The barrier syncs the directory.
//! - A root is a file that a rename replaces, under a lock of the directory
//!   that also holds between processes.

use crate::error::io_err;
use crate::{
    check_write, ErrorKind, PackId, PackLimits, Packs, PartWriter, Result, RootKey, Roots,
    StoreError, Version, MAX_ROOT,
};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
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

/// Makes a directory and those above it, and syncs the new names.
pub(crate) fn make_dir(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    let above = match path.parent() {
        Some(p) if p != Path::new("") => p,
        _ => Path::new("."),
    };
    make_dir(above)?;
    match fs::create_dir(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
        r => r?,
    }
    File::open(above)?.sync_all()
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
    synced: Sticky,
}

impl LocalPacks {
    /// Opens or makes the packs of a directory.
    pub fn open(dir: &Path) -> Result<Self> {
        let p = LocalPacks {
            packs: dir.join("packs"),
            parts: dir.join("parts"),
            synced: Sticky::default(),
        };
        make_dir(&p.packs).map_err(io_err("open"))?;
        make_dir(&p.parts).map_err(io_err("open"))?;
        Ok(p)
    }

    /// A new file for the bytes of a pack.
    fn temp(&self, id: PackId) -> io::Result<(String, File)> {
        let name = format!("{}.{}", id.name(), hex(&random()?));
        let file = File::create_new(self.parts.join(&name))?;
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
        w.upload = self.temp(id).map_err(io_err("begin"))?.0;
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
        self.publish(op, w.id, &w.upload, &file)
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        self.drop_temp("abort", &w.upload)
    }

    fn abort_below(&self, epoch: u64) -> Result<()> {
        let op = "abort_below";
        for entry in fs::read_dir(&self.parts).map_err(io_err(op))? {
            let name = entry.map_err(io_err(op))?.file_name();
            let Some(name) = name.to_str() else { continue };
            let id = name.split_once('.').and_then(|(id, _)| PackId::parse(id));
            if id.is_some_and(|id| id.epoch() < epoch) {
                self.drop_temp(op, name)?;
            }
        }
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
        fs::write(p.parts.join("note"), b"x").unwrap();
        p.each(&mut |id, _| panic!("{id:?}")).unwrap();
        p.abort_below(u64::MAX).unwrap();
        assert!(p.parts.join("note").exists());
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
