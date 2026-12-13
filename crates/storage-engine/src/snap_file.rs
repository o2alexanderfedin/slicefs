//! The open snapshot object of a reader (D-7, #524, research R-6).
//!
//! An object of at most [`Tuning::snapshot_whole_max`] bytes is read whole,
//! with one GET, into a scratch file on the local disk (through the fixed
//! buffer of the backend, not into RAM). All its pages are then read from
//! that file with positional reads. A longer object is read by ranges: one
//! GET of its tail and roots at the open, then the pages that a lookup needs.
//!
//! The tail hash checks the tail, the roots and the head at the open; the
//! index hash checks each page when a lookup reads it, so a changed byte of
//! the local copy gives `Corrupt`, never other bytes (T-49-05).
//!
//! Both forms keep the pages that lookups read in a [`PageCache`], after the
//! check and the unpack, up to [`Tuning::snapshot_cache`] bytes. The lock of
//! the cache covers only its map: a miss reads with no lock held, so the
//! lookups of many threads run at the same time. Two threads that miss the
//! same page can both read it; that is allowed.
//!
//! [`Tuning::snapshot_whole_max`]: crate::Tuning::snapshot_whole_max
//! [`Tuning::snapshot_cache`]: crate::Tuning::snapshot_cache

use crate::error::{Result, corrupt};
use crate::snapshot::SnapshotReader;
use crate::store::Store;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use storage::{Scratch, SnapName, TempScratch};

/// The name of the copy in its own scratch folder.
const COPY: &str = "snap";

/// The first read of an object that is read by ranges: a 32nd of the
/// object, at most 4 MiB (and at least the 64 KiB of an open). The roots are
/// 65 bytes for each page of a part in one level, so they are in this read
/// for pages of 2 KiB or more (the default is 256 KiB); a part gets a second
/// level above 64,000 pages, which makes its roots short again. Only roots of
/// more than 4 MiB need a second read.
fn first_read(len: u64) -> u64 {
    (len / 32).min(4 << 20)
}

/// A read of the object: fills all of the buffer from the offset, or fails.
pub(crate) type SnapRead = Box<dyn Fn(u64, &mut [u8]) -> Result<()> + Send + Sync>;

/// The pages of one object after their check and unpack, by offset, up to a
/// byte limit. The oldest page goes first when a new one does not fit.
pub(crate) struct PageCache {
    max: usize,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    pages: HashMap<u64, ([u8; 16], Arc<Vec<u8>>)>,
    order: VecDeque<u64>,
    bytes: usize,
}

impl PageCache {
    pub(crate) fn new(max: usize) -> Self {
        PageCache { max, kept: Mutex::new(Kept::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The page at `off` whose index entry has the hash `hash`.
    pub(crate) fn get(&self, off: u64, hash: &[u8; 16]) -> Option<Arc<Vec<u8>>> {
        let kept = self.lock();
        let (h, page) = kept.pages.get(&off)?;
        (h == hash).then(|| Arc::clone(page))
    }

    /// Keeps a page. A page longer than the limit is not kept.
    pub(crate) fn put(&self, off: u64, hash: [u8; 16], page: Arc<Vec<u8>>) {
        let n = page.len();
        if n > self.max {
            return;
        }
        let mut kept = self.lock();
        if kept.pages.contains_key(&off) {
            return;
        }
        while kept.bytes + n > self.max {
            let Some(old) = kept.order.pop_front() else { break };
            if let Some((_, p)) = kept.pages.remove(&old) {
                kept.bytes -= p.len();
            }
        }
        kept.pages.insert(off, (hash, page));
        kept.order.push_back(off);
        kept.bytes += n;
    }

    /// The bytes of the kept pages.
    pub(crate) fn bytes(&self) -> usize {
        self.lock().bytes
    }
}

/// An open snapshot object: a reader over the local copy or over ranged
/// reads of the backend, with a page cache. It is `Sync`.
pub(crate) struct SnapFile {
    pub(crate) reader: SnapshotReader<SnapRead>,
}

impl SnapFile {
    /// Opens the object `name` of the store: one GET of the whole object into
    /// a scratch file when it is small, else one ranged GET of its tail and
    /// roots. Its page cache holds up to [`Tuning::snapshot_cache`] bytes.
    ///
    /// [`Tuning::snapshot_cache`]: crate::Tuning::snapshot_cache
    pub(crate) fn open(store: &Store, name: SnapName) -> Result<SnapFile> {
        Self::open_with(store, name, store.t.snapshot_cache, None)
    }

    /// [`SnapFile::open`] with a page cache of `cache` bytes. `reads`, when
    /// given, counts each read of the object from the backend: the one
    /// whole copy, or each ranged read (on S3, each GET).
    pub(crate) fn open_with(store: &Store, name: SnapName, cache: usize, reads: Option<Arc<AtomicU64>>) -> Result<SnapFile> {
        let count = move || {
            if let Some(r) = &reads {
                r.fetch_add(1, Ordering::Relaxed);
            }
        };
        let read: SnapRead = if name.len <= store.t.snapshot_whole_max {
            let scratch = TempScratch::new(&store.scratch);
            scratch.create(COPY)?;
            store.again(|| {
                count();
                store.packs.snap_copy(name, &mut |off, piece| scratch.write(COPY, off, piece))
            })?;
            Box::new(move |off, buf| Ok(scratch.read(COPY, off, buf)?))
        } else {
            let store = store.clone();
            Box::new(move |off, buf| {
                let n = store.again(|| {
                    count();
                    store.packs.snap_read(name, off, buf)
                })?;
                match n == buf.len() {
                    true => Ok(()),
                    false => Err(corrupt(format_args!("the snapshot object {name} is short"))),
                }
            })
        };
        let reader = SnapshotReader::open_with(read, name.len, store.hasher, first_read(name.len))?;
        let reader = reader.with_cache(cache);
        Ok(SnapFile { reader })
    }
}
