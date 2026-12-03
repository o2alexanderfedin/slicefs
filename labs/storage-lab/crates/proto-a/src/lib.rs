//! Prototype A: the file layer of the product (`PackIo`), made wider.
//!
//! - [`files`] is the contract: named files in a few namespaces.
//! - `local` is the backend for one directory (`dir` is a real one), and
//!   `blob` the one for S3.
//! - `root` is the head.
//! - `store`, `index`, `gc` and `journal` are the store over the contract. They have no code for one backend.
//! - This file is the adapter to the facade.

pub mod blob;
mod dir;
pub mod files;
mod gc;
mod index;
mod journal;
pub mod local;
mod pack;
mod root;
mod sorted;
mod store;

use blob::{BlobFiles, Routed};
use dir::{DirHead, DirHome};
use fastcdc::v2020;
use files::FileStore;
use lab_facade::{
    Candidate, ChunkParams, ChunkRef, CrashModel, Epoch, ErrorKind, Exec, GcReport, GcTicket,
    HeadRecord, Info, Location, Lsn, ObjId, ObjReader, OpSet, OpenMode, Page, Result, Session,
    Source, Space, StoreError, StreamRef, Verdict, Version, World, stream,
};
use local::{LocalFiles, LocalHome, LocalNote, WorldHome};
use root::{Head, HeadCell, RefHead};
use std::sync::Arc;
use store::{BATCH_BYTES, BATCH_ITEMS, Got, Store};

/// Which files a store is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Place {
    /// Blobs when a blob is durable at once (S3), else local files.
    #[default]
    Auto,
    /// Local files.
    Local,
    /// Packs and roots in blobs, the local-only list in local files.
    Remote,
}

/// Design A.
#[derive(Default)]
pub struct ProtoA {
    pub place: Place,
}

impl Candidate for ProtoA {
    fn name(&self) -> &'static str {
        "proto-a"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        let writer = mode == OpenMode::Writer;
        let mut n = 1;
        loop {
            let note = Arc::new(LocalNote::new(home_of(world)?, writer)?);
            let fs = self.backend(world, note.clone())?;
            let head = Head::new(head_of(world)?, note.clone());
            match Store::open(world.clone(), fs, head, writer) {
                Ok(store) => return Ok(Arc::new(SessionA(Arc::new(store)))),
                // A sync of an older session failed beside this open, and it
                // can have hit what the open wrote. So it starts again.
                Err(e) if e.kind == ErrorKind::Io && note.found() && n < OPENS => n += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

/// How often an open starts again after a failed sync of another session.
const OPENS: usize = 5;

/// The local files of a world.
fn home_of(world: &Arc<dyn World>) -> Result<Arc<dyn LocalHome>> {
    Ok(match (world.local(), world.location()) {
        (Some(_), _) => Arc::new(WorldHome::new(world.clone())),
        (None, Location::Dir(dir) | Location::S3 { local: dir, .. }) => {
            Arc::new(DirHome::new(world.clone(), dir.join("proto-a"))?)
        }
        (None, Location::Memory) => {
            return Err(StoreError::new(ErrorKind::Unsupported, "open"));
        }
    })
}

impl ProtoA {
    /// The backend for a world.
    fn backend(&self, world: &Arc<dyn World>, note: Arc<LocalNote>) -> Result<Arc<dyn FileStore>> {
        let local: Arc<dyn FileStore> = Arc::new(LocalFiles::new(home_of(world)?, note));
        let remote = match self.place {
            Place::Auto => world.crash_model(Space::Blob) == CrashModel::AckDurable,
            Place::Local => false,
            Place::Remote => true,
        };
        if !remote {
            return Ok(local);
        }
        if world.blobs().is_none() {
            return Err(StoreError::new(ErrorKind::Unsupported, "open"));
        }
        let remote = Arc::new(BlobFiles::new(world.clone(), local.clone()));
        Ok(Arc::new(Routed { local, remote }))
    }
}

/// The head of a world.
fn head_of(world: &Arc<dyn World>) -> Result<Box<dyn HeadCell>> {
    if world.refs().is_some() {
        return Ok(Box::new(RefHead(world.clone())));
    }
    match world.location() {
        Location::Dir(dir) => Ok(Box::new(DirHead::new(dir.join("proto-a"))?)),
        _ => Err(StoreError::new(ErrorKind::Unsupported, "open")),
    }
}

struct SessionA(Arc<Store>);

impl SessionA {
    /// Counts a call and runs it.
    fn run<T>(&self, name: &'static str, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.0.meter().add(name, 1);
        self.0.mine(name, f(&self.0))
    }
}

/// Design A has no device operation: a file layer has no place for one.
fn host(op: &'static str, via: Exec) -> Result<()> {
    if via == Exec::Device {
        return Err(StoreError::new(ErrorKind::Unsupported, op));
    }
    Ok(())
}

fn small(op: &'static str, n: usize) -> Result<()> {
    if n > BATCH_ITEMS {
        return Err(StoreError::new(ErrorKind::Unsupported, op));
    }
    Ok(())
}

impl Session for SessionA {
    fn info(&self) -> Info {
        Info {
            max_batch_items: BATCH_ITEMS,
            max_batch_bytes: BATCH_BYTES,
            max_object_bytes: pack::MAX_OBJECT,
            durable_on_return: false,
            reads_survive_removal: false,
            ops: OpSet::default(),
        }
    }

    fn epoch(&self) -> Epoch {
        Epoch(self.0.epoch)
    }

    fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        self.run("call.put", |s| s.put(items, out))
    }

    fn get(
        &self,
        ids: &[ObjId],
        via: Exec,
        sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        host("get", via)?;
        small("get", ids.len())?;
        self.run("call.get", |s| {
            let call = s.call(ids, false)?;
            s.read(Some(&call), ids, &mut |i, got| match got {
                Got::Data(d) => sink(i, Some(d)),
                Got::Missing => sink(i, None),
                Got::Bad => Err(StoreError::new(ErrorKind::Corrupt, "get")),
            })
        })
    }

    fn exists(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        host("exists", via)?;
        small("exists", ids.len())?;
        *out = self.run("call.exists", |s| s.exists(ids))?;
        Ok(())
    }

    fn verify(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        host("verify", via)?;
        small("verify", ids.len())?;
        out.clear();
        out.resize(ids.len(), Verdict::Missing);
        self.run("call.verify", |s| {
            s.read(None, ids, &mut |i, got| {
                out[i] = match got {
                    Got::Data(_) => Verdict::Good,
                    Got::Missing => Verdict::Missing,
                    Got::Bad => Verdict::Bad,
                };
                Ok(())
            })
        })
    }

    fn chunk(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        host("chunk", via)?;
        out.clear();
        // The cutter stops the program for a size out of its range.
        let good = (v2020::MINIMUM_MIN..=v2020::MINIMUM_MAX).contains(&p.min)
            && (v2020::AVERAGE_MIN..=v2020::AVERAGE_MAX).contains(&p.avg)
            && (v2020::MAXIMUM_MIN..=v2020::MAXIMUM_MAX).contains(&p.max)
            && p.min <= p.avg
            && p.avg <= p.max;
        if !good {
            return Err(StoreError::new(ErrorKind::Unsupported, "chunk"));
        }
        self.0.meter().add("call.chunk", 1);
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
        let limit = limit.min(BATCH_ITEMS);
        self.run("call.scan", |s| s.scan(after, limit))
    }

    fn open_reader(&self, id: &ObjId) -> Result<Option<Box<dyn ObjReader>>> {
        let len = self.run("call.open_reader", |s| s.len_of(id))?;
        Ok(len.map(|len| {
            let r: Box<dyn ObjReader> = Box::new(Reader {
                store: self.0.clone(),
                id: *id,
                len: len.into(),
            });
            r
        }))
    }

    fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        self.run("call.write_stream", |s| {
            let _pins = s.call(&[], true)?;
            stream::write_stream(self, src)
        })
    }

    fn read_stream(&self, s: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
        stream::read_stream(self, s, off, buf)
    }

    fn stream_objects(&self, s: &StreamRef, f: &mut dyn FnMut(&ObjId) -> Result<()>) -> Result<()> {
        stream::stream_objects(self, s, f)
    }

    fn barrier(&self) -> Result<()> {
        self.run("call.barrier", |s| s.barrier().map(drop))
    }

    fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        self.run("call.log_append", |s| s.log_append(rec))
    }

    fn fsync(&self) -> Result<()> {
        self.run("call.fsync", |s| s.fs.barrier(files::Ns::Segment))
    }

    fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        self.run("call.replay", |s| s.replay(f))
    }

    fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        self.run("call.head", Store::head)
    }

    fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.run("call.commit", |s| s.commit(expected, head))
    }

    fn gc_begin(&self) -> Result<GcTicket> {
        self.run("call.gc_begin", |s| s.gc_begin().map(GcTicket))
    }

    fn gc_feed(&self, t: GcTicket, sorted_live: &[ObjId]) -> Result<()> {
        small("gc_feed", sorted_live.len())?;
        self.run("call.gc_feed", |s| s.gc_feed(t.0, sorted_live))
    }

    fn gc_finish(&self, t: GcTicket, via: Exec) -> Result<GcReport> {
        let device = via == Exec::Device;
        self.run("call.gc_finish", |s| s.gc_finish(t.0, device))
    }

    fn close(&self) -> Result<()> {
        Ok(())
    }
}

/// An open object. It finds the object again at each read, because a GC can
/// move it.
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
        let end = off.checked_add(buf.len() as u64);
        let end = end.filter(|e| *e <= self.len);
        let Some(end) = end else {
            return Err(StoreError::new(ErrorKind::Io, op));
        };
        let ids = [self.id];
        let mut read = || {
            let call = self.store.call(&ids, false)?;
            self.store.read(Some(&call), &ids, &mut |_, got| match got {
                Got::Data(d) => {
                    let part = d.get(off as usize..end as usize);
                    let part = part.ok_or(StoreError::new(ErrorKind::Corrupt, op))?;
                    buf.copy_from_slice(part);
                    Ok(())
                }
                Got::Missing => Err(StoreError::new(ErrorKind::NotFound, op)),
                Got::Bad => Err(StoreError::new(ErrorKind::Corrupt, op)),
            })
        };
        let done = read();
        self.store.mine(op, done)
    }
}
