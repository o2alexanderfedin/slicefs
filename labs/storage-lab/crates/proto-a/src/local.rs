//! The local backend: files of one directory.
//!
//! Only this file knows about temporary files, renames and the publish lock.

use crate::files::{FileKey, FileStore, Ns, NsInfo, ReadReq, Sink, again, joined};
use lab_facade::{ErrorKind, LocalSpace, Page, Result, StoreError, World};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// Where the local files are.
pub trait LocalHome: Send + Sync {
    fn space(&self) -> &dyn LocalSpace;
    /// Renames, and gives AlreadyExists when the new name is taken. After an
    /// error nothing changed.
    fn name_new(&self, from: &str, to: &str) -> Result<()>;
    /// The space can free ranges of a file.
    fn punches(&self) -> bool;
}

type Lock = Mutex<()>;

/// The locks of the worlds that are in use, by address.
static NAMING: Mutex<Vec<(usize, Weak<Lock>)>> = Mutex::new(Vec::new());

/// The local space of a world. It has only a rename that replaces. So the
/// check and the rename are under a lock that all sessions of the world
/// share. It stands for the flock of the store.
pub struct WorldHome {
    world: Arc<dyn World>,
    naming: Arc<Lock>,
}

impl WorldHome {
    /// The caller checked that the world has a local space.
    pub fn new(world: Arc<dyn World>) -> Self {
        let place = Arc::as_ptr(&world).cast::<()>() as usize;
        let mut locks = NAMING.lock().unwrap();
        locks.retain(|(_, l)| l.strong_count() > 0);
        let known = locks.iter().find(|(p, _)| *p == place);
        let naming = known.and_then(|(_, l)| l.upgrade()).unwrap_or_else(|| {
            let l = Arc::new(Lock::new(()));
            locks.push((place, Arc::downgrade(&l)));
            l
        });
        WorldHome { world, naming }
    }
}

impl LocalHome for WorldHome {
    fn space(&self) -> &dyn LocalSpace {
        self.world
            .local()
            .expect("the open checked that it is there")
    }

    fn name_new(&self, from: &str, to: &str) -> Result<()> {
        let _one = self.naming.lock().unwrap();
        if found(again(|| self.space().len(to)))?.is_some() {
            return Err(StoreError::new(ErrorKind::AlreadyExists, "put_durable"));
        }
        again(|| self.space().rename(from, to))
    }

    fn punches(&self) -> bool {
        true
    }
}

#[derive(Default)]
struct Open {
    len: u64,
    dirty: bool,
}

/// The backend.
pub struct LocalFiles {
    home: Box<dyn LocalHome>,
    open: Mutex<HashMap<FileKey, Arc<Mutex<Open>>>>,
    /// A name changed since the last `sync_dir`.
    dir_dirty: AtomicBool,
    /// A sync failed. What it did not save is lost for good, so this session
    /// promises nothing more.
    broken: AtomicBool,
    temps: AtomicU64,
}

const TEMP: &str = "tmp-";

fn name(k: FileKey) -> String {
    format!("{}-{:016x}", k.ns.name(), k.num)
}

/// `None` in place of NotFound.
fn found<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl LocalFiles {
    pub fn new(home: Box<dyn LocalHome>) -> Self {
        LocalFiles {
            home,
            open: Mutex::default(),
            // An earlier session can have left a name that is not durable.
            dir_dirty: AtomicBool::new(true),
            broken: AtomicBool::new(false),
            temps: AtomicU64::new(0),
        }
    }

    fn fs(&self) -> &dyn LocalSpace {
        self.home.space()
    }

    fn works(&self, op: &'static str) -> Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(StoreError::with(
                ErrorKind::Io,
                op,
                "an earlier sync failed; open the store again",
            ));
        }
        Ok(())
    }

    /// Runs a sync. A failure breaks the session.
    fn synced(&self, f: impl Fn() -> Result<()>) -> Result<()> {
        let r = again(f);
        if r.as_ref().is_err_and(|e| e.kind == ErrorKind::Io) {
            self.broken.store(true, Ordering::SeqCst);
        }
        r
    }

    fn sync_names(&self) -> Result<()> {
        if !self.dir_dirty.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let r = self.synced(|| self.fs().sync_dir());
        if r.is_err() {
            self.dir_dirty.store(true, Ordering::SeqCst);
        }
        r
    }

    fn sync_open(&self, k: FileKey, o: &Mutex<Open>) -> Result<()> {
        let mut o = o.lock().unwrap();
        if o.dirty {
            self.synced(|| self.fs().sync(&name(k)))?;
            o.dirty = false;
        }
        Ok(())
    }

    fn write_temp(&self, temp: &str, data: &[u8]) -> Result<()> {
        again(|| self.fs().create(temp))?;
        if !data.is_empty() {
            again(|| self.fs().write_at(temp, 0, data))?;
        }
        self.synced(|| self.fs().sync(temp))
    }

    /// Gives the temporary file its name. After an error nothing changed.
    fn publish(&self, temp: &str, k: FileKey, if_absent: bool) -> Result<()> {
        if if_absent {
            return again(|| self.home.name_new(temp, &name(k)));
        }
        again(|| self.fs().rename(temp, &name(k)))
    }
}

impl FileStore for LocalFiles {
    fn info(&self, ns: Ns) -> NsInfo {
        NsInfo {
            max_append_bytes: 16 << 20,
            max_put_bytes: 16 << 20,
            seal_bytes: if ns == Ns::Segment {
                16 << 20
            } else {
                64 << 20
            },
            barrier_seals: false,
            punch: self.home.punches().then_some(4096),
            local: true,
        }
    }

    fn list(&self, ns: Ns, after: Option<&[u8]>, limit: usize) -> Result<Page<u64>> {
        let prefix = format!("{}-", ns.name());
        let page = again(|| self.fs().list(&prefix, after, limit))?;
        let items = page.items.iter();
        Ok(Page {
            items: items
                .filter_map(|n| u64::from_str_radix(&n[prefix.len()..], 16).ok())
                .collect(),
            next: page.next,
        })
    }

    fn len(&self, k: FileKey) -> Result<Option<u64>> {
        found(again(|| self.fs().len(&name(k))))
    }

    fn read_ranges(&self, reqs: &[ReadReq], sink: &mut Sink<'_>) -> Result<()> {
        joined(
            reqs,
            &mut |k, off, buf| {
                let name = name(k);
                found(again(|| self.fs().read_at(&name, off, buf)))
            },
            sink,
        )
    }

    fn append(&self, k: FileKey, data: &[u8]) -> Result<u64> {
        self.works("append")?;
        let known = self.open.lock().unwrap().get(&k).cloned();
        let file = match known {
            Some(f) => f,
            None => {
                again(|| self.fs().create(&name(k)))?;
                self.dir_dirty.store(true, Ordering::SeqCst);
                let mut open = self.open.lock().unwrap();
                open.entry(k).or_default().clone()
            }
        };
        let mut f = file.lock().unwrap();
        let off = f.len;
        let name = name(k);
        // A write that failed can leave bytes. They are not in `len`, so the
        // next append writes over them.
        f.dirty = true;
        again(|| self.fs().write_at(&name, off, data))?;
        f.len += data.len() as u64;
        Ok(off)
    }

    fn seal(&self, k: FileKey) -> Result<()> {
        self.works("seal")?;
        let known = self.open.lock().unwrap().get(&k).cloned();
        match known {
            Some(o) => self.sync_open(k, &o)?,
            None => self.synced(|| self.fs().sync(&name(k)))?,
        }
        self.sync_names()?;
        self.open.lock().unwrap().remove(&k);
        Ok(())
    }

    fn barrier(&self, ns: Ns) -> Result<()> {
        self.works("barrier")?;
        let mut files: Vec<_> = {
            let open = self.open.lock().unwrap();
            let of_ns = open.iter().filter(|(k, _)| k.ns == ns);
            of_ns.map(|(k, o)| (*k, o.clone())).collect()
        };
        files.sort_by_key(|(k, _)| *k);
        for (k, o) in files {
            self.sync_open(k, &o)?;
        }
        self.sync_names()
    }

    fn put_durable(&self, k: FileKey, data: &[u8], if_absent: bool) -> Result<()> {
        self.works("put_durable")?;
        let n = self.temps.fetch_add(1, Ordering::SeqCst);
        // The process and the address make the name differ between the
        // sessions that live.
        let own = std::ptr::from_ref(self) as usize;
        let temp = format!("{TEMP}{:x}-{own:x}-{n:x}", std::process::id());
        let made = self
            .write_temp(&temp, data)
            .and_then(|()| self.publish(&temp, k, if_absent));
        if let Err(e) = made {
            // What stays behind goes at an open.
            let _ = self.fs().remove(&temp);
            return Err(e);
        }
        self.dir_dirty.store(true, Ordering::SeqCst);
        // Every reader sees the file now, but maybe not after a crash.
        self.sync_names()
            .map_err(|e| StoreError::with(ErrorKind::Ambiguous, "put_durable", e))
    }

    fn remove(&self, keys: &[FileKey]) -> Result<()> {
        for k in keys {
            self.open.lock().unwrap().remove(k);
            found(again(|| self.fs().remove(&name(*k))))?;
        }
        Ok(())
    }

    fn punch(&self, k: FileKey, ranges: &[(u64, u64)]) -> Result<()> {
        for (off, len) in ranges {
            again(|| self.fs().punch(&name(k), *off, *len))?;
        }
        Ok(())
    }

    fn clean(&self) -> Result<()> {
        for prefix in [TEMP, "spool-", "stage-"] {
            loop {
                let page = again(|| self.fs().list(prefix, None, 1000))?;
                if page.items.is_empty() {
                    break;
                }
                for n in page.items {
                    found(again(|| self.fs().remove(&n)))?;
                }
            }
        }
        Ok(())
    }
}
