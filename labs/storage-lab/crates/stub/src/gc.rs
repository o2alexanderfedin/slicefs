//! The pins and the live set of a GC.
//!
//! A pin marks an object as used: for the time of a call, and when a GC is
//! active until that GC ends. A GC takes its dead objects under the lock and
//! deletes them outside of it. A call that needs one of them waits until the
//! delete is done, so it never finds an object that is about to go.
//!
//! The live ids are in blobs `g/<epoch>/<ticket>/<number>`, one per
//! `gc_feed`. The session holds only the first id of each, so its memory does
//! not grow with the live set. An open as Writer removes such blobs.

use lab_facade::{BlobSpace, ErrorKind, GcTicket, ObjId, PutCond, Result, StoreError};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// The blobs of the live sets.
pub(crate) const PREFIX: &str = "g/";
/// The bytes of an id.
const ID: usize = 33;

#[derive(Default)]
pub(crate) struct Gc {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    last_ticket: u64,
    active: Option<Active>,
    /// The objects of the calls that run now, with the count of the calls.
    running: HashMap<ObjId, u32>,
    /// The objects that a GC deletes now.
    leaving: HashSet<ObjId>,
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
}

impl Drop for Pin<'_> {
    fn drop(&mut self) {
        let mut s = self.gc.lock();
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
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    pub fn pin(&self, ids: &[ObjId]) -> Pin<'_> {
        let mut s = self.lock();
        while ids.iter().any(|id| s.leaving.contains(id)) {
            s = self.changed.wait(s).unwrap();
        }
        for id in ids {
            *s.running.entry(*id).or_default() += 1;
        }
        if let Some(a) = &mut s.active {
            a.touched.extend(ids);
        }
        Pin {
            gc: self,
            ids: ids.to_vec(),
        }
    }

    /// Starts a GC. Gives the ticket and the live set of a GC that this one
    /// replaces.
    pub fn begin(&self) -> (GcTicket, Vec<Arc<LivePart>>) {
        let mut s = self.lock();
        s.last_ticket += 1;
        let ticket = GcTicket(s.last_ticket);
        let touched = s.running.keys().copied().collect();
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
        blobs.put(&name, &data, PutCond::Always)?;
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
            sum: ObjId::of(&data),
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
        let a = s.active(t, "stub.gc_finish")?;
        ids.retain(|id| !(pins && a.touched.contains(id)));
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

    /// Ends the GC.
    pub fn end(&self, t: GcTicket) -> Result<()> {
        let mut s = self.lock();
        s.active(t, "stub.gc_finish")?;
        s.active = None;
        Ok(())
    }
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
        if self.loaded.as_ref().is_none_or(|(at, _)| *at != k) {
            let p = &self.parts[k];
            let mut data = vec![0; p.len];
            let n = blobs.get_range(&p.name, 0, &mut data)?;
            // A wrong live set would remove live objects.
            if n != p.len || ObjId::of(&data) != p.sum {
                return Err(StoreError::new(ErrorKind::Corrupt, "stub.gc_finish"));
            }
            let (ids, _) = data.as_chunks::<ID>();
            self.loaded = Some((k, ids.iter().map(|c| ObjId(*c)).collect()));
        }
        Ok(self
            .loaded
            .as_ref()
            .is_some_and(|(_, ids)| ids.binary_search(id).is_ok()))
    }
}
