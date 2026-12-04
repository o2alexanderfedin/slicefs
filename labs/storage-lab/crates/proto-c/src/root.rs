//! The two small values.
//!
//! - `Head` has the epoch, the covered position of each log, and the published
//!   head. One swap changes all of them, so an old epoch can publish nothing.
//! - Both values say which packs are durable for sure. A new session trusts
//!   no other pack.
//! - `Doomed` has the packs that a GC is about to remove. A GC swaps it
//!   before it removes a pack, and each new Writer swaps it too. So the
//!   removal of an older session fails, or the new session sees it and does
//!   not count on these packs.

use crate::lower::{PackId, RootKey, Roots};
use crate::pack::{corrupt, id_at, short_hash, u32_at, u64_at};
use lab_facade::{Epoch, ErrorKind, HeadRecord, Result, StoreError, Version};

const HEAD_MAGIC: &[u8; 8] = b"lab-c-h2";
const DOOM_MAGIC: &[u8; 8] = b"lab-c-d2";
/// The tries of an open against other opens.
const TRIES: usize = 16;

pub fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// Pack numbers as ranges. A range has only numbers of packs that were
/// written as a whole before a barrier that gave Ok. A pack that is not in
/// here can be good, but nobody knows.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Ranges(Vec<(u64, u64)>);

/// The most ranges. A pack that drops out is only copied at the next open.
const RANGES: usize = 1024;

impl Ranges {
    pub fn has(&self, n: u64) -> bool {
        let i = self.0.partition_point(|(from, _)| *from <= n);
        i > 0 && n < self.0[i - 1].1
    }

    pub fn add(&mut self, n: u64) {
        if self.has(n) {
            return;
        }
        let i = self.0.partition_point(|(from, _)| *from <= n);
        self.0.insert(i, (n, n + 1));
        if i + 1 < self.0.len() && self.0[i + 1].0 == n + 1 {
            self.0[i].1 = self.0.remove(i + 1).1;
        }
        if i > 0 && self.0[i - 1].1 == n {
            self.0[i - 1].1 = self.0.remove(i).1;
        }
        if self.0.len() > RANGES {
            self.0.remove(0);
        }
    }

    /// Takes the other ranges in.
    pub fn join(&mut self, other: &Ranges) {
        self.0.extend(&other.0);
        self.0.sort_unstable();
        let mut out: Vec<(u64, u64)> = Vec::new();
        for (from, to) in self.0.drain(..) {
            match out.last_mut() {
                Some(l) if from <= l.1 => l.1 = l.1.max(to),
                _ => out.push((from, to)),
            }
        }
        out.drain(..out.len().saturating_sub(RANGES));
        self.0 = out;
    }

    /// Drops the ranges that have no pack any more.
    pub fn keep(&mut self, f: impl Fn(u64, u64) -> bool) {
        self.0.retain(|(from, to)| f(*from, *to));
    }

    fn write(&self, v: &mut Vec<u8>) {
        pairs(&self.0, v);
    }
}

fn pairs(all: &[(u64, u64)], v: &mut Vec<u8>) {
    v.extend_from_slice(&(all.len() as u32).to_le_bytes());
    for (a, b) in all {
        v.extend_from_slice(&a.to_le_bytes());
        v.extend_from_slice(&b.to_le_bytes());
    }
}

/// Reads the parts of a value one after the other.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n).ok_or_else(|| corrupt("root"))?;
        self.0 = b;
        Ok(a)
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64_at(self.take(8)?, 0))
    }

    fn count(&mut self) -> Result<usize> {
        Ok(u32_at(self.take(4)?, 0) as usize)
    }

    fn pairs(&mut self) -> Result<Vec<(u64, u64)>> {
        (0..self.count()?)
            .map(|_| Ok((self.u64()?, self.u64()?)))
            .collect()
    }
}

/// What the head says about the log of one host.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Cover {
    /// The log.
    pub id: u64,
    /// The epoch that wrote this.
    pub epoch: u64,
    /// Records below this position are not replayed.
    pub covered: u64,
    /// But these records are: their append was running at the commit.
    pub open: Vec<u64>,
    /// The epochs that took the log over, and where. Records of an older
    /// epoch after that place do not count.
    pub starts: Vec<(u64, u64)>,
}

/// The value of the root `Head`.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct HeadValue {
    pub epoch: u64,
    /// The epoch and the count of the last commit. A new epoch keeps it, so
    /// a commit with a lost answer can see that it worked.
    pub by: (u64, u64),
    pub logs: Vec<Cover>,
    /// The packs that are durable for sure.
    pub proven: Ranges,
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
    /// What the head says about a log.
    pub fn cover(&self, id: u64) -> Cover {
        let c = self.logs.iter().find(|c| c.id == id).cloned();
        c.unwrap_or(Cover {
            id,
            ..Cover::default()
        })
    }

    pub fn set_cover(&mut self, c: Cover) {
        self.logs.retain(|l| l.id != c.id);
        self.logs.push(c);
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut v = HEAD_MAGIC.to_vec();
        for n in [self.epoch, self.by.0, self.by.1] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&(self.logs.len() as u32).to_le_bytes());
        for c in &self.logs {
            for n in [c.id, c.epoch, c.covered] {
                v.extend_from_slice(&n.to_le_bytes());
            }
            v.extend_from_slice(&(c.open.len() as u32).to_le_bytes());
            for n in &c.open {
                v.extend_from_slice(&n.to_le_bytes());
            }
            pairs(&c.starts, &mut v);
        }
        self.proven.write(&mut v);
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
        let mut p = Parts(open(v, HEAD_MAGIC, 24)?);
        let mut out = HeadValue {
            epoch: p.u64()?,
            by: (p.u64()?, p.u64()?),
            ..HeadValue::default()
        };
        for _ in 0..p.count()? {
            out.logs.push(Cover {
                id: p.u64()?,
                epoch: p.u64()?,
                covered: p.u64()?,
                open: (0..p.count()?).map(|_| p.u64()).collect::<Result<_>>()?,
                starts: p.pairs()?,
            });
        }
        out.proven = Ranges(p.pairs()?);
        if !p.0.is_empty() {
            let number = p.u64()?;
            let root = match p.take(1)?[0] {
                0 => None,
                _ => Some(id_at(p.take(33)?, 0)),
            };
            out.head = Some(HeadRecord {
                number,
                root,
                payload: p.0.to_vec(),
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

/// Decides about a value that changed. True: an earlier try can have worked.
type Other<'a> = dyn Fn(Option<(Vec<u8>, Version)>, bool) -> Result<Version> + 'a;

/// Swaps a value. After an answer that says nothing for sure it reads again.
/// A server that could not decide gives CasConflict too, so a conflict counts
/// only when the value changed. `other` decides then: it gets the value, and
/// if an earlier try of this call can have worked.
fn swap(
    roots: &dyn Roots,
    key: RootKey,
    expected: Option<&Version>,
    new: &[u8],
    other: &Other<'_>,
) -> Result<Version> {
    let mut unsure = false;
    let unknown = |e| StoreError::with(ErrorKind::Ambiguous, "root.swap", e);
    for _ in 1..TRIES {
        match roots.swap(key, expected, new) {
            Err(e) if e.kind == ErrorKind::Ambiguous => unsure = true,
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) if unsure => return Err(unknown(e)),
            r => return r,
        }
        let now = roots.get(key).map_err(|e| match unsure {
            true => unknown(e),
            false => e,
        })?;
        match now {
            Some((v, version)) if v == new => return Ok(version),
            now if now.as_ref().map(|(_, v)| v) != expected => return other(now, unsure),
            _ => {}
        }
    }
    let kind = match unsure {
        true => ErrorKind::Ambiguous,
        false => ErrorKind::Transient,
    };
    err(kind, "root.swap")
}

/// Publishes a head value on top of `old`. True: a newer epoch is on top of
/// the new value.
pub fn publish(
    roots: &dyn Roots,
    expected: &Version,
    old: &HeadValue,
    new: &HeadValue,
) -> Result<(Version, bool)> {
    let passed = std::cell::Cell::new(false);
    let other = |now: Option<(Vec<u8>, Version)>, unsure: bool| {
        if let (Some((v, version)), true) = (now, unsure) {
            let now = HeadValue::from_bytes(&v);
            // The swap can have worked.
            let by = now
                .map_err(|e| StoreError::with(ErrorKind::Ambiguous, "root.swap", e))?
                .by;
            if by == new.by {
                passed.set(true);
                return Ok(version);
            }
            if by != old.by {
                // Somebody committed after that. Nobody can tell.
                return err(ErrorKind::Ambiguous, "root.swap");
            }
        }
        err(ErrorKind::CasConflict, "root.swap")
    };
    let v = swap(
        roots,
        RootKey::Head,
        Some(expected),
        &new.to_bytes(),
        &other,
    )?;
    Ok((v, passed.get()))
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
    /// The packs that are durable for sure. The head can be older than a GC.
    pub proven: Ranges,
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
        let mut p = Parts(open(&v, DOOM_MAGIC, 8)?);
        let epoch = p.u64()?;
        let packs = p.pairs()?;
        let proven = Ranges(p.pairs()?);
        let id = |(num, len): (u64, u64)| PackId { num, len };
        Ok(Doomed {
            version: Some(version),
            packs: packs.into_iter().map(id).collect(),
            proven,
            epoch,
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
    pub fn publish(
        &mut self,
        roots: &dyn Roots,
        ep: Epoch,
        packs: Vec<PackId>,
        proven: Ranges,
    ) -> Result<()> {
        let mut v = DOOM_MAGIC.to_vec();
        v.extend_from_slice(&ep.0.to_le_bytes());
        let list: Vec<(u64, u64)> = packs.iter().map(|p| (p.num, p.len)).collect();
        pairs(&list, &mut v);
        proven.write(&mut v);
        // A newer Writer swaps it beside this one. Or an earlier request of
        // this session came late: then the value is read again.
        let late = std::cell::Cell::new(false);
        let other = |now: Option<(Vec<u8>, Version)>, _| {
            let epoch = now.and_then(|(v, _)| Some(u64_at(open(&v, DOOM_MAGIC, 8).ok()?, 0)));
            late.set(epoch == Some(ep.0));
            err(ErrorKind::CasConflict, "epoch")
        };
        let expected = self.version.as_ref();
        let new = swap(roots, RootKey::Doomed, expected, &seal(v), &other);
        let late = late.get();
        self.unsure = late || matches!(&new, Err(e) if e.kind == ErrorKind::Ambiguous);
        if late {
            return err(ErrorKind::Transient, "root.swap");
        }
        let new = new?;
        self.epoch = ep.0;
        self.version = Some(new);
        self.packs = packs;
        self.proven = proven;
        Ok(())
    }
}

/// A new Writer takes the list over. An older session may swap it at the
/// same time, and then this one reads it again. A newer one may be there
/// first: then this one is the older session.
pub fn take_doomed(roots: &dyn Roots, ep: Epoch) -> Result<Doomed> {
    for _ in 0..TRIES {
        let mut d = Doomed::load(roots)?;
        if d.epoch > ep.0 {
            return err(ErrorKind::CasConflict, "epoch");
        }
        let (packs, proven) = (d.packs.clone(), d.proven.clone());
        match d.publish(roots, ep, packs, proven) {
            Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
            r => return r.map(|()| d),
        }
    }
    err(ErrorKind::Transient, "open")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::ObjId;

    #[test]
    fn head_bytes() {
        let mut v = HeadValue {
            epoch: 3,
            by: (2, 9),
            logs: vec![Cover {
                id: 1,
                epoch: 2,
                covered: 30,
                open: vec![4, 5],
                starts: vec![(1, 0), (2, 8)],
            }],
            proven: Ranges(vec![(1, 5)]),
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

    /// A late request of this session is no newer Writer.
    #[test]
    fn a_late_list_does_not_stop_the_next_one() {
        use lab_facade::{CrashModel, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: std::sync::Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let low = crate::lower::Spaces::new(&world, lab_facade::OpenMode::Writer).unwrap();
        let mut d = take_doomed(&low, Epoch(3)).unwrap();
        let pack = |num| vec![PackId { num, len: 9 }];
        let mut late = Doomed::load(&low).unwrap();
        let none = Ranges::default;
        late.publish(&low, Epoch(3), pack(1), none()).unwrap();
        let e = d.publish(&low, Epoch(3), pack(2), none()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient);
        d.refresh(&low, Epoch(3)).unwrap();
        assert_eq!(d.packs, pack(1));
        d.publish(&low, Epoch(3), pack(2), none()).unwrap();
        // A newer Writer is a conflict.
        take_doomed(&low, Epoch(4)).unwrap();
        let e = d.publish(&low, Epoch(3), pack(5), none()).unwrap_err();
        assert_eq!(e.kind, ErrorKind::CasConflict);
    }

    #[test]
    fn ranges_join() {
        let mut r = Ranges::default();
        for n in [5, 7, 6, 1, 3, 2, 9] {
            r.add(n);
        }
        assert_eq!(r.0, [(1, 4), (5, 8), (9, 10)]);
        let mut other = Ranges(vec![(4, 5), (20, 21)]);
        other.join(&r);
        assert_eq!(other.0, [(1, 8), (9, 10), (20, 21)]);
        assert!(other.has(7) && !other.has(8) && !other.has(0) && other.has(20));
    }
}
