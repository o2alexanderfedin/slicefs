//! A real directory, for a world that has a path and no local space.

use crate::local::LocalHome;
use crate::root::HeadCell;
use lab_facade::{ErrorKind, LocalSpace, Page, Result, StoreError, Version, World, names};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct DirHome {
    world: Arc<dyn World>,
    dir: PathBuf,
}

fn no(op: &'static str) -> impl Fn(io::Error) -> StoreError {
    move |e| {
        let kind = match e.kind() {
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            io::ErrorKind::StorageFull => ErrorKind::NoSpace,
            io::ErrorKind::TimedOut => ErrorKind::TimedOut,
            _ => ErrorKind::Io,
        };
        StoreError::with(kind, op, e)
    }
}

/// Makes a directory, and makes its name durable.
fn make_dir(dir: &Path) -> Result<()> {
    let op = "open";
    if dir.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dir).map_err(no(op))?;
    let Some(up) = dir.parent() else {
        return Ok(());
    };
    File::open(up).and_then(|d| d.sync_all()).map_err(no(op))
}

impl DirHome {
    /// Makes the directory when it is not there.
    pub fn new(world: Arc<dyn World>, dir: PathBuf) -> Result<Self> {
        make_dir(&dir)?;
        Ok(DirHome { world, dir })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn writable(&self, op: &'static str, name: &str) -> Result<File> {
        let mut o = OpenOptions::new();
        o.write(true).open(self.path(name)).map_err(no(op))
    }
}

impl LocalHome for DirHome {
    fn space(&self) -> &dyn LocalSpace {
        self
    }

    fn punches(&self) -> bool {
        // The standard library has no call for it.
        false
    }
}

impl LocalSpace for DirHome {
    fn create(&self, name: &str) -> Result<()> {
        let path = self.path(name);
        File::create_new(path).map(drop).map_err(no("create"))
    }

    fn write_at(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let op = "write_at";
        let f = self.writable(op, name)?;
        f.write_all_at(data, off).map_err(no(op))?;
        // A newer session can have taken the file by a rename while the
        // bytes went out. Then nobody knows if it has seen them.
        if !self.path(name).exists() {
            return Err(StoreError::new(ErrorKind::Ambiguous, op));
        }
        let m = self.world.meter();
        m.add(names::WRITE_BYTES, data.len() as u64);
        m.max(names::MAX_CALL_BYTES, data.len() as u64);
        Ok(())
    }

    fn read_at(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read_at";
        let f = File::open(self.path(name)).map_err(no(op))?;
        let mut n = 0;
        while n < buf.len() {
            match f.read_at(&mut buf[n..], off + n as u64) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(no(op)(e)),
            }
        }
        let m = self.world.meter();
        m.add(names::READ_BYTES, n as u64);
        m.max(names::MAX_CALL_BYTES, n as u64);
        Ok(n)
    }

    fn len(&self, name: &str) -> Result<u64> {
        let m = fs::metadata(self.path(name)).map_err(no("len"))?;
        Ok(m.len())
    }

    fn set_len(&self, name: &str, len: u64) -> Result<()> {
        let op = "set_len";
        self.writable(op, name)?.set_len(len).map_err(no(op))
    }

    fn sync(&self, name: &str) -> Result<()> {
        let op = "sync";
        self.world.meter().add(names::SYNCS, 1);
        self.writable(op, name)?.sync_all().map_err(no(op))
    }

    fn rename(&self, from: &str, to: &str) -> Result<()> {
        fs::rename(self.path(from), self.path(to)).map_err(no("rename"))
    }

    fn remove(&self, name: &str) -> Result<()> {
        fs::remove_file(self.path(name)).map_err(no("remove"))
    }

    fn punch(&self, _: &str, _: u64, _: u64) -> Result<()> {
        Err(StoreError::new(ErrorKind::Unsupported, "punch"))
    }

    /// One call reads all names of the directory.
    fn list(&self, prefix: &str, after: Option<&[u8]>, limit: usize) -> Result<Page<String>> {
        let op = "list";
        let mut items = Vec::new();
        for e in fs::read_dir(&self.dir).map_err(no(op))? {
            let name = e.map_err(no(op))?.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with(prefix) && after.is_none_or(|a| name.as_bytes() > a) {
                items.push(name.to_string());
            }
        }
        items.sort_unstable();
        let more = items.len() > limit.max(1);
        items.truncate(limit.max(1));
        let last = items.last().filter(|_| more);
        let next = last.map(|n| n.clone().into_bytes());
        Ok(Page { items, next })
    }

    fn sync_dir(&self) -> Result<()> {
        let op = "sync_dir";
        self.world.meter().add(names::SYNCS, 1);
        let dir = File::open(&self.dir).map_err(no(op))?;
        dir.sync_all().map_err(no(op))
    }
}

/// The head in a real directory. A file lock makes the compare and the
/// rename one step, also for another process.
pub struct DirHead {
    dir: PathBuf,
}

impl DirHead {
    pub fn new(dir: PathBuf) -> Result<Self> {
        make_dir(&dir)?;
        Ok(DirHead { dir })
    }

    /// The lock ends when the value is dropped.
    fn lock(&self, op: &'static str) -> Result<File> {
        let mut o = OpenOptions::new();
        let o = o.write(true).create(true).truncate(false);
        let f = o.open(self.dir.join("head.lock")).map_err(no(op))?;
        f.lock().map_err(no(op))?;
        Ok(f)
    }
}

fn version(d: &[u8]) -> Version {
    Version(blake3::hash(d).as_bytes().to_vec())
}

/// Each value has a nonce, so the hash of a value is a version.
impl HeadCell for DirHead {
    fn get(&self) -> Result<Option<(Vec<u8>, Version)>> {
        match fs::read(self.dir.join("head")) {
            Ok(d) => {
                let v = version(&d);
                Ok(Some((d, v)))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(no("head")(e)),
        }
    }

    fn swap(&self, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "head_swap";
        let _lock = self.lock(op)?;
        if self.get()?.map(|(_, v)| v).as_ref() != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, op));
        }
        let temp = self.dir.join("head.new");
        fs::write(&temp, new).map_err(no(op))?;
        let f = File::open(&temp).map_err(no(op))?;
        f.sync_all().map_err(no(op))?;
        fs::rename(&temp, self.dir.join("head")).map_err(no(op))?;
        Ok(version(new))
    }

    fn sync(&self) -> Result<()> {
        let op = "sync_dir";
        let dir = File::open(&self.dir).map_err(no(op))?;
        dir.sync_all().map_err(no(op))
    }
}
