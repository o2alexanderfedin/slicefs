//! A shared store in a directory of a local disk. Many processes can use it.
//!
//! ```text
//! pack/<writer>/<pack>        a pack; with `.new` at the end it gives no hits
//! pack/<writer>/<pack>.part   a pack that is being written
//! name/ branch/ lease/ gc/ moved/
//!                             values, each with its version before it
//! temp/                       values that are being written
//! lock-pack lock-name ...     held by one change at a time
//! ```
//!
//! Who syncs a directory:
//!
//! | Directory | Who |
//! |---|---|
//! | `pack/<writer>` | only its writer; others only delete in it |
//! | `pack` | a writer that makes its directory, with the lock |
//! | the directories of values | the caller of a swap, with the lock |
//!
//! So no two live processes sync one directory at the same time, and a failed
//! sync loses nothing of another one. After a failed sync the handle is broken.
//! A delete is not synced: after a power loss the thing can be there again, and
//! that does no harm.

use crate::error::io_err;
use crate::local::{make_dir_with, new_locked, random, remove_dead, FileSync};
use crate::shared::{check_key, check_pack, check_value, decode};
use crate::{
    ErrorKind, Listed, PackName, Result, SharedPacks, Space, StoreError, Values, Version, WriterId,
};
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The bytes of a version, before its value.
const VERSION: usize = 24;
const MAX_PACK: u64 = 64 << 20;
const NEW: &str = ".new";
const PART: &str = ".part";
/// The pack files that one handle keeps open, so random reads do not open and
/// close a file for each object. A process has one handle for each store
/// directory ([`SharedDir::shared`]), so this bounds the open pack files of a
/// process for each store.
const OPEN_PACKS: usize = 64;

/// The handles of this process, one for each store directory (its canonical
/// path). A handle that nobody uses any more leaves the map at the next call.
static HANDLES: Mutex<Option<HashMap<PathBuf, Weak<SharedDir>>>> = Mutex::new(None);

/// The store of a directory.
pub struct SharedDir {
    dir: PathBuf,
    /// The last sync failed. Nobody knows what is durable.
    broken: AtomicBool,
    /// The threads of this process write packs one at a time.
    packs: Mutex<()>,
    /// The open pack files, the last used one at the end. A pack never changes,
    /// so an open file stays right until the pack is removed.
    open: Mutex<Vec<(PackName, Arc<File>)>>,
    /// The calls of [`SharedDir::pack_file`]: each [`OPEN_PACKS`]th one looks
    /// for open files of removed packs.
    uses: AtomicUsize,
    sync: fn(&File) -> io::Result<()>,
    /// The `FileSync` of [`SharedDir::shared_with`]; `Full` for the others.
    mode: FileSync,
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
        for d in ["pack", "name", "lease", "gc", "branch", "moved", "temp"] {
            make_dir_with(&dir.join(d), mode.all_fn()).map_err(io_err("open"))?;
        }
        Ok(SharedDir {
            dir: dir.to_path_buf(),
            broken: AtomicBool::new(false),
            packs: Mutex::new(()),
            open: Mutex::new(Vec::new()),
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
    /// its own open file. The system frees the lock of a killed process.
    fn lock(&self, name: &str) -> io::Result<File> {
        let f = File::create(self.dir.join(format!("lock-{name}")))?;
        f.lock()?;
        Ok(f)
    }

    fn writer_dir(&self, w: WriterId) -> PathBuf {
        self.dir.join("pack").join(w.to_string())
    }

    /// The final path and the one before it.
    fn paths(&self, name: PackName) -> [PathBuf; 2] {
        let dir = self.writer_dir(name.writer);
        let tail = name.tail();
        [dir.join(&tail), dir.join(tail + NEW)]
    }

    /// The open file of a pack. It can have its final name between two looks.
    ///
    /// A pack that another handle removed (another process: `slicefs gc`) stays
    /// on the disk while a file of it is open here. So each [`OPEN_PACKS`]th
    /// call, and each open of a new file, closes the cached files of packs
    /// that have no name any more ([`SharedDir::close_removed`]).
    fn pack_file(&self, name: PackName) -> io::Result<Arc<File>> {
        if self.uses.fetch_add(1, Ordering::Relaxed) % OPEN_PACKS == OPEN_PACKS - 1 {
            self.close_removed();
        }
        {
            let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = open.iter().position(|(n, _)| *n == name) {
                let used = open.remove(at);
                let file = used.1.clone();
                open.push(used);
                return Ok(file);
            }
        }
        let [last, new] = self.paths(name);
        let mut file = File::open(&last);
        for other in [&new, &last] {
            if matches!(&file, Err(e) if missing(e)) {
                file = File::open(other);
            }
        }
        let file = Arc::new(file?);
        self.close_removed();
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        // Another thread can have opened it meanwhile.
        if let Some((_, other)) = open.iter().find(|(n, _)| *n == name) {
            return Ok(other.clone());
        }
        if open.len() >= OPEN_PACKS {
            open.remove(0);
        }
        open.push((name, file.clone()));
        Ok(file)
    }

    /// Closes the cached files of packs that have no name in the directory any
    /// more (a link count of 0): their disk space is free when the last file is
    /// closed. A file that cannot be looked at is closed too.
    fn close_removed(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|(_, f)| f.metadata().is_ok_and(|m| m.nlink() > 0));
    }

    /// Closes the files of packs, for a pack that is removed or written again.
    fn forget(&self, names: &[PackName]) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|(n, _)| !names.contains(n));
    }

    /// Makes the directory of a writer. Its name is durable before a pack is
    /// in it. The caller has the lock.
    fn make_writer(&self, dir: &Path) -> io::Result<()> {
        if dir.is_dir() {
            return Ok(());
        }
        match fs::create_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            r => r?,
        }
        self.sync_dir(&self.dir.join("pack"))
    }

    fn write_pack(&self, name: PackName, data: &[u8]) -> io::Result<()> {
        let _turn = self.packs.lock().unwrap_or_else(|e| e.into_inner());
        let dir = self.writer_dir(name.writer);
        let [last, new] = self.paths(name);
        let part = dir.join(name.tail() + PART);
        let file = {
            // So nobody takes the directory away while it is empty.
            let _lock = self.lock("pack")?;
            self.make_writer(&dir)?;
            new_locked(&part)?
        };
        file.write_all_at(data, 0)?;
        self.synced(&file)?;
        fs::rename(&part, &new)?;
        self.sync_dir(&dir)?;
        // Not synced. When it is lost, the pack still is there as `.new`.
        fs::rename(&new, &last)
    }

    fn value(&self, space: Space, key: &str) -> PathBuf {
        self.dir.join(space.dir()).join(key)
    }

    fn swap_value(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        let op = "swap";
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
        self.forget(&[name]);
        self.write_pack(name, data).map_err(|e| match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => io_err(op)(e),
            _ => StoreError::with(ErrorKind::Io, op, e),
        })
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let file = self.pack_file(name).map_err(io_err(op))?;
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

    /// Takes directories with no pack away too, and what killed writers left in
    /// them.
    fn remove(&self, names: &[PackName]) -> Result<()> {
        let op = "remove";
        self.forget(names);
        for name in names {
            for path in self.paths(*name) {
                match fs::remove_file(path) {
                    Err(e) if missing(&e) => {}
                    r => r.map_err(io_err(op))?,
                }
            }
        }
        // A read between the first call and the delete can have opened one.
        self.forget(names);
        let _lock = self.lock("pack").map_err(io_err(op))?;
        for entry in fs::read_dir(self.dir.join("pack")).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let name = entry.file_name();
            if name.to_str().and_then(WriterId::parse).is_none() {
                continue;
            }
            match remove_dead(&entry.path(), PART) {
                Err(e) if missing(&e) => continue,
                r => r.map_err(io_err(op))?,
            }
            match fs::remove_dir(entry.path()) {
                Err(e) if missing(&e) || e.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                r => r.map_err(io_err(op))?,
            }
        }
        Ok(())
    }

    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()> {
        let op = "each";
        for entry in fs::read_dir(self.dir.join("pack")).map_err(io_err(op))? {
            let entry = entry.map_err(io_err(op))?;
            let writer = entry.file_name().to_str().and_then(WriterId::parse);
            let Some(writer) = writer else { continue };
            // A rename during a list can hide a name, so it is read twice.
            let mut found: BTreeSet<(PackName, bool)> = BTreeSet::new();
            for _ in 0..2 {
                let dir = match fs::read_dir(entry.path()) {
                    Err(e) if missing(&e) => break,
                    r => r.map_err(io_err(op))?,
                };
                for e in dir {
                    let name = e.map_err(io_err(op))?.file_name();
                    let Some(text) = name.to_str() else { continue };
                    let (tail, sure) = match text.strip_suffix(NEW) {
                        Some(t) => (t, false),
                        None => (text, true),
                    };
                    if let Some(p) = PackName::of_tail(writer, tail) {
                        found.insert((p, sure));
                    }
                }
            }
            let mut last = None;
            for (name, _) in &found {
                if last.replace(*name) == Some(*name) {
                    continue;
                }
                let sure = found.contains(&(*name, true));
                let [a, b] = self.paths(*name);
                let mut meta = fs::metadata(&a);
                if matches!(&meta, Err(e) if missing(e)) {
                    meta = fs::metadata(&b);
                }
                match meta {
                    // It went during the list.
                    Err(e) if missing(&e) => {}
                    m => f(Listed {
                        name: *name,
                        len: m.map_err(io_err(op))?.len(),
                        sure,
                    })?,
                }
            }
        }
        Ok(())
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
        let _lock = self.lock(space.dir()).map_err(io_err(op))?;
        match fs::remove_file(self.value(space, key)) {
            Err(e) if missing(&e) => Ok(()),
            r => r.map_err(io_err(op)),
        }
    }

    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()> {
        let op = "remove_if";
        check_key(op, key)?;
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: u64, len: u64) -> PackName {
        PackName {
            writer: WriterId(7),
            num: n,
            len,
        }
    }

    fn all(s: &SharedDir) -> Vec<(u64, bool)> {
        let mut out = Vec::new();
        s.each(&mut |l| {
            out.push((l.name.num, l.sure));
            Ok(())
        })
        .unwrap();
        out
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
    fn the_cache_of_open_files_stays_bounded_and_forgets_removed_packs() {
        let dir = tempfile::tempdir().unwrap();
        let d = SharedDir::open(dir.path()).unwrap();
        let names: Vec<PackName> = (0..2 * OPEN_PACKS as u64).map(|n| name(n, 64)).collect();
        for n in &names {
            d.write(*n, &[9; 64]).unwrap();
            assert_eq!(d.read(*n, 0, &mut [0; 8]).unwrap(), 8);
            assert!(d.open.lock().unwrap().len() <= OPEN_PACKS);
        }
        assert_eq!(d.open.lock().unwrap().len(), OPEN_PACKS);
        let last = *names.last().unwrap();
        SharedPacks::remove(&d, &[last]).unwrap();
        assert!(d.open.lock().unwrap().iter().all(|(n, _)| *n != last));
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
        let cached = |d: &SharedDir, n: PackName| d.open.lock().unwrap().iter().any(|(m, _)| *m == n);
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
        // The directory of the writer, the file, the names in it.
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
        let [last, new] = s.paths(p);
        fs::rename(last, new).unwrap();
        assert_eq!(all(&s), [(1, false)]);
        let mut b = [0; 4];
        assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 4);
        // A killed writer left a part.
        fs::write(s.writer_dir(p.writer).join("x.part"), b"").unwrap();
        SharedPacks::remove(&s, &[p]).unwrap();
        assert_eq!(fs::read_dir(dir.path().join("pack")).unwrap().count(), 0);
    }

    /// A live writer loses nothing when others take empty directories away.
    #[test]
    fn empty_directories_go_beside_a_live_writer() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::with_sync(dir.path(), |_| Ok(())).unwrap();
        fs::create_dir(s.writer_dir(WriterId(99))).unwrap();
        fs::write(s.writer_dir(WriterId(99)).join("x.part"), b"").unwrap();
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
        assert_eq!(fs::read_dir(dir.path().join("pack")).unwrap().count(), 0);
    }

    #[test]
    fn files_of_others_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = SharedDir::open(dir.path()).unwrap();
        fs::write(dir.path().join("name/NOTE"), b"x").unwrap();
        fs::create_dir(dir.path().join("pack/note")).unwrap();
        assert!(all(&s).is_empty());
        assert!(s.list(Space::Name, "", None, 9).unwrap().is_empty());
        fs::write(dir.path().join("name/short"), b"x").unwrap();
        let e = s.get(Space::Name, "short").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Corrupt);
    }
}
