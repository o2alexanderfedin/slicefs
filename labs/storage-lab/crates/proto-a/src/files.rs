//! The contract of design A: named files in a few namespaces. It is the
//! product trait `PackIo`, made wider: the root files, the write log and the
//! control files are on the same trait as the packs.
//!
//! No call needs a handle that stays open between two calls, and no call has
//! an offset that the caller picks for a write.

use lab_facade::{ErrorKind, Page, Result, StoreError};
use std::cell::Cell;

/// The namespaces.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Ns {
    /// Object records.
    Pack,
    /// The sorted list of the objects of a sealed pack.
    Idx,
    /// The places of the packs that are dead. The head names the one that
    /// counts. Nothing of a pack goes before its place is in that file.
    Dead,
    /// A sorted part of the store index.
    Run,
    /// The list of the runs. Each epoch has its own.
    Manifest,
    /// The write log.
    Segment,
    /// Temporary sorted lists of a GC.
    Spool,
    /// The bytes of a pack that is not on the remote store yet.
    Stage,
}

impl Ns {
    /// The short name, for file names and keys.
    pub fn name(self) -> &'static str {
        match self {
            Ns::Pack => "pack",
            Ns::Idx => "idx",
            Ns::Dead => "dead",
            Ns::Run => "run",
            Ns::Manifest => "manifest",
            Ns::Segment => "segment",
            Ns::Spool => "spool",
            Ns::Stage => "stage",
        }
    }

    /// The local-only list (D8). These namespaces are on a local disk with
    /// every backend:
    ///
    /// | Namespace | Why it may be local | When the host disk is lost |
    /// |---|---|---|
    /// | Run, Manifest | Made from the Idx files. | Made again at the next open. |
    /// | Segment | `fsync` promises the host disk, not the remote store. | The store goes back to its last commit. |
    /// | Spool | Lives as long as one GC. | Nothing is lost. |
    /// | Stage | Not durable before `barrier`. | Nothing that was promised is lost. |
    ///
    /// Temporary files of `put_durable` are a fifth kind. They have no
    /// namespace; only the local backend has them. The note about a failed
    /// sync is a sixth kind: it counts only until a crash.
    pub fn local_only(self) -> bool {
        match self {
            Ns::Pack | Ns::Idx | Ns::Dead => false,
            Ns::Run | Ns::Manifest | Ns::Segment | Ns::Spool | Ns::Stage => true,
        }
    }
}

/// The name of a file.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct FileKey {
    pub ns: Ns,
    pub num: u64,
}

impl FileKey {
    pub fn new(ns: Ns, num: u64) -> Self {
        FileKey { ns, num }
    }
}

/// The epoch of the session that made a file: each file number starts with
/// it.
pub fn epoch_of(num: u64) -> u64 {
    num >> 32
}

/// What a backend can do with a namespace.
#[derive(Clone, Copy, Debug)]
pub struct NsInfo {
    /// The most bytes of one `append`.
    pub max_append_bytes: usize,
    /// The most bytes of one `put_durable`.
    pub max_put_bytes: usize,
    /// The size at which the caller should seal a file and start a new one.
    pub seal_bytes: u64,
    /// `barrier` ends every open file: the next `append` needs a new one.
    pub barrier_seals: bool,
    /// `punch` frees space. The ranges must be multiples of this.
    pub punch: Option<u64>,
    /// The files are on the host disk.
    pub local: bool,
}

/// One range to read.
#[derive(Clone, Copy, Debug)]
pub struct ReadReq {
    pub key: FileKey,
    pub off: u64,
    pub len: u32,
}

/// The sink of `read_ranges`: the index of the request, and the bytes, or
/// `None` when the file does not exist or ends before the range does.
pub type Sink<'a> = dyn FnMut(usize, Option<&[u8]>) -> Result<()> + 'a;

/// Files in namespaces. A backend emulates them.
pub trait FileStore: Send + Sync {
    /// The limits of a namespace. No constant of the store depends on a
    /// backend.
    fn info(&self, ns: Ns) -> NsInfo;
    /// The numbers of the files, in any order. The token is opaque.
    fn list(&self, ns: Ns, after: Option<&[u8]>, limit: usize) -> Result<Page<u64>>;
    /// The length, or `None` when the file does not exist.
    fn len(&self, k: FileKey) -> Result<Option<u64>>;
    /// Reads a batch. The sink gets each index once, in any order.
    fn read_ranges(&self, reqs: &[ReadReq], sink: &mut Sink<'_>) -> Result<()>;
    /// Adds bytes to the end of a file and gives their offset, which the
    /// backend picks. The first append makes the file. After an error
    /// nothing was added. Readers see the bytes at once.
    fn append(&self, k: FileKey, data: &[u8]) -> Result<u64>;
    /// Ends the appends of a file and makes it durable. It can be called
    /// again, and also for a file of an earlier session.
    fn seal(&self, k: FileKey) -> Result<()>;
    /// After Ok, every earlier append of the namespace is durable.
    fn barrier(&self, ns: Ns) -> Result<()>;
    /// Writes a whole small file, and replaces an older one: atomic, and
    /// durable when it returns.
    fn put_durable(&self, k: FileKey, data: &[u8]) -> Result<()>;
    /// Gives a file of the host disk a new name. False: it does not exist.
    /// A session that still writes or removes by the old name gets NotFound
    /// from then on. So a new epoch takes files away from an older one.
    fn rename(&self, from: FileKey, to: FileKey) -> Result<bool>;
    /// Removes files. A name that does not exist is no error.
    fn remove(&self, keys: &[FileKey]) -> Result<()>;
    /// Frees ranges of a file. They read as zeros or as the old bytes.
    fn punch(&self, k: FileKey, ranges: &[(u64, u64)]) -> Result<()>;
    /// Removes what sessions older than `epoch` left and no file needs:
    /// temporary files, staged bytes, uploads. The writer of that epoch calls
    /// it at its open.
    fn clean(&self, epoch: u64) -> Result<()>;
}

/// How often a call is tried.
const TRIES: usize = 3;

/// Calls again after a failure that changed nothing.
pub fn again<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let mut n = 1;
    loop {
        match f() {
            Err(e) if n < TRIES && passing(e.kind) => n += 1,
            r => return r,
        }
    }
}

/// As [`again`], and after Ambiguous too: for a call that can run twice.
pub fn again_idempotent<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let mut n = 1;
    loop {
        match f() {
            Err(e) if n < TRIES && (passing(e.kind) || e.kind == ErrorKind::Ambiguous) => n += 1,
            r => return r,
        }
    }
}

fn passing(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Transient | ErrorKind::TimedOut)
}

/// All numbers of a namespace, in order.
pub fn list_all(fs: &dyn FileStore, ns: Ns) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = fs.list(ns, after.as_deref(), 1000)?;
        out.extend(page.items);
        match page.next {
            Some(t) => after = Some(t),
            None => break,
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// Reads one range, or `None` as in [`Sink`].
pub fn read_one(fs: &dyn FileStore, key: FileKey, off: u64, len: u32) -> Result<Option<Vec<u8>>> {
    let mut out = None;
    fs.read_ranges(&[ReadReq { key, off, len }], &mut |_, d| {
        out = d.map(<[u8]>::to_vec);
        Ok(())
    })?;
    Ok(out)
}

/// Reads a whole small file.
pub fn read_all(fs: &dyn FileStore, key: FileKey) -> Result<Option<Vec<u8>>> {
    match fs.len(key)? {
        None => Ok(None),
        Some(0) => Ok(Some(Vec::new())),
        Some(n) => {
            let n =
                u32::try_from(n).map_err(|_| StoreError::new(ErrorKind::Corrupt, "read_all"))?;
            read_one(fs, key, 0, n)
        }
    }
}

/// Reads from a file into a buffer: the number of bytes, or `None` when the
/// file does not exist.
pub type ReadFile<'a> = dyn FnMut(FileKey, u64, &mut [u8]) -> Result<Option<usize>> + 'a;

/// The most bytes of one read that serves more than one request.
const JOIN: u64 = 1 << 20;

thread_local! {
    static SCRATCH: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// Runs `f` with a buffer that the thread uses again, so a large read does
/// not need new memory each time.
pub fn with_scratch<T>(f: impl FnOnce(&mut Vec<u8>) -> T) -> T {
    let mut buf = SCRATCH.take();
    buf.clear();
    let out = f(&mut buf);
    // What one thread keeps has a limit.
    if buf.capacity() <= 2 * JOIN as usize {
        SCRATCH.set(buf);
    }
    out
}

/// Serves a batch with few reads: requests that touch in the same file are
/// one read.
pub fn joined(reqs: &[ReadReq], read: &mut ReadFile<'_>, sink: &mut Sink<'_>) -> Result<()> {
    let mut order: Vec<usize> = (0..reqs.len()).collect();
    order.sort_by_key(|i| (reqs[*i].key, reqs[*i].off));
    with_scratch(|buf| joined_in(reqs, &order, buf, read, sink))
}

fn joined_in(
    reqs: &[ReadReq],
    order: &[usize],
    buf: &mut Vec<u8>,
    read: &mut ReadFile<'_>,
    sink: &mut Sink<'_>,
) -> Result<()> {
    let mut at = 0;
    while at < order.len() {
        let first = reqs[order[at]];
        let mut end = first.off + u64::from(first.len);
        let mut to = at + 1;
        while to < order.len() {
            let r = reqs[order[to]];
            let r_end = r.off + u64::from(r.len);
            if r.key != first.key || r.off > end || r_end.max(end) - first.off > JOIN {
                break;
            }
            end = end.max(r_end);
            to += 1;
        }
        buf.clear();
        buf.resize((end - first.off) as usize, 0);
        let got = read(first.key, first.off, buf)?;
        for i in &order[at..to] {
            let r = reqs[*i];
            let from = (r.off - first.off) as usize;
            let part = from..from + r.len as usize;
            let there = got.is_some_and(|n| part.end <= n);
            sink(*i, there.then(|| &buf[part]))?;
        }
        at = to;
    }
    Ok(())
}
