//! Prototype B of the storage lab: immutable blobs, a ref store with compare
//! and swap, and a log store. [`contract`] has the traits. `RULES.md` says how
//! the crate meets the rules R1 to R10 and what is always local.

// The sinks are written out: an alias would hide what they take.
#![allow(clippy::type_complexity)]

pub mod contract;

mod backend;
mod gc;
mod head;
mod index;
mod logrec;
mod offload;
mod pack;
mod run;
mod store;
mod stream;

pub use store::Sizes;

use lab_facade::{
    Candidate, ChunkParams, ChunkRef, Epoch, ErrorKind, Exec, GcReport, GcTicket, HeadRecord, Info,
    Lsn, ObjId, ObjReader, Op, OpSet, OpenMode, Page, Result, Rng, Session, Source, StoreError,
    StreamRef, Verdict, Version, World, stream as tree,
};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;
use store::{Got, MAX_BYTES, MAX_ITEMS, Store};

/// The candidate.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProtoB {
    /// The sizes. Tests make them small, to reach the code of large stores.
    pub sizes: Sizes,
}

/// Bytes that no other session has.
fn random() -> [u8; 16] {
    let mut b = [0; 16];
    for (i, part) in b.chunks_mut(8).enumerate() {
        // Each `RandomState` has new random keys.
        part.copy_from_slice(&RandomState::new().hash_one(i).to_le_bytes());
    }
    b
}

impl Candidate for ProtoB {
    fn name(&self) -> &'static str {
        "proto-b"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        let me = random();
        let unique = format!("{:032x}", u128::from_le_bytes(me));
        let writer = mode == OpenMode::Writer;
        let stores = backend::stores(world, writer, &unique)?;
        let mut sizes = self.sizes;
        let most = stores.blobs.info().max_put_bytes / 2;
        sizes.pack_bytes = sizes.pack_bytes.min(most as usize);
        let mut store = Store::new(stores, sizes, writer, me);
        store.open()?;
        Ok(Arc::new(BSession {
            store: Arc::new(store),
        }))
    }
}

struct BSession {
    store: Arc<Store>,
}

fn err(kind: ErrorKind, op: &'static str, what: &'static str) -> StoreError {
    StoreError::with(kind, op, what)
}

fn check_items(n: usize, op: &'static str) -> Result<()> {
    if n > MAX_ITEMS {
        return Err(err(ErrorKind::Unsupported, op, "too many items"));
    }
    Ok(())
}

impl BSession {
    /// The start of a changing call.
    fn change(&self, op: &'static str) -> Result<&Store> {
        self.store.can_write(op)?;
        self.store.fence(op)?;
        Ok(&self.store)
    }

    /// An error for a device op that is not there.
    fn offered(&self, via: Exec, wanted: &[Op], op: &'static str) -> Result<()> {
        let ops = self.info().ops;
        if via == Exec::Device && !wanted.iter().any(|op| ops.has(*op)) {
            return Err(err(ErrorKind::Unsupported, op, "the device does not do it"));
        }
        Ok(())
    }
}

/// The bytes that go to the device at one time.
const DEVICE_BYTES: usize = 4 << 20;

impl BSession {
    /// Reads objects with no check and lets the device check the hashes.
    fn verify_by_device(&self, ids: &[ObjId], out: &mut [Verdict]) -> Result<()> {
        let mut rng = Rng::new(RandomState::new().hash_one(0));
        let mut wait: Vec<(usize, Vec<u8>)> = Vec::new();
        let mut bytes = 0;
        let mut ask = |wait: &mut Vec<(usize, Vec<u8>)>, out: &mut [Verdict]| {
            if wait.is_empty() {
                return;
            }
            let items: Vec<(ObjId, &[u8])> = wait.iter().map(|(i, d)| (ids[*i], &d[..])).collect();
            let said = offload::check(&*self.store.s.offload, &mut rng, &items);
            for ((i, _), v) in wait.iter().zip(said) {
                out[*i] = v;
            }
            wait.clear();
        };
        self.store.read(ids, false, false, &mut |i, got| {
            match got {
                Got::Missing => out[i] = Verdict::Missing,
                // Not even the stored form is right.
                Got::Bad => out[i] = Verdict::Bad,
                Got::Good(d) => {
                    if bytes + d.len() > DEVICE_BYTES {
                        ask(&mut wait, out);
                        bytes = 0;
                    }
                    bytes += d.len();
                    wait.push((i, d.to_vec()));
                }
            }
            Ok(())
        })?;
        ask(&mut wait, out);
        Ok(())
    }
}

impl Session for BSession {
    fn info(&self) -> Info {
        Info {
            max_batch_items: MAX_ITEMS,
            max_batch_bytes: MAX_BYTES,
            max_object_bytes: MAX_BYTES,
            durable_on_return: false,
            reads_survive_removal: false,
            ops: match self.store.s.offload.can_verify() {
                true => OpSet::default().with(Op::Verify),
                false => OpSet::default(),
            },
        }
    }

    fn epoch(&self) -> Epoch {
        self.store.epoch
    }

    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        let op = "put";
        out.clear();
        self.store.can_write(op)?;
        check_items(items.len(), op)?;
        if items.iter().map(|d| d.len()).sum::<usize>() > MAX_BYTES {
            return Err(err(ErrorKind::Unsupported, op, "too many bytes"));
        }
        let _in = self.store.gate.enter();
        self.change(op)?.put(items, out)
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        let op = "get";
        check_items(ids.len(), op)?;
        self.offered(via, &[Op::Decompress], op)?;
        let _in = self.store.gate.enter();
        self.store.read(ids, true, true, &mut |i, got| match got {
            Got::Missing => sink(i, None),
            Got::Good(d) => sink(i, Some(d)),
            Got::Bad => Err(err(ErrorKind::Corrupt, op, "an object is wrong")),
        })
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        let op = "exists";
        out.clear();
        check_items(ids.len(), op)?;
        self.offered(via, &[Op::Exists], op)?;
        let mut core = self.store.core();
        for id in ids {
            out.push(core.find(id, false)?.is_some());
        }
        Ok(())
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        let op = "verify";
        out.clear();
        check_items(ids.len(), op)?;
        self.offered(via, &[Op::Verify], op)?;
        out.resize(ids.len(), Verdict::Missing);
        if via == Exec::Device {
            return self.verify_by_device(ids, out);
        }
        self.store.read(ids, false, true, &mut |i, got| {
            out[i] = match got {
                Got::Missing => Verdict::Missing,
                Got::Good(_) => Verdict::Good,
                Got::Bad => Verdict::Bad,
            };
            Ok(())
        })
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        use fastcdc::v2020 as cdc;
        let op = "chunk";
        out.clear();
        self.offered(via, &[Op::Chunk], op)?;
        let fits = (cdc::MINIMUM_MIN..=cdc::MINIMUM_MAX).contains(&p.min)
            && (cdc::AVERAGE_MIN..=cdc::AVERAGE_MAX).contains(&p.avg)
            && (cdc::MAXIMUM_MIN..=cdc::MAXIMUM_MAX).contains(&p.max)
            && p.min <= p.avg
            && p.avg <= p.max;
        if !fits {
            return Err(err(ErrorKind::Unsupported, op, "the cutter has limits"));
        }
        for c in cdc::FastCDC::new(data, p.min, p.avg, p.max) {
            out.push(ChunkRef {
                off: c.offset as u64,
                len: c.length as u32,
                id: ObjId::of(&data[c.offset..c.offset + c.length]),
            });
        }
        Ok(())
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        let after = match after {
            None => None,
            Some(t) => Some(ObjId(t.try_into().map_err(|_| {
                err(ErrorKind::Unsupported, "scan", "not a token of scan")
            })?)),
        };
        let limit = limit.clamp(1, MAX_ITEMS);
        let (items, more) = self.store.core().index.page(after.as_ref(), limit)?;
        let next = items.last().filter(|_| more).map(|id| id.0.to_vec());
        Ok(Page { items, next })
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        let _in = self.store.gate.enter();
        let Some(loc) = self.store.core().find(id, true)? else {
            return Ok(None);
        };
        Ok(Some(Box::new(Reader {
            store: self.store.clone(),
            id: *id,
            len: u64::from(loc.raw),
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.store.can_write("write_stream")?;
        let _in = self.store.gate.enter();
        self.change("write_stream")?;
        if src.len() <= self.store.sizes.small_stream {
            return tree::write_stream(self, src);
        }
        self.store.write_stream(src)
    }

    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
        tree::read_stream(self, s, off, buf)
    }

    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()> {
        tree::stream_objects(self, s, f)
    }

    fn barrier(&self) -> Result<()> {
        let op = "barrier";
        if !self.store.writer {
            return Ok(());
        }
        self.store.can_write(op)?;
        if self.store.has_staged() {
            self.store.fence(op)?;
        }
        self.store.barrier()
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.store.can_write("log_append")?;
        self.store.log_append(rec)
    }

    fn fsync(&self) -> Result<()> {
        if !self.store.writer {
            return Ok(());
        }
        self.store.can_write("fsync")?;
        self.store.fsync()
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        let from = self.store.read_head()?.map_or(0, |(v, _)| v.log_from);
        self.store.read_log(from, f)
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        let Some((v, _)) = self.store.follow()? else {
            return Ok(None);
        };
        let version = v.version();
        Ok(v.head.map(|h| (h, version)))
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        let op = "commit";
        let s = &self.store;
        s.can_write(op)?;
        let covered = s.log_end()?;
        let mut h = s.lock_head(op)?;
        let now = h.value.head.as_ref().map(|_| h.value.version());
        if now.as_ref() != expected {
            return Err(err(ErrorKind::CasConflict, op, "the version is old"));
        }
        // With nothing to seal, the compare and swap alone is the check.
        if s.has_staged() {
            s.fence(op)?;
        }
        s.barrier()?;
        let mut new = h.value.clone();
        new.commits += 1;
        new.log_from = new.log_from.max(covered);
        new.head = Some(head.clone());
        s.swap_head(&mut h, new)?;
        let (version, from) = (h.value.version(), h.value.log_from);
        drop(h);
        // The head covers these records. When the drop fails, the next commit
        // or the next open does it.
        let _ = s.s.log.drop_before(s.epoch, Lsn(from));
        Ok(version)
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.change("gc_begin")?.gc_begin()
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        check_items(sorted_live.len(), "gc_feed")?;
        self.change("gc_feed")?.gc_feed(t, sorted_live)
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        let s = self.change("gc_finish")?;
        self.offered(via, &[Op::Sweep, Op::Compact], "gc_finish")?;
        s.gc_finish(t)
    }

    fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// It looks up the object at each read, so a GC can move it.
struct Reader {
    store: Arc<Store>,
    id: ObjId,
    len: u64,
}

impl ObjReader for Reader {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        let op = "read_at";
        let _in = self.store.gate.enter();
        self.store
            .read(&[self.id], true, true, &mut |_, got| match got {
                Got::Missing => Err(err(ErrorKind::NotFound, op, "the object was removed")),
                Got::Bad => Err(err(ErrorKind::Corrupt, op, "the object is wrong")),
                Got::Good(d) => {
                    let from = usize::try_from(off).ok().and_then(|o| d.get(o..));
                    match from.and_then(|d| d.get(..buf.len())) {
                        Some(d) => buf.copy_from_slice(d),
                        None => return Err(err(ErrorKind::Io, op, "past the end")),
                    }
                    Ok(())
                }
            })
    }
}
