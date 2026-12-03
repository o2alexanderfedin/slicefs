//! Uploads that are not complete.
//!
//! An upload is one data file `<id>.data`. It starts as the header of the
//! blob to come, with the id as the version, and each part goes to its end.
//! When the parts are there once and in order, the complete is only a sync
//! and a rename. Else the parts are copied to a new file with a small buffer.
//!
//! The list of the parts is in memory. A sync of the blob space saves it in
//! `<id>.parts`, after the bytes of the parts, so a saved part is always
//! whole. A crash loses the parts that came after the last sync.
//!
//! Memory: one open file and at most 10,000 small entries for each upload in
//! use. An upload that is saved and not in use leaves memory when there are
//! more than [`KEPT`].

use crate::disk::{
    Cx, Synced, VERSION, check_sum, copy, io_err, missing, open_rw, read_full, version,
};
use crate::name::{file_name, last};
use crate::page::{self, LIST_PAGE};
use crate::values::{Values, header, payload_at, read_header, too_long};
use lab_facade::{ErrorKind, Page, PutCond, Result, StoreError, UploadId, Version};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};

/// The smallest part that is not the last one, as on S3.
pub(crate) const MIN_PART: u64 = 5 << 20;
/// The uploads that stay in memory with no need.
const KEPT: usize = 32;
/// The bytes of one entry of a saved list.
const ENTRY: usize = 4 + 8 + 8 + VERSION + 8;

#[derive(Clone)]
struct Part {
    off: u64,
    len: u64,
    version: [u8; VERSION],
}

struct State {
    parts: BTreeMap<u32, Part>,
    /// The parts that the saved list does not have, oldest first.
    unsaved: Vec<(u32, Part)>,
    /// Where the next part goes.
    end: u64,
    /// Complete or dropped.
    closed: bool,
}

/// The saved list.
struct Saved {
    file: Option<Synced>,
    len: u64,
}

pub(crate) struct Upload {
    pub key: String,
    id: [u8; VERSION],
    data: Synced,
    state: Mutex<State>,
    saved: Mutex<Saved>,
}

pub(crate) struct Uploads {
    dir: PathBuf,
    synced: Synced,
    open: Mutex<HashMap<[u8; VERSION], Arc<Upload>>>,
}

fn hex(id: &[u8; VERSION]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; VERSION]> {
    let mut id = [0; VERSION];
    let (pairs, []) = s.as_bytes().as_chunks::<2>() else {
        return None;
    };
    if pairs.len() != VERSION {
        return None;
    }
    for (b, p) in id.iter_mut().zip(pairs) {
        *b = u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()?;
    }
    // Only the one right form counts.
    (hex(&id) == s).then_some(id)
}

fn name(id: &[u8; VERSION], key: &str) -> String {
    format!("{}/{key}", hex(id))
}

fn parse(u: &str) -> Option<([u8; VERSION], &str)> {
    let (id, key) = u.split_once('/')?;
    Some((unhex(id)?, key))
}

fn no(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, why)
}

fn not_found(op: &'static str) -> StoreError {
    StoreError::new(ErrorKind::NotFound, op)
}

fn entry(number: u32, p: &Part) -> Vec<u8> {
    let mut e = number.to_le_bytes().to_vec();
    e.extend(p.off.to_le_bytes());
    e.extend(p.len.to_le_bytes());
    e.extend(p.version);
    e.extend(check_sum(&[&e]));
    e
}

fn parse_entry(e: &[u8]) -> Option<(u32, Part)> {
    let number = u32::from_le_bytes(e[..4].try_into().ok()?);
    let p = Part {
        off: u64::from_le_bytes(e[4..12].try_into().ok()?),
        len: u64::from_le_bytes(e[12..20].try_into().ok()?),
        version: e[20..20 + VERSION].try_into().ok()?,
    };
    (entry(number, &p) == e).then_some((number, p))
}

impl Upload {
    /// The state, when the upload is still there.
    fn state(&self, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let s = self.state.lock().unwrap();
        if s.closed { Err(not_found(op)) } else { Ok(s) }
    }

    /// Adds a part. `write` puts its bytes at the offset that it gets.
    pub fn add(
        &self,
        cx: Cx<'_>,
        op: &'static str,
        number: u32,
        len: u64,
        write: impl FnOnce(&File, u64) -> io::Result<()>,
    ) -> Result<Version> {
        let off = {
            let mut s = self.state(op)?;
            let off = s.end;
            s.end = off
                .checked_add(len)
                .ok_or_else(|| StoreError::with(ErrorKind::Io, op, "past the end"))?;
            off
        };
        write(&self.data.file, off).map_err(io_err(op))?;
        let part = Part {
            off,
            len,
            version: cx.disk.version(),
        };
        let mut s = self.state(op)?;
        s.unsaved.push((number, part.clone()));
        let v = version(&part.version);
        s.parts.insert(number, part);
        Ok(v)
    }

    /// Saves the parts and their list.
    fn save(&self, cx: Cx<'_>, list: &Path) -> io::Result<()> {
        let mut saved = self.saved.lock().unwrap();
        let new: Vec<u8> = {
            let s = self.state.lock().unwrap();
            if s.closed || s.unsaved.is_empty() {
                return Ok(());
            }
            s.unsaved.iter().flat_map(|(n, p)| entry(*n, p)).collect()
        };
        let save = |saved: &mut Saved| {
            self.data.sync(cx)?;
            let file = match &saved.file {
                Some(f) => f,
                None => {
                    let file = match open_rw(list, false) {
                        Err(e) if missing(&e) => open_rw(list, true)?,
                        f => f?,
                    };
                    saved.file.insert(Synced::new(file))
                }
            };
            file.file.write_all_at(&new, saved.len)?;
            file.sync(cx)
        };
        match save(&mut saved) {
            Ok(()) => {}
            // It ended while the sync ran, so nothing is left to save.
            Err(_) if self.state.lock().unwrap().closed => return Ok(()),
            Err(e) => return Err(e),
        }
        saved.len += new.len() as u64;
        let mut s = self.state.lock().unwrap();
        s.unsaved.drain(..new.len() / ENTRY);
        Ok(())
    }
}

impl Uploads {
    /// Opens the directory and drops the lists that have no upload.
    pub fn new(dir: PathBuf) -> io::Result<Self> {
        for e in fs::read_dir(&dir)? {
            let path = e?.path();
            if let Some(id) = last(&path).strip_suffix(".parts")
                && !dir.join(format!("{id}.data")).exists()
            {
                fs::remove_file(&path)?;
            }
        }
        Ok(Uploads {
            synced: Synced::dir(&dir)?,
            dir,
            open: Mutex::new(HashMap::new()),
        })
    }

    fn data(&self, id: &[u8; VERSION]) -> PathBuf {
        self.dir.join(format!("{}.data", hex(id)))
    }

    fn list_file(&self, id: &[u8; VERSION]) -> PathBuf {
        self.dir.join(format!("{}.parts", hex(id)))
    }

    /// Keeps an upload in memory.
    fn keep(open: &mut HashMap<[u8; VERSION], Arc<Upload>>, u: Upload) -> Arc<Upload> {
        if open.len() >= KEPT {
            open.retain(|_, u| {
                // The state of an upload that is not in use is not locked.
                Arc::strong_count(u) > 1
                    || u.data.dirty.load(Ordering::SeqCst)
                    || !u.state.lock().unwrap().unsaved.is_empty()
            });
        }
        let u = Arc::new(u);
        open.insert(u.id, u.clone());
        u
    }

    pub fn begin(&self, cx: Cx<'_>, op: &'static str, key: &str) -> Result<UploadId> {
        if file_name(key).is_none() {
            return Err(too_long(op));
        }
        let id = cx.disk.version();
        let make = || {
            cx.replace(&self.data(&id), &[&header(key, &id)])?;
            open_rw(&self.data(&id), false)
        };
        let file = make().map_err(io_err(op))?;
        let up = Upload {
            key: key.to_string(),
            id,
            data: Synced::new(file),
            state: Mutex::new(State {
                parts: BTreeMap::new(),
                unsaved: Vec::new(),
                end: payload_at(key),
                closed: false,
            }),
            saved: Mutex::new(Saved { file: None, len: 0 }),
        };
        Self::keep(&mut self.open.lock().unwrap(), up);
        Ok(UploadId(name(&id, key)))
    }

    /// Finds an upload.
    pub fn get(&self, op: &'static str, u: &UploadId) -> Result<Arc<Upload>> {
        let (id, key) = parse(&u.0).ok_or_else(|| not_found(op))?;
        // The lock is held, so an upload that ends is not read again.
        let mut open = self.open.lock().unwrap();
        let up = match open.get(&id) {
            Some(up) => up.clone(),
            None => match self.load(id).map_err(io_err(op))? {
                Some(up) => Self::keep(&mut open, up),
                None => return Err(not_found(op)),
            },
        };
        if up.key == key {
            Ok(up)
        } else {
            Err(not_found(op))
        }
    }

    /// Reads an upload that is not in memory.
    fn load(&self, id: [u8; VERSION]) -> io::Result<Option<Upload>> {
        let file = match open_rw(&self.data(&id), false) {
            Err(e) if missing(&e) => return Ok(None),
            f => f?,
        };
        let Some((v, key)) = read_header(&file)? else {
            return Ok(None);
        };
        if v != id {
            return Ok(None);
        }
        let mut parts = BTreeMap::new();
        let mut len = 0;
        match File::open(self.list_file(&id)) {
            Err(e) if missing(&e) => {}
            Err(e) => return Err(e),
            Ok(list) => {
                let mut e = [0; ENTRY];
                while read_full(&list, len, &mut e)? == ENTRY {
                    let Some((number, p)) = parse_entry(&e) else {
                        break;
                    };
                    parts.insert(number, p);
                    len += ENTRY as u64;
                }
            }
        }
        let end = file.metadata()?.len().max(payload_at(&key));
        Ok(Some(Upload {
            key,
            id,
            data: Synced::new(file),
            state: Mutex::new(State {
                parts,
                unsaved: Vec::new(),
                end,
                closed: false,
            }),
            saved: Mutex::new(Saved { file: None, len }),
        }))
    }

    pub fn complete(
        &self,
        cx: Cx<'_>,
        op: &'static str,
        u: &UploadId,
        parts: &[(u32, Version)],
        cond: PutCond<'_>,
        blobs: &Values,
    ) -> Result<Version> {
        let up = self.get(op, u)?;
        let mut s = up.state(op)?;
        if parts.is_empty() || !parts.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(no(op, "there is no part, or the parts are not in order"));
        }
        let mut list: Vec<(u64, u64)> = Vec::with_capacity(parts.len());
        for (i, (number, v)) in parts.iter().enumerate() {
            let part = s.parts.get(number).filter(|p| version(&p.version) == *v);
            let part = part.ok_or_else(|| not_found(op))?;
            if i + 1 < parts.len() && part.len < MIN_PART {
                return Err(no(op, "a part that is not the last one is too small"));
            }
            list.push((part.off, part.len));
        }
        blobs.check(op, &up.key, cond)?;
        let mut at = payload_at(&up.key);
        let in_order = list.iter().all(|(off, len)| {
            let next = *off == at;
            at += len;
            next
        });
        let data = self.data(&up.id);
        if in_order && at == s.end {
            up.data.sync(cx).map_err(io_err(op))?;
            blobs.publish(op, &up.key, cond, |to| fs::rename(&data, to))?;
        } else {
            let temp = cx.temp().map_err(io_err(op))?;
            let head = header(&up.key, &up.id);
            temp.write(&[&head]).map_err(io_err(op))?;
            let mut at = head.len() as u64;
            for (off, len) in list {
                copy(&up.data.file, off, &temp.file, at, len).map_err(io_err(op))?;
                at += len;
            }
            cx.flush(&temp.file).map_err(io_err(op))?;
            blobs.publish(op, &up.key, cond, |to| temp.rename(to))?;
        }
        s.closed = true;
        // The upload may go only when the blob is durable: a crash must not
        // lose both. From here on the blob is visible.
        let end = || {
            blobs.synced.sync(cx)?;
            self.remove(&up.id)?;
            // Only now: an entry that is closed stops a second load.
            self.open.lock().unwrap().remove(&up.id);
            Ok(())
        };
        end().map_err(|e: io::Error| StoreError::with(ErrorKind::Ambiguous, op, e))?;
        Ok(version(&up.id))
    }

    fn remove(&self, id: &[u8; VERSION]) -> io::Result<()> {
        for path in [self.data(id), self.list_file(id)] {
            match fs::remove_file(path) {
                Err(e) if missing(&e) => {}
                r => r?,
            }
        }
        Ok(())
    }

    /// Drops an upload. The removal is durable when the call returns.
    pub fn abort(&self, cx: Cx<'_>, op: &'static str, u: &UploadId) -> Result<()> {
        let up = self.get(op, u)?;
        let mut s = up.state(op)?;
        self.remove(&up.id).map_err(io_err(op))?;
        s.closed = true;
        self.open.lock().unwrap().remove(&up.id);
        self.synced.sync(cx).map_err(io_err(op))
    }

    /// Saves every part.
    pub fn sync(&self, cx: Cx<'_>) -> io::Result<()> {
        let open: Vec<_> = self.open.lock().unwrap().values().cloned().collect();
        for up in open {
            up.save(cx, &self.list_file(&up.id))?;
        }
        self.synced.sync(cx)
    }

    /// One page, in the order of the keys. Each page reads the header of
    /// every upload.
    pub fn list(
        &self,
        op: &'static str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, UploadId)>> {
        let after = match after {
            None => None,
            Some(t) => {
                let t = std::str::from_utf8(t).ok().and_then(parse);
                let (id, key) = t.ok_or_else(|| no(op, "not a token"))?;
                Some((key.to_string(), id))
            }
        };
        let item = |path: &Path| {
            let Some(id) = last(path).strip_suffix(".data").and_then(unhex) else {
                return Ok(None);
            };
            let found = match File::open(path) {
                Err(e) if missing(&e) => return Ok(None),
                f => read_header(&f?)?,
            };
            let up = found.filter(|(v, _)| *v == id).map(|(_, key)| (key, id));
            Ok(up.filter(|u| after.as_ref().is_none_or(|a| u > a)))
        };
        let limit = limit.clamp(1, LIST_PAGE);
        let (found, more) = page::smallest(&self.dir, limit, item).map_err(io_err(op))?;
        let items = found.into_iter().map(|(key, id)| {
            let u = UploadId(name(&id, &key));
            (key, u)
        });
        Ok(page::page(items.collect(), more, |(_, u)| u.0.clone()))
    }
}
