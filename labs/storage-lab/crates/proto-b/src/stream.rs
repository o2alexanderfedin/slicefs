//! Streams. The layout is the tree of the facade helper, so its read side
//! works. A long stream goes straight to packs that are uploads, part by part.
//! It holds one part.

use crate::contract::{BlobId, Upload};
use crate::pack::{self, Loc, MAX_ENTRIES};
use crate::store::Store;
use lab_facade::stream::{FAN, LEAF};
use lab_facade::{ErrorKind, ObjId, Result, Source, StreamRef, Version};
use std::collections::HashMap;

/// The bytes that one read of the source takes.
const READ: usize = 1 << 20;

/// A pack that is sent as an upload.
struct Sending {
    id: BlobId,
    up: Upload,
    buf: Vec<u8>,
    /// The bytes of the parts that were sent.
    sent: u64,
    parts: Vec<(u32, Version)>,
    /// The records of this pack. Others cannot read them yet.
    here: HashMap<ObjId, Loc>,
}

/// One stream that is written.
struct Writing<'a> {
    s: &'a Store,
    now: Option<Sending>,
    part_bytes: usize,
}

impl Writing<'_> {
    fn begin(&self) -> Result<Sending> {
        let id = self.s.core().new_pack(self.s.epoch);
        // One part and the last record. A growing buffer would be copied.
        let mut buf = Vec::with_capacity(self.part_bytes + LEAF);
        buf.extend(pack::header(0));
        Ok(Sending {
            id,
            up: self.s.s.blobs.begin(self.s.epoch, id)?,
            buf,
            sent: 0,
            parts: Vec::new(),
            here: HashMap::new(),
        })
    }

    /// Stores one object when it is not there.
    fn put(&mut self, data: &[u8]) -> Result<ObjId> {
        let id = ObjId::of(data);
        let here = self.now.as_ref().is_some_and(|n| n.here.contains_key(&id));
        if here || self.s.core().find(&id, true)?.is_some() {
            return Ok(id);
        }
        let now = match &mut self.now {
            Some(now) => now,
            None => {
                let new = self.begin()?;
                self.now.insert(new)
            }
        };
        let (form, stored) = pack::encode(data);
        let loc = Loc {
            pack: now.id,
            off: (now.sent + now.buf.len() as u64) as u32,
            len: stored.len() as u32,
            raw: data.len() as u32,
            form,
        };
        now.buf.extend_from_slice(&stored);
        now.here.insert(id, loc);
        let len = now.sent + now.buf.len() as u64;
        if len >= self.s.sizes.stream_pack_bytes as u64 || now.here.len() >= MAX_ENTRIES {
            self.end()?;
        } else if now.buf.len() >= self.part_bytes {
            send(self.s, now)?;
        }
        Ok(id)
    }

    /// Ends the pack. Its objects can be read from here on.
    fn end(&mut self) -> Result<()> {
        let Some(now) = &mut self.now else {
            return Ok(());
        };
        let s = self.s;
        s.room()?;
        let mut entries: Vec<(ObjId, Loc)> = now.here.drain().collect();
        let at = now.sent + now.buf.len() as u64;
        pack::finish(&mut now.buf, at, &mut entries);
        send(s, now)?;
        complete(s, now)?;
        s.note_blob(now.id, now.sent);
        self.now = None;
        let mut core = s.core();
        for (id, loc) in entries {
            if core.index.get(&id)?.is_none() {
                core.index.set(&id, Some(loc));
            }
            core.pin(&id)?;
        }
        Ok(())
    }
}

fn send(s: &Store, now: &mut Sending) -> Result<()> {
    let number = now.parts.len() as u32 + 1;
    let v = s.s.blobs.part(s.epoch, &now.up, number, &now.buf)?;
    now.parts.push((number, v));
    now.sent += now.buf.len() as u64;
    now.buf.clear();
    Ok(())
}

fn complete(s: &Store, now: &Sending) -> Result<()> {
    match s.s.blobs.complete(s.epoch, &now.up, &now.parts) {
        // The key is of this session only, so an earlier try worked.
        Err(e) if e.kind == ErrorKind::AlreadyExists => Ok(()),
        Err(e) if e.kind == ErrorKind::Ambiguous => {
            let mut lens = Vec::new();
            s.s.blobs.lens(&[now.id], &mut lens)?;
            match lens[..] {
                [Some(n)] if n == now.sent => Ok(()),
                _ => Err(e),
            }
        }
        r => r,
    }
}

impl Store {
    /// Writes a stream as uploads.
    pub fn write_stream(&self, src: &mut dyn Source) -> Result<StreamRef> {
        let info = self.s.blobs.info();
        let most = info.max_put_bytes.min(64 << 20) as usize;
        let mut w = Writing {
            s: self,
            now: None,
            part_bytes: self
                .sizes
                .part_bytes
                .max(info.min_part_bytes as usize)
                .min(most),
        };
        let got = tree(&mut w, src).and_then(|root| {
            w.end()?;
            Ok(root)
        });
        if let Some(now) = &w.now {
            // It failed. The next open also drops what is left.
            let _ = self.s.blobs.abort(self.epoch, &now.up);
        }
        Ok(StreamRef {
            root: got?,
            len: src.len(),
        })
    }
}

/// Writes the leaves and the nodes over them.
fn tree(w: &mut Writing<'_>, src: &mut dyn Source) -> Result<ObjId> {
    let len = src.len();
    let mut buf = vec![0; len.min(READ as u64) as usize];
    let mut levels: Vec<Vec<ObjId>> = vec![Vec::new()];
    let mut off = 0;
    loop {
        let n = (len - off).min(buf.len() as u64) as usize;
        src.read_at(off, &mut buf[..n])?;
        off += n as u64;
        let leaves = if n == 0 { &buf[..0] } else { &buf[..n] };
        let mut first = true;
        for leaf in leaves.chunks(LEAF) {
            let id = w.put(leaf)?;
            add(w, &mut levels, 0, id)?;
            first = false;
        }
        if first {
            let id = w.put(&[])?;
            add(w, &mut levels, 0, id)?;
        }
        if off == len {
            break;
        }
    }
    let mut l = 0;
    loop {
        if l + 1 == levels.len() && levels[l].len() == 1 {
            return Ok(levels[l][0]);
        }
        if !levels[l].is_empty() {
            let id = node(w, &mut levels[l])?;
            add(w, &mut levels, l + 1, id)?;
        }
        l += 1;
    }
}

fn node(w: &mut Writing<'_>, ids: &mut Vec<ObjId>) -> Result<ObjId> {
    let bytes: Vec<u8> = ids.drain(..).flat_map(|id| id.0).collect();
    w.put(&bytes)
}

/// Adds an id to a level and writes the node when it is full.
fn add(w: &mut Writing<'_>, levels: &mut Vec<Vec<ObjId>>, level: usize, id: ObjId) -> Result<()> {
    if level == levels.len() {
        levels.push(Vec::new());
    }
    levels[level].push(id);
    if levels[level].len() == FAN {
        let id = node(w, &mut levels[level])?;
        add(w, levels, level + 1, id)?;
    }
    Ok(())
}
