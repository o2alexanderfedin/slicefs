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
mod pins;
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

impl ProtoB {
    fn open_once(
        &self,
        world: &Arc<dyn World>,
        mode: OpenMode,
        tries: u32,
    ) -> Result<Arc<dyn Session>> {
        let me = random();
        let unique = format!("{:032x}", u128::from_le_bytes(me));
        let writer = mode == OpenMode::Writer;
        let stores = backend::stores(world, writer, &unique)?;
        let mut sizes = self.sizes;
        let most = stores.blobs.info().max_put_bytes / 2;
        sizes.pack_bytes = sizes.pack_bytes.min(most as usize);
        let mut store = Store::new(stores, sizes, writer, me);
        match store.open() {
            // It starts again, so it writes all again that the sync can have
            // lost.
            Err(_) if store.open_again() && tries > 0 => self.open_once(world, mode, tries - 1),
            Err(e) => Err(e),
            Ok(()) => Ok(Arc::new(BSession {
                store: Arc::new(store),
            })),
        }
    }
}

impl Candidate for ProtoB {
    fn name(&self) -> &'static str {
        "proto-b"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        self.open_once(world, mode, 4)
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

const DAMAGED: &str = "not found, and a pack is damaged";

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
                Got::Unknown => return Err(err(ErrorKind::Corrupt, "verify", DAMAGED)),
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
        let _pins = self.store.write_call();
        let r = self.change(op).and_then(|s| s.put(items, out));
        self.store.mine(op, r)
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
        // An error of the sink is the one of the caller.
        let mut own = false;
        let r = self.store.read(ids, true, true, &mut |i, got| {
            let r = match got {
                Got::Missing => sink(i, None),
                Got::Good(d) => sink(i, Some(d)),
                Got::Bad => return Err(err(ErrorKind::Corrupt, op, "an object is wrong")),
                Got::Unknown => return Err(err(ErrorKind::Corrupt, op, DAMAGED)),
            };
            own |= r.is_err();
            r
        });
        match own {
            true => r,
            false => self.store.mine(op, r),
        }
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        let op = "exists";
        out.clear();
        check_items(ids.len(), op)?;
        self.offered(via, &[Op::Exists], op)?;
        let s = &self.store;
        let look = |out: &mut Vec<bool>| {
            out.clear();
            let mut core = s.core();
            for id in ids {
                out.push(core.find(id, false)?.is_some());
            }
            Ok(out.contains(&false))
        };
        let r = look(out).and_then(
            |missing| match missing && (!s.look_again()? || look(out)?) {
                true => s.sure_missing(op),
                false => Ok(()),
            },
        );
        s.mine(op, r)
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        let op = "verify";
        out.clear();
        check_items(ids.len(), op)?;
        self.offered(via, &[Op::Verify], op)?;
        out.resize(ids.len(), Verdict::Missing);
        let r = match via {
            Exec::Device => self.verify_by_device(ids, out),
            _ => self.store.read(ids, false, true, &mut |i, got| {
                out[i] = match got {
                    Got::Missing => Verdict::Missing,
                    Got::Good(_) => Verdict::Good,
                    Got::Bad => Verdict::Bad,
                    Got::Unknown => return Err(err(ErrorKind::Corrupt, op, DAMAGED)),
                };
                Ok(())
            }),
        };
        self.store.mine(op, r)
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
        let s = &self.store;
        if !s.core().bad.is_empty() {
            s.heal()?;
            s.sure_missing("scan")?;
        }
        let page = s.core().index.page(after.as_ref(), limit);
        let (items, more) = s.mine("scan", page)?;
        if s.writer {
            s.fence("scan")?;
        }
        let next = items.last().filter(|_| more).map(|id| id.0.to_vec());
        Ok(Page { items, next })
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        let _in = self.store.gate.enter();
        let s = &self.store;
        let op = "open_reader";
        let find = || s.mine(op, s.core().find(id, true));
        let mut found = find()?;
        if found.is_none() && s.mine(op, s.look_again())? {
            found = find()?;
        }
        let Some(loc) = found else {
            return s.sure_missing(op).map(|()| None);
        };
        Ok(Some(Box::new(Reader {
            store: self.store.clone(),
            id: *id,
            len: u64::from(loc.raw),
        })))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.store.can_write("write_stream")?;
        let op = "write_stream";
        let _in = self.store.gate.enter();
        let _pins = self.store.write_call();
        self.change(op)?;
        if src.len() <= self.store.sizes.small_stream {
            return tree::write_stream(self, src);
        }
        self.store.mine(op, self.store.write_stream(src))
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
        self.store.save_suspect(op)?;
        self.store.barrier().map(drop)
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
        self.store.read_log(f)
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
        s.mine(op, s.commit(expected, head))
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        let op = "gc_begin";
        let r = self.change(op).and_then(Store::gc_begin);
        self.store.mine(op, r)
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        let op = "gc_feed";
        check_items(sorted_live.len(), op)?;
        let r = self.change(op).and_then(|s| s.gc_feed(t, sorted_live));
        self.store.mine(op, r)
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        let op = "gc_finish";
        let s = self.change(op)?;
        self.offered(via, &[Op::Sweep, Op::Compact], op)?;
        s.mine(op, s.gc_finish(t))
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
        let r = self
            .store
            .read(&[self.id], true, true, &mut |_, got| match got {
                Got::Unknown => Err(err(ErrorKind::Corrupt, op, DAMAGED)),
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
            });
        self.store.mine(op, r)
    }
}
