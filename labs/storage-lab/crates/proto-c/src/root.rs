//! The two small values and the owner file.
//!
//! - `Head` has the epoch, the covered log position and the published head.
//!   One swap changes all of them, so an old epoch can publish nothing.
//! - `Doomed` has the packs that a GC is about to remove. A GC swaps it
//!   before it removes a pack, and each new Writer swaps it too. So the
//!   removal of an older session fails, or the new session sees it and does
//!   not count on these packs.
//! - The scratch file `owner` has the epoch that may append to the journal.
//!   The journal is of one host, so a check of it needs no remote request.

use crate::lower::{PackId, RootKey, Roots, Scratch};
use crate::pack::{corrupt, id_at, short_hash, u32_at, u64_at};
use lab_facade::{Epoch, ErrorKind, HeadRecord, Result, StoreError, Version};

const HEAD_MAGIC: &[u8; 8] = b"lab-c-h1";
const DOOM_MAGIC: &[u8; 8] = b"lab-c-d1";
pub const OWNER: &str = "owner";
/// The tries of an open against other opens.
const TRIES: usize = 16;

pub fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// The value of the root `Head`.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct HeadValue {
    pub epoch: u64,
    /// Log records below this position are not replayed.
    pub covered: u64,
    /// Counts the commits of one epoch, so each value is written once.
    pub seq: u64,
    pub head: Option<HeadRecord>,
}

/// Adds a hash.
fn seal(mut v: Vec<u8>) -> Vec<u8> {
    let h = short_hash(&v);
    v.extend_from_slice(&h);
    v
}

/// The bytes after the magic, when the hash is right.
fn open<'a>(v: &'a [u8], magic: &[u8], least: usize) -> Result<&'a [u8]> {
    let bad = || corrupt("root");
    let (body, hash) = v.split_last_chunk::<16>().ok_or_else(bad)?;
    let body = body.strip_prefix(magic).ok_or_else(bad)?;
    if short_hash(&v[..v.len() - 16]) != *hash || body.len() < least {
        return Err(bad());
    }
    Ok(body)
}

impl HeadValue {
    fn to_bytes(&self) -> Vec<u8> {
        let mut v = HEAD_MAGIC.to_vec();
        for n in [self.epoch, self.covered, self.seq] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        if let Some(h) = &self.head {
            v.extend_from_slice(&h.number.to_le_bytes());
            v.push(u8::from(h.root.is_some()));
            if let Some(id) = &h.root {
                v.extend_from_slice(&id.0);
            }
            v.extend_from_slice(&h.payload);
        }
        seal(v)
    }

    fn from_bytes(v: &[u8]) -> Result<Self> {
        let b = open(v, HEAD_MAGIC, 24)?;
        let mut out = HeadValue {
            epoch: u64_at(b, 0),
            covered: u64_at(b, 8),
            seq: u64_at(b, 16),
            head: None,
        };
        let rest = &b[24..];
        if rest.len() >= 9 {
            let with_root = rest[8] == 1;
            let payload = if with_root { 9 + 33 } else { 9 };
            if rest.len() < payload {
                return Err(corrupt("root"));
            }
            out.head = Some(HeadRecord {
                number: u64_at(rest, 0),
                root: with_root.then(|| id_at(rest, 9)),
                payload: rest[payload..].to_vec(),
            });
        }
        Ok(out)
    }
}

/// Reads the head value.
pub fn load(roots: &dyn Roots) -> Result<Option<(HeadValue, Version)>> {
    match roots.get(RootKey::Head)? {
        Some((v, version)) => Ok(Some((HeadValue::from_bytes(&v)?, version))),
        None => Ok(None),
    }
}

/// CasConflict when the epoch is not the newest one.
pub fn check(roots: &dyn Roots, ep: Epoch) -> Result<(HeadValue, Version)> {
    match load(roots)? {
        Some((v, version)) if v.epoch == ep.0 => Ok((v, version)),
        _ => err(ErrorKind::CasConflict, "epoch"),
    }
}

/// Swaps a value that nobody else can write. After Ambiguous it reads again,
/// so the answer is certain when a read works.
fn swap(
    roots: &dyn Roots,
    key: RootKey,
    expected: Option<&Version>,
    new: &[u8],
) -> Result<Version> {
    for _ in 1..TRIES {
        match roots.swap(key, expected, new) {
            Err(e) if e.kind == ErrorKind::Ambiguous => {}
            r => return r,
        }
        let now = roots.get(key).map_err(|e| {
            // The read failed, so the outcome is still unknown.
            StoreError::with(ErrorKind::Ambiguous, "root.swap", e)
        })?;
        match now {
            Some((v, version)) if v == new => return Ok(version),
            now if now.as_ref().map(|(_, v)| v) != expected => {
                return err(ErrorKind::CasConflict, "root.swap");
            }
            _ => {}
        }
    }
    err(ErrorKind::Ambiguous, "root.swap")
}

/// Publishes a head value.
pub fn publish(roots: &dyn Roots, expected: &Version, new: &HeadValue) -> Result<Version> {
    swap(roots, RootKey::Head, Some(expected), &new.to_bytes())
}

/// Starts a new epoch. The caller makes it durable.
pub fn take_epoch(roots: &dyn Roots) -> Result<HeadValue> {
    for _ in 0..TRIES {
        let now = load(roots)?;
        let (mut v, version) = match now {
            Some((v, version)) => (v, Some(version)),
            None => (HeadValue::default(), None),
        };
        v.epoch += 1;
        v.seq = 0;
        match roots.swap(RootKey::Head, version.as_ref(), &v.to_bytes()) {
            Ok(_) => return Ok(v),
            // Two sessions can write the same bytes here. So after Ambiguous
            // this one takes one more epoch.
            Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
            Err(e) => return Err(e),
        }
    }
    err(ErrorKind::Transient, "open")
}

/// The packs that a GC removes, with the version of the value.
#[derive(Default)]
pub struct Doomed {
    pub version: Option<Version>,
    pub packs: Vec<PackId>,
    /// The epoch that wrote the value.
    epoch: u64,
    /// The last swap has an unknown outcome.
    unsure: bool,
}

impl Doomed {
    pub fn load(roots: &dyn Roots) -> Result<Self> {
        let Some((v, version)) = roots.get(RootKey::Doomed)? else {
            return Ok(Doomed::default());
        };
        let b = open(&v, DOOM_MAGIC, 12)?;
        let list = b[12..].as_chunks::<16>().0;
        if list.len() != u32_at(b, 8) as usize {
            return Err(corrupt("root"));
        }
        let id = |p: &[u8; 16]| PackId {
            num: u64_at(p, 0),
            len: u64_at(p, 8),
        };
        Ok(Doomed {
            version: Some(version),
            packs: list.iter().map(id).collect(),
            epoch: u64_at(b, 0),
            unsure: false,
        })
    }

    /// After a swap with an unknown outcome this reads the value again. The
    /// value of a newer epoch gives CasConflict.
    pub fn refresh(&mut self, roots: &dyn Roots, ep: Epoch) -> Result<()> {
        if !self.unsure {
            return Ok(());
        }
        let now = Doomed::load(roots)?;
        if now.epoch != ep.0 {
            return err(ErrorKind::CasConflict, "epoch");
        }
        *self = now;
        Ok(())
    }

    /// Publishes a list. An epoch that a newer Writer came after gets
    /// CasConflict.
    pub fn publish(&mut self, roots: &dyn Roots, ep: Epoch, packs: Vec<PackId>) -> Result<()> {
        let mut v = DOOM_MAGIC.to_vec();
        v.extend_from_slice(&ep.0.to_le_bytes());
        v.extend_from_slice(&(packs.len() as u32).to_le_bytes());
        for p in &packs {
            v.extend_from_slice(&p.num.to_le_bytes());
            v.extend_from_slice(&p.len.to_le_bytes());
        }
        let new = swap(roots, RootKey::Doomed, self.version.as_ref(), &seal(v));
        self.unsure = matches!(&new, Err(e) if e.kind == ErrorKind::Ambiguous);
        let new = new?;
        self.epoch = ep.0;
        self.version = Some(new);
        self.packs = packs;
        Ok(())
    }
}

/// A new Writer takes the list over. An older session may swap it at the
/// same time, and then this one reads it again.
pub fn take_doomed(roots: &dyn Roots, ep: Epoch) -> Result<Doomed> {
    for _ in 0..TRIES {
        let mut d = Doomed::load(roots)?;
        let packs = d.packs.clone();
        match d.publish(roots, ep, packs) {
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            r => return r.map(|()| d),
        }
    }
    err(ErrorKind::Transient, "open")
}

/// Makes this epoch the owner of the journal.
pub fn take_journal(scratch: &dyn Scratch, ep: Epoch) -> Result<()> {
    match scratch.create(OWNER) {
        Err(e) if e.kind != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let mut v = ep.0.to_le_bytes().to_vec();
    v.extend_from_slice(&short_hash(&ep.0.to_le_bytes()));
    scratch.write(OWNER, 0, &v)
}

/// CasConflict when another epoch owns the journal.
pub fn check_journal(scratch: &dyn Scratch, ep: Epoch) -> Result<()> {
    let mut v = [0; 24];
    match scratch.read(OWNER, 0, &mut v) {
        Err(e) if e.kind == ErrorKind::NotFound => return err(ErrorKind::CasConflict, "epoch"),
        r => r?,
    }
    if short_hash(&v[..8]) != v[8..] {
        return Err(corrupt("owner"));
    }
    if u64_at(&v, 0) != ep.0 {
        return err(ErrorKind::CasConflict, "epoch");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::ObjId;

    #[test]
    fn head_bytes() {
        let mut v = HeadValue {
            epoch: 3,
            covered: 9,
            seq: 1,
            head: None,
        };
        for root in [None, Some(ObjId::of(b"root"))] {
            assert_eq!(HeadValue::from_bytes(&v.to_bytes()).unwrap(), v);
            v.head = Some(HeadRecord {
                number: 5,
                root,
                payload: b"more".to_vec(),
            });
        }
        let good = v.to_bytes();
        assert_eq!(HeadValue::from_bytes(&good).unwrap(), v);
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0xff;
            assert!(HeadValue::from_bytes(&bad).is_err());
            assert!(HeadValue::from_bytes(&good[..i]).is_err());
        }
    }
}
