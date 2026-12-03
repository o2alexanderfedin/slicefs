//! The pins and the live set of a GC.
//!
//! A pin marks an object as used: for the time of a call, and when a GC is
//! active until that GC ends. The pin of a put also holds for each GC that
//! starts before a later commit works. A GC takes its dead objects under the lock and
//! removes them outside of it. A call that needs one of them waits until the
//! removal is done, so it never finds an object that is about to go.
//!
//! The live ids are in blobs `g/<epoch>/<ticket>/<number>`, one per
//! `gc_feed`. The session holds only the first id of each, so its memory does
//! not grow with the live set. An open as Writer removes such blobs.

use crate::StubBug;
use crate::object::replace;
use crate::retry::TRIES;
use lab_facade::{BlobSpace, ErrorKind, GcTicket, ObjId, PutCond, Result, StoreError};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// The blobs of the live sets.
pub(crate) const PREFIX: &str = "g/";
/// The bytes of an id.
const ID: usize = 33;

/// The epoch in the name of a part of a live set.
pub(crate) fn epoch_of(name: &str) -> u64 {
    let rest = name.strip_prefix(PREFIX).unwrap_or(name);
    let epoch = rest.split('/').next().and_then(|e| e.parse().ok());
    epoch.unwrap_or(0)
}

#[derive(Default)]
pub(crate) struct Gc {
    /// Only for the bugs of a test.
    bug: StubBug,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    last_ticket: u64,
    active: Option<Active>,
    /// The objects of the calls that run now, with the count of the calls.
    running: HashMap<ObjId, u32>,
    /// The objects that a GC removes now.
    leaving: HashSet<ObjId>,
    /// The objects of puts that no commit was called for yet.
    uncommitted: HashSet<ObjId>,
    /// The objects of puts before a commit that runs now.
    committing: HashMap<u64, HashSet<ObjId>>,
    last_commit: u64,
}

struct Active {
    ticket: GcTicket,
    touched: HashSet<ObjId>,
    live: Vec<Arc<LivePart>>,
    last: Option<ObjId>,
}

/// One part of the live set.
pub(crate) struct LivePart {
    first: ObjId,
    pub name: String,
    /// The id of the bytes, for a check after the read.
    sum: ObjId,
    len: usize,
}

/// Pins objects while it lives.
pub(crate) struct Pin<'a> {
    gc: &'a Gc,
    ids: Vec<ObjId>,
    put: bool,
}

impl Drop for Pin<'_> {
    fn drop(&mut self) {
        let mut s = self.gc.lock();
        if self.put {
            // A commit that came in between does not count for this put.
            s.uncommitted.extend(&self.ids);
        }
        for id in &self.ids {
            if let Some(n) = s.running.get_mut(id) {
                *n -= 1;
                if *n == 0 {
                    s.running.remove(id);
                }
            }
        }
    }
}

impl State {
    /// The active GC, when the ticket is the one of it.
    fn active(&mut self, t: GcTicket, op: &'static str) -> Result<&mut Active> {
        match &mut self.active {
            Some(a) if a.ticket == t => Ok(a),
            _ => Err(StoreError::new(ErrorKind::NotFound, op)),
        }
    }
}

impl Gc {
    pub fn new(bug: StubBug) -> Self {
        Gc {
            bug,
            ..Gc::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// The pin of a read.
    pub fn pin(&self, ids: &[ObjId]) -> Pin<'_> {
        self.pin_for(ids, false)
    }

    /// The pin of a put.
    pub fn pin_put(&self, ids: &[ObjId]) -> Pin<'_> {
        self.pin_for(ids, true)
    }

    fn pin_for(&self, ids: &[ObjId], put: bool) -> Pin<'_> {
        let mut s = self.lock();
        while ids.iter().any(|id| s.leaving.contains(id)) {
            s = self.changed.wait(s).unwrap();
        }
        for id in ids {
            *s.running.entry(*id).or_default() += 1;
        }
        if let Some(a) = &mut s.active
            && self.bug != StubBug::PinEndsWithCall
        {
            a.touched.extend(ids);
        }
        Pin {
            gc: self,
            ids: ids.to_vec(),
            put,
        }
    }

    /// A commit starts. It covers the puts that have returned.
    pub fn commit_begin(&self) -> u64 {
        let mut s = self.lock();
        s.last_commit += 1;
        let number = s.last_commit;
        let ids = std::mem::take(&mut s.uncommitted);
        s.committing.insert(number, ids);
        number
    }

    /// The commit ended. When it did not work, the puts count as before.
    pub fn commit_end(&self, number: u64, worked: bool) {
        let mut s = self.lock();
        let ids = s.committing.remove(&number);
        if !worked {
            s.uncommitted.extend(ids.into_iter().flatten());
        }
    }

    /// Starts a GC. Gives the ticket and the live set of a GC that this one
    /// replaces.
    pub fn begin(&self) -> (GcTicket, Vec<Arc<LivePart>>) {
        let mut s = self.lock();
        s.last_ticket += 1;
        let ticket = GcTicket(s.last_ticket);
        let mut touched = HashSet::new();
        if self.bug != StubBug::RunningNotPinned {
            touched.extend(s.running.keys());
        }
        if !matches!(
            self.bug,
            StubBug::PinsStartAtBegin | StubBug::RunningNotPinned | StubBug::PinEndsWithCall
        ) {
            touched.extend(&s.uncommitted);
            touched.extend(s.committing.values().flatten());
        }
        let old = s.active.replace(Active {
            ticket,
            touched,
            live: Vec::new(),
            last: None,
        });
        (ticket, old.map_or_else(Vec::new, |a| a.live))
    }

    /// Adds a part to the live set. `dir` is the name before the number.
    pub fn feed(&self, blobs: &dyn BlobSpace, dir: &str, t: GcTicket, ids: &[ObjId]) -> Result<()> {
        const OP: &str = "stub.gc_feed";
        let number = {
            let mut s = self.lock();
            let a = s.active(t, OP)?;
            if !a.last.iter().chain(ids).is_sorted() {
                return Err(StoreError::with(
                    ErrorKind::Unsupported,
                    OP,
                    "the ids go down",
                ));
            }
            a.live.len()
        };
        let (Some(first), Some(last)) = (ids.first(), ids.last()) else {
            return Ok(());
        };
        let data: Vec<u8> = ids.iter().flat_map(|id| id.0).collect();
        let name = format!("{dir}/{number}");
        let sum = ObjId::of(&data);
        store_part(blobs, &name, &data, &sum)?;
        // Only a part that is stored counts, so a failed call can be made
        // again.
        let mut s = self.lock();
        let a = s.active(t, OP)?;
        if a.live.len() != number {
            return Err(StoreError::with(
                ErrorKind::Unsupported,
                OP,
                "two feeds at one time",
            ));
        }
        a.last = Some(*last);
        a.live.push(Arc::new(LivePart {
            first: *first,
            name,
            sum,
            len: data.len(),
        }));
        Ok(())
    }

    /// The live set that was fed.
    pub fn live(&self, t: GcTicket) -> Result<LiveSet> {
        let mut s = self.lock();
        let a = s.active(t, "stub.gc_finish")?;
        Ok(LiveSet {
            parts: a.live.clone(),
            loaded: None,
        })
    }

    /// Takes the objects that are not pinned from the candidates of a
    /// removal. They are leaving until [`Gc::left`]. `pins` is false for a
    /// bug of a test: then the pins do not count.
    pub fn take(&self, t: GcTicket, mut ids: Vec<ObjId>, pins: bool) -> Result<Vec<ObjId>> {
        let mut s = self.lock();
        if self.bug == StubBug::DroppedGcGoesOn {
            // The pins of whatever GC is active.
            if let Some(a) = &s.active {
                ids.retain(|id| !a.touched.contains(id));
            }
        } else {
            let a = s.active(t, "stub.gc_finish")?;
            ids.retain(|id| !(pins && a.touched.contains(id)));
        }
        let running = pins && self.bug != StubBug::RunningNotPinned;
        ids.retain(|id| !(running && s.running.contains_key(id)));
        // A list can give an id twice.
        ids.retain(|id| s.leaving.insert(*id));
        Ok(ids)
    }

    /// The removal ended, well or not.
    pub fn left(&self, ids: &[ObjId]) {
        let mut s = self.lock();
        for id in ids {
            s.leaving.remove(id);
        }
        self.changed.notify_all();
    }

    pub fn is_active(&self, t: GcTicket) -> bool {
        self.lock().active.as_ref().is_some_and(|a| a.ticket == t)
    }

    /// Ends the GC.
    pub fn end(&self, t: GcTicket) -> Result<()> {
        let mut s = self.lock();
        s.active(t, "stub.gc_finish")?;
        s.active = None;
        Ok(())
    }
}

/// Stores one part of a live set.
fn store_part(blobs: &dyn BlobSpace, name: &str, data: &[u8], sum: &ObjId) -> Result<()> {
    match replace(blobs, name, data, PutCond::Always) {
        // The answer got lost: the blob is there as a whole or not at all.
        Err(e)
            if e.kind == ErrorKind::Ambiguous
                && read_part(blobs, name, data.len(), sum)?.is_some() =>
        {
            Ok(())
        }
        r => r,
    }
}

/// Reads one part of a live set. `None`: the bytes are wrong each time.
fn read_part(
    blobs: &dyn BlobSpace,
    name: &str,
    len: usize,
    sum: &ObjId,
) -> Result<Option<Vec<ObjId>>> {
    for _ in 0..TRIES {
        let mut data = vec![0; len];
        let n = match blobs.get_range(name, 0, &mut data) {
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(None),
            r => r?,
        };
        if n == len && ObjId::of(&data) == *sum {
            return Ok(Some(
                data.as_chunks::<ID>().0.iter().map(|c| ObjId(*c)).collect(),
            ));
        }
    }
    Ok(None)
}

/// Answers if an id is live. It holds one part at a time. Ids that ascend
/// load each part once.
pub(crate) struct LiveSet {
    pub parts: Vec<Arc<LivePart>>,
    loaded: Option<(usize, Vec<ObjId>)>,
}

impl LiveSet {
    pub fn has(&mut self, blobs: &dyn BlobSpace, id: &ObjId) -> Result<bool> {
        // The last part that starts at or below the id.
        let Some(k) = self
            .parts
            .partition_point(|p| p.first <= *id)
            .checked_sub(1)
        else {
            return Ok(false);
        };
        self.load(blobs, k)?;
        Ok(self
            .loaded
            .as_ref()
            .is_some_and(|(_, ids)| ids.binary_search(id).is_ok()))
    }

    /// Loads part `k`.
    fn load(&mut self, blobs: &dyn BlobSpace, k: usize) -> Result<()> {
        if self.loaded.as_ref().is_some_and(|(at, _)| *at == k) {
            return Ok(());
        }
        let p = &self.parts[k];
        // A wrong live set would remove live objects.
        let Some(ids) = read_part(blobs, &p.name, p.len, &p.sum)? else {
            return Err(StoreError::new(ErrorKind::Corrupt, "stub.gc_finish"));
        };
        self.loaded = Some((k, ids));
        Ok(())
    }

    /// The live ids from `first` to `last`, or `None` when they are more than
    /// `most`.
    pub fn between(
        &mut self,
        blobs: &dyn BlobSpace,
        first: &ObjId,
        last: &ObjId,
        most: usize,
    ) -> Result<Option<Vec<ObjId>>> {
        let start = self.parts.partition_point(|p| p.first <= *first);
        let end = self.parts.partition_point(|p| p.first <= *last);
        let mut out: Vec<ObjId> = Vec::new();
        for k in start.saturating_sub(1)..end {
            self.load(blobs, k)?;
            if let Some((_, ids)) = &self.loaded {
                out.extend(ids.iter().filter(|id| (first..=last).contains(id)));
            }
            if out.len() > most {
                return Ok(None);
            }
        }
        // An id can be fed twice.
        out.dedup();
        Ok(Some(out))
    }

    /// All live ids. Only for a bug of a test: the memory grows.
    pub fn all(&mut self, blobs: &dyn BlobSpace) -> Result<Vec<ObjId>> {
        let mut out = Vec::new();
        for k in 0..self.parts.len() {
            self.load(blobs, k)?;
            if let Some((_, ids)) = &self.loaded {
                out.extend(ids);
            }
        }
        Ok(out)
    }
}
