//! The pass-through stub: the simplest candidate that can pass the suite. It
//! is no design under test. It proves that the suite, the world and the bench
//! work.
//!
//! An object is one blob `o/<id>`. The head, the epoch and the covered log
//! position are one value of the ref `head`. The log is the log space.
//!
//! A GC deletes blobs. It copies nothing.
//!
//! The epoch check of a changing call reads the ref before the change. It
//! finds an older session in a test, but it cannot stop a call that passed
//! the check just before a new session opened. Only `commit` is safe there,
//! because it swaps the same ref.

mod gc;
mod head;

use fastcdc::v2020;
use gc::Gc;
use head::HeadValue;
use lab_facade::{
    BlobSpace, Candidate, ChunkParams, ChunkRef, CrashModel, Epoch, ErrorKind, Exec, GcReport,
    GcTicket, HeadRecord, Info, LogSpace, Lsn, ObjId, ObjReader, OpSet, OpenMode, Page, PutCond,
    RefSpace, Result, Session, Source, Space, StoreError, StreamRef, Verdict, Version, World,
    stream,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};

/// The bugs that a test can switch on. Each one must make a property fail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StubBug {
    /// No bug.
    #[default]
    None,
    /// `commit` publishes the head with no sync of the objects before it.
    HeadBeforeObjects,
    /// `put` writes an object again that is there.
    DoubleStore,
    /// `fsync` does nothing.
    FsyncDoesNothing,
    /// `commit` does not look at the expected version.
    CasIgnoresVersion,
    /// `replay` starts at the first record of the log.
    ReplayIgnoresHead,
    /// A GC removes objects that were used after its start.
    GcIgnoresTouched,
    /// An open reader of a removed object gives Ok and no bytes.
    ReaderGivesWrongBytes,
    /// `scan` loses the last id of a page that is not the last page.
    ScanLosesLastOfPage,
    /// `put` does not store the last item of a batch of more than one.
    BatchDropsLast,
    /// A changing call does not check the epoch.
    EpochNotChecked,
}

/// The stub.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stub {
    /// The bug that is switched on.
    pub bug: StubBug,
}

/// The most items of one batch.
const MAX_ITEMS: usize = 1024;
/// The most bytes of one `put`.
const MAX_BATCH: usize = 4 << 20;
/// The most bytes of one object.
const MAX_OBJECT: usize = 64 << 10;
/// The ref of the head.
const HEAD: &str = "head";
/// The tries of an open against other opens.
const OPEN_TRIES: usize = 16;

fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// The blobs of the objects.
const OBJECTS: &str = "o/";

fn blob_name(id: &ObjId) -> String {
    format!("{OBJECTS}{id}")
}

/// The id in a blob name.
fn name_id(name: &str) -> Option<ObjId> {
    let hex = name.strip_prefix(OBJECTS)?.as_bytes();
    let (pairs, []) = hex.as_chunks::<2>() else {
        return None;
    };
    let mut id = [0; 33];
    if pairs.len() != id.len() {
        return None;
    }
    for (b, p) in id.iter_mut().zip(pairs) {
        *b = u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()?;
    }
    Some(ObjId(id))
}

impl Candidate for Stub {
    fn name(&self) -> &'static str {
        "stub"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        if world.blobs().is_none() || world.refs().is_none() || world.log().is_none() {
            return err(ErrorKind::Unsupported, "stub.open");
        }
        let mut s = StubSession {
            world: world.clone(),
            bug: self.bug,
            mode,
            epoch: Epoch(0),
            log_next: AtomicU64::new(0),
            gc: Gc::default(),
            streams: RwLock::new(()),
            me: Weak::new(),
        };
        let covered = match mode {
            OpenMode::Reader => {
                let seen = s.load()?.map(|(v, _)| v).unwrap_or_default();
                s.epoch = Epoch(seen.epoch);
                seen.covered
            }
            OpenMode::Writer => {
                let covered = s.take_epoch()?;
                s.drop_live_sets()?;
                covered
            }
        };
        let mut next = covered;
        s.log().read(Lsn(covered), &mut |l, _| {
            next = l.0 + 1;
            Ok(true)
        })?;
        s.log_next = AtomicU64::new(next);
        Ok(Arc::new_cyclic(|me| {
            s.me = me.clone();
            s
        }))
    }
}

struct StubSession {
    world: Arc<dyn World>,
    bug: StubBug,
    mode: OpenMode,
    epoch: Epoch,
    /// The position after the last record that this session knows.
    log_next: AtomicU64,
    gc: Gc,
    /// A stream write holds this, and the start of a GC waits for it.
    streams: RwLock<()>,
    /// This session, for the readers.
    me: Weak<StubSession>,
}

impl StubSession {
    // `open` checked that the three spaces are there.
    fn blobs(&self) -> &dyn BlobSpace {
        self.world.blobs().expect("the world has blobs")
    }

    fn refs(&self) -> &dyn RefSpace {
        self.world.refs().expect("the world has refs")
    }

    fn log(&self) -> &dyn LogSpace {
        self.world.log().expect("the world has a log")
    }

    /// Counts a call of the contract.
    fn count(&self, name: &'static str) {
        self.world.meter().add(name, 1);
    }

    /// The value of the head ref.
    fn load(&self) -> Result<Option<(HeadValue, Version)>> {
        match self.refs().get(HEAD)? {
            None => Ok(None),
            Some((data, v)) => match HeadValue::decode(&data) {
                Some(h) => Ok(Some((h, v))),
                None => err(ErrorKind::Corrupt, "stub.head"),
            },
        }
    }

    /// Starts a new epoch and gives the covered log position.
    fn take_epoch(&mut self) -> Result<u64> {
        for _ in 0..OPEN_TRIES {
            let (mut value, seen) = match self.load()? {
                Some((h, v)) => (h, Some(v)),
                None => (HeadValue::default(), None),
            };
            value.epoch += 1;
            match self.refs().cas(HEAD, seen.as_ref(), &value.encode()) {
                Ok(_) => {}
                Err(e) if e.kind == ErrorKind::CasConflict => continue,
                Err(e) => return Err(e),
            }
            self.refs().sync()?;
            // A crash can come between a commit and its drop. This also
            // makes sure that no covered position is given again.
            self.log().drop_before(Lsn(value.covered))?;
            self.epoch = Epoch(value.epoch);
            return Ok(value.covered);
        }
        err(ErrorKind::CasConflict, "stub.open")
    }

    /// Stops a changing call of a Reader or of an older epoch.
    fn may_change(&self, op: &'static str) -> Result<Option<(HeadValue, Version)>> {
        if self.mode == OpenMode::Reader {
            return err(ErrorKind::Unsupported, op);
        }
        let now = self.load()?;
        match &now {
            Some((h, _)) if h.epoch == self.epoch.0 => Ok(now),
            Some(_) if self.bug == StubBug::EpochNotChecked => Ok(now),
            _ => err(ErrorKind::CasConflict, op),
        }
    }

    /// Removes the live sets of GCs that did not end.
    fn drop_live_sets(&self) -> Result<()> {
        loop {
            let page = self.blobs().list(gc::PREFIX, None, MAX_ITEMS)?;
            let names: Vec<&str> = page.items.iter().map(|(n, _)| n.as_str()).collect();
            if names.is_empty() {
                return Ok(());
            }
            self.blobs().delete(&names)?;
        }
    }

    /// Removes the blobs of a live set that is not needed. What stays goes
    /// at the next open.
    fn drop_parts(&self, parts: &[Arc<gc::LivePart>]) {
        for names in parts.chunks(MAX_ITEMS) {
            let names: Vec<&str> = names.iter().map(|p| p.name.as_str()).collect();
            let _ = self.blobs().delete(&names);
        }
    }

    /// The host path is the only one.
    fn host(&self, via: Exec, op: &'static str) -> Result<()> {
        match via {
            Exec::Auto | Exec::Host => Ok(()),
            Exec::Device => err(ErrorKind::Unsupported, op),
        }
    }

    fn check_batch(&self, items: usize, op: &'static str) -> Result<()> {
        if items > MAX_ITEMS {
            return err(ErrorKind::Unsupported, op);
        }
        Ok(())
    }

    /// Reads one object into `buf` and gives its length, or `None`. `buf`
    /// has one byte more than the largest object.
    fn read(&self, id: &ObjId, buf: &mut [u8]) -> Result<Option<usize>> {
        match self.blobs().get_range(&blob_name(id), 0, buf) {
            Ok(n) => Ok(Some(n)),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Session for StubSession {
    fn info(&self) -> Info {
        Info {
            max_batch_items: MAX_ITEMS,
            max_batch_bytes: MAX_BATCH,
            max_object_bytes: MAX_OBJECT,
            durable_on_return: self.world.crash_model(Space::Blob) == CrashModel::AckDurable,
            reads_survive_removal: false,
            ops: OpSet::default(),
        }
    }

    fn epoch(&self) -> Epoch {
        self.epoch
    }

    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        self.count("call.put");
        out.clear();
        self.check_batch(items.len(), "stub.put")?;
        let bytes: usize = items.iter().map(|d| d.len()).sum();
        if bytes > MAX_BATCH || items.iter().any(|d| d.len() > MAX_OBJECT) {
            return err(ErrorKind::Unsupported, "stub.put");
        }
        self.may_change("stub.put")?;
        out.extend(items.iter().map(|d| ObjId::of(d)));
        let _pin = self.gc.pin(out);
        let mut stored = items.len();
        if self.bug == StubBug::BatchDropsLast && stored > 1 {
            stored -= 1;
        }
        let cond = match self.bug {
            StubBug::DoubleStore => PutCond::Always,
            _ => PutCond::IfAbsent,
        };
        for (data, id) in items[..stored].iter().zip(out.iter()) {
            match self.blobs().put(&blob_name(id), data, cond) {
                Ok(_) => {}
                Err(e) if e.kind == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        self.count("call.get");
        self.check_batch(ids.len(), "stub.get")?;
        self.host(via, "stub.get")?;
        let _pin = self.gc.pin(ids);
        let mut buf = vec![0; MAX_OBJECT + 1];
        for (i, id) in ids.iter().enumerate() {
            match self.read(id, &mut buf)? {
                Some(n) if ObjId::of(&buf[..n]) == *id => sink(i, Some(&buf[..n]))?,
                Some(_) => return err(ErrorKind::Corrupt, "stub.get"),
                None => sink(i, None)?,
            }
        }
        Ok(())
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        self.count("call.exists");
        out.clear();
        self.check_batch(ids.len(), "stub.exists")?;
        self.host(via, "stub.exists")?;
        for id in ids {
            out.push(self.blobs().head(&blob_name(id))?.is_some());
        }
        Ok(())
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        self.count("call.verify");
        out.clear();
        self.check_batch(ids.len(), "stub.verify")?;
        self.host(via, "stub.verify")?;
        let mut buf = vec![0; MAX_OBJECT + 1];
        for id in ids {
            out.push(match self.read(id, &mut buf)? {
                Some(n) if ObjId::of(&buf[..n]) == *id => Verdict::Good,
                Some(_) => Verdict::Bad,
                None => Verdict::Missing,
            });
        }
        Ok(())
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        self.count("call.chunk");
        out.clear();
        self.host(via, "stub.chunk")?;
        // The cutter panics on sizes out of its limits.
        if !(v2020::MINIMUM_MIN..=v2020::MINIMUM_MAX).contains(&p.min)
            || !(v2020::AVERAGE_MIN..=v2020::AVERAGE_MAX).contains(&p.avg)
            || !(v2020::MAXIMUM_MIN..=v2020::MAXIMUM_MAX).contains(&p.max)
            || p.min > p.avg
            || p.avg > p.max
        {
            return err(ErrorKind::Unsupported, "stub.chunk");
        }
        for c in v2020::FastCDC::new(data, p.min, p.avg, p.max) {
            out.push(ChunkRef {
                off: c.offset as u64,
                len: c.length as u32,
                id: ObjId::of(&data[c.offset..c.offset + c.length]),
            });
        }
        Ok(())
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        self.count("call.scan");
        let mut page = self.blobs().list(OBJECTS, after, limit)?;
        if self.bug == StubBug::ScanLosesLastOfPage && page.next.is_some() {
            page.items.pop();
        }
        Ok(Page {
            items: page.items.iter().filter_map(|(n, _)| name_id(n)).collect(),
            next: page.next,
        })
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        self.count("call.open_reader");
        let _pin = self.gc.pin(&[*id]);
        let Some((len, _)) = self.blobs().head(&blob_name(id))? else {
            return Ok(None);
        };
        Ok(Some(Box::new(StubReader {
            session: self.me.upgrade().expect("the caller holds the session"),
            id: *id,
            len,
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.count("call.write_stream");
        let _running = self.streams.read().unwrap();
        stream::write_stream(self, src)
    }

    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
        self.count("call.read_stream");
        stream::read_stream(self, s, off, buf)
    }

    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()> {
        self.count("call.stream_objects");
        stream::stream_objects(self, s, f)
    }

    fn barrier(&self) -> Result<()> {
        self.count("call.barrier");
        self.blobs().sync()
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.count("call.log_append");
        self.may_change("stub.log_append")?;
        let at = self.log().append(rec)?;
        self.log_next.fetch_max(at.0 + 1, Ordering::SeqCst);
        Ok(at)
    }

    fn fsync(&self) -> Result<()> {
        self.count("call.fsync");
        if self.bug == StubBug::FsyncDoesNothing {
            return Ok(());
        }
        self.log().sync()
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.count("call.replay");
        let mut covered = self.load()?.map_or(0, |(h, _)| h.covered);
        if self.bug == StubBug::ReplayIgnoresHead {
            covered = 0;
        }
        self.log().read(Lsn(covered), &mut |l, rec| {
            f(l, rec)?;
            Ok(true)
        })
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        self.count("call.head");
        Ok(self.load()?.and_then(|(h, v)| Some((h.record?, v))))
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.count("call.commit");
        let covered = self.log_next.load(Ordering::SeqCst);
        let Some((now, seen)) = self.may_change("stub.commit")? else {
            return err(ErrorKind::CasConflict, "stub.commit");
        };
        // The open wrote the ref, so it has a version before the first
        // commit too. The caller does not know that one.
        let expects = match (&now.record, expected) {
            (None, None) => true,
            (Some(_), Some(v)) => *v == seen,
            _ => false,
        };
        if !expects && self.bug != StubBug::CasIgnoresVersion {
            return err(ErrorKind::CasConflict, "stub.commit");
        }
        if self.bug != StubBug::HeadBeforeObjects {
            self.blobs().sync()?;
        }
        let value = HeadValue {
            epoch: self.epoch.0,
            covered: covered.max(now.covered),
            record: Some(head.clone()),
        };
        let value_bytes = value.encode();
        let version = match self.refs().cas(HEAD, Some(&seen), &value_bytes) {
            // The bug: take the newest version and try again.
            Err(e)
                if e.kind == ErrorKind::CasConflict && self.bug == StubBug::CasIgnoresVersion =>
            {
                return self.commit(expected, head);
            }
            r => r?,
        };
        self.refs().sync()?;
        // The head is durable, so the commit is done. A drop that fails only
        // costs space, and the next open or commit does it again.
        let _ = self.log().drop_before(Lsn(value.covered));
        Ok(version)
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.count("call.gc_begin");
        self.may_change("stub.gc_begin")?;
        let (ticket, old) = {
            let _no_stream = self.streams.write().unwrap();
            self.gc.begin()
        };
        self.drop_parts(&old);
        Ok(ticket)
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        self.count("call.gc_feed");
        self.check_batch(sorted_live.len(), "stub.gc_feed")?;
        self.may_change("stub.gc_feed")?;
        let dir = format!("{}{}/{}", gc::PREFIX, self.epoch.0, t.0);
        self.gc.feed(self.blobs(), &dir, t, sorted_live)
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        const OP: &str = "stub.gc_finish";
        self.count("call.gc_finish");
        self.may_change(OP)?;
        self.host(via, OP)?;
        let mut live = self.gc.live(t)?;
        // A removal is durable at once. So the head that the live set was
        // made from must be durable first, or a crash brings an older head
        // back.
        self.blobs().sync()?;
        self.refs().sync()?;
        let mut report = GcReport::default();
        let mut after: Option<Vec<u8>> = None;
        loop {
            self.may_change(OP)?;
            let page = self.blobs().list(OBJECTS, after.as_deref(), MAX_ITEMS)?;
            let mut sizes = HashMap::new();
            let mut dead = Vec::new();
            for (name, len) in &page.items {
                let Some(id) = name_id(name) else { continue };
                if !live.has(self.blobs(), &id)? {
                    sizes.insert(id, *len);
                    dead.push(id);
                }
            }
            let pins = self.bug != StubBug::GcIgnoresTouched;
            let dead = self.gc.take(t, dead, pins)?;
            if !dead.is_empty() {
                let names: Vec<String> = dead.iter().map(blob_name).collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let gone = self.blobs().delete(&names);
                self.gc.left(&dead);
                gone?;
            }
            report.removed_objects += dead.len() as u64;
            report.removed_bytes += dead.iter().map(|id| sizes[id]).sum::<u64>();
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        self.gc.end(t)?;
        self.drop_parts(&live.parts);
        Ok(report)
    }

    fn close(&self) -> Result<()> {
        self.count("call.close");
        Ok(())
    }
}

/// Reads the whole object each time (64 KiB at the most), so it can check it.
struct StubReader {
    session: Arc<StubSession>,
    id: ObjId,
    len: u64,
}

impl ObjReader for StubReader {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        const OP: &str = "stub.reader.read_at";
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > self.len) {
            return err(ErrorKind::Io, OP);
        }
        let _pin = self.session.gc.pin(&[self.id]);
        let mut whole = vec![0; MAX_OBJECT + 1];
        match self.session.read(&self.id, &mut whole)? {
            None if self.session.bug == StubBug::ReaderGivesWrongBytes => Ok(()),
            None => err(ErrorKind::NotFound, OP),
            Some(n) if n as u64 == self.len && ObjId::of(&whole[..n]) == self.id => {
                buf.copy_from_slice(&whole[off as usize..][..buf.len()]);
                Ok(())
            }
            Some(_) => err(ErrorKind::Corrupt, OP),
        }
    }
}
