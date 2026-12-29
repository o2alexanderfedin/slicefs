//! A shared store in a directory of a local disk. Many processes can use it.
//!
//! ```text
//! pack/<h2>/<hex>             a pack; with `.new` at the end it gives no hits
//! snap/<h2>/<hex>             a snapshot object
//! name/ branch/ lease/ gc/ moved/
//!                             values, each with its version before it
//! temp/<space>                a value that is being written
//! temp/<hex>.part             a pack that is being written
//! temp/snap-<hex>.part        a snapshot object that is being written
//! lock-pack lock-snap lock-name ...
//!                             held by one change at a time
//! ```
//!
//! `<hex>` is the key of the pack or of the snapshot object ([`PackKey`]),
//! `<h2>` its characters 3 and 4.
//!
//! Who syncs a directory:
//!
//! | Directory | Who |
//! |---|---|
//! | `pack/<h2>` | a writer that moves a pack into it, with the lock `lock-pack` |
//! | `pack` | a writer that makes a `<h2>` directory, with the lock `lock-pack` |
//! | `snap/<h2>` | a writer that moves a snapshot object into it, with the lock `lock-snap` |
//! | `snap` | a writer that makes a `<h2>` directory, with the lock `lock-snap` |
//! | the directories of values | the caller of a swap, with the lock |
//!
//! So no two live processes sync one directory at the same time, and a failed
//! sync loses nothing of another one. After a failed sync the handle is broken.
//! A delete is not synced: after a power loss the thing can be there again, and
//! that does no harm. A `<h2>` directory stays when it is empty.

use crate::error::io_err;
use crate::local::{make_dir_with, new_locked, random, remove_dead, FileSync};
use crate::shared::{check_key, check_pack, check_snap, check_value, decode};
use crate::{
    ErrorKind, Listed, PackKey, PackName, Result, SharedPacks, SnapName, Space, StoreError, Values,
    Version,
};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock, Weak};
use crate::disk::Stages;

/// The bytes of a version, before its value.
const VERSION: usize = 24;
const MAX_PACK: u64 = 64 << 20;
const NEW: &str = ".new";
const PART: &str = ".part";
/// The bytes of one step of the copy of a snapshot object: the RAM of a write.
const COPY: u64 = 1 << 20;
/// The pack files that one handle keeps open, so random reads do not open and
/// close a file for each object. A process has one handle for each store
/// directory ([`SharedDir::shared`]), so this bounds the open pack files of a
/// process for each store.
const OPEN_PACKS: usize = 64;

/// The handles of this process, one for each store directory (its canonical
/// path). A handle that nobody uses any more leaves the map at the next call.
static HANDLES: Mutex<Option<HashMap<PathBuf, Weak<SharedDir>>>> = Mutex::new(None);

struct Cached {
    file: Arc<File>,
    used: AtomicUsize,
}

/// The store of a directory.
pub struct SharedDir {
    dir: PathBuf,
    /// The last sync failed. Nobody knows what is durable.
    broken: AtomicBool,
    /// Private file staging is bounded. Publication still takes lock-pack.
    packs: Stages,
    open: RwLock<HashMap<PackKey, Cached>>,
    opening: [Mutex<()>; 16],
    invalidations: AtomicUsize,
    /// The calls of [`SharedDir::pack_file`]: each [`OPEN_PACKS`]th one looks
    /// for open files of removed packs.
    uses: AtomicUsize,
    sync: fn(&File) -> io::Result<()>,
    /// The `FileSync` of [`SharedDir::shared_with`]; `Full` for the others.
    mode: FileSync,
}

/// The lock file `lock-<name>` of the store `dir`, made when it is not there.
/// It is opened for write (a flock over NFS needs it), but never truncated:
/// the open of an existing lock file changes nothing in the store.
fn lock_file(dir: &Path, name: &str) -> io::Result<File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("lock-{name}")))
}

fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

impl SharedDir {
    /// Opens or makes the store.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::with_sync(dir, File::sync_all)
    }

    /// The handle of the store `dir` for this process: the one that is open
    /// already, or a new one. Every user of one store in a process (a mount,
    /// its collector thread, each view of a following mount) shares one cache of
    /// open pack files, so the open files of the process stay bounded, and a
    /// pack that one of them removes is closed for all. A broken handle (a sync
    /// failed) is not given out again: the caller gets a new one.
    pub fn shared(dir: &Path) -> Result<Arc<Self>> {
        Self::shared_with(dir, FileSync::Full)
    }

    /// [`SharedDir::shared`] with the sync `sync` (`FileSync::Skip` only for a
    /// test in a temporary folder). A handle with another sync is not given
    /// out: the caller gets a new one, which replaces it in the map.
    pub fn shared_with(dir: &Path, sync: FileSync) -> Result<Arc<Self>> {
        let made = Arc::new(Self::open_with(dir, sync.all_fn(), sync)?);
        let key = fs::canonicalize(dir).map_err(io_err("open"))?;
        let mut handles = HANDLES.lock().unwrap_or_else(|e| e.into_inner());
        let handles = handles.get_or_insert_with(HashMap::new);
        handles.retain(|_, h| h.strong_count() > 0);
        let usable = |h: &Arc<SharedDir>| !h.broken.load(Ordering::SeqCst) && h.mode == sync;
        if let Some(h) = handles.get(&key).and_then(Weak::upgrade).filter(usable) {
            return Ok(h);
        }
        handles.insert(key, Arc::downgrade(&made));
        Ok(made)
    }

    fn with_sync(dir: &Path, sync: fn(&File) -> io::Result<()>) -> Result<Self> {
        Self::open_with(dir, sync, FileSync::Full)
    }

    fn open_with(dir: &Path, sync: fn(&File) -> io::Result<()>, mode: FileSync) -> Result<Self> {
        for d in ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp"] {
            let new = !dir.join(d).is_dir();
            make_dir_with(&dir.join(d), mode.all_fn()).map_err(io_err("open"))?;
            // A new store gets the lock file of each space with the space, so
            // no later read makes one. The file is not synced: when a crash
            // loses it, the first lock makes it again.
            if new && d != "temp" {
                lock_file(dir, d).map_err(io_err("open"))?;
            }
        }
        Ok(SharedDir {
            dir: dir.to_path_buf(),
            broken: AtomicBool::new(false),
            packs: Stages::configured(),
            open: RwLock::new(HashMap::with_capacity(OPEN_PACKS)),
            opening: std::array::from_fn(|_| Mutex::new(())),
            invalidations: AtomicUsize::new(0),
            uses: AtomicUsize::new(0),
            sync,
            mode,
        })
    }

    fn alive(&self, op: &'static str) -> Result<()> {
        match self.broken.load(Ordering::SeqCst) {
            true => Err(StoreError::with(
                ErrorKind::Io,
                op,
                "an earlier sync failed; open again",
            )),
            false => Ok(()),
        }
    }

    /// Syncs a file or a directory.
    fn synced(&self, f: &File) -> io::Result<()> {
        let done = (self.sync)(f);
        if done.is_err() {
            self.broken.store(true, Ordering::SeqCst);
        }
        done
    }

    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.synced(&File::open(dir)?)
    }

    /// One change at a time, also between processes and threads: each call has
    /// its own open file. The system frees the lock of a killed process. A
    /// list takes the lock too, so a read changes nothing in a store that has
    /// its lock files ([`SharedDir::open`] makes them with a new store).
    fn lock(&self, name: &str) -> io::Result<File> {
        let f = lock_file(&self.dir, name)?;
        f.lock()?;
        Ok(f)
    }

    /// The final path and the one before it.
    fn paths(&self, key: PackKey) -> [PathBuf; 2] {
        let last = self.dir.join("pack").join(key.path());
        let new = PathBuf::from(format!("{}{NEW}", last.display()));
        [last, new]
    }

    /// Peak simultaneous pack writes, peak admitted payload bytes, and the
    /// count of admissions that waited since this handle opened.
    pub fn pack_write_stats(&self) -> (usize, usize, u64) {
        self.packs.stats()
    }

    fn cached(&self, key: PackKey, stamp: usize) -> Option<Arc<File>> {
        let open = self.open.read().unwrap_or_else(|e| e.into_inner());
        let entry = open.get(&key)?;
        entry.used.fetch_max(stamp, Ordering::Relaxed);
        Some(entry.file.clone())
    }

    /// Hits share a read lock. Only an actual miss takes an open stripe.
    /// A miss and every 64th call still check for external unlinks.
    fn pack_file(&self, name: PackKey) -> io::Result<Arc<File>> {
        let stamp = self.uses.fetch_add(1, Ordering::Relaxed);
        let periodic = stamp % OPEN_PACKS == OPEN_PACKS - 1;
        if periodic {
            self.close_removed();
        }
        if let Some(file) = self.cached(name, stamp) {
            return Ok(file);
        }
        let stripe = usize::from(name.0[1]) % self.opening.len();
        let _opening = self.opening[stripe].lock().unwrap_or_else(|e| e.into_inner());
        if let Some(file) = self.cached(name, stamp) {
            return Ok(file);
        }
        let epoch = self.invalidations.load(Ordering::Acquire);
        let [last, new] = self.paths(name);
        let mut file = File::open(&last);
        for other in [&new, &last] {
            if matches!(&file, Err(e) if missing(e)) {
                file = File::open(other);
            }
        }
        let file = Arc::new(file?);
        if !periodic {
            self.close_removed();
        }
        let mut open = self.open.write().unwrap_or_else(|e| e.into_inner());
        // A same-handle remove may have finished both forget calls during
        // the open. The in-flight reader can finish but must not repin it.
        if self.invalidations.load(Ordering::Acquire) != epoch {
            return Ok(file);
        }
        let victim = if open.len() >= OPEN_PACKS {
            let oldest = open.iter().min_by_key(|(_, e)| e.used.load(Ordering::Relaxed))
                .map(|(key, _)| *key).expect("full descriptor cache");
            open.remove(&oldest)
        } else {
            None
        };
        open.insert(name, Cached { file: file.clone(), used: AtomicUsize::new(stamp) });
        drop(open);
        drop(victim);
        Ok(file)
    }

    /// Take weak references so a scan never pins a whole discarded cache.
    /// Only remove the exact descriptor checked, even if its key was reused.
    fn close_removed(&self) {
        let mut check: Vec<_> = {
            let open = self.open.read().unwrap_or_else(|e| e.into_inner());
            open.iter().map(|(&key, e)| (key, Arc::downgrade(&e.file))).collect()
        };
        check.retain(|(_, weak)| weak.upgrade().is_some_and(|file| {
            !file.metadata().is_ok_and(|m| m.nlink() > 0)
        }));
        if check.is_empty() {
            return;
        }
        let mut retired = Vec::with_capacity(check.len());
        let mut open = self.open.write().unwrap_or_else(|e| e.into_inner());
        for (key, checked) in check {
            if open.get(&key).is_some_and(|e| Weak::ptr_eq(&checked, &Arc::downgrade(&e.file))) {
                retired.push(open.remove(&key));
            }
        }
        drop(open);
        drop(retired);
    }

    fn forget(&self, names: &[PackKey]) {
        if names.is_empty() {
            return;
        }
        let mut retired = Vec::with_capacity(names.len().min(OPEN_PACKS));
        let mut open = self.open.write().unwrap_or_else(|e| e.into_inner());
        self.invalidations.fetch_add(1, Ordering::Release);
        for key in names {
            if let Some(entry) = open.remove(key) {
                retired.push(entry);
            }
        }
        drop(open);
        drop(retired);
    }

    /// Makes a `<h2>` directory of `pack` or `snap`. Its name is durable
    /// before a file is in it. The caller has the lock of the area.
    fn make_sub(&self, dir: &Path) -> io::Result<()> {
        if dir.is_dir() {
            return Ok(());
        }
        match fs::create_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            r => r?,
        }
        self.sync_dir(dir.parent().expect("pack or snap"))
    }

    /// The path of a snapshot object.
    fn snap_path(&self, key: PackKey) -> PathBuf {
        self.dir.join("snap").join(key.path())
    }

    /// Writes a snapshot object once: a copy into `temp/` with a fixed buffer,
    /// a sync, and a move that refuses a key that is there. Only the look for
    /// the key, the move and the sync of the directory hold `lock-snap`.
    fn write_snap(&self, name: SnapName, from: &File) -> Result<()> {
        let op = "snap_write";
        let plain = |e: io::Error| match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => io_err(op)(e),
            io::ErrorKind::AlreadyExists => StoreError::with(ErrorKind::AlreadyExists, op, e),
            _ => StoreError::with(ErrorKind::Io, op, e),
        };
        let last = self.snap_path(name.key);
        let dir = last.parent().expect("snap/<h2>").to_path_buf();
        let temp = self.dir.join("temp");
        let part = temp.join(format!("snap-{}{PART}", name.key));
        let file = match new_locked(&part) {
            // A killed writer of the same key can have left it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                remove_dead(&temp, PART).map_err(plain)?;
                new_locked(&part).map_err(plain)?
            }
            f => f.map_err(plain)?,
        };
        let moved = (|| {
            let mut buf = vec![0; COPY.min(name.len) as usize];
            let mut off = 0;
            while off < name.len {
                let n = (name.len - off).min(COPY) as usize;
                from.read_exact_at(&mut buf[..n], off)?;
                file.write_all_at(&buf[..n], off)?;
                off += n as u64;
            }
            self.synced(&file)?;
            let lock = self.lock("snap")?;
            match fs::symlink_metadata(&last) {
                Err(e) if missing(&e) => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
            }
            self.make_sub(&dir)?;
            fs::rename(&part, &last)?;
            Ok(lock)
        })();
        let lock = match moved {
            Ok(lock) => lock,
            Err(e) => {
                match fs::remove_file(&part) {
                    Err(r) if !missing(&r) => return Err(plain(r)),
                    _ => {}
                }
                return Err(plain(e));
            }
        };
        // Others can see it now, but it is durable only after the sync.
        let synced = self.sync_dir(&dir);
        drop(lock);
        synced.map_err(|e| StoreError::with(ErrorKind::Ambiguous, op, e))
    }

    fn check_pack_health(&self) -> io::Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(io::Error::other("an earlier sync failed; open again"));
        }
        Ok(())
    }

    /// Writes a pack once: a key that is there already gives `AlreadyExists`
    /// and changes nothing.
    fn write_pack(&self, key: PackKey, data: &[u8]) -> io::Result<()> {
        let _turn = self.packs.enter(data.len());
        self.check_pack_health()?;
        let [last, new] = self.paths(key);
        let dir = last.parent().expect("pack/<h2>").to_path_buf();
        let part = self.dir.join("temp").join(format!("{key}{PART}"));
        let file = new_locked(&part)?;
        let mut owns_part = true;
        let moved = (|| {
            file.write_all_at(data, 0)?;
            self.synced(&file)?;
            // One writer at a time looks for the key, moves the pack and syncs
            // the directory, also between processes.
            let _lock = self.lock("pack")?;
            // A peer could have failed a sync while we staged this pack.
            self.check_pack_health()?;
            // Older writers may rename .new to final after releasing the
            // lock. Look at .new first so the key cannot slip between checks.
            for path in [&new, &last] {
                match fs::symlink_metadata(path) {
                    Err(e) if missing(&e) => {}
                    Err(e) => return Err(e),
                    Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
                }
            }
            self.make_sub(&dir)?;
            fs::rename(&part, &new)?;
            // A second writer may now own a fresh .part at the old path.
            owns_part = false;
            self.sync_dir(&dir)?;
            // Not synced. A lost final rename leaves a durable .new.
            fs::rename(&new, &last)
        })();
        if moved.is_err() && owns_part {
            match fs::remove_file(&part) {
                Err(e) if !missing(&e) => return Err(e),
                _ => {}
            }
        }
        moved
    }

    fn value(&self, space: Space, key: &str) -> PathBuf {
        self.dir.join(space.dir()).join(key)
    }

    /// True for a space that a store opens without (the store index, and
    /// #719: the records of bad copies) when its folder is not there:
    /// [`SharedDir::open`] does not make it (a store of an older build has
    /// none), so a read of it has nothing to find and takes no lock, which
    /// would make the lock file.
    fn not_made(&self, space: Space) -> bool {
        lazy(space) && !self.dir.join(space.dir()).is_dir()
    }

    fn swap_value(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        let op = "swap";
        // The first write of a space that a store opens without (the store
        // index, the records of bad copies) makes its folder, and syncs the
        // name in the store folder. Before the lock: the lock file is made
        // beside the folder.
        if lazy(space) {
            // A failed sync of the store folder leaves the name of the new
            // folder not durable, and a retry would find the folder and skip
            // the sync: this handle is broken, as after any failed sync.
            make_dir_with(&self.dir.join(space.dir()), self.sync).map_err(|e| {
                self.broken.store(true, Ordering::SeqCst);
                io_err(op)(e)
            })?;
        }
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        let now = self.get(space, key)?.map(|(_, v)| v);
        if now.as_ref() != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, op));
        }
        let version = random().map_err(io_err(op))?;
        // Only the holder of the lock uses this file.
        let temp = self.dir.join("temp").join(space.dir());
        let write = || {
            let file = File::create(&temp)?;
            file.write_all_at(&version, 0)?;
            file.write_all_at(new, VERSION as u64)?;
            self.synced(&file)
        };
        write().map_err(io_err(op))?;
        // From here on others can see it.
        fs::rename(&temp, self.value(space, key))
            .and_then(|()| self.sync_dir(&self.dir.join(space.dir())))
            .map_err(|e| StoreError::with(ErrorKind::Ambiguous, op, e))?;
        Ok(Version(version.to_vec()))
    }
}

impl SharedPacks for SharedDir {
    fn max_pack(&self) -> u64 {
        MAX_PACK
    }

    fn write(&self, name: PackName, data: &[u8]) -> Result<()> {
        let op = "write";
        check_pack(MAX_PACK, name, data)?;
        self.alive(op)?;
        self.write_pack(name.key, data).map_err(|e| match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => io_err(op)(e),
            io::ErrorKind::AlreadyExists => StoreError::with(ErrorKind::AlreadyExists, op, e),
            _ => StoreError::with(ErrorKind::Io, op, e),
        })
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let file = self.pack_file(name.key).map_err(io_err(op))?;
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

    /// Takes away too what killed writers left in `temp/`.
    fn remove(&self, names: &[PackName]) -> Result<()> {
        let op = "remove";
        let keys: Vec<PackKey> = names.iter().map(|n| n.key).collect();
        self.forget(&keys);
        for key in &keys {
            for path in self.paths(*key) {
                match fs::remove_file(path) {
                    Err(e) if missing(&e) => {}
                    r => r.map_err(io_err(op))?,
                }
            }
        }
        // A read between the first call and the delete can have opened one.
        self.forget(&keys);
        remove_dead(&self.dir.join("temp"), PART).map_err(io_err(op))
    }

    /// Gives only names of the form `<h2>/<hex>` ([`PackKey::path`]), with or
    /// without `.new`; it skips all other names.
    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()> {
        let op = "each";
        for entry in fs::read_dir(self.dir.join("pack")).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let sub = entry.file_name();
            let Some(sub) = sub.to_str() else { continue };
            let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
            if sub.len() != 2 || !sub.bytes().all(hex) {
                continue;
            }
            // A rename during a list can hide a name, so it is read twice.
            let mut found: BTreeSet<(PackKey, bool)> = BTreeSet::new();
            for _ in 0..2 {
                let dir = match fs::read_dir(entry.path()) {
                    Err(e) if missing(&e) => break,
                    r => r.map_err(io_err(op))?,
                };
                for e in dir {
                    let name = e.map_err(io_err(op))?.file_name();
                    let Some(text) = name.to_str() else { continue };
                    let (text, sure) = match text.strip_suffix(NEW) {
                        Some(t) => (t, false),
                        None => (text, true),
                    };
                    if let Some(key) = PackKey::of_path(&format!("{sub}/{text}")) {
                        found.insert((key, sure));
                    }
                }
            }
            let mut last = None;
            for (key, _) in &found {
                if last.replace(*key) == Some(*key) {
                    continue;
                }
                let sure = found.contains(&(*key, true));
                let [a, b] = self.paths(*key);
                let mut meta = fs::metadata(&a);
                if matches!(&meta, Err(e) if missing(e)) {
                    meta = fs::metadata(&b);
                }
                match meta {
                    // It went during the list.
                    Err(e) if missing(&e) => {}
                    m => {
                        let len = m.map_err(io_err(op))?.len();
                        let name = PackName { key: *key, len };
                        f(Listed { name, len, sure })?;
                    }
                }
            }
        }
        Ok(())
    }

    fn snap_write(&self, name: SnapName, from: &File) -> Result<()> {
        check_snap(name, from)?;
        self.alive("snap_write")?;
        self.write_snap(name, from)
    }

    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "snap_read";
        let file = File::open(self.snap_path(name.key)).map_err(io_err(op))?;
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

    /// Gives only names of the form `<h2>/<hex>` ([`PackKey::path`]); it skips
    /// all other names.
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()> {
        let op = "snap_each";
        for entry in fs::read_dir(self.dir.join("snap")).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let sub = entry.file_name();
            let Some(sub) = sub.to_str() else { continue };
            let dir = match fs::read_dir(entry.path()) {
                // It is a file, or it went.
                Err(e) if missing(&e) || e.kind() == io::ErrorKind::NotADirectory => continue,
                r => r.map_err(io_err(op))?,
            };
            for e in dir {
                let e = e.map_err(io_err(op))?;
                let text = e.file_name();
                let Some(text) = text.to_str() else { continue };
                let Some(key) = PackKey::of_path(&format!("{sub}/{text}")) else {
                    continue;
                };
                match e.metadata() {
                    // It went during the list.
                    Err(e) if missing(&e) => {}
                    m => f(SnapName { key, len: m.map_err(io_err(op))?.len() })?,
                }
            }
        }
        Ok(())
    }

    /// Takes away too what killed writers left in `temp/`.
    fn snap_remove(&self, names: &[SnapName]) -> Result<()> {
        let op = "snap_remove";
        for name in names {
            match fs::remove_file(self.snap_path(name.key)) {
                Err(e) if missing(&e) => {}
                r => r.map_err(io_err(op))?,
            }
        }
        remove_dead(&self.dir.join("temp"), PART).map_err(io_err(op))
    }
}

impl Values for SharedDir {
    fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        check_key(op, key)?;
        let file = match File::open(self.value(space, key)) {
            Err(e) if missing(&e) => return Ok(None),
            f => f.map_err(io_err(op))?,
        };
        let most = VERSION + crate::MAX_ROOT;
        let mut data = Vec::new();
        file.take(most as u64 + 1)
            .read_to_end(&mut data)
            .map_err(io_err(op))?;
        if data.len() < VERSION || data.len() > most {
            return Err(StoreError::with(ErrorKind::Corrupt, op, "a wrong length"));
        }
        let value = data.split_off(VERSION);
        Ok(Some((value, Version(data))))
    }

    fn swap(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        check_key("swap", key)?;
        check_value("swap", new)?;
        self.alive("swap")?;
        self.swap_value(space, key, expected, new)
    }

    fn remove(&self, space: Space, key: &str) -> Result<()> {
        let op = "remove";
        check_key(op, key)?;
        if self.not_made(space) {
            return Ok(());
        }
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        match fs::remove_file(self.value(space, key)) {
            Err(e) if missing(&e) => Ok(()),
            r => r.map_err(io_err(op)),
        }
    }

    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()> {
        let op = "remove_if";
        check_key(op, key)?;
        if self.not_made(space) {
            return Ok(());
        }
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        match self.get(space, key)? {
            None => Ok(()),
            Some((_, v)) if v != *version => Err(StoreError::new(ErrorKind::CasConflict, op)),
            Some(_) => match fs::remove_file(self.value(space, key)) {
                Err(e) if missing(&e) => Ok(()),
                r => r.map_err(io_err(op)),
            },
        }
    }

    /// Holds one page in RAM. Each page reads the whole directory.
    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, u64)>> {
        let op = "list";
        if self.not_made(space) {
            return Ok(Vec::new());
        }
        let dir = self.dir.join(space.dir());
        // No swap renames a file while the directory is read.
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        let mut page: BTreeSet<String> = BTreeSet::new();
        for e in fs::read_dir(&dir).map_err(io_err(op))? {
            let name = e.map_err(io_err(op))?.file_name();
            let Some(key) = name.to_str() else { continue };
            let wanted = key.starts_with(prefix) && after.is_none_or(|a| key > a);
            if wanted && decode(key).is_some() {
                page.insert(key.to_string());
                if page.len() > limit.max(1) {
                    page.pop_last();
                }
            }
        }
        let len = |key: String| {
            let m = fs::metadata(dir.join(&key)).map_err(io_err(op))?;
            Ok((key, m.len().saturating_sub(VERSION as u64)))
        };
        page.into_iter().map(len).collect()
    }

    /// A complete user-facing listing needs one directory traversal, not
    /// one traversal per page. Do not materialize tombstones or keep a cache
    /// between calls. Other processes take the same lock for each mutation.
    fn list_longer_than(&self, space: Space, prefix: &str, min_len: u64) -> Result<Vec<String>> {
        let op = "list";
        if self.not_made(space) {
            return Ok(Vec::new());
        }
        let dir = self.dir.join(space.dir());
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let name = entry.file_name();
            let Some(key) = name.to_str() else { continue };
            if key.starts_with(prefix) && decode(key).is_some() {
                // Follow the same metadata semantics as the paged listing.
                let len = fs::metadata(entry.path()).map_err(io_err(op))?.len();
                if len.saturating_sub(VERSION as u64) > min_len {
                    out.push(key.to_owned());
                }
            }
        }
        out.sort_unstable();
        Ok(out)
    }
}

/// True for a space whose folder [`SharedDir::open`] does not make: the first
/// key write makes it. A store of an older build has none of these folders.
fn lazy(space: Space) -> bool {
    matches!(space, Space::Index | Space::BadCopy)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::PACK_KEY;

    #[test]
    fn complete_filtered_listing_matches_pages_and_observes_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = SharedDir::shared_with(dir.path(), FileSync::Skip).unwrap();
        let prefix = crate::encode("branch/");
        let mut expected = Vec::new();
        for i in 0..1100 {
            let key = crate::encode(&format!("branch/{i:04}"));
            let len = if i % 3 == 0 { 24 } else { 25 };
            store.swap(Space::Branch, &key, None, &[0; 25][..len]).unwrap();
            if len > 24 {
                expected.push(key);
            }
        }
        let escaped = crate::encode("branch/Æ");
        store.swap(Space::Branch, &escaped, None, &[1; 25]).unwrap();
        expected.push(escaped.clone());
        expected.sort_unstable();
        store.swap(Space::Branch, "outside", None, &[1; 25]).unwrap();
        // Noncanonical filesystem debris is filtered by both implementations.
        fs::write(dir.path().join("branch").join(format!("{prefix}%zz")), [0; 100]).unwrap();
        let mut paged = Vec::new();
        let mut after = None;
        loop {
            let page = store.list(Space::Branch, &prefix, after.as_deref(), 17).unwrap();
            if page.is_empty() {
                break;
            }
            after = page.last().map(|(key, _)| key.clone());
            paged.extend(page.into_iter().filter_map(|(key, len)| (len > 24).then_some(key)));
        }
        assert_eq!(paged, expected);
        assert_eq!(store.list_longer_than(Space::Branch, &prefix, 24).unwrap(), expected);
        let reopened = SharedDir::open(dir.path()).unwrap();
        Values::remove(&reopened, Space::Branch, &escaped).unwrap();
        expected.retain(|key| key != &escaped);
        assert_eq!(store.list_longer_than(Space::Branch, &prefix, 24).unwrap(), expected);
        assert!(store.list_longer_than(Space::Index, "", 0).unwrap().is_empty());
        assert!(!dir.path().join(Space::Index.dir()).exists());
    }

    /// The pack `n`: its key has `n` after the tag byte, so packs of one low
    /// byte of `n` share a `<h2>` directory.
    fn name(n: u64, len: u64) -> PackName {
        let mut key = [0; PACK_KEY];
        key[0] = 1;
        key[1..9].copy_from_slice(&n.to_le_bytes());
        PackName {
            key: PackKey(key),
            len,
        }
    }

    fn num(name: PackName) -> u64 {
        u64::from_le_bytes(name.key.0[1..9].try_into().unwrap())
    }

    fn all(s: &SharedDir) -> Vec<(u64, bool)> {
        let mut out = Vec::new();
        s.each(&mut |l| {
            assert_eq!(l.len, l.name.len);
            out.push((num(l.name), l.sure));
            Ok(())
        })
        .unwrap();
        out
    }

    /// The files in the `<h2>` directories and the parts in `temp/`.
    fn files(dir: &Path) -> usize {
        let subs = fs::read_dir(dir.join("pack")).unwrap();
        let packs: usize = subs.map(|d| fs::read_dir(d.unwrap().path()).unwrap().count()).sum();
        let parts = fs::read_dir(dir.join("temp")).unwrap();
        packs + parts.filter(|e| e.as_ref().unwrap().path().to_string_lossy().ends_with(PART)).count()
    }

    /// The first syncs work, and then one fails.
    fn fails_at(dir: &Path, n: usize) -> SharedDir {
        use std::sync::atomic::AtomicUsize;
        // Each test thread has its own count.
        thread_local!(static LEFT: AtomicUsize = const { AtomicUsize::new(0) });
        let s = SharedDir::with_sync(dir, |f| {
            match LEFT.with(|l| l.fetch_sub(1, Ordering::SeqCst)) {
                0 => Err(io::Error::other("the sync fails")),
                _ => f.sync_all(),
            }
        });
        LEFT.with(|l| l.store(n, Ordering::SeqCst));
        s.unwrap()
    }

    #[test]
    fn cold_readers_share_a_descriptor_and_unlink_does_not_break_a_live_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        let p = name(7, 4);
        store.write(p, b"test").unwrap();
        let start = std::sync::Barrier::new(8);
        let files = std::thread::scope(|scope| {
            let readers: Vec<_> = (0..8).map(|_| scope.spawn(|| {
                start.wait();
                store.pack_file(p.key).unwrap()
            })).collect();
            readers.into_iter().map(|t| t.join().unwrap()).collect::<Vec<_>>()
        });
        assert!(files.iter().all(|f| Arc::ptr_eq(f, &files[0])));
        SharedPacks::remove(&store, &[p]).unwrap();
        assert_eq!(store.pack_file(p.key).unwrap_err().kind(), io::ErrorKind::NotFound);
        let mut data = [0; 4];
        files[0].read_exact_at(&mut data, 0).unwrap();
        assert_eq!(&data, b"test");
    }

    #[test]
    fn cache_retains_recently_used_descriptors_when_full() {
        let dir = tempfile::tempdir().unwrap();
        let store = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        for n in 0..=OPEN_PACKS as u64 {
            store.write(name(n, 1), &[1]).unwrap();
        }
        for n in 0..OPEN_PACKS as u64 {
            store.pack_file(name(n, 1).key).unwrap();
        }
        store.pack_file(name(0, 1).key).unwrap();
        store.pack_file(name(OPEN_PACKS as u64, 1).key).unwrap();
        let open = store.open.read().unwrap();
        assert!(open.contains_key(&name(0, 1).key));
        assert!(!open.contains_key(&name(1, 1).key));
        assert_eq!(open.len(), OPEN_PACKS);
    }

    // Pause private file syncs without ever holding the publication lock.
    // Only the workers in this test install a hook.
    #[test]
    fn two_stages_overlap_and_a_failed_peer_blocks_publication() {
        use std::cell::RefCell;
        use std::sync::mpsc::{channel, Receiver, Sender};
        type Pause = (Sender<()>, Receiver<bool>);
        thread_local! { static PAUSE: RefCell<Option<Pause>> = const { RefCell::new(None) }; }
        fn sync(_: &File) -> io::Result<()> {
            if let Some((ready, go)) = PAUSE.with(|p| p.borrow_mut().take()) {
                ready.send(()).unwrap();
                if !go.recv().unwrap_or(false) {
                    return Err(io::Error::other("injected private sync failure"));
                }
            }
            Ok(())
        }
        for fail in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut store = SharedDir::with_sync(dir.path(), sync).unwrap();
            store.packs = Stages::new(2, 8);
            let store = &store;
            std::thread::scope(|scope| {
                let (ready, arrived) = channel();
                let start = |i| {
                    let (go, wait) = channel();
                    let signal = ready.clone();
                    let job = scope.spawn(move || {
                        PAUSE.with(|p| *p.borrow_mut() = Some((signal, wait)));
                        store.write(name(i, 4), b"data")
                    });
                    (go, job)
                };
                let (one, a) = start(1);
                let (two, b) = start(2);
                for _ in 0..2 {
                    arrived.recv_timeout(std::time::Duration::from_secs(30)).expect("both stages must enter");
                }
                assert_eq!(store.pack_write_stats(), (2, 8, 0));
                // GC cannot reclaim either live part.
                SharedPacks::remove(store, &[]).unwrap();
                assert_eq!(files(dir.path()), 2);
                one.send(!fail).unwrap();
                assert_eq!(a.join().unwrap().is_err(), fail);
                two.send(true).unwrap();
                assert_eq!(b.join().unwrap().is_err(), fail);
            });
            assert_eq!(files(dir.path()), if fail { 0 } else { 2 });
            if !fail {
                let mut found = all(store);
                found.sort_unstable();
                assert_eq!(found, [(1, true), (2, true)]);
            }
        }
    }

    #[test]
    fn concurrent_duplicate_key_never_overwrites_the_winner() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        store.packs = Stages::new(2, 8);
        let p = name(12, 4);
        let gate = std::sync::Barrier::new(2);
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| { gate.wait(); store.write(p, b"aaaa") });
            gate.wait();
            let b = store.write(p, b"bbbb");
            (a.join().unwrap(), b)
        });
        let mut out = [0; 4];
        assert_eq!(store.read(p, 0, &mut out).unwrap(), 4);
        match (a, b) {
            (Ok(()), Err(e)) => { assert_eq!(e.kind, ErrorKind::AlreadyExists); assert_eq!(&out, b"aaaa"); }
            (Err(e), Ok(())) => { assert_eq!(e.kind, ErrorKind::AlreadyExists); assert_eq!(&out, b"bbbb"); }
            _ => panic!("expected one winner"),
        }
        assert_eq!(files(dir.path()), 1);
    }

    #[test]
    fn the_cache_of_open_files_stays_bounded_and_forgets_removed_packs() {
        let dir = tempfile::tempdir().unwrap();
        // No sync: each pack is in a new `<h2>` directory, and the cache does
        // not depend on syncs.
        let d = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        let names: Vec<PackName> = (0..2 * OPEN_PACKS as u64).map(|n| name(n, 64)).collect();
        for n in &names {
            d.write(*n, &[9; 64]).unwrap();
            assert_eq!(d.read(*n, 0, &mut [0; 8]).unwrap(), 8);
            assert!(d.open.read().unwrap().len() <= OPEN_PACKS);
        }
        assert_eq!(d.open.read().unwrap().len(), OPEN_PACKS);
        let last = *names.last().unwrap();
        SharedPacks::remove(&d, &[last]).unwrap();
        assert!(d.open.read().unwrap().iter().all(|(n, _)| *n != last.key));
    }

    /// WR-05 of the Phase 41 review: a pack that another handle (another
    /// process) removed is closed here too, so its disk space is free. The
    /// next open of a new pack file looks, and so does each `OPEN_PACKS`th read.
    #[test]
    fn a_pack_that_another_handle_removed_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let (here, there) = (SharedDir::open(dir.path()).unwrap(), SharedDir::open(dir.path()).unwrap());
        let (gone, other, third) = (name(1, 64), name(2, 64), name(3, 64));
        for n in [gone, other, third] {
            here.write(n, &[9; 64]).unwrap();
        }
        assert_eq!(here.read(gone, 0, &mut [0; 8]).unwrap(), 8);
        assert_eq!(here.read(other, 0, &mut [0; 8]).unwrap(), 8);
        let cached = |d: &SharedDir, n: PackName| d.open.read().unwrap().iter().any(|(m, _)| *m == n.key);
        assert!(cached(&here, gone));
        SharedPacks::remove(&there, &[gone]).unwrap();
        // The open of a new file closes it.
        assert_eq!(here.read(third, 0, &mut [0; 8]).unwrap(), 8);
        assert!(!cached(&here, gone), "the removed pack stays open");
        // Reads of cached files only: the OPEN_PACKS-th read closes it.
        assert_eq!(here.read(gone, 0, &mut [0; 8]).map_err(|e| e.kind), Err(ErrorKind::NotFound));
        here.write(name(4, 64), &[9; 64]).unwrap();
        assert_eq!(here.read(name(4, 64), 0, &mut [0; 8]).unwrap(), 8);
        SharedPacks::remove(&there, &[name(4, 64)]).unwrap();
        for _ in 0..OPEN_PACKS {
            assert_eq!(here.read(other, 0, &mut [0; 8]).unwrap(), 8);
        }
        assert!(!cached(&here, name(4, 64)), "a removed pack stays open while only cached files are read");
    }

    /// WR-05: one handle for each store directory in a process, so the open
    /// files of all users of the store are one bounded set, and a remove
    /// through one user closes the file for every user.
    #[test]
    fn a_process_has_one_handle_for_each_store_directory() {
        let dir = tempfile::tempdir().unwrap();
        let a = SharedDir::shared(dir.path()).unwrap();
        let b = SharedDir::shared(&dir.path().join(".")).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        let other = tempfile::tempdir().unwrap();
        assert!(!Arc::ptr_eq(&a, &SharedDir::shared(other.path()).unwrap()));
        // A broken handle is not given out again.
        a.broken.store(true, Ordering::SeqCst);
        let c = SharedDir::shared(dir.path()).unwrap();
        assert!(!Arc::ptr_eq(&a, &c));
        assert!(Arc::ptr_eq(&c, &SharedDir::shared(dir.path()).unwrap()));
    }

    #[test]
    fn a_failed_sync_breaks_the_handle_and_gives_no_hit() {
        // The file, the new `<h2>` directory, the names in it.
        for n in 0..3 {
            let dir = tempfile::tempdir().unwrap();
            let s = fails_at(dir.path(), n);
            let p = name(1, 1);
            assert!(SharedPacks::write(&s, p, b"a").is_err());
            assert!(SharedPacks::write(&s, name(2, 1), b"a").is_err(), "broken");
            let e = s.swap(Space::Lease, "a", None, b"x").unwrap_err();
            assert_eq!(e.kind, ErrorKind::Io);
            // Others see no pack that gives hits, and can go on.
            let other = SharedDir::open(dir.path()).unwrap();
            assert!(all(&other).iter().all(|p| !p.1), "{n}");
            SharedPacks::write(&other, name(3, 1), b"a").unwrap();
            other.swap(Space::Lease, "a", None, b"x").unwrap();
        }
    }

    #[test]
    fn a_failed_sync_of_a_swap_is_not_a_clear_answer() {
        let dir = tempfile::tempdir().unwrap();
        let s = fails_at(dir.path(), 0);
        let e = s.swap(Space::Name, "a", None, b"x").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io, "nobody can see the value");
        assert!(s.get(Space::Name, "a").unwrap().is_none());
        let s = fails_at(dir.path(), 1);
        let e = s.swap(Space::Name, "a", None, b"x").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Ambiguous);
        assert!(s.get(Space::Name, "a").unwrap().is_some());
    }

    #[test]
    fn a_pack_of_a_power_loss_is_read_but_gives_no_hit() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        let p = name(1, 4);
        SharedPacks::write(&s, p, b"abcd").unwrap();
        assert_eq!(all(&s), [(1, true)]);
        let [last, new] = s.paths(p.key);
        fs::rename(last, new).unwrap();
        assert_eq!(all(&s), [(1, false)]);
        let mut b = [0; 4];
        assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 4);
        // A `.new` name is there: the key is taken.
        let e = SharedPacks::write(&s, p, b"abcd").unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        // A killed writer left a part.
        fs::write(dir.path().join("temp").join("x.part"), b"").unwrap();
        SharedPacks::remove(&s, &[p]).unwrap();
        assert_eq!(files(dir.path()), 0);
    }

    /// A pack is written once: a second write of its key changes nothing.
    #[test]
    fn a_key_is_written_once() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        let p = name(5, 4);
        SharedPacks::write(&s, p, b"abcd").unwrap();
        let e = SharedPacks::write(&s, p, b"wxyz").unwrap_err();
        assert_eq!(e.kind, ErrorKind::AlreadyExists);
        let mut b = [0; 4];
        assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 4);
        assert_eq!(&b, b"abcd");
        assert_eq!(all(&s), [(5, true)]);
        assert_eq!(files(dir.path()), 1, "no part is left");
        let path = dir.path().join("pack").join(p.key.path());
        assert_eq!(fs::read(path).unwrap(), b"abcd");
    }

    /// A live writer loses nothing when others take dead parts away.
    #[test]
    fn dead_parts_go_beside_a_live_writer() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        fs::write(dir.path().join("temp").join("x.part"), b"").unwrap();
        std::thread::scope(|sc| {
            let done = sc.spawn(|| {
                for n in 0..300 {
                    let p = name(n, 1);
                    SharedPacks::write(&s, p, b"a").unwrap();
                    SharedPacks::remove(&s, &[p]).unwrap();
                }
            });
            while !done.is_finished() {
                SharedPacks::remove(&s, &[]).unwrap();
            }
        });
        assert_eq!(files(dir.path()), 0);
    }

    #[test]
    fn files_of_others_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        fs::write(dir.path().join("name/NOTE"), b"x").unwrap();
        fs::create_dir(dir.path().join("pack/note")).unwrap();
        // Names of another form in a `<h2>` directory, and a key in the wrong one.
        let key = name(0xab, 1).key;
        fs::create_dir(dir.path().join("pack/ab")).unwrap();
        fs::create_dir(dir.path().join("pack/cd")).unwrap();
        for bad in ["x", "x.new", &key.to_string().to_uppercase(), &format!("{key}.part"), &format!("{key}0")] {
            fs::write(dir.path().join("pack/ab").join(bad), b"x").unwrap();
        }
        fs::write(dir.path().join("pack/cd").join(key.to_string()), b"x").unwrap();
        assert!(all(&s).is_empty());
        assert!(s.list(Space::Name, "", None, 9).unwrap().is_empty());
        fs::write(dir.path().join("name/short"), b"x").unwrap();
        let e = s.get(Space::Name, "short").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Corrupt);
    }

    /// The names of the store index: a read of a store with no `sindex/`
    /// folder finds nothing and makes no folder and no lock file; the first
    /// swap makes both, and the later calls work as for the other spaces.
    #[test]
    fn the_index_space_is_made_by_its_first_write_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        let tree = |d: &Path| {
            let mut names: Vec<String> =
                fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let before = tree(dir.path());
        assert!(!before.iter().any(|n| n.contains("sindex")));
        assert_eq!(s.get(Space::Index, "m-0").unwrap(), None);
        assert!(s.list(Space::Index, "", None, 9).unwrap().is_empty());
        Values::remove(&s, Space::Index, "m-0").unwrap();
        s.remove_if(Space::Index, "m-0", &Version(b"x".to_vec())).unwrap();
        assert_eq!(tree(dir.path()), before, "a read made a folder or a file");
        // The first write makes the folder and the lock file.
        let v = s.swap(Space::Index, "m-0", None, b"one").unwrap();
        let after = tree(dir.path());
        assert!(after.contains(&"sindex".to_string()) && after.contains(&"lock-sindex".to_string()), "{after:?}");
        assert_eq!(s.get(Space::Index, "m-0").unwrap(), Some((b"one".to_vec(), v.clone())));
        assert_eq!(s.list(Space::Index, "m-", None, 9).unwrap(), [("m-0".to_string(), 3)]);
        assert_eq!(s.swap(Space::Index, "m-0", None, b"two").map_err(|e| e.kind), Err(ErrorKind::CasConflict));
        s.remove_if(Space::Index, "m-0", &v).unwrap();
        assert_eq!(s.get(Space::Index, "m-0").unwrap(), None);
        // The folder is made once; a second store handle sees it.
        let t = SharedDir::open(dir.path()).unwrap();
        assert!(t.list(Space::Index, "", None, 9).unwrap().is_empty());
    }

    /// A sync that fails at the first write of the store index is an error,
    /// and the handle is not used any more.
    #[test]
    fn a_failed_sync_of_the_index_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::with_sync(dir.path(), |_| Err(io::Error::other("the sync fails"))).unwrap();
        // `with_sync` made the other folders with the real sync (`all_fn`), so
        // only the new folder meets the failing one.
        assert_eq!(s.swap(Space::Index, "m-0", None, b"x").map_err(|e| e.kind), Err(ErrorKind::Io));
        // The folder is there now, but its name may not be durable: a retry
        // does not succeed on the handle that saw the failure.
        assert!(dir.path().join("sindex").is_dir());
        assert_eq!(s.swap(Space::Index, "m-0", None, b"x").map_err(|e| e.kind), Err(ErrorKind::Io));
        assert_eq!(s.get(Space::Index, "m-0").unwrap(), None);
    }

    /// The records of bad copies (#719): a read of a store with no `badcopy/`
    /// folder finds nothing and makes no folder and no lock file; the first
    /// swap makes both, and the later calls work as for the other spaces.
    #[test]
    fn the_bad_copy_space_is_made_by_its_first_write_only() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        let tree = |d: &Path| {
            let mut names: Vec<String> =
                fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        let before = tree(dir.path());
        assert!(!before.iter().any(|n| n.contains("badcopy")));
        assert_eq!(s.get(Space::BadCopy, "m-0").unwrap(), None);
        assert!(s.list(Space::BadCopy, "", None, 9).unwrap().is_empty());
        Values::remove(&s, Space::BadCopy, "m-0").unwrap();
        s.remove_if(Space::BadCopy, "m-0", &Version(b"x".to_vec())).unwrap();
        assert_eq!(tree(dir.path()), before, "a read made a folder or a file");
        // The first write makes the folder and the lock file.
        let v = s.swap(Space::BadCopy, "m-0", None, b"one").unwrap();
        let after = tree(dir.path());
        assert!(after.contains(&"badcopy".to_string()) && after.contains(&"lock-badcopy".to_string()), "{after:?}");
        assert_eq!(s.get(Space::BadCopy, "m-0").unwrap(), Some((b"one".to_vec(), v.clone())));
        assert_eq!(s.list(Space::BadCopy, "m-", None, 9).unwrap(), [("m-0".to_string(), 3)]);
        assert_eq!(s.swap(Space::BadCopy, "m-0", None, b"two").map_err(|e| e.kind), Err(ErrorKind::CasConflict));
        s.remove_if(Space::BadCopy, "m-0", &v).unwrap();
        assert_eq!(s.get(Space::BadCopy, "m-0").unwrap(), None);
        // The folder is made once; a second store handle sees it.
        let t = SharedDir::open(dir.path()).unwrap();
        assert!(t.list(Space::BadCopy, "", None, 9).unwrap().is_empty());
    }

    /// A sync that fails at the first record of a bad copy is an error,
    /// and the handle is not used any more.
    #[test]
    fn a_failed_sync_of_the_bad_copy_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::with_sync(dir.path(), |_| Err(io::Error::other("the sync fails"))).unwrap();
        // `with_sync` made the other folders with the real sync (`all_fn`), so
        // only the new folder meets the failing one.
        assert_eq!(s.swap(Space::BadCopy, "m-0", None, b"x").map_err(|e| e.kind), Err(ErrorKind::Io));
        // The folder is there now, but its name may not be durable: a retry
        // does not succeed on the handle that saw the failure.
        assert!(dir.path().join("badcopy").is_dir());
        assert_eq!(s.swap(Space::BadCopy, "m-0", None, b"x").map_err(|e| e.kind), Err(ErrorKind::Io));
        assert_eq!(s.get(Space::BadCopy, "m-0").unwrap(), None);
    }
}
