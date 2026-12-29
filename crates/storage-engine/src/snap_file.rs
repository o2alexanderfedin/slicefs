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
//! the cache covers its map and its use order, and no read: a miss reads with no lock held, so the
//! lookups of many threads run at the same time. Two threads that miss the
//! same page can both read it; that is allowed.
//!
//! [`Tuning::snapshot_whole_max`]: crate::Tuning::snapshot_whole_max
//! [`Tuning::snapshot_cache`]: crate::Tuning::snapshot_cache

use crate::error::{Result, corrupt};
use crate::snapshot::SnapshotReader;
use crate::store::Store;
use std::collections::HashMap;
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
/// byte limit. The page used least recently goes first when a new one does
/// not fit (#573): a page that every lookup uses, such as the dictionary
/// page, stays. The use order is a list in a slab, as in the page cache of
/// the index (#496), so a hit takes one lock, one hash lookup and a few
/// index writes.
pub(crate) struct PageCache {
    max: usize,
    kept: Mutex<Kept>,
}

/// No slot.
const NIL: usize = usize::MAX;

/// A kept page and its place in the use order.
struct Slot {
    off: u64,
    hash: [u8; 16],
    /// None when the slot is free.
    page: Option<Arc<Vec<u8>>>,
    /// The slot used before this one.
    prev: usize,
    /// The next slot in use order, or in the free list when vacant.
    next: usize,
}

/// The pages, and their use order as a list through the slots. The slots
/// are at most the pages that the limit holds at one time.
struct Kept {
    map: HashMap<u64, usize>,
    slots: Vec<Slot>,
    /// Head of the free list, threaded through vacant slots.
    free: usize,
    /// The slot used least recently.
    head: usize,
    /// The slot used last.
    tail: usize,
    bytes: usize,
}

impl Default for Kept {
    fn default() -> Self {
        Kept { map: HashMap::new(), slots: Vec::new(), free: NIL, head: NIL, tail: NIL, bytes: 0 }
    }
}

impl Kept {
    /// Takes a slot out of the use order.
    fn unlink(&mut self, i: usize) {
        let (prev, next) = (self.slots[i].prev, self.slots[i].next);
        match prev {
            NIL => self.head = next,
            p => self.slots[p].next = next,
        }
        match next {
            NIL => self.tail = prev,
            n => self.slots[n].prev = prev,
        }
    }

    /// Puts a slot at the end of the use order.
    fn push_back(&mut self, i: usize) {
        self.slots[i].prev = self.tail;
        self.slots[i].next = NIL;
        match self.tail {
            NIL => self.head = i,
            t => self.slots[t].next = i,
        }
        self.tail = i;
    }

    fn insert(&mut self, off: u64, hash: [u8; 16], page: Arc<Vec<u8>>) {
        self.bytes += page.len();
        let slot = Slot { off, hash, page: Some(page), prev: NIL, next: NIL };
        let i = if self.free == NIL {
            self.slots.push(slot);
            self.slots.len() - 1
        } else {
            let i = self.free;
            self.free = self.slots[i].next;
            self.slots[i] = slot;
            i
        };
        self.push_back(i);
        self.map.insert(off, i);
    }

    fn remove(&mut self, off: u64) {
        if let Some(i) = self.map.remove(&off) {
            self.unlink(i);
            let page = self.slots[i].page.take().expect("a used slot has a page");
            self.bytes -= page.len();
            self.slots[i].prev = NIL;
            self.slots[i].next = self.free;
            self.free = i;
        }
    }
}

impl PageCache {
    pub(crate) fn new(max: usize) -> Self {
        PageCache { max, kept: Mutex::new(Kept::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The page at `off` whose index entry has the hash `hash`. A hit makes
    /// the page the one used last; a page with another hash is a miss and
    /// keeps its place.
    pub(crate) fn get(&self, off: u64, hash: &[u8; 16]) -> Option<Arc<Vec<u8>>> {
        let mut kept = self.lock();
        let i = *kept.map.get(&off)?;
        if kept.slots[i].hash != *hash {
            return None;
        }
        if kept.tail != i {
            kept.unlink(i);
            kept.push_back(i);
        }
        kept.slots[i].page.clone()
    }

    /// Keeps a page as the one used last, after the pages used least
    /// recently make room. A page longer than the limit is not kept. A page
    /// at a kept offset (two threads that missed it) takes its place.
    pub(crate) fn put(&self, off: u64, hash: [u8; 16], page: Arc<Vec<u8>>) {
        if page.len() > self.max {
            return;
        }
        let mut kept = self.lock();
        kept.remove(off);
        // Room first, so the slots are at most the pages of the limit.
        while kept.bytes + page.len() > self.max {
            let old = kept.head;
            if old == NIL {
                break;
            }
            let o = kept.slots[old].off;
            kept.remove(o);
        }
        kept.insert(off, hash, page);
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

#[cfg(test)]
mod tests {
    use super::PageCache;
    use std::sync::Arc;

    /// A page of `n` bytes with the hash `h` (the cache does not check the
    /// hash against the bytes; the reader does that before the put).
    fn page(n: usize, h: u8) -> ([u8; 16], Arc<Vec<u8>>) {
        ([h; 16], Arc::new(vec![h; n]))
    }

    fn put(c: &PageCache, off: u64, n: usize) {
        let (h, p) = page(n, off as u8);
        c.put(off, h, p);
    }

    fn has(c: &PageCache, off: u64) -> bool {
        c.get(off, &[off as u8; 16]).is_some()
    }

    /// SNAPC-01: a hit makes a page recent, so a new page drops the page
    /// used least recently, not the oldest page.
    #[test]
    fn a_hit_keeps_a_page() {
        let c = PageCache::new(30);
        for off in 1..=3 {
            put(&c, off, 10);
        }
        assert!(has(&c, 1));
        put(&c, 4, 10);
        assert!(has(&c, 1), "the page used last stays");
        assert!(!has(&c, 2), "the page used least recently goes");
        assert!(has(&c, 3) && has(&c, 4));
        assert_eq!(c.bytes(), 30);
    }

    /// With no hits the pages go in the order of their puts.
    #[test]
    fn pages_go_in_use_order() {
        let c = PageCache::new(30);
        for off in 1..=5 {
            put(&c, off, 10);
        }
        assert!(!has(&c, 1) && !has(&c, 2));
        // The gets of 3, 4 and 5 leave 3 as the page used least recently.
        assert!(has(&c, 3) && has(&c, 4) && has(&c, 5));
        put(&c, 6, 20);
        assert!(!has(&c, 3) && !has(&c, 4), "two pages make room for one of 20 bytes");
        assert!(has(&c, 5) && has(&c, 6));
        assert_eq!(c.bytes(), 30);
    }

    /// The bytes stay at or below the limit, and a page longer than the limit
    /// is not kept (and drops nothing).
    #[test]
    fn the_cache_keeps_its_byte_limit() {
        let c = PageCache::new(25);
        for off in 0..100 {
            put(&c, off, 1 + (off as usize * 7) % 13);
            assert!(c.bytes() <= 25, "{} bytes", c.bytes());
        }
        let before = c.bytes();
        put(&c, 1000, 26);
        assert!(!has(&c, 1000), "a page longer than the limit is not kept");
        assert_eq!(c.bytes(), before);
        put(&c, 1001, 25);
        assert!(has(&c, 1001), "a page of the limit is kept");
        assert_eq!(c.bytes(), 25);
    }

    /// D-03: a page comes back only for the hash of its index entry, and a
    /// get with another hash does not make it recent.
    #[test]
    fn a_wrong_hash_is_a_miss() {
        let c = PageCache::new(20);
        put(&c, 1, 10);
        put(&c, 2, 10);
        assert!(c.get(1, &[9; 16]).is_none());
        put(&c, 3, 10);
        assert!(!has(&c, 1), "the miss did not make page 1 recent");
        assert!(has(&c, 2) && has(&c, 3));
    }

    /// The slots, the map, the free list and the use order agree: each used
    /// slot is in the map and in the order once, each other slot is free, and
    /// the slots are at most the pages that the limit can hold.
    fn check_slots(c: &PageCache, most_pages: usize) {
        let kept = c.lock();
        let mut visited = vec![false; kept.slots.len()];
        assert!(kept.slots.len() <= most_pages, "{} slots for at most {most_pages} pages", kept.slots.len());
        let nil = super::NIL;
        let (mut i, mut prev, mut seen, mut bytes) = (kept.head, nil, 0, 0);
        while i != nil {
            assert!(!visited[i], "active list has no loop");
            visited[i] = true;
            assert_eq!(kept.slots[i].prev, prev, "the back link of slot {i}");
            assert_eq!(kept.map.get(&kept.slots[i].off), Some(&i), "slot {i} is in the map");
            bytes += kept.slots[i].page.as_ref().expect("a slot in the order has a page").len();
            seen += 1;
            assert!(seen <= kept.map.len(), "the order has no loop");
            prev = i;
            i = kept.slots[i].next;
        }
        assert_eq!(prev, kept.tail);
        assert_eq!(seen, kept.map.len(), "each page is in the order");
        assert_eq!(bytes, kept.bytes);
        let mut f = kept.free;
        while f != nil {
            assert!(!visited[f], "free list has no loop or active slot");
            visited[f] = true;
            assert!(kept.slots[f].page.is_none(), "free slot {f} has no page");
            assert_eq!(kept.slots[f].prev, nil);
            f = kept.slots[f].next;
        }
        assert!(visited.into_iter().all(|v| v), "each slot is used or free");
    }

    /// WR-01 of the review: after many puts, hits and evictions, the slot
    /// list does not grow past the pages that the limit holds (the free slots
    /// are used again), and its links agree with the map.
    #[test]
    fn the_slots_are_used_again_and_stay_linked() {
        let c = PageCache::new(40);
        for round in 0..500u64 {
            let off = (round * 7) % 23;
            put(&c, off, 1 + (round as usize % 4) * 3);
            if round % 3 == 0 {
                let _ = has(&c, (round * 5) % 23);
            }
            check_slots(&c, 40);
        }
    }

    /// IN-03 of the review: a put of another page (another hash and length)
    /// at a kept offset replaces the old page and its byte count.
    #[test]
    fn a_new_page_at_a_kept_offset_replaces_the_old_one() {
        let c = PageCache::new(30);
        put(&c, 1, 10);
        c.put(1, [7; 16], Arc::new(vec![7; 15]));
        assert!(c.get(1, &[7; 16]).is_some_and(|p| p.len() == 15), "the new page is kept");
        assert!(!has(&c, 1), "the old hash is a miss");
        assert_eq!(c.bytes(), 15);
        check_slots(&c, 30);
    }

    /// A second put of a kept offset (two threads that missed the same page)
    /// counts its bytes one time and makes the page recent.
    #[test]
    fn a_second_put_of_a_page_counts_once() {
        let c = PageCache::new(30);
        put(&c, 1, 10);
        put(&c, 2, 10);
        put(&c, 1, 10);
        assert_eq!(c.bytes(), 20);
        put(&c, 3, 10);
        put(&c, 4, 10);
        assert!(has(&c, 1), "the second put made page 1 recent");
        assert!(!has(&c, 2));
        assert_eq!(c.bytes(), 30);
    }
}
