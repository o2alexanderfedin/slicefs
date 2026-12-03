//! The blobs of the objects: how they come and how they go.

use crate::format::{self, GONE, Stored};
use crate::retired::{MOST, RETIRED, RetiredValue};
use crate::retry::TRIES;
use crate::{Found, MAX_ITEMS, MAX_OBJECT, OBJECTS, OPEN_TRIES, StubBug, StubSession};
use crate::{blob_name, err};
use lab_facade::{
    BlobSpace, ErrorKind, ObjId, Op, PutCond, RefSpace, Result, Space, StoreError, Version,
};
use std::sync::atomic::Ordering;

/// A blob with this name: a sync of the blobs failed. It is not synced, so a
/// crash removes it together with the changes that the sync did not save.
const LOST: &str = "lost";

/// Writes a whole blob with an upload, so a crash never cuts it.
pub(crate) fn replace(
    blobs: &dyn BlobSpace,
    name: &str,
    data: &[u8],
    cond: PutCond<'_>,
) -> Result<()> {
    const OP: &str = "stub.replace";
    let always = matches!(cond, PutCond::Always);
    for _ in 0..TRIES {
        let u = match blobs.upload_begin(name) {
            // A world with no uploads.
            Err(e) if e.kind == ErrorKind::Unsupported => {
                return blobs.put(name, data, cond).map(drop);
            }
            r => r?,
        };
        let done = blobs
            .upload_part(&u, 1, data)
            .and_then(|v| blobs.upload_complete(&u, &[(1, v)], cond));
        let e = match done {
            Ok(_) => return Ok(()),
            Err(e) => e,
        };
        // What stays goes at the next open.
        let _ = blobs.upload_abort(&u);
        match e.kind {
            // The open of another Writer dropped the upload.
            ErrorKind::NotFound => {}
            // The same bytes again do no harm.
            ErrorKind::Ambiguous if always => {}
            _ => return Err(e),
        }
    }
    err(ErrorKind::Transient, OP)
}

impl StubSession {
    /// Reads one object, with `frame` for its frame. Wrong bytes are read
    /// again.
    pub(crate) fn look_with(
        &self,
        id: &ObjId,
        frame: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>,
    ) -> Result<Found> {
        if let Some(d) = self.buggy.staged.lock().unwrap().get(id) {
            // Only for a bug of a test.
            return Ok(Found::Good(d.clone()));
        }
        if self.is_hidden(id)? {
            return Ok(Found::Missing);
        }
        let name = self.name_of(id)?;
        let mut buf = vec![0; format::most_stored(MAX_OBJECT)];
        for _ in 0..TRIES {
            let n = match self.blobs().get_range(&name, 0, &mut buf) {
                Ok(n) => n,
                Err(e) if e.kind == ErrorKind::NotFound => return Ok(Found::Missing),
                Err(e) => return Err(e),
            };
            if buf[..n] == *GONE {
                return Ok(Found::Missing);
            }
            let stored = match format::unwrap(&buf[..n]) {
                _ if self.bug == StubBug::ReadNotChecked => {
                    Stored::Good(format::rest_unchecked(&buf[..n]))
                }
                stored => stored,
            };
            match stored {
                // These bugs take it for a put that was never durable.
                Stored::Cut
                    if matches!(self.bug, StubBug::CutIsMissing | StubBug::DedupTrustsBlob) =>
                {
                    return Ok(Found::Missing);
                }
                Stored::Cut | Stored::Bad => {}
                Stored::Good(f) => match frame(f) {
                    Some(d) if self.trusts_bytes() => return Ok(Found::Good(d)),
                    Some(d) if ObjId::of(&d) == *id => return Ok(Found::Good(d)),
                    // The frame is checked, so the object itself is wrong.
                    _ => return Ok(Found::Bad),
                },
            }
            if self.bug == StubBug::BadAtOnce {
                break;
            }
        }
        Ok(Found::Bad)
    }

    /// Only for two bugs of a test.
    fn trusts_bytes(&self) -> bool {
        self.bug == StubBug::ReadNotChecked || self.bug == StubBug::TrustsDevice(Op::Decompress)
    }

    /// Reads one object on the host.
    pub(crate) fn look(&self, id: &ObjId) -> Result<Found> {
        self.look_with(id, &mut |f| format::decompress(f, MAX_OBJECT))
    }

    /// Stores one object. An object that is there is read, so a wrong one is
    /// written again.
    pub(crate) fn store(&self, id: &ObjId, data: &[u8]) -> Result<()> {
        let io = |e: std::io::Error| StoreError::with(ErrorKind::Io, "stub.put", e);
        let bytes = || format::compress(data).map(|f| format::wrap(&f)).map_err(io);
        let name = blob_name(id);
        match self.bug {
            StubBug::DedupTrustsBlob => {
                // A plain put, which a crash can cut.
                let gone = Some(GONE.len() as u64);
                let found = self.blobs().head(&name)?.map(|(len, _)| len);
                return match found {
                    Some(_) if found != gone => Ok(()),
                    _ => self
                        .blobs()
                        .put(&name, &bytes()?, PutCond::Always)
                        .map(drop),
                };
            }
            StubBug::DoubleStore => {}
            StubBug::OpenTrustsList => {
                if !self.is_known(id) {
                    self.buggy.staged.lock().unwrap().insert(*id, data.to_vec());
                    return Ok(());
                }
            }
            StubBug::LocalListIsTrusted | StubBug::ListOutlivesObjects if self.is_known(id) => {
                return Ok(());
            }
            _ => {
                if matches!(self.look(id)?, Found::Good(_)) {
                    return Ok(());
                }
            }
        }
        self.note_change(Space::Blob);
        replace(&self.blobs(), &name, &bytes()?, PutCond::Always)?;
        if self.bug == StubBug::LocalListIsAll {
            self.buggy.known.lock().unwrap().insert(*id);
        }
        Ok(())
    }

    fn load_retired(&self) -> Result<Option<(RetiredValue, Version)>> {
        for _ in 0..TRIES {
            let Some((data, v)) = self.refs().get(RETIRED)? else {
                return Ok(None);
            };
            if let Some(r) = RetiredValue::decode(&data) {
                return Ok(Some((r, v)));
            }
        }
        err(ErrorKind::Corrupt, "stub.retired")
    }

    /// The open of a Writer: no older session can retire an object from now
    /// on, and what was retired cannot go any more.
    pub(crate) fn take_retired(&mut self) -> Result<()> {
        const OP: &str = "stub.open";
        for _ in 0..OPEN_TRIES {
            let (mut value, seen) = match self.load_retired()? {
                Some((r, v)) => (r, Some(v)),
                None => (RetiredValue::default(), None),
            };
            let slow = self.bug == StubBug::SlowOpenGoesOn;
            if value.epoch > self.epoch.0 && !slow {
                return err(ErrorKind::CasConflict, OP);
            }
            if value.epoch != self.epoch.0 {
                value.epoch = self.epoch.0;
                value.number = 0;
                match self.refs().cas(RETIRED, seen.as_ref(), &value.encode()) {
                    Ok(_) => {}
                    Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                // Read it again for its version.
                continue;
            }
            if self.bug != StubBug::OldGcGoesOn {
                for id in &value.ids {
                    self.rescue(id)?;
                }
            }
            let retired = self.retired.get_mut().unwrap();
            retired.value = value;
            retired.version = seen;
            return Ok(());
        }
        err(ErrorKind::Transient, OP)
    }

    /// Writes a blob again, so that it has another version.
    fn rescue(&self, id: &ObjId) -> Result<()> {
        let name = blob_name(id);
        for _ in 0..OPEN_TRIES {
            let Some((len, v)) = self.blobs().head(&name)? else {
                return Ok(());
            };
            let mut data = vec![0; len as usize];
            let n = match self.blobs().get_range(&name, 0, &mut data) {
                Err(e) if e.kind == ErrorKind::NotFound => return Ok(()),
                r => r?,
            };
            if data == GONE {
                return Ok(());
            }
            if n as u64 != len {
                continue;
            }
            match replace(&self.blobs(), &name, &data, PutCond::IfMatch(&v)) {
                Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
                r => return r,
            }
        }
        err(ErrorKind::Transient, "stub.open")
    }

    /// Names the objects that go now.
    fn retire(&self, ids: &[ObjId]) -> Result<()> {
        const OP: &str = "stub.gc_finish";
        let mut known = self.retired.lock().unwrap();
        let value = RetiredValue {
            epoch: self.epoch.0,
            number: known.value.number + 1,
            ids: ids.to_vec(),
        };
        for _ in 0..TRIES {
            match self
                .refs()
                .cas(RETIRED, known.version.as_ref(), &value.encode())
            {
                Ok(v) => {
                    known.version = Some(v);
                    known.value = value;
                    return Ok(());
                }
                Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
                Err(e) => return Err(e),
            }
            match self.load_retired()? {
                Some((now, _))
                    if now.epoch != self.epoch.0
                        && !matches!(self.bug, StubBug::OldGcGoesOn | StubBug::EpochNotChecked) =>
                {
                    return err(ErrorKind::CasConflict, OP);
                }
                Some((now, v)) => {
                    let done = now == value;
                    known.version = Some(v);
                    known.value = now;
                    if done {
                        return Ok(());
                    }
                }
                None => known.version = None,
            }
        }
        err(ErrorKind::Transient, OP)
    }

    /// Removes dead objects. Gives how many went. A blob that changed in the
    /// meantime stays: a late put of an older session wrote it again. It can
    /// go in the next GC.
    pub(crate) fn remove(&self, dead: &[ObjId]) -> Result<u64> {
        let mut gone = 0;
        for ids in dead.chunks(MOST) {
            let mut seen = Vec::new();
            for id in ids {
                if let Some((_, v)) = self.blobs().head(&blob_name(id))? {
                    seen.push((*id, v));
                }
            }
            self.retire(ids)?;
            for (id, v) in seen {
                let done = match self.bug {
                    StubBug::OldGcGoesOn | StubBug::OpenTrustsList | StubBug::UnknownIsDead => {
                        self.blobs().delete(&[&blob_name(&id)])?;
                        true
                    }
                    _ => self.mark_gone(&id, &v)?,
                };
                gone += u64::from(done);
            }
        }
        if !dead.is_empty() {
            self.retire(&[])?;
        }
        Ok(gone)
    }

    /// Puts the mark in the place of an object of this version.
    fn mark_gone(&self, id: &ObjId, v: &Version) -> Result<bool> {
        let name = blob_name(id);
        for _ in 0..OPEN_TRIES {
            match replace(&self.blobs(), &name, GONE, PutCond::IfMatch(v)) {
                Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
                r => return r.map(|()| true),
            }
            // Was it our own write, or another one, or no change at all?
            match self.blobs().head(&name)? {
                Some((_, now)) if now == *v => {}
                Some((len, _)) => return Ok(len == GONE.len() as u64),
                None => return Ok(true),
            }
        }
        err(ErrorKind::Transient, "stub.gc_finish")
    }

    /// A sync of the blobs failed. The next session must know it.
    pub(crate) fn note_lost(&self) {
        let _ = self.blobs().put(LOST, b"lost", PutCond::Always);
    }

    /// The open of a Writer after a failed sync with no crash: a later sync
    /// saves only what is written again.
    pub(crate) fn write_lost_again(&self) -> Result<()> {
        if self.bug == StubBug::TrustsLostBytes || self.blobs().head(LOST)?.is_none() {
            return Ok(());
        }
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = self.blobs().list(OBJECTS, after.as_deref(), MAX_ITEMS)?;
            for (name, len) in &page.items {
                let mut data = vec![0; *len as usize];
                let n = match self.blobs().get_range(name, 0, &mut data) {
                    Err(e) if e.kind == ErrorKind::NotFound => continue,
                    r => r?,
                };
                replace(&self.blobs(), name, &data[..n], PutCond::Always)?;
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        self.blobs().sync()?;
        self.blobs().delete(&[LOST])
    }

    /// Serializes the syncs of a session and stops them after a failed one.
    pub(crate) fn sync(&self, op: &'static str, sync: impl Fn() -> Result<()>) -> Result<()> {
        if self.bug == StubBug::JoinsRunningSync && self.syncs.try_lock().is_err() {
            return Ok(());
        }
        let both = self.bug == StubBug::SyncsAtOnce;
        if both {
            self.not_broken(op)?;
        }
        let _one = (!both).then(|| self.syncs.lock().unwrap());
        if !both {
            self.not_broken(op)?;
        }
        match sync() {
            Err(e) if !matches!(e.kind, ErrorKind::Transient | ErrorKind::TimedOut) => {
                if self.bug == StubBug::SyncTriedAgain {
                    return sync();
                }
                self.broken.store(true, Ordering::SeqCst);
                self.note_lost();
                Err(e)
            }
            r => r,
        }
    }
}
