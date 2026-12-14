//! Streams and directories as objects: put them with a [`Writer`], and read
//! them back from a [`Reader`], part by part.
//!
//! - A file is cut into chunks (FastCDC 4/8/32 KiB, as in the product). Pages of
//!   chunk ids are over them, and pages of pages.
//! - A directory is sorted entries in pages. An entry has a name, a mode, and a
//!   file, a directory or the target of a symbolic link. Owners and times are
//!   not kept, so the same content has the same root.
//!
//! RAM: a window of a file, one page for each level, and the names of one
//! directory at a time.

use crate::error::{Error, Result, bad, corrupt};
use crate::{Clock, ObjectId, Reader, Refs, SliceScope, Writer};
use object_core::{CHUNK_MAX, ChunkProfile, ID_LEN};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The kind of an object with no references.
pub const DATA: u8 = 0;
/// The kind of a page of a file. The root of a stream has it.
pub const FILE: u8 = 1;
/// The kind of a page of a directory. The root of a directory has it.
pub const DIR: u8 = 2;

/// The bytes after which a page is full.
const PAGE: usize = 32 << 10;
/// The bytes of a file that a put holds.
const WINDOW: usize = 1 << 20;
/// The bytes of a file that a read holds.
const READ: u64 = 4 << 20;
/// The most levels of pages. Enough for each length of 64 bits.
const LEVELS: u8 = 16;

/// The references of files and directories.
pub struct BuildRefs;

impl Refs for BuildRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
        match kind {
            DATA => Ok(Vec::new()),
            FILE => {
                let (level, parts) = file_page(data)?;
                let kind = if level == 0 { DATA } else { FILE };
                Ok(parts.into_iter().map(|(id, _)| (id, kind)).collect())
            }
            DIR => match dir_page(data)? {
                DirPage::Pages(ids) => Ok(ids.into_iter().map(|id| (id, DIR)).collect()),
                DirPage::Entries(all) => Ok(all.iter().filter_map(Entry::target).collect()),
            },
            // Not knowing is no reason to delete.
            _ => Err(corrupt(format_args!(
                "an object of the unknown kind {kind}"
            ))),
        }
    }
}

/// What an entry of a directory is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    File { id: ObjectId, size: u64 },
    Dir { id: ObjectId },
    Link { target: Vec<u8> },
}

/// An entry of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: Vec<u8>,
    /// The permission bits.
    pub mode: u32,
    pub item: Item,
}

impl Entry {
    fn target(&self) -> Option<(ObjectId, u8)> {
        match &self.item {
            Item::File { id, .. } => Some((*id, FILE)),
            Item::Dir { id } => Some((*id, DIR)),
            Item::Link { .. } => None,
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let (kind, size, rest): (u8, u64, &[u8]) = match &self.item {
            Item::File { id, size } => (0, *size, &id.0),
            Item::Dir { id } => (1, 0, &id.0),
            Item::Link { target } => (2, 0, target),
        };
        out.extend_from_slice(&(self.name.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.name);
        out.push(kind);
        out.extend_from_slice(&self.mode.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(rest.len() as u32).to_le_bytes());
        out.extend_from_slice(rest);
    }
}

struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| corrupt("a page"))?;
        self.0 = b;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("4 bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("8 bytes"),
        ))
    }

    fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()?;
        self.take(n as usize)
    }

    fn id(&mut self) -> Result<ObjectId> {
        Ok(ObjectId(self.take(ID_LEN)?.try_into().expect("an id")))
    }
}

/// The level of a page, and its parts with the bytes that each one covers.
fn file_page(data: &[u8]) -> Result<(u8, Vec<(ObjectId, u64)>)> {
    let mut i = In(data);
    let level = i.take(1)?[0];
    let mut parts = Vec::new();
    while !i.0.is_empty() {
        parts.push((i.id()?, i.u64()?));
    }
    match level < LEVELS {
        true => Ok((level, parts)),
        false => Err(corrupt("a page of a file")),
    }
}

enum DirPage {
    Pages(Vec<ObjectId>),
    Entries(Vec<Entry>),
}

fn dir_page(data: &[u8]) -> Result<DirPage> {
    let mut i = In(data);
    if i.take(1)?[0] > 0 {
        let mut ids = Vec::new();
        while !i.0.is_empty() {
            ids.push(i.id()?);
        }
        return Ok(DirPage::Pages(ids));
    }
    let mut all = Vec::new();
    while !i.0.is_empty() {
        let name = i.bytes()?.to_vec();
        let kind = i.take(1)?[0];
        let (mode, size) = (i.u32()?, i.u64()?);
        let rest = i.bytes()?;
        let id = || Ok::<_, Error>(ObjectId(rest.try_into().map_err(|_| corrupt("an entry"))?));
        let item = match kind {
            0 => Item::File { id: id()?, size },
            1 => Item::Dir { id: id()? },
            2 => Item::Link {
                target: rest.to_vec(),
            },
            _ => return Err(corrupt("an entry of a directory")),
        };
        let plain = !name.is_empty() && name != b"." && name != b"..";
        if !plain || name.contains(&b'/') || name.contains(&0) {
            return Err(corrupt("a name in a directory"));
        }
        all.push(Entry { name, mode, item });
    }
    Ok(DirPage::Entries(all))
}

/// Pages of one file or of one directory.
struct Pages<'a> {
    w: &'a Writer,
    kind: u8,
    levels: Vec<Level>,
}

struct Level {
    data: Vec<u8>,
    refs: Vec<(ObjectId, u8)>,
    /// The bytes of the file that the page covers.
    covers: u64,
}

impl<'a> Pages<'a> {
    fn new(w: &'a Writer, kind: u8) -> Self {
        let mut p = Pages {
            w,
            kind,
            levels: Vec::new(),
        };
        p.add_level();
        p
    }

    fn add_level(&mut self) {
        self.levels.push(Level {
            data: vec![self.levels.len() as u8],
            refs: Vec::new(),
            covers: 0,
        });
    }

    fn add(
        &mut self,
        level: usize,
        part: &[u8],
        target: Option<(ObjectId, u8)>,
        covers: u64,
    ) -> Result<()> {
        if level == self.levels.len() {
            self.add_level();
        }
        let l = &mut self.levels[level];
        if l.data.len() > 1 && l.data.len() + part.len() > PAGE {
            self.end_page(level)?;
        }
        let l = &mut self.levels[level];
        l.data.extend_from_slice(part);
        l.refs.extend(target);
        l.covers += covers;
        Ok(())
    }

    /// Writes a page and adds it to the one above.
    fn end_page(&mut self, level: usize) -> Result<()> {
        let empty = vec![level as u8];
        let l = &mut self.levels[level];
        let data = std::mem::replace(&mut l.data, empty);
        let refs = std::mem::take(&mut l.refs);
        let covers = std::mem::take(&mut l.covers);
        let id = self.w.put_node(&data, &refs)?;
        let part = self.part(&id, covers);
        self.add(level + 1, &part, Some((id, self.kind)), covers)
    }

    /// How a page names the one below it.
    fn part(&self, id: &ObjectId, covers: u64) -> Vec<u8> {
        let mut part = id.0.to_vec();
        if self.kind == FILE {
            part.extend_from_slice(&covers.to_le_bytes());
        }
        part
    }

    /// The id of the top page.
    fn finish(mut self) -> Result<ObjectId> {
        let mut level = 0;
        while level + 1 < self.levels.len() {
            self.end_page(level)?;
            level += 1;
        }
        let top = &self.levels[level];
        self.w.put_node(&top.data, &top.refs)
    }
}

/// Puts a stream. Gives its root, of the kind [`FILE`], and its length.
pub fn put_stream(w: &Writer, mut src: &mut dyn Read) -> Result<(ObjectId, u64)> {
    // A commit of another thread keeps what this put.
    let _stream = w.stream();
    let mut pages = Pages::new(w, FILE);
    let (mut buf, mut size, mut end) = (Vec::with_capacity(WINDOW), 0, false);
    loop {
        let room = WINDOW - buf.len();
        let got = (&mut src).take(room as u64).read_to_end(&mut buf)?;
        end |= got < room;
        let mut done = 0;
        for r in ChunkProfile::DEFAULT.ranges(&buf) {
            // More bytes can move the end of this chunk.
            if !end && r.start + CHUNK_MAX as usize > buf.len() {
                break;
            }
            let id = w.put(&buf[r.clone()])?;
            let part = pages.part(&id, r.len() as u64);
            pages.add(0, &part, Some((id, DATA)), r.len() as u64)?;
            size += r.len() as u64;
            done = r.end;
        }
        buf.drain(..done);
        if end {
            return Ok((pages.finish()?, size));
        }
    }
}

/// Puts a directory with all below it. Gives its root, of the kind [`DIR`].
/// Links are not followed. Other things than files, directories and links are
/// an error.
pub fn put_dir(w: &Writer, dir: &Path) -> Result<ObjectId> {
    let _stream = w.stream();
    let mut names: Vec<_> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<std::io::Result<_>>()?;
    names.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let mut pages = Pages::new(w, DIR);
    for name in names {
        let path = dir.join(&name);
        let meta = fs::symlink_metadata(&path)?;
        let item = if meta.is_dir() {
            Item::Dir {
                id: put_dir(w, &path)?,
            }
        } else if meta.is_symlink() {
            Item::Link {
                target: fs::read_link(&path)?.into_os_string().into_vec(),
            }
        } else if meta.is_file() {
            let (id, size) = put_stream(w, &mut File::open(&path)?)?;
            Item::File { id, size }
        } else {
            return Err(bad(&format!(
                "{}: not a file, a directory or a link",
                path.display()
            )));
        };
        let entry = Entry {
            name: name.into_vec(),
            mode: meta.permissions().mode() & 0o7777,
            item,
        };
        let mut part = Vec::new();
        entry.write(&mut part);
        pages.add(0, &part, entry.target(), 0)?;
    }
    pages.finish()
}

/// Reads a stream from its start, and gives it part by part. Gives its length.
pub fn read_stream(
    r: &Reader,
    root: &ObjectId,
    f: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<u64> {
    let mut size = 0;
    read_pages(r, root, LEVELS, &mut size, f)?;
    Ok(size)
}

fn read_pages(
    r: &Reader,
    id: &ObjectId,
    below: u8,
    size: &mut u64,
    f: &mut dyn FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let (level, parts) = file_page(&r.get(id)?)?;
    if level >= below {
        return Err(corrupt("the pages of a file"));
    }
    if level > 0 {
        return parts
            .iter()
            .try_for_each(|(id, _)| read_pages(r, id, level, size, f));
    }
    let mut rest = &parts[..];
    while !rest.is_empty() {
        let mut bytes = 0;
        let mut n = 0;
        while n < rest.len() && (n == 0 || bytes + rest[n].1 <= READ) {
            bytes += rest[n].1;
            n += 1;
        }
        let ids: Vec<ObjectId> = rest[..n].iter().map(|p| p.0).collect();
        for (data, (_, len)) in r.get_many(&ids)?.iter().zip(rest) {
            if data.len() as u64 != *len {
                return Err(corrupt("the length of a chunk"));
            }
            *size += len;
            f(data)?;
        }
        rest = &rest[n..];
    }
    Ok(())
}

/// Gives the entries of a directory, in order of their names.
pub fn read_dir(r: &Reader, root: &ObjectId, f: &mut dyn FnMut(Entry) -> Result<()>) -> Result<()> {
    match dir_page(&r.get(root)?)? {
        DirPage::Pages(ids) => ids.iter().try_for_each(|id| read_dir(r, id, f)),
        DirPage::Entries(all) => all.into_iter().try_for_each(f),
    }
}

/// Writes a directory of a commit to the disk, with `threads` files at a time.
/// The target must not exist, or must be an empty directory.
pub fn get_dir(r: &Reader, root: &ObjectId, to: &Path, threads: usize) -> Result<()> {
    match fs::create_dir(to) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if fs::read_dir(to)?.next().is_some() {
                return Err(bad(&format!("{} is not empty", to.display())));
            }
        }
        done => done?,
    }
    type Job = (PathBuf, ObjectId, u64, u32);
    let (send, jobs) = sync_channel::<Job>(2 * threads.max(1));
    let jobs = Arc::new(Mutex::new(jobs));
    let failed: Mutex<Option<Error>> = Mutex::new(None);
    let mut modes: Vec<(PathBuf, u32)> = Vec::new();
    let made = std::thread::scope(|sc| {
        for _ in 0..threads.max(1) {
            let (jobs, failed) = (jobs.clone(), &failed);
            sc.spawn(move || {
                loop {
                    let job = jobs.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok((path, id, size, mode)) = job else {
                        return;
                    };
                    if let Err(e) = get_file(r, &path, &id, size, mode) {
                        let mut f = failed.lock().unwrap_or_else(|e| e.into_inner());
                        f.get_or_insert(e);
                        return;
                    }
                }
            });
        }
        drop(jobs);
        let made = make_dir(r, root, to, &mut modes, &mut |job| {
            // The other end is gone when all threads stopped with an error.
            send.send(job).map_err(|_| bad("the threads ended"))
        });
        drop(send);
        made
    });
    if let Some(e) = failed.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(e);
    }
    made?;
    // The last ones are the deepest. A directory can have no right to write.
    for (path, mode) in modes.iter().rev() {
        fs::set_permissions(path, fs::Permissions::from_mode(*mode))?;
    }
    Ok(())
}

fn make_dir(
    r: &Reader,
    root: &ObjectId,
    to: &Path,
    modes: &mut Vec<(PathBuf, u32)>,
    send: &mut dyn FnMut((PathBuf, ObjectId, u64, u32)) -> Result<()>,
) -> Result<()> {
    let mut todo: VecDeque<(ObjectId, PathBuf)> = [(*root, to.to_path_buf())].into();
    while let Some((id, dir)) = todo.pop_front() {
        let mut last: Option<Vec<u8>> = None;
        read_dir(r, &id, &mut |e| {
            // So no name comes twice, and a link is never written through.
            if last.as_ref().is_some_and(|l| *l >= e.name) {
                return Err(corrupt("the order of a directory"));
            }
            let path = dir.join(std::ffi::OsStr::from_bytes(&e.name));
            last = Some(e.name);
            match e.item {
                Item::File { id, size } => send((path, id, size, e.mode)),
                Item::Link { target } => {
                    let target = std::ffi::OsString::from_vec(target);
                    Ok(std::os::unix::fs::symlink(target, path)?)
                }
                Item::Dir { id } => {
                    fs::create_dir(&path)?;
                    modes.push((path.clone(), e.mode));
                    todo.push_back((id, path));
                    Ok(())
                }
            }
        })?;
    }
    Ok(())
}

fn get_file(r: &Reader, path: &Path, id: &ObjectId, size: u64, mode: u32) -> Result<()> {
    let mut how = File::options();
    let mut file = how.write(true).create_new(true).mode(0o600).open(path)?;
    let got = read_stream(r, id, &mut |part| Ok(file.write_all(part)?))?;
    if got != size {
        return Err(corrupt(format_args!("the length of {}", path.display())));
    }
    Ok(file.set_permissions(fs::Permissions::from_mode(mode))?)
}

/// Runs `f`, and beside it renews a writer or a reader once for each `every`
/// of `clock`. Give the clock of the store whose lease it renews: the store
/// judges the lease on that clock, so the renewals and the expiry use one
/// clock. An error of a renewal is seen by the next publish, commit or read;
/// `LeaseLost` ends the renewals. The renewer ends at once when `f` returns
/// or panics.
pub fn keep_alive<T>(
    clock: &dyn Clock,
    every: Duration,
    renew: &(dyn Fn() -> Result<()> + Sync),
    f: impl FnOnce() -> T,
) -> T {
    let sync = Renewer::default();
    std::thread::scope(|sc| {
        sc.spawn(|| sync.run(clock, every, renew));
        // The renewer has its track and its start time before `f` can move
        // the clock.
        let mut g = sync.lock();
        while !g.started {
            g = sync.wake.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        drop(g);
        let _stop = Raise(&sync, |k| k.stop = true);
        f()
    })
}

/// The flags of the renewer of [`keep_alive`].
#[derive(Default)]
struct Flags {
    /// The renewer has its track and its start time.
    started: bool,
    /// `f` has returned: the renewer ends.
    stop: bool,
}

#[derive(Default)]
struct Renewer {
    flags: Mutex<Flags>,
    wake: Condvar,
}

/// Sets a flag under the lock and wakes the other thread when it is dropped,
/// also at a panic.
struct Raise<'a>(&'a Renewer, fn(&mut Flags));

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        let mut g = self.0.lock();
        (self.1)(&mut g);
        self.0.wake.notify_all();
    }
}

impl Renewer {
    fn lock(&self) -> MutexGuard<'_, Flags> {
        self.flags.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self, clock: &dyn Clock, every: Duration, renew: &(dyn Fn() -> Result<()> + Sync)) {
        let started = Raise(self, |k| k.started = true);
        let track = clock.track("keep-alive");
        let mut deadline = clock.now().checked_add(every);
        drop(started);
        let mut g = self.lock();
        loop {
            if g.stop {
                return;
            }
            let Some(end) = deadline else {
                // An `every` too large for the clock: wait for the stop only.
                if let Some(t) = &track {
                    t.waits(None);
                }
                g = self.wake.wait(g).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            // One read of the clock for each turn: the slice counts from it.
            let now = clock.now();
            let left = end.saturating_sub(now);
            if left.is_zero() {
                drop(g);
                if let Some(t) = &track {
                    t.runs();
                }
                if let Err(Error::LeaseLost) = renew() {
                    return;
                }
                deadline = now.checked_add(every);
                g = self.lock();
                continue;
            }
            if let Some(t) = &track {
                t.waits(Some(end));
            }
            // A scope for this turn only: the track holds the clock between
            // the turns, and the renew is not a wait.
            let scope = SliceScope::new(clock);
            g = self.wake.wait_timeout(g, scope.slice(left)).unwrap_or_else(PoisonError::into_inner).0;
            drop(scope);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_pages_are_corrupt() {
        let entry = |name: &[u8]| {
            let e = Entry {
                name: name.to_vec(),
                mode: 0o644,
                item: Item::Link {
                    target: b"x".to_vec(),
                },
            };
            let mut page = vec![0];
            e.write(&mut page);
            page
        };
        assert!(dir_page(&entry(b"good")).is_ok());
        for name in [&b""[..], b".", b"..", b"a/b", b"/", b"a\0"] {
            assert!(dir_page(&entry(name)).is_err(), "{name:?}");
        }
        let good = entry(b"good");
        for cut in 2..good.len() {
            assert!(dir_page(&good[..cut]).is_err(), "{cut}");
        }
        let mut odd = good.clone();
        odd[9] = 7;
        assert!(dir_page(&odd).is_err());
        for page in [&[][..], &[LEVELS], &[0, 1]] {
            assert!(file_page(page).is_err());
        }
        assert!(BuildRefs.refs(9, b"").is_err());
        assert!(BuildRefs.refs(DATA, b"x").unwrap().is_empty());
    }
}
