//! The local backend: files of one directory.
//!
//! Only this file knows about temporary files.

use crate::files::{FileKey, FileStore, Ns, NsInfo, ReadReq, Sink, again, epoch_of, joined};
use crate::root::{Note, nonce};
use lab_facade::{ErrorKind, LocalSpace, Page, Result, StoreError, World};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Where the local files are.
pub trait LocalHome: Send + Sync {
    fn space(&self) -> &dyn LocalSpace;
    /// The space can free ranges of a file.
    fn punches(&self) -> bool;
}

/// The local space of a world.
pub struct WorldHome {
    world: Arc<dyn World>,
}

impl WorldHome {
    /// The caller checked that the world has a local space.
    pub fn new(world: Arc<dyn World>) -> Self {
        WorldHome { world }
    }
}

impl LocalHome for WorldHome {
    fn space(&self) -> &dyn LocalSpace {
        self.world
            .local()
            .expect("the open checked that it is there")
    }

    fn punches(&self) -> bool {
        true
    }
}

/// The file of the note.
const NOTE: &str = "failed";
const NOTE_BYTES: usize = 16;

/// A note is a file with random bytes. It needs no sync: after a crash there
/// is nothing that an earlier failed sync can still take away.
pub struct LocalNote {
    home: Arc<dyn LocalHome>,
    /// The note when the session began.
    first: Option<[u8; NOTE_BYTES]>,
    /// The note of another session was found.
    found: AtomicBool,
}

impl LocalNote {
    /// A Reader does no sync, so it needs no note.
    pub fn new(home: Arc<dyn LocalHome>, writer: bool) -> Result<Self> {
        let mut note = LocalNote {
            home,
            first: None,
            found: AtomicBool::new(false),
        };
        if writer {
            // One read can be wrong, so two must give the same.
            note.first = note.read()?;
            for _ in 0..10 {
                let now = note.read()?;
                if now == note.first {
                    break;
                }
                note.first = now;
            }
        }
        Ok(note)
    }

    fn read(&self) -> Result<Option<[u8; NOTE_BYTES]>> {
        let mut buf = [0; NOTE_BYTES];
        let n = found(again(|| self.home.space().read_at(NOTE, 0, &mut buf)))?;
        Ok(n.map(|_| buf))
    }

    /// True when a session left a note beside this one.
    pub fn found(&self) -> bool {
        self.found.load(Ordering::SeqCst)
    }
}

impl Note for LocalNote {
    fn leave(&self) {
        let space = self.home.space();
        // An error says that it is there, or the write says what is wrong.
        let _ = again(|| space.create(NOTE));
        let mut b = [0; NOTE_BYTES];
        b[..8].copy_from_slice(&nonce().to_le_bytes());
        b[8..].copy_from_slice(&nonce().to_le_bytes());
        let _ = again(|| space.write_at(NOTE, 0, &b));
    }

    fn check(&self) -> Result<()> {
        // A read that is wrong never gives the right bytes.
        for _ in 0..3 {
            if self.read()? == self.first {
                return Ok(());
            }
        }
        self.found.store(true, Ordering::SeqCst);
        Err(StoreError::with(
            ErrorKind::Io,
            "sync",
            "a sync of another session failed; open the store again",
        ))
    }
}

#[derive(Default)]
struct Open {
    len: u64,
    dirty: bool,
}

/// The backend.
pub struct LocalFiles {
    home: Arc<dyn LocalHome>,
    note: Arc<LocalNote>,
    open: Mutex<HashMap<FileKey, Arc<Mutex<Open>>>>,
    /// A name changed since the last `sync_dir`.
    dir_dirty: AtomicBool,
    /// One sync at a time: the one that waits sees that an earlier one
    /// failed, and that what it needs is saved.
    syncs: Mutex<()>,
    epoch: AtomicU64,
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
    pub fn new(home: Arc<dyn LocalHome>, note: Arc<LocalNote>) -> Self {
        LocalFiles {
            home,
            note,
            open: Mutex::default(),
            // An earlier session can have left a name that is not durable.
            dir_dirty: AtomicBool::new(true),
            syncs: Mutex::new(()),
            epoch: AtomicU64::new(0),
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

    /// Runs a sync. A failure breaks the session: it can have hit the bytes
    /// or the names of any other call.
    fn synced(&self, f: impl Fn() -> Result<()>) -> Result<()> {
        let _one = self.syncs.lock().unwrap();
        self.synced_alone(f)
    }

    /// The caller holds `syncs`.
    fn synced_alone(&self, f: impl Fn() -> Result<()>) -> Result<()> {
        self.works("sync")?;
        let r = again(f);
        if r.as_ref().is_err_and(|e| e.kind == ErrorKind::Io) {
            self.broken.store(true, Ordering::SeqCst);
            self.note.leave();
        }
        r?;
        // The sync can say Ok for what a sync of an older session lost.
        let r = self.note.check();
        if self.note.found() {
            self.broken.store(true, Ordering::SeqCst);
        }
        r
    }

    fn sync_names(&self) -> Result<()> {
        // The flag and the sync are one step for the others: who sees a clear
        // flag knows that the sync is done.
        let _one = self.syncs.lock().unwrap();
        self.works("sync_dir")?;
        if !self.dir_dirty.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        let r = self.synced_alone(|| self.fs().sync_dir());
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

    /// The local files of a kind, with the epoch that each one is from.
    fn of_epochs(&self, prefix: &str) -> Result<Vec<(u64, String)>> {
        let mut out = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(|| self.fs().list(prefix, after.as_deref(), 1000))?;
            for n in page.items {
                let hex = n[prefix.len()..].split('-').next().unwrap_or("");
                if let Ok(num) = u64::from_str_radix(hex, 16) {
                    out.push((epoch_of(num), n));
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => return Ok(out),
            }
        }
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

    fn put_durable(&self, k: FileKey, data: &[u8]) -> Result<()> {
        self.works("put_durable")?;
        let n = self.temps.fetch_add(1, Ordering::SeqCst);
        let epoch = self.epoch.load(Ordering::SeqCst) << 32;
        let temp = format!("{TEMP}{epoch:016x}-{n:x}");
        let made = self
            .write_temp(&temp, data)
            .and_then(|()| again(|| self.fs().rename(&temp, &name(k))));
        if let Err(e) = made {
            // What stays behind goes at an open.
            let _ = self.fs().remove(&temp);
            return Err(e);
        }
        self.dir_dirty.store(true, Ordering::SeqCst);
        // No head says yet that the file is there, so a caller that gets an
        // error here changed nothing that counts.
        self.sync_names()
    }

    fn rename(&self, from: FileKey, to: FileKey) -> Result<bool> {
        self.open.lock().unwrap().remove(&from);
        let done = found(again(|| self.fs().rename(&name(from), &name(to))))?;
        self.dir_dirty.store(true, Ordering::SeqCst);
        Ok(done.is_some())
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

    fn clean(&self, epoch: u64) -> Result<()> {
        self.epoch.store(epoch, Ordering::SeqCst);
        for prefix in [TEMP, "spool-", "stage-"] {
            for (of, n) in self.of_epochs(prefix)? {
                if of < epoch {
                    found(again(|| self.fs().remove(&n)))?;
                }
            }
        }
        Ok(())
    }
}
