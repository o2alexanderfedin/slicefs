//! The adapter: the facade of the lab over the engine, the roots and the
//! journal. The policy of the host is here: epochs, commits, the log.

use crate::engine::{GcId, GcPace, ObjectEngine};
use crate::host::{HostEngine, Lower, Tuning};
use crate::lower::{Journal, Roots, Scratch, Spaces};
use crate::pack::{corrupt, short_hash, u32_at};
use crate::root::{self, Doomed, OWNER, err};
use lab_facade::{
    ChunkParams, ChunkRef, Epoch, ErrorKind, Exec, GcReport, GcTicket, HeadRecord, Info, Lsn,
    ObjId, ObjReader, OpenMode, Page, Result, Session, Source, StoreError, StreamRef, Verdict,
    Version, World, stream,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// A log record: length u32, a check of the length u32, hash 16, bytes. A cut
/// record is shorter than its length says; a wrong one has a wrong hash.
const FRAME: usize = 24;
/// Makes a wrong length look wrong.
const LEN_CHECK: u32 = 0x5a3c_96e1;

/// An open store.
pub struct CSession {
    engine: Arc<HostEngine>,
    roots: Arc<dyn Roots>,
    journal: Arc<dyn Journal>,
    scratch: Arc<dyn Scratch>,
    world: Arc<dyn World>,
    mode: OpenMode,
    epoch: Epoch,
    /// The position after the last log record that this session knows.
    log_end: AtomicU64,
    /// Counts the commits, so each head value is written once.
    commits: AtomicU64,
    /// The head that this session published last.
    last: Mutex<Option<(root::HeadValue, Version)>>,
    /// Held by a stream write. A GC starts when no stream is written.
    streams: RwLock<()>,
}

/// Opens the store.
pub fn open(world: &Arc<dyn World>, mode: OpenMode, t: Tuning) -> Result<Arc<dyn Session>> {
    let low = Arc::new(Spaces::new(world)?);
    let (value, doomed) = match mode {
        OpenMode::Reader => {
            let head = root::load(&*low)?.map(|(v, _)| v).unwrap_or_default();
            (head, Doomed::load(&*low)?)
        }
        OpenMode::Writer => {
            let head = root::take_epoch(&*low)?;
            // From here on an older session removes no pack.
            let doomed = root::take_doomed(&*low, Epoch(head.epoch))?;
            Roots::barrier(&*low)?;
            clean(&low)?;
            root::take_journal(&*low, Epoch(head.epoch))?;
            // A lost record can have a position below the covered one. A new
            // record must not get it.
            low.drop_before(Lsn(head.covered))?;
            (head, doomed)
        }
    };
    let epoch = Epoch(value.epoch);
    let mut end = value.covered;
    Journal::read(&*low, Lsn(value.covered), &mut |l, _| {
        end = l.0 + 1;
        Ok(true)
    })?;
    let lower = Lower {
        packs: low.clone(),
        roots: low.clone(),
        scratch: low.clone(),
    };
    let reader = mode == OpenMode::Reader;
    let engine = HostEngine::open(lower, world, t, epoch, doomed, reader)?;
    Ok(Arc::new(CSession {
        engine: Arc::new(engine),
        roots: low.clone(),
        journal: low.clone(),
        scratch: low,
        world: world.clone(),
        mode,
        epoch,
        log_end: AtomicU64::new(end),
        commits: AtomicU64::new(0),
        last: Mutex::new(None),
        streams: RwLock::new(()),
    }))
}

/// Removes what earlier sessions left: scratch files and pack parts.
fn clean(low: &Spaces) -> Result<()> {
    use crate::lower::Packs;
    for name in low.names()? {
        if name != OWNER {
            match Scratch::remove(low, &name) {
                // The session that made it removed it.
                Err(e) if e.kind == ErrorKind::NotFound => {}
                r => r?,
            }
        }
    }
    low.abort_all()
}

/// The bytes of a framed record. `None`: the write of it was cut.
fn record(f: &[u8]) -> Result<Option<&[u8]>> {
    if f.len() < FRAME {
        return Ok(None);
    }
    let len = u32_at(f, 0);
    if u32_at(f, 4) != len ^ LEN_CHECK {
        return Err(corrupt("log"));
    }
    let data = &f[FRAME..];
    if data.len() < len as usize {
        return Ok(None);
    }
    if data.len() > len as usize || short_hash(data) != f[8..FRAME] {
        return Err(corrupt("log"));
    }
    Ok(Some(data))
}

fn framed(rec: &[u8]) -> Vec<u8> {
    let len = rec.len() as u32;
    let mut f = len.to_le_bytes().to_vec();
    f.extend_from_slice(&(len ^ LEN_CHECK).to_le_bytes());
    f.extend_from_slice(&short_hash(rec));
    f.extend_from_slice(rec);
    f
}

impl CSession {
    fn count(&self, name: &'static str) {
        self.world.meter().add(name, 1);
    }

    /// A Reader changes nothing.
    fn writer(&self) -> Result<()> {
        match self.mode {
            OpenMode::Writer => Ok(()),
            OpenMode::Reader => err(ErrorKind::Unsupported, "reader"),
        }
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
        self.engine.put_batch(self.epoch, items, out, &mut did)
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        self.count("call.get_batch");
        self.engine.get_batch(ids, via, sink)
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        self.count("call.contains_batch");
        self.engine.contains_batch(ids, via, out)
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        self.count("call.verify_batch");
        self.engine.verify_batch(ids, via, out)
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        self.count("call.cut");
        self.engine.cut(data, p, via, out)
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        self.count("call.scan");
        self.engine.scan(after, limit)
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        let Some(len) = self.engine.look(id)? else {
            return Ok(None);
        };
        Ok(Some(Box::new(Reader {
            engine: self.engine.clone(),
            id: *id,
            len,
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.writer()?;
        let _stream = self.streams.read().unwrap();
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
            OpenMode::Writer => self.engine.barrier(self.epoch),
            OpenMode::Reader => Ok(()),
        }
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.count("call.log_append");
        self.writer()?;
        self.engine.alive()?;
        root::check_journal(&*self.scratch, self.epoch)?;
        let l = self.journal.append(&framed(rec))?;
        self.log_end.fetch_max(l.0 + 1, Ordering::SeqCst);
        Ok(l)
    }

    fn fsync(&self) -> Result<()> {
        self.count("call.fsync");
        self.engine.alive()?;
        match self.mode {
            OpenMode::Writer => self.engine.synced(self.journal.sync()),
            OpenMode::Reader => Ok(()),
        }
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.count("call.replay");
        let from = root::load(&*self.roots)?.map_or(0, |(v, _)| v.covered);
        self.journal.read(Lsn(from), &mut |l, frame| {
            if let Some(rec) = record(frame)? {
                f(l, rec)?;
            }
            Ok(true)
        })
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        self.count("call.head");
        let now = root::load(&*self.roots)?;
        Ok(now.and_then(|(v, version)| Some((v.head?, version))))
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.count("call.commit");
        self.writer()?;
        self.engine.alive()?;
        let end = self.log_end.load(Ordering::SeqCst);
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
        let new = root::HeadValue {
            epoch: self.epoch.0,
            covered: end.max(now.covered),
            seq: self.commits.fetch_add(1, Ordering::SeqCst) + 1,
            head: Some(head.clone()),
        };
        let published = root::publish(&*self.roots, &version, &new)?;
        // The head is there. When it is not durable for sure, the outcome is
        // unknown.
        if let Err(e) = self.engine.synced(self.roots.barrier()) {
            return Err(StoreError::with(ErrorKind::Ambiguous, "commit", e));
        }
        // The head hides these records also when this fails.
        let _ = self.journal.drop_before(Lsn(new.covered));
        *self.last.lock().unwrap() = Some((new, published.clone()));
        Ok(published)
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.count("call.gc_begin");
        self.writer()?;
        // A stream that is written now ends first. The caller makes the live
        // set later, so it knows the stream.
        let _no_stream = self.streams.write().unwrap();
        Ok(GcTicket(self.engine.gc_begin(self.epoch)?.0))
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        self.count("call.gc_feed");
        self.writer()?;
        self.engine.gc_feed(self.epoch, GcId(t.0), sorted_live)
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        self.count("call.gc_finish");
        self.writer()?;
        let pace = GcPace::default();
        self.engine.gc_finish(self.epoch, GcId(t.0), pace, via)
    }

    fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// Reads an object by its id each time, so it holds nothing back.
struct Reader {
    engine: Arc<HostEngine>,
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
        self.engine.get_batch(&[self.id], Exec::Auto, &mut |_, d| {
            let Some(d) = d else {
                return err(ErrorKind::NotFound, "reader.read_at");
            };
            let part = d.get(from..from + buf.len());
            buf.copy_from_slice(part.ok_or_else(|| corrupt("reader.read_at"))?);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_record_is_no_record_and_a_wrong_one_is_corrupt() {
        for rec in [&b""[..], b"a", b"a longer record"] {
            let f = framed(rec);
            assert_eq!(record(&f).unwrap(), Some(rec));
            for cut in 0..f.len() {
                assert!(record(&f[..cut]).unwrap().is_none());
            }
            for i in 0..f.len() {
                let mut bad = f.clone();
                bad[i] ^= 0xff;
                assert!(record(&bad).is_err(), "byte {i}");
            }
        }
    }
}
