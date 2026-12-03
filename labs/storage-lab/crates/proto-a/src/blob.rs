//! The S3 backend: it emulates files with blobs.
//!
//! A pack that takes appends is a staging file on the host disk. Its parts go
//! out as an upload while it grows. `barrier` must end the upload, because
//! nothing of an upload can be read before that. So a barrier seals the pack
//! (`NsInfo::barrier_seals`).
//!
//! Only this file knows about keys, uploads, parts and lost responses.

use crate::files::{
    FileKey, FileStore, Ns, NsInfo, ReadReq, Sink, again, again_idempotent, epoch_of, joined,
    read_one,
};
use lab_facade::{
    BlobSpace, CrashModel, ErrorKind, Page, PutCond, Result, Space, StoreError, UploadId, Version,
    World,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The bytes of one part: some whole blocks.
const PART: u64 = 8 << 20;
/// The staged bytes that have one check. A wrong read of the staging file
/// must not get into the store.
const BLOCK: usize = 1 << 20;
/// A pack above this is an upload; a smaller one is one put.
const ONE_PUT: u64 = 256 << 10;
/// The keys of one delete.
const DELETE: usize = 500;
const TRIES: usize = 3;
/// Every key of the store starts with this.
const HOME: &str = "a/";

/// A file that takes appends: a pack or a Dead file.
struct Open {
    key: FileKey,
    /// The staged bytes, and how many of them are in parts.
    len: u64,
    sent: u64,
    upload: Option<UploadId>,
    parts: Vec<(u32, Version)>,
    /// The hashes of the whole blocks, and of the block that grows.
    blocks: Vec<blake3::Hash>,
    tail: blake3::Hasher,
}

impl Open {
    fn new(key: FileKey) -> Self {
        Open {
            key,
            len: 0,
            sent: 0,
            upload: None,
            parts: Vec::new(),
            blocks: Vec::new(),
            tail: blake3::Hasher::new(),
        }
    }

    /// Notes bytes that were staged at `off`. A failed append can leave bytes
    /// in the staging file, and the next one writes over them.
    fn note(&mut self, off: u64, mut data: &[u8]) {
        self.len = off + data.len() as u64;
        let mut fill = off as usize % BLOCK;
        while !data.is_empty() {
            let (now, rest) = data.split_at(data.len().min(BLOCK - fill));
            self.tail.update(now);
            fill += now.len();
            if fill == BLOCK {
                self.blocks.push(self.tail.finalize());
                self.tail.reset();
                fill = 0;
            }
            data = rest;
        }
    }

    /// True when the bytes are the ones that were staged at `off`, the start
    /// of a block.
    fn good(&self, off: u64, data: &[u8]) -> bool {
        let first = off as usize / BLOCK;
        data.chunks(BLOCK).enumerate().all(|(i, d)| {
            let want = match self.blocks.get(first + i) {
                Some(h) => *h,
                None => self.tail.finalize(),
            };
            blake3::hash(d) == want
        })
    }
}

pub struct BlobFiles {
    world: Arc<dyn World>,
    stage: Arc<dyn FileStore>,
    /// No two files of a store have the same number, so a staging file has
    /// the number of its file.
    open: Mutex<HashMap<FileKey, Arc<Mutex<Open>>>>,
    /// The blobs need a sync to be durable (not so on S3).
    needs_sync: bool,
    /// The part that goes out. There is one at a time.
    part: Mutex<Vec<u8>>,
    broken: AtomicBool,
}

fn home(ns: Ns) -> String {
    format!("{HOME}{}/", ns.name())
}

fn name(k: FileKey) -> String {
    format!("{}{:016x}", home(k.ns), k.num)
}

fn stage(num: u64) -> FileKey {
    FileKey::new(Ns::Stage, num)
}

/// The answer does not say what is there now.
fn look_again(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Ambiguous
            | ErrorKind::AlreadyExists
            | ErrorKind::CasConflict
            | ErrorKind::NotFound
    )
}

fn passing(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Transient | ErrorKind::TimedOut)
}

impl BlobFiles {
    /// `stage` holds the staging files. The caller checked that the world has
    /// blobs.
    pub fn new(world: Arc<dyn World>, stage: Arc<dyn FileStore>) -> Self {
        BlobFiles {
            needs_sync: world.crash_model(Space::Blob) == CrashModel::DirtyWindow,
            world,
            stage,
            open: Mutex::default(),
            part: Mutex::default(),
            broken: AtomicBool::new(false),
        }
    }

    fn blobs(&self) -> &dyn BlobSpace {
        self.world
            .blobs()
            .expect("the open checked that it is there")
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

    fn sync(&self) -> Result<()> {
        if !self.needs_sync {
            return Ok(());
        }
        let r = again(|| self.blobs().sync());
        if r.as_ref().is_err_and(|e| e.kind == ErrorKind::Io) {
            self.broken.store(true, Ordering::SeqCst);
        }
        r
    }

    fn head(&self, name: &str) -> Result<Option<u64>> {
        Ok(again(|| self.blobs().head(name))?.map(|(len, _)| len))
    }

    /// True when the blob has exactly these bytes, `None` when there is none.
    fn same(&self, name: &str, data: &[u8]) -> Result<Option<bool>> {
        let Some(len) = self.head(name)? else {
            return Ok(None);
        };
        if len != data.len() as u64 {
            return Ok(Some(false));
        }
        let mut buf = vec![0; data.len()];
        match again(|| self.blobs().get_range(name, 0, &mut buf)) {
            Ok(n) => Ok(Some(n == data.len() && buf == data)),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Creates a blob. A lost response is cleared up by a read: no other
    /// writer makes a blob with the same bytes.
    fn create(&self, name: &str, data: &[u8]) -> Result<()> {
        let mut n = 1;
        loop {
            let e = match self.blobs().put(name, data, PutCond::IfAbsent) {
                Ok(_) => return Ok(()),
                Err(e) => e,
            };
            if look_again(e.kind) {
                let there = self.same(name, data);
                match there.map_err(|e| StoreError::with(ErrorKind::Ambiguous, "create", e))? {
                    Some(true) => return Ok(()),
                    Some(false) => return Err(StoreError::new(ErrorKind::AlreadyExists, "create")),
                    None => {}
                }
            } else if !passing(e.kind) {
                return Err(e);
            }
            n += 1;
            if n > TRIES {
                let kind = if passing(e.kind) {
                    e.kind
                } else {
                    // It is certain that nothing is there.
                    ErrorKind::Transient
                };
                return Err(StoreError::with(kind, "create", e));
            }
        }
    }

    /// Reads staged bytes, from the start of a block on.
    fn staged(&self, num: u64, o: &Open, off: u64, len: u64, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        out.reserve(len as usize);
        for at in (off..off + len).step_by(BLOCK) {
            let req = ReadReq {
                key: stage(num),
                off: at,
                len: (off + len - at).min(BLOCK as u64) as u32,
            };
            let mut good = false;
            for _ in 0..TRIES {
                self.stage.read_ranges(&[req], &mut |_, d| {
                    if let Some(d) = d.filter(|d| o.good(at, d)) {
                        good = true;
                        out.extend_from_slice(d);
                    }
                    Ok(())
                })?;
                if good {
                    break;
                }
            }
            if !good {
                return Err(StoreError::new(ErrorKind::Corrupt, "stage"));
            }
        }
        Ok(())
    }

    /// The upload is gone, so it starts again at the next try. The staging
    /// file still has all bytes.
    fn start_again(o: &mut Open, e: StoreError) -> StoreError {
        (o.upload, o.sent) = (None, 0);
        o.parts.clear();
        StoreError::with(ErrorKind::Transient, "seal", e)
    }

    /// Sends one part of the staging file.
    fn send(&self, num: u64, o: &mut Open, len: u64) -> Result<()> {
        if o.upload.is_none() {
            let key = name(o.key);
            o.upload = Some(again_idempotent(|| self.blobs().upload_begin(&key))?);
        }
        let Some(u) = &o.upload else {
            return Ok(());
        };
        if len == 0 {
            return Ok(());
        }
        let mut data = self.part.lock().unwrap();
        self.staged(num, o, o.sent, len, &mut data)?;
        let number = o.parts.len() as u32 + 1;
        let v = match again_idempotent(|| self.blobs().upload_part(u, number, &data)) {
            Err(e) if e.kind == ErrorKind::NotFound => return Err(Self::start_again(o, e)),
            r => r?,
        };
        o.parts.push((number, v));
        o.sent += len;
        Ok(())
    }

    /// Makes the parts one blob.
    fn complete(&self, o: &mut Open) -> Result<()> {
        let Some(u) = &o.upload else {
            return Ok(());
        };
        let key = name(o.key);
        let mut n = 1;
        loop {
            let done = self.blobs().upload_complete(u, &o.parts, PutCond::IfAbsent);
            let e = match done {
                Ok(_) => return Ok(()),
                Err(e) => e,
            };
            if look_again(e.kind) {
                // No other session uses the number of this pack.
                if self.head(&key)? == Some(o.len) {
                    return Ok(());
                }
                if e.kind == ErrorKind::NotFound {
                    return Err(Self::start_again(o, e));
                }
            } else if !passing(e.kind) {
                return Err(e);
            }
            n += 1;
            if n > TRIES {
                // Nothing was compared: a file has only one writer.
                let kind = match e.kind {
                    k if passing(k) => k,
                    _ => ErrorKind::Transient,
                };
                return Err(StoreError::with(kind, "seal", e));
            }
        }
    }

    fn seal_pack(&self, num: u64, o: &mut Open) -> Result<()> {
        if o.len == 0 {
            return Ok(());
        }
        if o.upload.is_none() && o.len <= ONE_PUT {
            let mut data = Vec::new();
            self.staged(num, o, 0, o.len, &mut data)?;
            self.create(&name(o.key), &data)?;
        } else {
            while o.sent < o.len {
                self.send(num, o, PART.min(o.len - o.sent))?;
            }
            self.complete(o)?;
        }
        self.sync()
    }
}

impl FileStore for BlobFiles {
    fn info(&self, _: Ns) -> NsInfo {
        NsInfo {
            max_append_bytes: 16 << 20,
            max_put_bytes: 16 << 20,
            seal_bytes: 64 << 20,
            barrier_seals: true,
            punch: None,
            local: false,
        }
    }

    fn list(&self, ns: Ns, after: Option<&[u8]>, limit: usize) -> Result<Page<u64>> {
        let prefix = home(ns);
        let page = again(|| self.blobs().list(&prefix, after, limit))?;
        let items = page.items.iter();
        Ok(Page {
            items: items
                .filter_map(|(n, _)| u64::from_str_radix(&n[prefix.len()..], 16).ok())
                .collect(),
            next: page.next,
        })
    }

    fn len(&self, k: FileKey) -> Result<Option<u64>> {
        let open = self.open.lock().unwrap().get(&k).cloned();
        if let Some(o) = open {
            return Ok(Some(o.lock().unwrap().len));
        }
        self.head(&name(k))
    }

    fn read_ranges(&self, reqs: &[ReadReq], sink: &mut Sink<'_>) -> Result<()> {
        joined(
            reqs,
            &mut |k, off, buf| {
                if self.open.lock().unwrap().contains_key(&k) {
                    let part = read_one(&*self.stage, stage(k.num), off, buf.len() as u32)?;
                    // It is on the remote store when the stage is gone.
                    if let Some(d) = part {
                        buf.copy_from_slice(&d);
                        return Ok(Some(d.len()));
                    }
                }
                let name = name(k);
                match again(|| self.blobs().get_range(&name, off, buf)) {
                    Ok(n) => Ok(Some(n)),
                    Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e),
                }
            },
            sink,
        )
    }

    fn append(&self, k: FileKey, data: &[u8]) -> Result<u64> {
        self.works("append")?;
        let off = self.stage.append(stage(k.num), data)?;
        let open = {
            let mut open = self.open.lock().unwrap();
            let new = || Arc::new(Mutex::new(Open::new(k)));
            open.entry(k).or_insert_with(new).clone()
        };
        let mut o = open.lock().unwrap();
        o.note(off, data);
        if o.len > ONE_PUT && o.upload.is_none() {
            // Errors here come again in `seal`, which tells the caller.
            let _ = self.send(k.num, &mut o, 0);
        }
        while o.len - o.sent >= PART && self.send(k.num, &mut o, PART).is_ok() {}
        Ok(off)
    }

    fn seal(&self, k: FileKey) -> Result<()> {
        self.works("seal")?;
        let open = self.open.lock().unwrap().get(&k).cloned();
        let Some(o) = open else {
            // It is whole, or it is not there.
            return self.sync();
        };
        self.seal_pack(k.num, &mut o.lock().unwrap())?;
        self.open.lock().unwrap().remove(&k);
        // What stays goes at the next open.
        let _ = self.stage.remove(&[stage(k.num)]);
        Ok(())
    }

    fn barrier(&self, ns: Ns) -> Result<()> {
        self.works("barrier")?;
        let mut open: Vec<FileKey> = self.open.lock().unwrap().keys().copied().collect();
        open.retain(|k| k.ns == ns);
        open.sort_unstable();
        for k in open {
            self.seal(k)?;
        }
        self.sync()
    }

    fn put_durable(&self, k: FileKey, data: &[u8]) -> Result<()> {
        self.works("put_durable")?;
        let name = name(k);
        again_idempotent(|| self.blobs().put(&name, data, PutCond::Always))?;
        self.sync()
    }

    fn rename(&self, _: FileKey, _: FileKey) -> Result<bool> {
        Err(StoreError::new(ErrorKind::Unsupported, "rename"))
    }

    fn remove(&self, keys: &[FileKey]) -> Result<()> {
        for part in keys.chunks(DELETE) {
            let names: Vec<String> = part.iter().map(|k| name(*k)).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            again_idempotent(|| self.blobs().delete(&names))?;
        }
        Ok(())
    }

    fn punch(&self, _: FileKey, _: &[(u64, u64)]) -> Result<()> {
        Err(StoreError::new(ErrorKind::Unsupported, "punch"))
    }

    fn clean(&self, epoch: u64) -> Result<()> {
        let mut found = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = again(|| self.blobs().uploads(after.as_deref(), 1000))?;
            found.extend(page.items);
            match page.next {
                Some(t) => after = Some(t),
                None => break,
            }
        }
        let older = |k: &str| {
            let num = k.strip_prefix(HOME)?.split_once('/')?.1;
            Some(epoch_of(u64::from_str_radix(num, 16).ok()?) < epoch)
        };
        for (key, u) in found.iter().filter(|(k, _)| older(k) == Some(true)) {
            match again_idempotent(|| self.blobs().upload_abort(u)) {
                // A second try after a lost response.
                Err(e) if e.kind == ErrorKind::NotFound => {}
                r => r.map_err(|e| StoreError::with(e.kind, "clean", format!("{key}: {e}")))?,
            }
        }
        Ok(())
    }
}

/// Sends each namespace to its place: the local-only ones to the host disk,
/// the others to the remote store.
pub struct Routed {
    pub local: Arc<dyn FileStore>,
    pub remote: Arc<dyn FileStore>,
}

impl Routed {
    fn of(&self, ns: Ns) -> &dyn FileStore {
        if ns.local_only() {
            &*self.local
        } else {
            &*self.remote
        }
    }

    /// Calls `f` with each place and its part of a list.
    fn split(
        &self,
        keys: &[FileKey],
        f: impl Fn(&dyn FileStore, &[FileKey]) -> Result<()>,
    ) -> Result<()> {
        let (local, remote): (Vec<_>, Vec<_>) =
            keys.iter().copied().partition(|k| k.ns.local_only());
        if !local.is_empty() {
            f(&*self.local, &local)?;
        }
        if !remote.is_empty() {
            f(&*self.remote, &remote)?;
        }
        Ok(())
    }
}

impl FileStore for Routed {
    fn info(&self, ns: Ns) -> NsInfo {
        self.of(ns).info(ns)
    }

    fn list(&self, ns: Ns, after: Option<&[u8]>, limit: usize) -> Result<Page<u64>> {
        self.of(ns).list(ns, after, limit)
    }

    fn len(&self, k: FileKey) -> Result<Option<u64>> {
        self.of(k.ns).len(k)
    }

    fn read_ranges(&self, reqs: &[ReadReq], sink: &mut Sink<'_>) -> Result<()> {
        for place in [true, false] {
            let of: Vec<usize> = (0..reqs.len())
                .filter(|i| reqs[*i].key.ns.local_only() == place)
                .collect();
            if of.is_empty() {
                continue;
            }
            let part: Vec<ReadReq> = of.iter().map(|i| reqs[*i]).collect();
            self.of(part[0].key.ns)
                .read_ranges(&part, &mut |i, d| sink(of[i], d))?;
        }
        Ok(())
    }

    fn append(&self, k: FileKey, data: &[u8]) -> Result<u64> {
        self.of(k.ns).append(k, data)
    }

    fn seal(&self, k: FileKey) -> Result<()> {
        self.of(k.ns).seal(k)
    }

    fn barrier(&self, ns: Ns) -> Result<()> {
        self.of(ns).barrier(ns)
    }

    fn put_durable(&self, k: FileKey, data: &[u8]) -> Result<()> {
        self.of(k.ns).put_durable(k, data)
    }

    fn rename(&self, from: FileKey, to: FileKey) -> Result<bool> {
        self.of(from.ns).rename(from, to)
    }

    fn remove(&self, keys: &[FileKey]) -> Result<()> {
        self.split(keys, |fs, keys| fs.remove(keys))
    }

    fn punch(&self, k: FileKey, ranges: &[(u64, u64)]) -> Result<()> {
        self.of(k.ns).punch(k, ranges)
    }

    fn clean(&self, epoch: u64) -> Result<()> {
        self.local.clean(epoch)?;
        self.remote.clean(epoch)
    }
}
