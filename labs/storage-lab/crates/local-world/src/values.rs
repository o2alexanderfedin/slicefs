//! Named values in files: the blobs and the refs.
//!
//! A value is one file: a header with the magic, the version and the key, and
//! then the payload. A file never changes. A new value is a temporary file
//! that is synced and then renamed. So a reader sees a whole value, and a
//! visible name never has bytes that a crash can lose.
//!
//! The compare and the rename are under one lock. The slow part, the write
//! and the sync of the temporary file, is not.

use crate::disk::{Cx, Synced, Temp, VERSION, io_err, missing, version};
use crate::name::{file_name, key_of, last};
use crate::page::{self, LIST_PAGE, Start};
use lab_facade::{ErrorKind, Page, PutCond, Result, StoreError, Version};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::ops::Bound;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAGIC: &[u8; 4] = b"LWV1";
/// The bytes of a header with no key.
const HEAD: usize = 4 + VERSION + 2;
/// The most names that a list keeps from one read of the directory. This is
/// the memory bound of a list: about 1 to 20 MB.
const WINDOW: usize = if cfg!(test) { 8 } else { 16 << 10 };

/// The header of a value.
pub(crate) fn header(key: &str, v: &[u8; VERSION]) -> Vec<u8> {
    let mut h = MAGIC.to_vec();
    h.extend(v);
    // `file_name` keeps a key below 64 KiB.
    h.extend((key.len() as u16).to_le_bytes());
    h.extend(key.as_bytes());
    h
}

/// Where the payload starts.
pub(crate) fn payload_at(key: &str) -> u64 {
    (HEAD + key.len()) as u64
}

/// The version and the key of a file, or `None` when it is no value.
pub(crate) fn read_header(f: &File) -> io::Result<Option<([u8; VERSION], String)>> {
    let whole = |r: io::Result<()>| match r {
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        r => r.map(|()| true),
    };
    let mut h = [0; HEAD];
    if !whole(f.read_exact_at(&mut h, 0))? || h[..4] != *MAGIC {
        return Ok(None);
    }
    let mut key = vec![0; u16::from_le_bytes([h[HEAD - 2], h[HEAD - 1]]) as usize];
    if !whole(f.read_exact_at(&mut key, HEAD as u64))? {
        return Ok(None);
    }
    let mut v = [0; VERSION];
    v.copy_from_slice(&h[4..4 + VERSION]);
    Ok(String::from_utf8(key).ok().map(|key| (v, key)))
}

/// A part of the names, in order, with no name left out.
struct Window {
    from: Start,
    /// The last name of the part. `None`: up to the end.
    upto: Option<String>,
    names: BTreeSet<String>,
}

impl Window {
    fn has(&self, start: &Start) -> bool {
        self.from <= *start && self.upto.as_ref().is_none_or(|u| start.0 < *u)
    }

    fn covers(&self, key: &str) -> bool {
        page::from(&self.from, key) && self.upto.as_deref().is_none_or(|u| key <= u)
    }
}

/// An open value.
pub(crate) struct Open {
    pub file: File,
    /// Where the payload starts.
    pub at: u64,
    pub len: u64,
}

pub(crate) struct Values {
    dir: PathBuf,
    pub synced: Synced,
    /// Held for a compare with its change of a name. Keeps the last window.
    names: Mutex<Option<Window>>,
}

fn corrupt(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Corrupt, op, "the header of a value is wrong")
}

impl Values {
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        Ok(Values {
            synced: Synced::dir(&dir)?,
            dir,
            names: Mutex::new(None),
        })
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        Some(self.dir.join(file_name(key)?))
    }

    /// Opens a value, or gives `None`.
    pub fn open(&self, op: &'static str, key: &str) -> Result<Option<Open>> {
        let Some(path) = self.path(key) else {
            return Ok(None);
        };
        let file = match File::open(path) {
            Err(e) if missing(&e) => return Ok(None),
            r => r.map_err(io_err(op))?,
        };
        let at = payload_at(key);
        let len = file.metadata().map_err(io_err(op))?.len().checked_sub(at);
        let len = len.ok_or_else(|| corrupt(op))?;
        Ok(Some(Open { file, at, len }))
    }

    /// The version of an open value.
    pub fn version_of(&self, op: &'static str, key: &str, open: &Open) -> Result<Version> {
        match read_header(&open.file).map_err(io_err(op))? {
            Some((v, k)) if k == key => Ok(version(&v)),
            _ => Err(corrupt(op)),
        }
    }

    /// Checks the condition of a put.
    pub fn check(&self, op: &'static str, key: &str, cond: PutCond<'_>) -> Result<()> {
        if matches!(cond, PutCond::Always) {
            return Ok(());
        }
        let now = self.open(op, key)?;
        let kind = match cond {
            PutCond::Always => return Ok(()),
            PutCond::IfAbsent if now.is_none() => return Ok(()),
            PutCond::IfAbsent => ErrorKind::AlreadyExists,
            PutCond::IfMatch(v) => {
                if let Some(open) = now
                    && self.version_of(op, key, &open)? == *v
                {
                    return Ok(());
                }
                ErrorKind::CasConflict
            }
        };
        Err(StoreError::new(kind, op))
    }

    /// Gives a synced file its name, when the condition holds.
    pub fn publish(
        &self,
        op: &'static str,
        key: &str,
        cond: PutCond<'_>,
        rename: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<()> {
        let path = self.path(key).ok_or_else(|| too_long(op))?;
        let mut names = self.names.lock().unwrap();
        self.check(op, key, cond)?;
        rename(&path).map_err(io_err(op))?;
        if let Some(w) = &mut *names {
            if w.covers(key) {
                w.names.insert(key.to_string());
            }
            if w.names.len() > 2 * WINDOW {
                *names = None;
            }
        }
        Ok(())
    }

    /// Writes a value. `wrote` runs when the bytes are written.
    pub fn put(
        &self,
        cx: Cx<'_>,
        op: &'static str,
        key: &str,
        data: &[u8],
        cond: PutCond<'_>,
        wrote: impl FnOnce(),
    ) -> Result<Version> {
        if self.path(key).is_none() {
            return Err(too_long(op));
        }
        // A put that cannot win writes nothing.
        self.check(op, key, cond)?;
        let v = cx.disk.version();
        let temp: Temp = cx.temp().map_err(io_err(op))?;
        temp.write(&[&header(key, &v), data]).map_err(io_err(op))?;
        wrote();
        cx.flush(&temp.file).map_err(io_err(op))?;
        self.publish(op, key, cond, |to| temp.rename(to))?;
        Ok(version(&v))
    }

    /// Removes values. The removal is durable when the call returns.
    pub fn delete(&self, cx: Cx<'_>, op: &'static str, keys: &[&str]) -> Result<()> {
        let mut gone = false;
        let mut bad = None;
        {
            let mut names = self.names.lock().unwrap();
            for key in keys {
                let Some(path) = self.path(key) else { continue };
                match fs::remove_file(path) {
                    Ok(()) => gone = true,
                    Err(e) if missing(&e) => {}
                    Err(e) => {
                        bad = Some(e);
                        break;
                    }
                }
                if let Some(w) = &mut *names {
                    w.names.remove(*key);
                }
            }
        }
        if gone {
            self.synced.sync(cx).map_err(io_err(op))?;
        }
        match bad {
            Some(e) => Err(io_err(op)(e)),
            None => Ok(()),
        }
    }

    /// The key of a file of the directory.
    fn key(&self, path: &Path) -> io::Result<Option<String>> {
        let name = last(path);
        if !name.starts_with('h') {
            return Ok(key_of(name));
        }
        // The name is a digest, so the key is in the file.
        let found = match File::open(path) {
            Err(e) if missing(&e) => return Ok(None),
            f => read_header(&f?)?,
        };
        let key = found.map(|(_, key)| key);
        Ok(key.filter(|k| file_name(k).as_deref() == Some(name)))
    }

    /// One page of names and lengths. A window of names stays in memory for
    /// the next page, and each put and delete keeps it right.
    pub fn list(
        &self,
        op: &'static str,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        let limit = limit.clamp(1, LIST_PAGE);
        let start = page::start(prefix, after);
        let mut names = self.names.lock().unwrap();
        let w = match names.take() {
            Some(w) if w.has(&start) => w,
            _ => {
                let item = |p: &Path| Ok(self.key(p)?.filter(|k| page::from(&start, k)));
                let (found, more) = page::smallest(&self.dir, WINDOW, item).map_err(io_err(op))?;
                Window {
                    from: start.clone(),
                    upto: found.last().filter(|_| more).cloned(),
                    names: found,
                }
            }
        };
        let w = names.insert(w);
        let first = match start.1 {
            true => Bound::Excluded(start.0),
            false => Bound::Included(start.0),
        };
        let mut items: Vec<(String, u64)> = Vec::new();
        for key in w.names.range((first, Bound::Unbounded)) {
            if !key.starts_with(prefix) {
                return Ok(page::page(items, false, |_| String::new()));
            }
            if items.len() == limit {
                return Ok(page::page(items, true, |(k, _)| k.clone()));
            }
            // The lock is held, so only a hand outside can make it go away.
            if let Some(open) = self.len(op, key)? {
                items.push((key.clone(), open));
            }
        }
        // The window ended, the directory perhaps not.
        Ok(Page {
            items,
            next: w.upto.clone().map(String::into_bytes),
        })
    }

    /// The length of the payload.
    fn len(&self, op: &'static str, key: &str) -> Result<Option<u64>> {
        let Some(path) = self.path(key) else {
            return Ok(None);
        };
        match fs::metadata(path) {
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(io_err(op)(e)),
            Ok(m) => Ok(Some(
                m.len()
                    .checked_sub(payload_at(key))
                    .ok_or_else(|| corrupt(op))?,
            )),
        }
    }
}

pub(crate) fn too_long(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, "the key is too long")
}
