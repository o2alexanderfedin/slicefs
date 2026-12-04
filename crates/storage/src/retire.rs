//! Retire, then purge: how a GC removes packs.
//!
//! The list is the root [`RootKey::Retired`]. Each step is one swap of it.
//!
//! 1. `retire` puts packs on the list with a time. They still can be read.
//! 2. `rescue` takes packs off the list. A writer that found an object in an
//!    old pack calls it before it publishes a root that needs the pack. A pack
//!    that it cannot rescue is gone for that writer.
//! 3. `purge` first marks the packs that are longer than the grace bound on
//!    the list. A marked pack cannot be rescued. Only then it removes them,
//!    and at last it takes them off the list.
//!
//! So a rescue and a purge of one pack never both work, at any clock. The
//! grace bound protects the time between a rescue and the next `retire`, and
//! readers that still use an old root.
//!
//! `claim` fences: after the claim of an epoch each call of an older epoch
//! gives CasConflict.

use crate::{ErrorKind, PackId, Packs, Result, RootKey, Roots, StoreError, Version};
use std::time::Duration;

const MAGIC: &[u8; 8] = b"slfsret1";
/// The bytes of a pack on the list.
const ENTRY: usize = 25;
/// The most packs on the list.
pub const MAX_RETIRED: usize = 32 << 10;
/// The tries of a step against other swaps.
const TRIES: usize = 16;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Entry {
    id: PackId,
    /// When it was retired, in milliseconds.
    at: u64,
    /// The purge of it has begun.
    marked: bool,
}

#[derive(Clone, Default, PartialEq, Debug)]
struct List {
    epoch: u64,
    entries: Vec<Entry>,
}

impl List {
    fn to_bytes(&self) -> Vec<u8> {
        let mut v = MAGIC.to_vec();
        v.extend_from_slice(&self.epoch.to_le_bytes());
        for e in &self.entries {
            for n in [e.id.num, e.id.len, e.at] {
                v.extend_from_slice(&n.to_le_bytes());
            }
            v.push(u8::from(e.marked));
        }
        let c = crc32c::crc32c(&v);
        v.extend_from_slice(&c.to_le_bytes());
        v
    }

    fn from_bytes(v: &[u8]) -> Option<List> {
        let (body, crc) = v.split_last_chunk::<4>()?;
        let rest = body.strip_prefix(MAGIC)?;
        let (epoch, rest) = rest.split_first_chunk::<8>()?;
        if crc32c::crc32c(body).to_le_bytes() != *crc || rest.len() % ENTRY != 0 {
            return None;
        }
        let n = |b: &[u8]| u64::from_le_bytes(b.try_into().expect("8 bytes"));
        let entry = |b: &[u8]| Entry {
            id: PackId {
                num: n(&b[..8]),
                len: n(&b[8..16]),
            },
            at: n(&b[16..24]),
            marked: b[24] != 0,
        };
        Some(List {
            epoch: u64::from_le_bytes(*epoch),
            entries: rest.chunks(ENTRY).map(entry).collect(),
        })
    }
}

/// The packs that a GC removes. Times are milliseconds of a clock that all
/// callers share, for example the Unix time.
pub struct RetireList<'a> {
    roots: &'a dyn Roots,
    epoch: u64,
}

impl<'a> RetireList<'a> {
    /// The list for the writer of `epoch`. CasConflict when a newer epoch has it.
    pub fn claim(roots: &'a dyn Roots, epoch: u64) -> Result<Self> {
        let list = RetireList { roots, epoch };
        list.change(true, |l| {
            l.epoch = epoch;
            Ok(())
        })?;
        Ok(list)
    }

    fn load(&self) -> Result<(List, Option<Version>)> {
        match self.roots.get(RootKey::Retired)? {
            None => Ok((List::default(), None)),
            Some((v, version)) => {
                let l = List::from_bytes(&v);
                let l = l.ok_or_else(|| StoreError::new(ErrorKind::Corrupt, "retire"))?;
                Ok((l, Some(version)))
            }
        }
    }

    /// Changes the list with one swap, and makes it durable. A change with an
    /// unknown outcome is Ambiguous; each step can be made again.
    fn change<T>(&self, claim: bool, f: impl Fn(&mut List) -> Result<T>) -> Result<T> {
        for _ in 0..TRIES {
            let (old, version) = self.load()?;
            if old.epoch > self.epoch || (!claim && old.epoch != self.epoch) {
                return Err(StoreError::with(
                    ErrorKind::CasConflict,
                    "retire",
                    "a newer epoch has the list",
                ));
            }
            let mut new = old.clone();
            let out = f(&mut new)?;
            if new == old && version.is_some() {
                // What this call read must not go away later.
                return self.roots.barrier().map(|()| out);
            }
            match self
                .roots
                .swap(RootKey::Retired, version.as_ref(), &new.to_bytes())
            {
                Ok(_) => return self.roots.barrier().map(|()| out),
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e),
            }
        }
        Err(StoreError::new(ErrorKind::Transient, "retire"))
    }

    /// Puts packs on the list. A pack that is on it keeps its time. Unsupported
    /// when the list gets too long: purge first.
    pub fn retire(&self, ids: &[PackId], now: u64) -> Result<()> {
        self.change(false, |l| {
            for id in ids {
                if !l.entries.iter().any(|e| e.id == *id) {
                    l.entries.push(Entry {
                        id: *id,
                        at: now,
                        marked: false,
                    });
                }
            }
            match l.entries.len() > MAX_RETIRED {
                true => Err(StoreError::unsupported("retire", "the list is too long")),
                false => Ok(()),
            }
        })
    }

    /// Takes packs off the list, and gives those that are lost for the caller
    /// because their purge has begun. A pack that was purged before is not on
    /// the list: the caller knows its packs from the list of packs.
    pub fn rescue(&self, ids: &[PackId]) -> Result<Vec<PackId>> {
        self.change(false, |l| {
            l.entries.retain(|e| e.marked || !ids.contains(&e.id));
            Ok(l.entries
                .iter()
                .map(|e| e.id)
                .filter(|id| ids.contains(id))
                .collect())
        })
    }

    /// Removes the packs that are on the list for `grace` or longer, and those
    /// that an earlier purge left. A time after `now` is not old.
    pub fn purge(&self, packs: &dyn Packs, now: u64, grace: Duration) -> Result<Vec<PackId>> {
        let gone = self.change(false, |l| {
            for e in &mut l.entries {
                let age = now.checked_sub(e.at).map(u128::from);
                e.marked |= age.is_some_and(|a| a >= grace.as_millis());
            }
            let marked = l.entries.iter().filter(|e| e.marked);
            Ok(marked.map(|e| e.id).collect::<Vec<_>>())
        })?;
        if !gone.is_empty() {
            packs.remove(&gone)?;
            self.change(false, |l| {
                l.entries.retain(|e| !gone.contains(&e.id));
                Ok(())
            })?;
        }
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::{MemStore, Op};

    const MS: Duration = Duration::from_millis(1);

    fn id(num: u64) -> PackId {
        PackId { num, len: 1 }
    }

    fn store(n: u64) -> MemStore {
        let m = MemStore::new().unwrap();
        for i in 1..=n {
            m.write(id(i), b"x").unwrap();
        }
        m
    }

    fn there(m: &MemStore) -> Vec<u64> {
        let mut out = Vec::new();
        m.each(&mut |id, _| {
            out.push(id.num);
            Ok(())
        })
        .unwrap();
        out
    }

    #[test]
    fn nothing_goes_before_the_grace_bound() {
        let m = store(2);
        let l = RetireList::claim(&m, 1).unwrap();
        l.retire(&[id(1)], 100).unwrap();
        // A later retire does not move the time.
        l.retire(&[id(1), id(2)], 105).unwrap();
        for now in [0, 99, 100, 109] {
            assert_eq!(l.purge(&m, now, 10 * MS).unwrap(), [], "{now}");
        }
        assert_eq!(there(&m), [1, 2]);
        assert_eq!(l.purge(&m, 110, 10 * MS).unwrap(), [id(1)]);
        assert_eq!(there(&m), [2]);
        assert_eq!(l.purge(&m, 115, 10 * MS).unwrap(), [id(2)]);
        assert_eq!(l.load().unwrap().0.entries, []);
    }

    #[test]
    fn a_rescued_pack_stays_and_a_marked_one_cannot_be_rescued() {
        let m = store(2);
        let l = RetireList::claim(&m, 1).unwrap();
        l.retire(&[id(1), id(2)], 0).unwrap();
        assert_eq!(l.rescue(&[id(1)]).unwrap(), []);
        // The purge dies after the mark and before the removal.
        m.fail(Op::Remove, ErrorKind::Io, false);
        l.purge(&m, 100, MS).unwrap_err();
        assert_eq!(there(&m), [1, 2]);
        assert_eq!(l.rescue(&[id(1), id(2)]).unwrap(), [id(2)]);
        // The next purge goes on, at any time.
        assert_eq!(l.purge(&m, 0, 100 * MS).unwrap(), [id(2)]);
        assert_eq!(there(&m), [1]);
    }

    /// Roots where a rescue comes between the load and the swap of a purge.
    struct Between<'a>(&'a MemStore, std::sync::atomic::AtomicBool);

    impl Roots for Between<'_> {
        fn get(&self, key: RootKey) -> Result<Option<(Vec<u8>, Version)>> {
            let got = self.0.get(key);
            if self.1.swap(false, std::sync::atomic::Ordering::SeqCst) {
                let l = RetireList {
                    roots: self.0,
                    epoch: 1,
                };
                assert_eq!(l.rescue(&[id(1)]).unwrap(), []);
            }
            got
        }
        fn swap(&self, k: RootKey, e: Option<&Version>, v: &[u8]) -> Result<Version> {
            self.0.swap(k, e, v)
        }
        fn barrier(&self) -> Result<()> {
            Roots::barrier(self.0)
        }
    }

    #[test]
    fn a_purge_never_removes_a_pack_that_was_rescued_under_it() {
        let m = store(2);
        let l = RetireList::claim(&m, 1).unwrap();
        l.retire(&[id(1), id(2)], 0).unwrap();
        let roots = Between(&m, true.into());
        let l = RetireList {
            roots: &roots,
            epoch: 1,
        };
        assert_eq!(l.purge(&m, 100, MS).unwrap(), [id(2)]);
        assert_eq!(there(&m), [1]);
    }

    #[test]
    fn a_crash_before_the_mark_is_durable_cannot_lose_a_rescued_pack() {
        let m = store(1);
        Packs::barrier(&m).unwrap();
        let l = RetireList::claim(&m, 1).unwrap();
        l.retire(&[id(1)], 0).unwrap();
        m.fail(Op::RootBarrier, ErrorKind::Io, false);
        l.purge(&m, 100, MS).unwrap_err();
        // The mark was not durable, so the pack must still be there.
        assert_eq!(there(&m), [1]);
        m.crash(false);
        let l = RetireList::claim(&m, 2).unwrap();
        assert_eq!(l.rescue(&[id(1)]).unwrap(), []);
        assert_eq!(there(&m), [1]);
    }

    #[test]
    fn an_old_epoch_changes_nothing() {
        let m = store(1);
        let old = RetireList::claim(&m, 1).unwrap();
        old.retire(&[id(1)], 0).unwrap();
        let new = RetireList::claim(&m, 2).unwrap();
        for e in [
            old.retire(&[id(1)], 0).err(),
            old.rescue(&[id(1)]).err(),
            old.purge(&m, 9, MS).err(),
            RetireList::claim(&m, 1).err(),
        ] {
            assert_eq!(e.unwrap().kind, ErrorKind::CasConflict);
        }
        assert_eq!(there(&m), [1]);
        // The new one takes the list over, also a second time.
        RetireList::claim(&m, 2).unwrap();
        assert_eq!(new.purge(&m, 9, MS).unwrap(), [id(1)]);
    }

    #[test]
    fn swaps_of_others_and_unknown_outcomes() {
        let m = store(1);
        let l = RetireList::claim(&m, 1).unwrap();
        m.fail(Op::Swap, ErrorKind::CasConflict, false);
        l.retire(&[id(1)], 0).unwrap();
        m.fail(Op::Swap, ErrorKind::Ambiguous, true);
        let e = l.rescue(&[id(1)]).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Ambiguous);
        assert_eq!(l.rescue(&[id(1)]).unwrap(), []);
        for _ in 0..TRIES {
            m.fail(Op::Swap, ErrorKind::CasConflict, false);
        }
        let e = l.retire(&[id(1)], 0).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Transient);
    }

    #[test]
    fn the_list_has_a_limit_and_a_check_sum() {
        let m = store(0);
        let l = RetireList::claim(&m, 1).unwrap();
        let many: Vec<PackId> = (0..=MAX_RETIRED as u64).map(id).collect();
        let some = &many[..3];
        l.retire(some, 7).unwrap();
        assert_eq!(l.load().unwrap().0.entries.len(), 3);
        let full = List {
            epoch: 1,
            entries: many
                .iter()
                .map(|id| Entry {
                    id: *id,
                    at: 0,
                    marked: true,
                })
                .collect(),
        };
        let v = m.get(RootKey::Retired).unwrap().unwrap().1;
        let v = m
            .swap(RootKey::Retired, Some(&v), &full.to_bytes())
            .unwrap();
        let e = l.retire(&[id(u64::MAX)], 0).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Unsupported);
        let mut bad = full.to_bytes();
        bad[20] ^= 1;
        m.swap(RootKey::Retired, Some(&v), &bad).unwrap();
        assert_eq!(l.rescue(&[]).unwrap_err().kind, ErrorKind::Corrupt);
    }
}
