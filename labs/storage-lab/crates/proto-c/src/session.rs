//! The adapter: the facade of the lab over the engine, the roots and the
//! journal. The policy of the host is here: epochs, commits, the log.

use crate::engine::{GcId, GcPace, ObjectEngine};
use crate::host::{HostEngine, Lower, Tuning};
use crate::log::{self, Log};
use crate::lower::{Journal, Packs, Roots, Spaces, scratch};
use crate::pack::corrupt;
use crate::root::{self, Doomed, err};
use crate::syncs::OTHER_SYNC;
use lab_facade::{
    ChunkParams, ChunkRef, Epoch, ErrorKind, Exec, GcReport, GcTicket, HeadRecord, Info, Lsn,
    ObjId, ObjReader, OpenMode, Page, Result, Session, Source, StoreError, StreamRef, Verdict,
    Version, World, stream,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// An open store.
pub struct CSession {
    engine: Arc<HostEngine>,
    roots: Arc<dyn Roots>,
    journal: Arc<dyn Journal>,
    /// A Reader has none.
    log: Option<Log>,
    world: Arc<dyn World>,
    mode: OpenMode,
    epoch: Epoch,
    /// Counts the commits, so each head value is written once.
    commits: AtomicU64,
    /// The head that this session published last.
    last: Mutex<Option<(root::HeadValue, Version)>>,
}

/// Opens the store.
pub fn open(world: &Arc<dyn World>, mode: OpenMode, t: Tuning) -> Result<Arc<dyn Session>> {
    let s = match mode {
        OpenMode::Reader => {
            let low = Arc::new(Spaces::new(world, mode)?);
            let head = root::load(&*low)?.map(|(v, _)| v).unwrap_or_default();
            let doomed = Doomed::load(&*low)?;
            session(world, &low, mode, head, doomed, None, t)
        }
        OpenMode::Writer => {
            let mut tries = 0;
            loop {
                tries += 1;
                // Each try looks for failed syncs from its start.
                let low = Arc::new(Spaces::new(world, mode)?);
                let head = root::take_epoch(&*low)?;
                let epoch = Epoch(head.epoch);
                // A newer Writer can open beside this one. Then this one
                // fails, and it changes nothing that the newer one needs.
                match fenced(&*low, epoch, writer(world, &low, head, t)) {
                    Err(e) if tries < TRIES && once_more(&*low, epoch, &e) => {}
                    Err(e) if e.kind == ErrorKind::Ambiguous => {
                        // Nothing that a caller can see was published.
                        break Err(StoreError::with(ErrorKind::Transient, "open", e));
                    }
                    r => break r,
                }
            }
        }
    };
    Ok(Arc::new(s?))
}

/// The tries of an open.
const TRIES: usize = 8;

/// An open starts again when a sync of another session failed beside it, or
/// when a crash after a failed sync took its epoch back and an older session
/// used the same one.
fn once_more(roots: &dyn Roots, epoch: Epoch, e: &StoreError) -> bool {
    (e.op == OTHER_SYNC || e.kind == ErrorKind::CasConflict) && root::check(roots, epoch).is_ok()
}

fn writer(
    world: &Arc<dyn World>,
    low: &Arc<Spaces>,
    head: root::HeadValue,
    t: Tuning,
) -> Result<CSession> {
    let epoch = Epoch(head.epoch);
    // From here on an older session removes no pack.
    let doomed = root::take_doomed(&**low, epoch)?;
    // When this is not sure, a crash can take the epoch back. An open uses no
    // epoch that a pack has.
    let _ = Roots::barrier(&**low)?;
    low.abort_below(head.epoch)?;
    let log = Log::open(low.clone(), low.clone(), &head)?;
    let s = session(world, low, OpenMode::Writer, head, doomed, Some(log), t)?;
    root::check(&**low, epoch)?;
    low.opened();
    Ok(s)
}

fn session(
    world: &Arc<dyn World>,
    low: &Arc<Spaces>,
    mode: OpenMode,
    head: root::HeadValue,
    doomed: Doomed,
    log: Option<Log>,
    t: Tuning,
) -> Result<CSession> {
    let epoch = Epoch(head.epoch);
    let reader = mode == OpenMode::Reader;
    let lower = Lower {
        packs: low.clone(),
        roots: low.clone(),
        scratch: scratch(world, head.epoch, reader)?,
    };
    let engine = HostEngine::open(lower, world, t, epoch, &head, doomed, reader)?;
    Ok(CSession {
        engine: Arc::new(engine),
        roots: low.clone(),
        journal: low.clone(),
        log,
        world: world.clone(),
        mode,
        epoch,
        commits: AtomicU64::new(0),
        last: Mutex::new(None),
    })
}

/// A newer Writer can remove what an older one reads. So an error of an older
/// one is CasConflict.
fn fenced<T>(roots: &dyn Roots, epoch: Epoch, r: Result<T>) -> Result<T> {
    if let Err(e) = &r
        && matches!(
            e.kind,
            ErrorKind::NotFound | ErrorKind::Corrupt | ErrorKind::AlreadyExists | ErrorKind::Io
        )
        && matches!(root::check(roots, epoch), Err(e) if e.kind == ErrorKind::CasConflict)
    {
        return err(ErrorKind::CasConflict, "epoch");
    }
    r
}

impl CSession {
    fn count(&self, name: &'static str) {
        self.world.meter().add(name, 1);
    }

    /// A Reader changes nothing.
    fn writer(&self) -> Result<&Log> {
        match &self.log {
            Some(log) => Ok(log),
            None => err(ErrorKind::Unsupported, "reader"),
        }
    }

    fn fenced<T>(&self, r: Result<T>) -> Result<T> {
        match self.mode {
            OpenMode::Writer => fenced(&*self.roots, self.epoch, r),
            OpenMode::Reader => r,
        }
    }

    fn publish(&self, log: &Log, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.engine.alive()?;
        let cover = log.cover();
        // With the version that this session wrote last, the swap alone checks
        // the epoch and the head, so no read is needed.
        let known = self.last.lock().unwrap().take();
        let known = known.filter(|(_, v)| Some(v) == expected);
        let (now, version) = match known {
            Some(k) => k,
            None => root::check(&*self.roots, self.epoch)?,
        };
        if now.head.as_ref().map(|_| &version) != expected {
            return err(ErrorKind::CasConflict, "commit");
        }
        self.engine.flush()?;
        let mut new = now.clone();
        new.by = (
            self.epoch.0,
            self.commits.fetch_add(1, Ordering::SeqCst) + 1,
        );
        new.set_cover(cover.clone());
        new.proven = self.engine.proven();
        new.head = Some(head.clone());
        let (published, passed) = root::publish(&*self.roots, &version, &now, &new)?;
        // The head is there. When it is not durable for sure, the outcome is
        // unknown.
        if let Err(e) = self.engine.root_barrier() {
            return Err(StoreError::with(ErrorKind::Ambiguous, "commit", e));
        }
        // The head hides these records also when this fails.
        if !log.wants_sync(&cover) || self.fsync().is_ok() {
            let _ = log.drop_covered(&cover);
        }
        if !passed {
            *self.last.lock().unwrap() = Some((new, published.clone()));
        }
        Ok(published)
    }
}

impl Session for CSession {
    fn info(&self) -> Info {
        let i = self.engine.info();
        Info {
            max_batch_items: i.max_batch_items,
            max_batch_bytes: i.max_batch_bytes,
            max_object_bytes: i.max_object_bytes,
            durable_on_return: i.durable_on_return,
            reads_survive_removal: false,
            ops: i.ops,
        }
    }

    fn epoch(&self) -> Epoch {
        self.epoch
    }

    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        self.count("call.put_batch");
        self.writer()?;
        let mut did = Vec::new();
        self.fenced(self.engine.put_batch(self.epoch, items, out, &mut did))
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        self.count("call.get_batch");
        self.fenced(self.engine.get_batch(ids, via, sink))
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        self.count("call.contains_batch");
        self.fenced(self.engine.contains_batch(ids, via, out))
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        self.count("call.verify_batch");
        self.fenced(self.engine.verify_batch(ids, via, out))
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        self.count("call.cut");
        self.engine.cut(data, p, via, out)
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        self.count("call.scan");
        self.fenced(self.engine.scan(after, limit))
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        let Some(len) = self.fenced(self.engine.look(id))? else {
            return Ok(None);
        };
        Ok(Some(Box::new(Reader {
            engine: self.engine.clone(),
            roots: self.roots.clone(),
            epoch: (self.mode == OpenMode::Writer).then_some(self.epoch),
            id: *id,
            len,
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.writer()?;
        // A commit while it runs ends no pin.
        let _stream = self.engine.stream();
        stream::write_stream(self, src)
    }

    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
        stream::read_stream(self, s, off, buf)
    }

    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()> {
        stream::stream_objects(self, s, f)
    }

    fn barrier(&self) -> Result<()> {
        self.count("call.barrier");
        match self.mode {
            OpenMode::Writer => self.fenced(self.engine.barrier(self.epoch)),
            OpenMode::Reader => Ok(()),
        }
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.count("call.log_append");
        let log = self.writer()?;
        self.engine.alive()?;
        log.append(rec)
    }

    fn fsync(&self) -> Result<()> {
        self.count("call.fsync");
        self.engine.alive()?;
        let Some(log) = &self.log else {
            return Ok(());
        };
        self.engine.log_sync(log)
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.count("call.replay");
        let head = || {
            Ok(root::load(&*self.roots)?
                .map(|(v, _)| v)
                .unwrap_or_default())
        };
        log::replay(&*self.journal, &head, f)
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        self.count("call.head");
        let now = root::load(&*self.roots)?;
        Ok(now.and_then(|(v, version)| Some((v.head?, version))))
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.count("call.commit");
        let log = self.writer()?;
        let cut = self.engine.commit_begins();
        let published = self.fenced(self.publish(log, expected, head))?;
        self.engine.commit_ended(cut);
        Ok(published)
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.count("call.gc_begin");
        self.writer()?;
        Ok(GcTicket(self.fenced(self.engine.gc_begin(self.epoch))?.0))
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        self.count("call.gc_feed");
        self.writer()?;
        self.fenced(self.engine.gc_feed(self.epoch, GcId(t.0), sorted_live))
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        self.count("call.gc_finish");
        self.writer()?;
        let pace = GcPace::default();
        self.fenced(self.engine.gc_finish(self.epoch, GcId(t.0), pace, via))
    }

    fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// Reads an object by its id each time, so it holds nothing back.
struct Reader {
    engine: Arc<HostEngine>,
    roots: Arc<dyn Roots>,
    /// The epoch of a Writer.
    epoch: Option<Epoch>,
    id: ObjId,
    len: u64,
}

impl ObjReader for Reader {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let end = off.checked_add(buf.len() as u64);
        if end.is_none_or(|e| e > self.len) {
            return err(ErrorKind::Io, "reader.read_at");
        }
        let from = off as usize;
        let r = self.engine.get_batch(&[self.id], Exec::Auto, &mut |_, d| {
            let Some(d) = d else {
                return err(ErrorKind::NotFound, "reader.read_at");
            };
            let part = d.get(from..from + buf.len());
            buf.copy_from_slice(part.ok_or_else(|| corrupt("reader.read_at"))?);
            Ok(())
        });
        match self.epoch {
            Some(epoch) => fenced(&*self.roots, epoch, r),
            None => r,
        }
    }
}
