//! The small values of the protocol, and their bytes.

use crate::error::{Result, corrupt};
use crate::liveness::Alive;
use crate::pack::{ID, id_at, short_hash, u64_at};
use object_core::ObjectId;
use storage::{PACK_KEY, PackKey, PackName, SnapName, WriterId};

const TAG: &[u8; 8] = b"slfstag1";
const DEAD: &[u8; 8] = b"slfsdead";
const LEASE: &[u8; 8] = b"slfslse2";
const BRANCH: &[u8; 8] = b"slfsbrn2";
const GC: &[u8; 8] = b"slfsgc01";
const MOVED: &[u8; 8] = b"slfsmov1";
/// The commits that a branch remembers.
pub const MARKS: usize = 16;
/// The bytes of a tombstone. Each other value of a tag or a branch is longer.
pub const TOMBSTONE: u64 = 24;

/// What a tag or a branch points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// Random: no two commits have the same.
    pub mark: u128,
    /// The count of the commits of a branch, from 1. 1 for a tag.
    pub number: u64,
    pub root: ObjectId,
    /// How to read the root, for the walk of the collector.
    pub kind: u8,
    /// Bytes of the caller.
    pub note: Vec<u8>,
    /// The journal of the writer, and the position that the commit covers.
    pub cover: Option<(u128, u64)>,
    /// The snapshot metadata object of the commit (D-09, D-17): its key and
    /// its length. Only a tag, a seed and an explicit snapshot have one.
    pub snap: Option<SnapName>,
    /// The pack-list object of the commit (D-10, `pack_list.rs`): the index
    /// or the one page of the packs that have all objects of the commit (a
    /// pack that is gone has a record that says where its objects are now).
    /// The record holds no pack list. A commit that is made from a held
    /// commit names the object of its source, also a snapshot object.
    /// `None` with `snap`: the dictionary of `snap` is the list (D-8).
    pub list: Option<SnapName>,
}

/// The lease of a writer or of a reader.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lease {
    pub id: WriterId,
    /// Each swap raises it.
    pub seq: u64,
    /// A reader writes no pack and has no hits.
    pub reader: bool,
    /// The last round of the collector that the owner saw.
    pub saw: u64,
    /// The first own pack that can have unpublished data.
    pub floor: u64,
    /// The condemned packs that must stay.
    pub saved: Vec<PackName>,
    /// The commits that must stay.
    pub holds: Vec<Commit>,
    /// The tag that is being published, and its key.
    pub committing: Option<(String, Commit)>,
    /// Only a marker: the lease is in the record of this branch.
    pub branch: Option<String>,
    /// What an opener of the branch can use to tell that the writer is dead.
    pub alive: Option<Alive>,
}

/// The record of a branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Branch {
    /// The last writer, also when it closed the branch.
    pub last: WriterId,
    /// The writer that has the branch now.
    pub lease: Option<Lease>,
    pub head: Option<Commit>,
    /// The marks of the last commits.
    pub marks: Vec<u128>,
}

/// The value of a tag or of a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant, reason = "a short-lived value of one record; a tombstone is rare")]
pub enum Tag {
    Live(Commit),
    /// The mark of the commit that was there.
    Dead(u128),
}

/// The state of the collector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gc {
    /// The collector that runs, or 0.
    pub owner: u128,
    /// Each swap raises it.
    pub seq: u64,
    pub round: u64,
    pub condemned: Vec<PackName>,
    pub doomed: Vec<PackName>,
    /// The snapshot objects that no live commit names, as the packs above
    /// (D-16): condemned in step 6, doomed in step 10.
    pub condemned_snaps: Vec<SnapName>,
    pub doomed_snaps: Vec<SnapName>,
    /// The tombstones that the collector watches.
    pub tombs: Vec<Tomb>,
}

/// A tombstone that a collector watches before it removes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tomb {
    /// 0: a tag. 1: a branch.
    pub space: u8,
    pub key: String,
    /// The version of the tombstone.
    pub version: Vec<u8>,
    /// The writers that lived when a collector first saw it.
    pub writers: Vec<u128>,
    /// The collector process that counts the time, and when it saw it first on
    /// its own clock, in milliseconds.
    pub by: u128,
    pub since: u64,
}

/// Puts the parts of a value one after the other.
struct Out(Vec<u8>);

impl Out {
    fn new(magic: &[u8; 8]) -> Self {
        Out(magic.to_vec())
    }

    fn u64(&mut self, n: u64) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn u128(&mut self, n: u128) {
        self.0.extend_from_slice(&n.to_le_bytes());
    }

    fn bytes(&mut self, b: &[u8]) {
        self.u64(b.len() as u64);
        self.0.extend_from_slice(b);
    }

    /// A short form of a number.
    fn short(&mut self, mut n: u64) {
        while n >= 0x80 {
            self.0.push(n as u8 | 0x80);
            n >>= 7;
        }
        self.0.push(n as u8);
    }

    /// Packs in order: the count, then for each pack its key (33 bytes) and
    /// its length (a short number).
    fn packs(&mut self, packs: &[PackName]) {
        let mut all = packs.to_vec();
        all.sort_unstable();
        all.dedup();
        self.short(all.len() as u64);
        for p in all {
            self.0.extend_from_slice(&p.key.0);
            self.short(p.len);
        }
    }

    /// Snapshot objects, coded as packs: a key and a length.
    fn snaps(&mut self, snaps: &[SnapName]) {
        let all: Vec<PackName> = snaps.iter().map(|s| PackName { key: s.key, len: s.len }).collect();
        self.packs(&all);
    }

    fn commit(&mut self, c: &Commit) {
        self.u128(c.mark);
        self.u64(c.number);
        self.0.extend_from_slice(&c.root.0);
        self.0.push(c.kind);
        self.bytes(&c.note);
        let (journal, upto) = c.cover.unwrap_or((0, 0));
        self.u128(journal);
        self.u64(upto);
        // 0: no snapshot object. 1: its key (33 bytes) and its length.
        self.snap(c.snap.as_ref());
        // The same for the pack-list object.
        self.snap(c.list.as_ref());
    }

    /// An object name that can be absent: 0, or 1 with its key (33 bytes)
    /// and its length (a short number).
    fn snap(&mut self, s: Option<&SnapName>) {
        match s {
            None => self.0.push(0),
            Some(s) => {
                self.0.push(1);
                self.0.extend_from_slice(&s.key.0);
                self.short(s.len);
            }
        }
    }

    fn lease(&mut self, l: &Lease) {
        self.u128(l.id.0);
        self.u64(l.seq);
        self.0.push(u8::from(l.reader));
        self.u64(l.saw);
        self.u64(l.floor);
        self.packs(&l.saved);
        self.short(l.holds.len() as u64);
        l.holds.iter().for_each(|c| self.commit(c));
        self.0.push(u8::from(l.committing.is_some()));
        if let Some((key, c)) = &l.committing {
            self.bytes(key.as_bytes());
            self.commit(c);
        }
        self.0.push(u8::from(l.branch.is_some()));
        if let Some(key) = &l.branch {
            self.bytes(key.as_bytes());
        }
        // 0: no proof. 1: `kernel_file` and `kernel`. 2: and `machine`.
        match &l.alive {
            None => self.0.push(0),
            Some(a) => {
                self.0.push(1 + u8::from(a.machine.is_some()));
                self.0.extend_from_slice(&a.kernel_file);
                self.0.extend_from_slice(&a.kernel);
                if let Some(m) = &a.machine {
                    self.0.extend_from_slice(m);
                }
            }
        }
    }

    fn done(mut self) -> Vec<u8> {
        let h = short_hash(&self.0);
        self.0.extend_from_slice(&h);
        self.0
    }
}

/// Takes the parts of a value.
struct In<'a> {
    rest: &'a [u8],
    what: &'static str,
}

impl<'a> In<'a> {
    fn new(v: &'a [u8], magic: &[u8; 8], what: &'static str) -> Result<Self> {
        let bad = || corrupt(what);
        let (body, hash) = v.split_last_chunk::<16>().ok_or_else(bad)?;
        let rest = body.strip_prefix(magic).ok_or_else(bad)?;
        if short_hash(body) != *hash {
            return Err(bad());
        }
        Ok(In { rest, what })
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self
            .rest
            .split_at_checked(n)
            .ok_or_else(|| corrupt(self.what))?;
        self.rest = b;
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u64(&mut self) -> Result<u64> {
        Ok(u64_at(self.take(8)?, 0))
    }

    fn u128(&mut self) -> Result<u128> {
        let b = self.take(16)?.try_into().expect("16 bytes");
        Ok(u128::from_le_bytes(b))
    }

    fn bytes(&mut self) -> Result<Vec<u8>> {
        let n = self.u64()?;
        Ok(self
            .take(usize::try_from(n).unwrap_or(usize::MAX))?
            .to_vec())
    }

    fn short(&mut self) -> Result<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let b = self.u8()?;
            n |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return Ok(n);
            }
        }
        Err(corrupt(self.what))
    }

    fn packs(&mut self) -> Result<Vec<PackName>> {
        let mut out = Vec::new();
        for _ in 0..self.short()? {
            let key = PackKey(self.take(PACK_KEY)?.try_into().expect("33 bytes"));
            let len = self.short()?;
            out.push(PackName { key, len });
        }
        Ok(out)
    }

    fn snaps(&mut self) -> Result<Vec<SnapName>> {
        Ok(self.packs()?.into_iter().map(|p| SnapName { key: p.key, len: p.len }).collect())
    }

    fn commit(&mut self) -> Result<Commit> {
        Ok(Commit {
            mark: self.u128()?,
            number: self.u64()?,
            root: id_at(self.take(ID)?, 0),
            kind: self.u8()?,
            note: self.bytes()?,
            cover: Some((self.u128()?, self.u64()?)).filter(|c| c.0 != 0),
            snap: self.snap()?,
            list: self.snap()?,
        })
    }

    fn snap(&mut self) -> Result<Option<SnapName>> {
        Ok(match self.u8()? {
            0 => None,
            1 => Some(SnapName {
                key: PackKey(self.take(PACK_KEY)?.try_into().expect("33 bytes")),
                len: self.short()?,
            }),
            _ => return Err(corrupt(self.what)),
        })
    }

    fn lease(&mut self) -> Result<Lease> {
        Ok(Lease {
            id: WriterId(self.u128()?),
            seq: self.u64()?,
            reader: self.u8()? != 0,
            saw: self.u64()?,
            floor: self.u64()?,
            saved: self.packs()?,
            holds: (0..self.short()?)
                .map(|_| self.commit())
                .collect::<Result<_>>()?,
            committing: match self.u8()? {
                0 => None,
                _ => {
                    let key = self.bytes()?;
                    let key = String::from_utf8(key).map_err(|_| corrupt(self.what))?;
                    Some((key, self.commit()?))
                }
            },
            branch: match self.u8()? {
                0 => None,
                _ => {
                    let key = self.bytes()?;
                    Some(String::from_utf8(key).map_err(|_| corrupt(self.what))?)
                }
            },
            alive: match self.u8()? {
                0 => None,
                flag @ (1 | 2) => Some(Alive {
                    kernel_file: self.digest()?,
                    kernel: self.digest()?,
                    machine: if flag == 2 { Some(self.digest()?) } else { None },
                }),
                _ => return Err(corrupt(self.what)),
            },
        })
    }

    fn digest(&mut self) -> Result<[u8; 32]> {
        Ok(self.take(32)?.try_into().expect("32 bytes"))
    }

    fn end(self) -> Result<()> {
        match self.rest.is_empty() {
            true => Ok(()),
            false => Err(corrupt(self.what)),
        }
    }
}

impl Tag {
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Tag::Live(c) => {
                let mut o = Out::new(TAG);
                o.commit(c);
                o.done()
            }
            Tag::Dead(mark) => [&DEAD[..], &mark.to_le_bytes()].concat(),
        }
    }

    pub fn from_bytes(v: &[u8]) -> Result<Tag> {
        if v.len() as u64 == TOMBSTONE && v.starts_with(DEAD) {
            let mark = v[8..].try_into().expect("16 bytes");
            return Ok(Tag::Dead(u128::from_le_bytes(mark)));
        }
        let mut i = In::new(v, TAG, "a tag")?;
        let c = i.commit()?;
        i.end()?;
        Ok(Tag::Live(c))
    }

    /// The kind of the commit of the tag record `v` when `v` has the layout
    /// of store format 10 (SliceFS 0.1.0). In that layout the commit lists its
    /// packs in groups of one writer (the writer, then the number and the
    /// length of each pack), and it has no `snap` and no `list` field.
    /// [`Tag::from_bytes`] refuses such a record as damaged. `None` for all
    /// other bytes. Only the header check uses it, to name the old format.
    pub(crate) fn format_10_kind(v: &[u8]) -> Option<u8> {
        let read = || -> Result<u8> {
            let mut i = In::new(v, TAG, "a tag")?;
            i.u128()?;
            i.u64()?;
            i.take(ID)?;
            let kind = i.u8()?;
            i.bytes()?;
            i.u128()?;
            i.u64()?;
            // Each step takes at least one byte, so the loops end with the
            // bytes.
            for _ in 0..i.short()? {
                i.u128()?;
                for _ in 0..i.short()? {
                    i.short()?;
                    i.short()?;
                }
            }
            i.end()?;
            Ok(kind)
        };
        read().ok()
    }
}

impl Lease {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut o = Out::new(LEASE);
        o.lease(self);
        o.done()
    }

    /// `None`: the lease has ended.
    pub fn from_bytes(v: &[u8]) -> Result<Option<Lease>> {
        if v.is_empty() {
            return Ok(None);
        }
        let mut i = In::new(v, LEASE, "a lease")?;
        let l = i.lease()?;
        i.end()?;
        Ok(Some(l))
    }
}

impl Branch {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut o = Out::new(BRANCH);
        o.u128(self.last.0);
        o.0.push(u8::from(self.lease.is_some()));
        if let Some(l) = &self.lease {
            o.lease(l);
        }
        o.0.push(u8::from(self.head.is_some()));
        if let Some(h) = &self.head {
            o.commit(h);
        }
        o.short(self.marks.len() as u64);
        self.marks.iter().for_each(|m| o.u128(*m));
        o.done()
    }

    /// `None`: the branch was deleted.
    pub fn from_bytes(v: &[u8]) -> Result<Option<Branch>> {
        if v.len() as u64 == TOMBSTONE && v.starts_with(DEAD) {
            return Ok(None);
        }
        let mut i = In::new(v, BRANCH, "a branch")?;
        let b = Branch {
            last: WriterId(i.u128()?),
            lease: match i.u8()? {
                0 => None,
                _ => Some(i.lease()?),
            },
            head: match i.u8()? {
                0 => None,
                _ => Some(i.commit()?),
            },
            marks: (0..i.short()?).map(|_| i.u128()).collect::<Result<_>>()?,
        };
        i.end()?;
        Ok(Some(b))
    }
}

impl Gc {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut o = Out::new(GC);
        o.u128(self.owner);
        o.u64(self.seq);
        o.u64(self.round);
        o.packs(&self.condemned);
        o.packs(&self.doomed);
        o.snaps(&self.condemned_snaps);
        o.snaps(&self.doomed_snaps);
        o.short(self.tombs.len() as u64);
        for t in &self.tombs {
            o.0.push(t.space);
            o.bytes(t.key.as_bytes());
            o.bytes(&t.version);
            o.short(t.writers.len() as u64);
            t.writers.iter().for_each(|w| o.u128(*w));
            o.u128(t.by);
            o.u64(t.since);
        }
        o.done()
    }

    pub fn from_bytes(v: &[u8]) -> Result<Gc> {
        let mut i = In::new(v, GC, "the state of the collector")?;
        let g = Gc {
            owner: i.u128()?,
            seq: i.u64()?,
            round: i.u64()?,
            condemned: i.packs()?,
            doomed: i.packs()?,
            condemned_snaps: i.snaps()?,
            doomed_snaps: i.snaps()?,
            tombs: Vec::new(),
        };
        let mut g = g;
        for _ in 0..i.short()? {
            let space = i.u8()?;
            let key = String::from_utf8(i.bytes()?).map_err(|_| corrupt(i.what))?;
            g.tombs.push(Tomb {
                space,
                key,
                version: i.bytes()?,
                writers: (0..i.short()?).map(|_| i.u128()).collect::<Result<_>>()?,
                by: i.u128()?,
                since: i.u64()?,
            });
        }
        i.end()?;
        Ok(g)
    }
}

/// The packs that have the objects of a deleted pack.
pub fn moved_to_bytes(to: &[PackName]) -> Vec<u8> {
    let mut o = Out::new(MOVED);
    o.packs(to);
    o.done()
}

pub fn moved_from_bytes(v: &[u8]) -> Result<Vec<PackName>> {
    let mut i = In::new(v, MOVED, "a moved pack")?;
    let packs = i.packs()?;
    i.end()?;
    Ok(packs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::liveness::HostIds;
    use crate::pack::object_id;

    /// A pack with a key made of `writer` and `num`.
    fn pack(writer: u128, num: u64) -> PackName {
        let mut key = [0; PACK_KEY];
        key[0] = 1;
        key[1..17].copy_from_slice(&writer.to_le_bytes());
        key[17..25].copy_from_slice(&num.to_le_bytes());
        PackName {
            key: PackKey(key),
            len: 1 << 25,
        }
    }

    /// A snapshot object of a test, with the key of a pack of a test.
    fn snap(writer: u128, num: u64) -> SnapName {
        let p = pack(writer, num);
        SnapName { key: p.key, len: 1 << 30 }
    }

    fn proof(machine: bool) -> Alive {
        Alive::of(
            &HostIds::new(machine.then_some([5; 16]), Some([6; 16])),
            Some((7, 8)),
            Some([9; 16]),
            "b",
        )
        .expect("a proof")
    }

    fn commit() -> Commit {
        Commit {
            mark: 1 << 100,
            number: 4,
            root: object_id(b"root"),
            kind: 2,
            note: b"note".to_vec(),
            cover: Some((3, 4)),
            snap: None,
            list: None,
        }
    }

    /// A commit with a snapshot object of `len` bytes.
    fn with_snap(len: u64) -> Commit {
        let mut key = [0x5a; PACK_KEY];
        key[0] = 1;
        Commit { snap: Some(SnapName { key: PackKey(key), len }), ..commit() }
    }

    /// D-17: a commit with and without a snapshot object reads back, in a tag,
    /// a lease and a branch, and each changed byte is seen.
    #[test]
    fn a_commit_with_a_snapshot_object_has_its_bytes() {
        let listed = Commit { list: with_snap(9).snap, ..commit() };
        for c in [commit(), with_snap(1), with_snap(5 << 40), listed] {
            let tag = Tag::Live(c.clone());
            assert_eq!(Tag::from_bytes(&tag.to_bytes()).unwrap(), tag);
            tight(&tag.to_bytes(), &|v| Tag::from_bytes(v).is_ok());
            let lease = Lease { holds: vec![c.clone()], committing: Some(("t".into(), c.clone())), ..Lease::default() };
            assert_eq!(Lease::from_bytes(&lease.to_bytes()).unwrap(), Some(lease));
            let branch = Branch { head: Some(c.clone()), ..Branch::default() };
            assert_eq!(Branch::from_bytes(&branch.to_bytes()).unwrap(), Some(branch));
        }
        // The key (33 bytes) and a short length (7 bytes for 5 TiB); the flag
        // byte is there with no object too.
        let len = |c: Commit| Tag::Live(c).to_bytes().len();
        assert_eq!(len(with_snap(5 << 40)) - len(commit()), 33 + 7);
    }

    /// A flag of the snapshot object or of the list object other than 0 and
    /// 1 is corrupt.
    #[test]
    fn an_unknown_flag_of_the_snapshot_object_is_corrupt() {
        // The flags are the last two bytes before the hash at the end: the
        // snapshot object, then the list object.
        for back in [2, 1] {
            let mut v = Tag::Live(commit()).to_bytes();
            let at = v.len() - 16 - back;
            assert_eq!(v[at], 0);
            v[at] = 2;
            let h = short_hash(&v[..v.len() - 16]);
            let end = v.len() - 16;
            v[end..].copy_from_slice(&h);
            assert!(Tag::from_bytes(&v).is_err());
        }
    }

    /// The tag record `sys/format` that SliceFS 0.1.0 (store format 10, rev
    /// 46ceffe) wrote: the value with no version. Its commit has the kind 10
    /// and one group of packs (one writer, one pack).
    const TAG_0_1_0: &str = "736c6673746167316649d90485594fc96905a6f02f5c844401000000000000001eb5a9c26a982e4ce7df18e6d040dbdc2e927c9f5862aa8022b5ff4c4e6306dcfd0a0000000000000000000000000000000000000000000000000000000000000000012b5bc741d61ac147cab648fc8c2102830100dc011518a79ae63537e14fc8a7891b2fef81";

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// A record in the layout of format 10: the commit of `c` with the packs
    /// `groups` (each a writer and its packs: number and length).
    fn format_10_record(c: &Commit, groups: &[(u128, &[(u64, u64)])]) -> Vec<u8> {
        let mut o = Out::new(TAG);
        o.u128(c.mark);
        o.u64(c.number);
        o.0.extend_from_slice(&c.root.0);
        o.0.push(c.kind);
        o.bytes(&c.note);
        o.u128(0);
        o.u64(0);
        o.short(groups.len() as u64);
        for (writer, packs) in groups {
            o.u128(*writer);
            o.short(packs.len() as u64);
            let mut last = 0;
            for (num, len) in *packs {
                o.short(num - last);
                o.short(*len);
                last = *num;
            }
        }
        o.done()
    }

    /// #621: a tag record of format 10 does not read in this build, and
    /// `format_10_kind` gives the kind of its commit. A record of format 11,
    /// a changed byte and a cut give `None`.
    #[test]
    fn a_tag_record_of_format_10_is_known_by_its_layout() {
        let real = unhex(TAG_0_1_0);
        assert_eq!(Tag::from_bytes(&real).unwrap_err().to_string(), "damaged data: a tag");
        assert_eq!(Tag::format_10_kind(&real), Some(10));
        tight(&real, &|v| Tag::format_10_kind(v).is_some());

        let c = commit();
        for groups in [&[][..], &[(1, &[(0, 220)][..])], &[(7, &[(2, 9), (900, 1 << 25)][..]), (9, &[(0, 1)][..])]] {
            let v = format_10_record(&c, groups);
            assert!(Tag::from_bytes(&v).is_err(), "{groups:?}");
            assert_eq!(Tag::format_10_kind(&v), Some(c.kind), "{groups:?}");
        }
        for c in [commit(), with_snap(1), Commit { list: with_snap(9).snap, ..commit() }] {
            assert_eq!(Tag::format_10_kind(&Tag::Live(c).to_bytes()), None, "a record of format 11");
        }
        assert_eq!(Tag::format_10_kind(&Tag::Dead(5).to_bytes()), None, "a tombstone");
    }

    /// Each byte that changes, and each cut, is seen.
    fn tight(v: &[u8], read: &dyn Fn(&[u8]) -> bool) {
        assert!(read(v));
        for i in 0..v.len() {
            let mut bad = v.to_vec();
            bad[i] ^= 0xff;
            assert!(!read(&bad), "byte {i}");
            // An ended lease has no bytes.
            assert!(i == 0 || !read(&v[..i]), "cut at {i}");
        }
    }

    #[test]
    fn values_and_their_bytes() {
        let lease = Lease {
            id: WriterId(5),
            seq: 9,
            reader: true,
            saw: 3,
            floor: 8,
            saved: vec![pack(2, 2)],
            holds: vec![commit()],
            committing: Some(("a%2fb".into(), commit())),
            branch: Some("b".into()),
            alive: Some(proof(true)),
        };
        let branch = Branch {
            last: WriterId(6),
            lease: Some(lease.clone()),
            head: Some(commit()),
            marks: vec![1, 2],
        };
        let gc = Gc {
            owner: 1,
            seq: 2,
            round: 3,
            condemned: vec![pack(1, 1)],
            doomed: vec![pack(3, 1), pack(3, 2)],
            condemned_snaps: vec![snap(4, 1)],
            doomed_snaps: vec![snap(5, 1), snap(5, 2)],
            tombs: vec![Tomb {
                space: 1,
                key: "k".into(),
                version: vec![1, 2],
                writers: vec![3],
                by: 4,
                since: 5,
            }],
        };
        let tag = Tag::Live(commit());
        assert_eq!(Tag::from_bytes(&tag.to_bytes()).unwrap(), tag);
        let l = lease.to_bytes();
        assert_eq!(Lease::from_bytes(&l).unwrap(), Some(lease));
        let b = branch.to_bytes();
        assert_eq!(Branch::from_bytes(&b).unwrap(), Some(branch));
        assert_eq!(Gc::from_bytes(&gc.to_bytes()).unwrap(), gc);
        let m = moved_to_bytes(&[pack(1, 1)]);
        assert_eq!(moved_from_bytes(&m).unwrap(), [pack(1, 1)]);
        tight(&tag.to_bytes(), &|v| Tag::from_bytes(v).is_ok());
        tight(&l, &|v| Lease::from_bytes(v).is_ok());
        tight(&b, &|v| Branch::from_bytes(v).is_ok());
        tight(&gc.to_bytes(), &|v| Gc::from_bytes(v).is_ok());
        tight(&m, &|v| moved_from_bytes(v).is_ok());
        assert_eq!(Lease::from_bytes(b"").unwrap(), None);
    }

    #[test]
    fn a_lease_with_no_proof_or_a_part_of_one_has_its_bytes() {
        for alive in [None, Some(proof(false)), Some(proof(true))] {
            let lease = Lease {
                id: WriterId(5),
                alive: alive.clone(),
                ..Lease::default()
            };
            let branch = Branch {
                last: WriterId(6),
                lease: Some(lease.clone()),
                ..Branch::default()
            };
            let (l, b) = (lease.to_bytes(), branch.to_bytes());
            assert_eq!(Lease::from_bytes(&l).unwrap(), Some(lease));
            assert_eq!(Branch::from_bytes(&b).unwrap(), Some(branch));
            tight(&l, &|v| Lease::from_bytes(v).is_ok());
            tight(&b, &|v| Branch::from_bytes(v).is_ok());
        }
        // The lengths differ: 0, 64 and 96 bytes of digests.
        let len = |a: Option<Alive>| Lease { alive: a, ..Lease::default() }.to_bytes().len();
        assert_eq!(len(Some(proof(false))) - len(None), 64);
        assert_eq!(len(Some(proof(true))) - len(Some(proof(false))), 32);
    }

    #[test]
    fn an_unknown_flag_of_the_proof_is_corrupt() {
        let mut lease = Lease::default().to_bytes();
        // The flag is the last byte before the hash at the end.
        let at = lease.len() - 16 - 1;
        assert_eq!(lease[at], 0);
        lease[at] = 3;
        let h = short_hash(&lease[..lease.len() - 16]);
        let end = lease.len() - 16;
        lease[end..].copy_from_slice(&h);
        assert!(Lease::from_bytes(&lease).is_err());
    }

    #[test]
    fn the_lease_bytes_have_no_raw_ids() {
        // Raw inputs: a machine id, a boot id, a device and an inode.
        let machine = [0x5a; 16];
        let boot = [0xc3; 16];
        let (dev, ino) = (0x0123_4567_89AB_CDEFu64, 0x0FED_CBA9_8765_4321u64);
        let a = Alive::of(&HostIds::new(Some(machine), Some(boot)), Some((dev, ino)), Some([9; 16]), "b").unwrap();
        let lease = Lease { alive: Some(a), ..Lease::default() };
        let branch = Branch { lease: Some(lease.clone()), ..Branch::default() };
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let dashed = |b: &[u8; 16]| {
            let h = hex(b);
            format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
        };
        let mut needles: Vec<Vec<u8>> = vec![machine.to_vec(), boot.to_vec(), dev.to_le_bytes().to_vec(), dev.to_be_bytes().to_vec(), ino.to_le_bytes().to_vec(), ino.to_be_bytes().to_vec()];
        for text in [hex(&machine), hex(&boot), dashed(&machine), dashed(&boot), format!("{dev:x}"), format!("{ino:x}"), format!("{dev:016x}"), format!("{ino:016x}")] {
            needles.push(text.to_lowercase().into_bytes());
            needles.push(text.to_uppercase().into_bytes());
        }
        for bytes in [lease.to_bytes(), branch.to_bytes()] {
            for n in &needles {
                assert!(!bytes.windows(n.len()).any(|w| w == n.as_slice()), "a raw id is in the bytes");
            }
        }
    }

    #[test]
    fn the_old_words_read_as_corrupt() {
        let mut l = Lease::default().to_bytes();
        l[7] = b'1';
        assert!(Lease::from_bytes(&l).is_err());
        let mut b = Branch::default().to_bytes();
        b[7] = b'1';
        assert!(Branch::from_bytes(&b).is_err());
    }

    #[test]
    fn a_tombstone_is_shorter_than_each_live_value() {
        let dead = Tag::Dead(77).to_bytes();
        assert_eq!(dead.len() as u64, TOMBSTONE);
        assert_eq!(Tag::from_bytes(&dead).unwrap(), Tag::Dead(77));
        assert_eq!(Branch::from_bytes(&dead).unwrap(), None);
        let least = Commit {
            note: Vec::new(),
            ..commit()
        };
        assert!(Tag::Live(least).to_bytes().len() as u64 > TOMBSTONE);
        assert!(Branch::default().to_bytes().len() as u64 > TOMBSTONE);
    }

    /// D-10: a record holds no pack list, only the name of its list object
    /// (its key and a short length). So a commit with a list of 1 pack and a
    /// commit with a list of 1,000,000 packs have records of about the same
    /// length: they differ only in the short number of the object length.
    #[test]
    fn a_record_does_not_grow_with_the_pack_count() {
        let with = |len: u64| {
            let mut c = with_snap(len);
            c.list = c.snap.take();
            Tag::Live(c).to_bytes().len()
        };
        // A page of 1 pack: head 64, one entry 41, one root entry 65, tail
        // 164 bytes.
        let one = with(64 + 41 + 65 + 164);
        // 1,000,000 packs at the default sizes: about 245 pages, each named
        // by an index entry of 87 bytes; the pages are other objects.
        let many = with(64 + 245 * 87 + 65 + 164);
        let none = Tag::Live(commit()).to_bytes().len();
        // The key (33 bytes) and a short length of 2 or 3 bytes.
        assert_eq!((one - none, many - none), (33 + 2, 33 + 3));
        assert!(many < 1024, "{many} bytes");
        // The moved/ record of a pack still lists packs.
        let mut p: Vec<PackName> = (0..1000).map(|k| pack(1, k)).collect();
        p.sort();
        let m = moved_to_bytes(&p);
        assert_eq!(moved_from_bytes(&m).unwrap(), p);
    }
}
