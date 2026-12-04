//! An in-memory backend with fault switches, for tests.
//!
//! Names and states are in RAM. The bytes of packs are in one file with no
//! name, so a large pack takes no RAM here either.
//!
//! | Fault | Switch |
//! |---|---|
//! | torn write | [`MemStore::crash`] with `torn` |
//! | failed sync | [`MemStore::fail`] on a barrier or a sync, not applied |
//! | lost answer | [`MemStore::fail`] with Ambiguous, applied |
//! | CAS conflict | [`MemStore::fail`] on a swap with CasConflict, not applied |
//! | unsynced data is dropped | [`MemStore::crash`] |

use crate::error::io_err;
use crate::scratch::unnamed;
use crate::{
    check_write, ErrorKind, Journal, Lsn, PackId, PackLimits, Packs, PartWriter, Result, RootKey,
    Roots, StoreError, Version, MAX_ROOT,
};
use std::collections::{BTreeMap, VecDeque};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::Mutex;

const LIMITS: PackLimits = PackLimits {
    max_write: 64 << 20,
    min_part: 1,
    max_parts: 10_000,
    durable_on_return: false,
};

/// The calls that can fail on demand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Write,
    Begin,
    Part,
    Finish,
    Abort,
    AbortBelow,
    Read,
    Remove,
    Each,
    PackBarrier,
    Get,
    Swap,
    RootBarrier,
    Append,
    JournalSync,
    JournalRead,
    DropBefore,
}

/// What a crash does with a thing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sync {
    /// No sync came after it.
    Dirty,
    /// A failed sync dropped it. No later sync makes it durable.
    Lost,
    Durable,
}

impl Sync {
    fn synced(&mut self, ok: bool) {
        if *self == Sync::Dirty {
            *self = if ok { Sync::Durable } else { Sync::Lost };
        }
    }
}

/// The places of bytes in the file.
type Extents = Vec<(u64, u64)>;

struct Pack {
    extents: Extents,
    sync: Sync,
}

struct Root {
    now: Option<(Vec<u8>, u64)>,
    durable: Option<(Vec<u8>, u64)>,
    sync: Sync,
}

struct Upload {
    id: PackId,
    extents: Extents,
}

#[derive(Default)]
struct State {
    faults: VecDeque<(Op, ErrorKind, bool)>,
    /// The end of the file.
    end: u64,
    /// The last number that was given for an upload or a version.
    count: u64,
    packs: BTreeMap<PackId, Pack>,
    uploads: BTreeMap<u64, Upload>,
    roots: BTreeMap<RootKey, Root>,
    log: VecDeque<(u64, Vec<u8>, Sync)>,
    floor: u64,
    next: u64,
}

impl State {
    fn count(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// Ends a barrier or a sync.
    fn sync(&mut self, op: Op, ok: bool) {
        match op {
            Op::PackBarrier => self.packs.values_mut().for_each(|p| p.sync.synced(ok)),
            Op::RootBarrier => {
                for r in self.roots.values_mut() {
                    r.sync.synced(ok);
                    if r.sync == Sync::Durable {
                        r.durable = r.now.clone();
                    }
                }
            }
            Op::JournalSync => self.log.iter_mut().for_each(|r| r.2.synced(ok)),
            _ => {}
        }
    }
}

/// The backend. It is [`Packs`], [`Roots`] and [`Journal`].
pub struct MemStore {
    payload: File,
    state: Mutex<State>,
}

impl MemStore {
    /// An empty store.
    pub fn new() -> Result<Self> {
        Ok(MemStore {
            payload: unnamed(&std::env::temp_dir()).map_err(io_err("new"))?,
            state: Mutex::default(),
        })
    }

    /// The next call of `op` gives an error of `kind`. `applied`: its work is
    /// done all the same. A barrier or a sync that is not applied loses the
    /// data that it should have made durable. Faults of one op queue up.
    pub fn fail(&self, op: Op, kind: ErrorKind, applied: bool) {
        let mut s = self.state.lock().unwrap();
        s.faults.push_back((op, kind, applied));
    }

    /// Drops everything that is not durable. `torn`: packs that are not
    /// durable keep the first half of their bytes.
    pub fn crash(&self, torn: bool) {
        let mut s = self.state.lock().unwrap();
        s.packs.retain(|_, p| {
            if p.sync == Sync::Durable {
                return true;
            }
            let mut left = p.extents.iter().map(|e| e.1).sum::<u64>() / 2;
            for e in &mut p.extents {
                e.1 = e.1.min(left);
                left -= e.1;
            }
            p.sync = Sync::Durable;
            torn
        });
        for r in s.roots.values_mut() {
            r.now = r.durable.clone();
            r.sync = Sync::Durable;
        }
        // A file is cut at the first record that is not right.
        if let Some(i) = s.log.iter().position(|r| r.2 != Sync::Durable) {
            s.next = s.log[i].0;
            s.log.truncate(i);
        }
    }

    /// Runs a call with its fault, if there is one.
    fn run<T>(
        &self,
        op: Op,
        name: &'static str,
        f: impl FnOnce(&mut State) -> Result<T>,
    ) -> Result<T> {
        let mut s = self.state.lock().unwrap();
        let fault = s.faults.iter().position(|(o, ..)| *o == op);
        match fault.and_then(|i| s.faults.remove(i)) {
            None => f(&mut s),
            Some((_, kind, true)) => {
                f(&mut s)?;
                Err(StoreError::with(kind, name, "the test says so"))
            }
            Some((_, kind, false)) => {
                s.sync(op, false);
                Err(StoreError::with(kind, name, "the test says so"))
            }
        }
    }

    fn store(&self, s: &mut State, op: &'static str, data: &[u8]) -> Result<(u64, u64)> {
        self.payload.write_all_at(data, s.end).map_err(io_err(op))?;
        s.end += data.len() as u64;
        Ok((s.end - data.len() as u64, data.len() as u64))
    }
}

fn add(s: &mut State, op: &'static str, id: PackId, extents: Extents) -> Result<()> {
    if s.packs.contains_key(&id) {
        return Err(StoreError::new(ErrorKind::AlreadyExists, op));
    }
    let sync = Sync::Dirty;
    s.packs.insert(id, Pack { extents, sync });
    Ok(())
}

fn upload(w: &PartWriter) -> u64 {
    w.upload.parse().expect("an upload of this backend")
}

impl Packs for MemStore {
    fn limits(&self) -> PackLimits {
        LIMITS
    }

    fn write(&self, id: PackId, data: &[u8]) -> Result<()> {
        check_write(&LIMITS, id, data)?;
        self.run(Op::Write, "write", |s| {
            let e = self.store(s, "write", data)?;
            add(s, "write", id, vec![e])
        })
    }

    fn begin(&self, id: PackId) -> Result<PartWriter> {
        let mut w = PartWriter::start(id, String::new())?;
        self.run(Op::Begin, "begin", |s| {
            let n = s.count();
            let extents = Vec::new();
            s.uploads.insert(n, Upload { id, extents });
            w.upload = n.to_string();
            Ok(w)
        })
    }

    fn part(&self, w: &mut PartWriter, data: &[u8]) -> Result<()> {
        let number = w.next(&LIMITS, data.len())? as usize;
        self.run(Op::Part, "part", |s| {
            let e = self.store(s, "part", data)?;
            let u = s.uploads.get_mut(&upload(w));
            let u = u.ok_or_else(|| StoreError::new(ErrorKind::NotFound, "part"))?;
            // The answer to this part can have been lost before.
            u.extents.truncate(number - 1);
            u.extents.push(e);
            Ok(())
        })?;
        w.stored(String::new(), data.len());
        Ok(())
    }

    fn finish(&self, w: &PartWriter) -> Result<()> {
        w.check_finish()?;
        self.run(Op::Finish, "finish", |s| {
            let n = upload(w);
            let u = s.uploads.get(&n);
            let u = u.ok_or_else(|| StoreError::new(ErrorKind::NotFound, "finish"))?;
            let extents = u.extents[..w.tags.len()].to_vec();
            add(s, "finish", w.id, extents)?;
            s.uploads.remove(&n);
            Ok(())
        })
    }

    fn abort(&self, w: &PartWriter) -> Result<()> {
        self.run(Op::Abort, "abort", |s| {
            s.uploads.remove(&upload(w));
            Ok(())
        })
    }

    fn abort_below(&self, epoch: u64) -> Result<()> {
        self.run(Op::AbortBelow, "abort_below", |s| {
            s.uploads.retain(|_, u| u.id.epoch() >= epoch);
            Ok(())
        })
    }

    fn read(&self, id: PackId, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let extents = self.run(Op::Read, op, |s| match s.packs.get(&id) {
            Some(p) => Ok(p.extents.clone()),
            None => Err(StoreError::new(ErrorKind::NotFound, op)),
        })?;
        let (mut skip, mut n) = (off, 0);
        for (at, len) in extents {
            let k = len.saturating_sub(skip).min((buf.len() - n) as u64) as usize;
            self.payload
                .read_exact_at(&mut buf[n..n + k], at + skip.min(len))
                .map_err(io_err(op))?;
            n += k;
            skip = skip.saturating_sub(len);
        }
        Ok(n)
    }

    fn remove(&self, ids: &[PackId]) -> Result<()> {
        self.run(Op::Remove, "remove", |s| {
            s.packs.retain(|id, _| !ids.contains(id));
            Ok(())
        })
    }

    fn each(&self, f: &mut dyn FnMut(PackId, u64) -> Result<()>) -> Result<()> {
        // `f` can call the store.
        let all = self.run(Op::Each, "each", |s| {
            let len = |p: &Pack| p.extents.iter().map(|e| e.1).sum();
            Ok(s.packs
                .iter()
                .map(|(id, p)| (*id, len(p)))
                .collect::<Vec<_>>())
        })?;
        all.into_iter().try_for_each(|(id, len)| f(id, len))
    }

    fn barrier(&self) -> Result<()> {
        self.run(Op::PackBarrier, "barrier", |s| {
            if s.packs.values().any(|p| p.sync == Sync::Lost) {
                let why = "an earlier sync failed";
                return Err(StoreError::with(ErrorKind::Io, "barrier", why));
            }
            s.sync(Op::PackBarrier, true);
            Ok(())
        })
    }
}

impl Roots for MemStore {
    fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
        self.run(Op::Get, "get", |s| {
            let now = s.roots.get(&key).and_then(|r| r.now.clone());
            Ok(now.map(|(v, n)| (v, Version(n.to_le_bytes().to_vec()))))
        })
    }

    fn swap(&self, key: RootKey, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        if new.len() > MAX_ROOT {
            return Err(StoreError::unsupported("swap", "the value is too long"));
        }
        self.run(Op::Swap, "swap", |s| {
            let n = s.count();
            let r = s.roots.entry(key).or_insert(Root {
                now: None,
                durable: None,
                sync: Sync::Durable,
            });
            let now = r.now.as_ref().map(|(_, n)| n.to_le_bytes().to_vec());
            if now.as_ref() != expected.map(|v| &v.0) {
                return Err(StoreError::new(ErrorKind::CasConflict, "swap"));
            }
            r.now = Some((new.to_vec(), n));
            r.sync = match r.sync {
                Sync::Lost => Sync::Lost,
                _ => Sync::Dirty,
            };
            Ok(Version(n.to_le_bytes().to_vec()))
        })
    }

    fn barrier(&self) -> Result<()> {
        self.run(Op::RootBarrier, "barrier", |s| {
            if s.roots.values().any(|r| r.sync == Sync::Lost) {
                let why = "an earlier sync failed";
                return Err(StoreError::with(ErrorKind::Io, "barrier", why));
            }
            s.sync(Op::RootBarrier, true);
            Ok(())
        })
    }
}

impl Journal for MemStore {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        self.run(Op::Append, "append", |s| {
            journal_good(s, "append")?;
            let lsn = s.next;
            s.log.push_back((lsn, rec.to_vec(), Sync::Dirty));
            s.next += 1;
            Ok(Lsn(lsn))
        })
    }

    fn sync(&self) -> Result<()> {
        self.run(Op::JournalSync, "sync", |s| {
            journal_good(s, "sync")?;
            s.sync(Op::JournalSync, true);
            Ok(())
        })
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        // `f` can call the journal.
        let all = self.run(Op::JournalRead, "journal.read", |s| {
            let from = s.log.iter().filter(|r| r.0 >= from.0);
            Ok(from.map(|r| (r.0, r.1.clone())).collect::<Vec<_>>())
        })?;
        for (lsn, rec) in all {
            if !f(Lsn(lsn), &rec)? {
                break;
            }
        }
        Ok(())
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        self.run(Op::DropBefore, "drop_before", |s| {
            journal_good(s, "drop_before")?;
            s.log.retain(|r| r.0 >= l.0);
            s.floor = s.floor.max(l.0);
            s.next = s.next.max(s.floor);
            // The new file is synced.
            s.sync(Op::JournalSync, true);
            Ok(())
        })
    }
}

fn journal_good(s: &State, op: &'static str) -> Result<()> {
    match s.log.iter().any(|r| r.2 == Sync::Lost) {
        true => Err(StoreError::with(
            ErrorKind::Io,
            op,
            "an earlier sync failed",
        )),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Journal, Packs, Roots};

    fn id(num: u64) -> PackId {
        PackId { num, len: 4 }
    }

    fn list(m: &MemStore) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        m.each(&mut |id, len| {
            out.push((id.num, len));
            Ok(())
        })
        .unwrap();
        out
    }

    fn records(m: &MemStore) -> Vec<u64> {
        let mut out = Vec::new();
        Journal::read(m, Lsn(0), &mut |l, _| {
            out.push(l.0);
            Ok(true)
        })
        .unwrap();
        out
    }

    #[test]
    fn a_crash_drops_what_is_not_synced() {
        let m = MemStore::new().unwrap();
        m.write(id(1), b"aaaa").unwrap();
        let v = m.swap(RootKey::Head, None, b"1").unwrap();
        m.append(b"1").unwrap();
        Packs::barrier(&m).unwrap();
        Roots::barrier(&m).unwrap();
        Journal::sync(&m).unwrap();
        m.write(id(2), b"bbbb").unwrap();
        m.swap(RootKey::Head, Some(&v), b"2").unwrap();
        m.append(b"2").unwrap();
        m.crash(false);
        assert_eq!(list(&m), [(1, 4)]);
        assert_eq!(m.get(RootKey::Head).unwrap(), Some((b"1".to_vec(), v)));
        assert_eq!(records(&m), [0]);
        assert_eq!(m.append(b"3").unwrap(), Lsn(1));
    }

    #[test]
    fn a_torn_pack_is_shorter_than_its_id_says() {
        let m = MemStore::new().unwrap();
        m.write(id(1), b"abcd").unwrap();
        let mut w = m.begin(PackId { num: 2, len: 0 }).unwrap();
        m.part(&mut w, b"abcd").unwrap();
        m.part(&mut w, b"efgh").unwrap();
        m.finish(&w).unwrap();
        m.crash(true);
        assert_eq!(list(&m), [(1, 2), (2, 4)]);
        let mut b = [0; 8];
        assert_eq!(Packs::read(&m, id(1), 0, &mut b).unwrap(), 2);
        assert_eq!(&b[..2], b"ab");
    }

    #[test]
    fn a_failed_sync_loses_the_data_also_when_a_later_one_is_asked_for() {
        let m = MemStore::new().unwrap();
        m.write(id(1), b"aaaa").unwrap();
        m.swap(RootKey::Head, None, b"1").unwrap();
        m.append(b"1").unwrap();
        m.fail(Op::PackBarrier, ErrorKind::Io, false);
        m.fail(Op::RootBarrier, ErrorKind::Io, false);
        m.fail(Op::JournalSync, ErrorKind::Io, false);
        Packs::barrier(&m).unwrap_err();
        Roots::barrier(&m).unwrap_err();
        Journal::sync(&m).unwrap_err();
        // The bytes are visible, but no later sync says Ok.
        assert_eq!(list(&m).len(), 1);
        Packs::barrier(&m).unwrap_err();
        let (_, v) = m.get(RootKey::Head).unwrap().unwrap();
        m.swap(RootKey::Head, Some(&v), b"2").unwrap();
        Roots::barrier(&m).unwrap_err();
        Journal::sync(&m).unwrap_err();
        m.append(b"2").unwrap_err();
        m.drop_before(Lsn(1)).unwrap_err();
        m.crash(false);
        assert_eq!(list(&m), []);
        assert_eq!(m.get(RootKey::Head).unwrap(), None);
        assert_eq!(records(&m), []);
        // A crash ends the bad state.
        m.append(b"3").unwrap();
        Journal::sync(&m).unwrap();
        Packs::barrier(&m).unwrap();
        Roots::barrier(&m).unwrap();
    }

    #[test]
    fn a_lost_answer_leaves_the_work_done() {
        let m = MemStore::new().unwrap();
        m.fail(Op::Write, ErrorKind::Ambiguous, true);
        assert_eq!(
            m.write(id(1), b"aaaa").unwrap_err().kind,
            ErrorKind::Ambiguous
        );
        assert_eq!(list(&m).len(), 1);
        m.fail(Op::Swap, ErrorKind::Ambiguous, true);
        let e = m.swap(RootKey::Head, None, b"1").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Ambiguous);
        assert!(m.get(RootKey::Head).unwrap().is_some());
        // The same part again is the same pack.
        let mut w = m.begin(PackId { num: 2, len: 0 }).unwrap();
        m.fail(Op::Part, ErrorKind::Ambiguous, true);
        m.part(&mut w, b"abcd").unwrap_err();
        m.part(&mut w, b"abcd").unwrap();
        m.finish(&w).unwrap();
        assert_eq!(list(&m), [(1, 4), (2, 4)]);
        assert_eq!(m.finish(&w).unwrap_err().kind, ErrorKind::NotFound);
    }

    #[test]
    fn a_conflict_on_demand_changes_nothing() {
        let m = MemStore::new().unwrap();
        m.fail(Op::Swap, ErrorKind::CasConflict, false);
        let e = m.swap(RootKey::Head, None, b"1").unwrap_err();
        assert_eq!(e.kind, ErrorKind::CasConflict);
        assert!(m.get(RootKey::Head).unwrap().is_none());
    }
}
