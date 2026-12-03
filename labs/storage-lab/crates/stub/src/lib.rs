//! The pass-through stub: the simplest candidate that can pass the suite. It
//! is no design under test. It proves that the suite, the world and the bench
//! work.
//!
//! An object is one blob `o/<id>`. The head, the epoch and the covered log
//! position are one value of the ref `head`. The log is the log space.
//!
//! The epoch check of a changing call reads the ref before the change. It
//! finds an older session in a test, but it cannot stop a call that passed
//! the check just before a new session opened. Only `commit` is safe there,
//! because it swaps the same ref.

mod head;

use head::HeadValue;
use lab_facade::{
    BlobSpace, Candidate, ChunkParams, ChunkRef, CrashModel, Epoch, ErrorKind, Exec, GcReport,
    GcTicket, HeadRecord, Info, LogSpace, Lsn, ObjId, ObjReader, OpSet, OpenMode, Page, PutCond,
    RefSpace, Result, Session, Source, Space, StoreError, StreamRef, Verdict, Version, World,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The bugs that a test can switch on. Each one must make a property fail.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StubBug {
    /// No bug.
    #[default]
    None,
    /// `commit` publishes the head with no sync of the objects before it.
    HeadBeforeObjects,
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

fn blob_name(id: &ObjId) -> String {
    format!("o/{id}")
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
        };
        let covered = match mode {
            OpenMode::Reader => {
                let seen = s.load()?.map(|(v, _)| v).unwrap_or_default();
                s.epoch = Epoch(seen.epoch);
                seen.covered
            }
            OpenMode::Writer => s.take_epoch()?,
        };
        let mut next = covered;
        s.log().read(Lsn(covered), &mut |l, _| {
            next = l.0 + 1;
            Ok(true)
        })?;
        s.log_next = AtomicU64::new(next);
        Ok(Arc::new(s))
    }
}

struct StubSession {
    world: Arc<dyn World>,
    bug: StubBug,
    mode: OpenMode,
    epoch: Epoch,
    /// The position after the last record that this session knows.
    log_next: AtomicU64,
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
            _ => err(ErrorKind::CasConflict, op),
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
        for (data, id) in items.iter().zip(out.iter()) {
            match self.blobs().put(&blob_name(id), data, PutCond::IfAbsent) {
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

    fn verify(&self, _ids: &[ObjId], _via: Exec, _out: &mut Vec<Verdict>) -> Result<()> {
        err(ErrorKind::Unsupported, "stub.verify")
    }

    fn chunk(
        &self,
        _data: &[u8],
        _p: ChunkParams,
        _via: Exec,
        _out: &mut Vec<ChunkRef>,
    ) -> Result<()> {
        err(ErrorKind::Unsupported, "stub.chunk")
    }

    fn scan(&self, _after: Option<&[u8]>, _limit: usize) -> Result<Page<ObjId>> {
        err(ErrorKind::Unsupported, "stub.scan")
    }

    fn open_reader(&self, _id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        err(ErrorKind::Unsupported, "stub.open_reader")
    }

    fn write_stream(&self, _src: &mut dyn Source) -> Result<StreamRef> {
        err(ErrorKind::Unsupported, "stub.write_stream")
    }

    fn read_stream(&self, _s: &StreamRef, _off: u64, _buf: &mut [u8]) -> Result<usize> {
        err(ErrorKind::Unsupported, "stub.read_stream")
    }

    fn stream_objects(
        &self,
        _s: &StreamRef,
        _f: &mut dyn FnMut(&ObjId) -> Result<()>,
    ) -> Result<()> {
        err(ErrorKind::Unsupported, "stub.stream_objects")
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
        self.log().sync()
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.count("call.replay");
        let covered = self.load()?.map_or(0, |(h, _)| h.covered);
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
        if !expects {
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
        let version = self.refs().cas(HEAD, Some(&seen), &value.encode())?;
        self.refs().sync()?;
        // The head is durable, so the commit is done. A drop that fails only
        // costs space, and the next open or commit does it again.
        let _ = self.log().drop_before(Lsn(value.covered));
        Ok(version)
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        err(ErrorKind::Unsupported, "stub.gc_begin")
    }

    fn gc_feed(&self, _t: GcTicket, _sorted_live: &[ObjId]) -> Result<()> {
        err(ErrorKind::Unsupported, "stub.gc_feed")
    }

    fn gc_finish(&self, _t: GcTicket, _via: Exec) -> Result<GcReport> {
        err(ErrorKind::Unsupported, "stub.gc_finish")
    }

    fn close(&self) -> Result<()> {
        self.count("call.close");
        Ok(())
    }
}
