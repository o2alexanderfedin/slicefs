//! A real directory, for a world that has a path and no local space.

use crate::local::LocalHome;
use lab_facade::{ErrorKind, LocalSpace, Page, Result, StoreError, World, names};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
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

impl DirHome {
    /// Makes the directory when it is not there.
    pub fn new(world: Arc<dyn World>, dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&dir).map_err(no("open"))?;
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

    /// `link` fails when the name is taken, also against another process.
    fn name_new(&self, from: &str, to: &str) -> Result<()> {
        let op = "put_durable";
        fs::hard_link(self.path(from), self.path(to)).map_err(no(op))?;
        // The file has its name; a temporary name that stays goes at an open.
        let _ = fs::remove_file(self.path(from));
        Ok(())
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
