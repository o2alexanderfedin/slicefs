//! The pack-list objects of commits (D-10, #515).
//!
//! A commit record holds no list of packs. A plain commit names one
//! pack-list object (`Commit::list`); a snapshot commit names only its
//! snapshot object, whose dictionary is its pack list (D-8). So the record
//! does not grow with the count of the packs.
//!
//! # The objects
//!
//! A pack-list object has the form of a snapshot object (`snapshot.rs`: the
//! same head, parts, roots and tail, the same checks, the same key space
//! `snap/<h2>/<hex>`). The role byte of the head tells its kind:
//!
//! ```text
//! role 2, a page   the dictionary part has the pack names of the page,
//!                  sorted by pack key: pack key 33, pack length u64 (41 B);
//!                  the node and the location parts are empty
//! role 1, an index the node part has one entry for each page, in the order
//!                  of the packs: id = the first pack key of the page (33),
//!                  kind 0, bytes = the key of the page object 33, its
//!                  length u64, its count of packs u64 (49 B); the location
//!                  and the dictionary parts are empty
//! ```
//!
//! A list with one page is that page alone; a list with more pages is its
//! index. An empty list has no object. A page ends after a pack key whose
//! last 4 bytes (a little-endian u32), masked by `cut_one_in - 1`, are 0, or
//! when it has `max_entries` packs ([`PackListCfg`]). So the cut points
//! depend only on the keys, and a later plan can share unchanged pages
//! between two commits by the name of the page.
//!
//! # Names
//!
//! The key of an object is the store hash of all its bytes, and the origin
//! in its tail (writer id and number) is part of them. Each object takes its
//! own origin number, so two objects never have the same name, also with the
//! same entries. A create-once write that finds the name is an error.
//!
//! The writer keeps the first origin number of a list in its in-flight set
//! until the commit that names the list is in its lease; the later numbers
//! are above it. So the floor rule of the collector keeps all objects of a
//! list that is being made (as for a snapshot object).
//!
//! # RAM
//!
//! A [`ListBuilder`] holds at most one page of packs and at most
//! `max_entries` index entries (the buffer of an external sort; more go to a
//! run file in the scratch folder). A [`ListReader`] holds one page of packs,
//! and for an index the roots and one page of index entries.

use crate::error::{Error, Result, bad, corrupt};
use crate::pack::{ID, u64_at};
use crate::record::Commit;
use crate::snapshot::{self, DictCursor, FIRST_READ, NodeCursor, Origin, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_SNAP, SnapshotReader};
use crate::store::Store;
use object_core::extsort::{MERGE_FAN_IN, SortCfg, Sorter, TmpDir};
use std::sync::Arc;
use storage::{ErrorKind, PACK_KEY, PackKey, PackName, SnapName};

/// An index entry while a list is built: the first pack key of the page, the
/// key of the page object, its length, its count of packs.
const INDEX_REC: usize = ID + PACK_KEY + 8 + 8;
/// The bytes of an index entry in the index object, after its id.
const INDEX_VALUE: usize = PACK_KEY + 8 + 8;
/// The most packs of one page that a reader takes.
pub const MAX_PAGE_ENTRIES: usize = 1 << 20;
/// A page object of at most this many bytes is read with one read.
const WHOLE_PAGE: u64 = 64 << 20;

/// The sizes of the pages of a pack list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PackListCfg {
    /// A page ends after a pack key whose last 4 bytes, masked by
    /// `cut_one_in - 1`, are 0: one key in `cut_one_in` on average. A power
    /// of two.
    pub cut_one_in: u32,
    /// The most packs of one page (1 to [`MAX_PAGE_ENTRIES`]).
    pub max_entries: usize,
}

impl Default for PackListCfg {
    fn default() -> Self {
        PackListCfg { cut_one_in: 4096, max_entries: 65_536 }
    }
}

impl PackListCfg {
    fn check(&self) -> Result<()> {
        if !self.cut_one_in.is_power_of_two() {
            return Err(bad("the cut rule of a pack list is not a power of two"));
        }
        if !(1..=MAX_PAGE_ENTRIES).contains(&self.max_entries) {
            return Err(bad("the page size of a pack list is out of range"));
        }
        Ok(())
    }

    /// True: a page ends after this key.
    pub fn cut(&self, key: &PackKey) -> bool {
        let tail = u32::from_le_bytes(key.0[PACK_KEY - 4..].try_into().expect("4 bytes"));
        tail & (self.cut_one_in - 1) == 0
    }
}

/// Writes an object of a pack list and stores it once.
fn store_object(
    store: &Store,
    origin: Origin,
    role: u8,
    nodes: &mut dyn FnMut() -> Result<Option<([u8; ID], Vec<u8>)>>,
    dict: &mut dyn FnMut() -> Result<Option<([u8; ID], u64)>>,
) -> Result<SnapName> {
    let spool = snapshot::write_sorted(&store.scratch, store.hasher, &store.t.snapshot, origin, role, nodes, dict)?;
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    match store.packs.snap_write(name, spool.file()) {
        Ok(()) => Ok(name),
        // The key has the origin in it, and an origin is used one time.
        Err(e) if e.kind == ErrorKind::AlreadyExists => {
            Err(Error::Corrupt(format!("the pack-list object {name} is there before its write")))
        }
        Err(e) => Err(e.into()),
    }
}

/// Builds the pack-list object of a commit from its packs, given in rising
/// order of the key, page by page. Each object that it writes takes a new
/// origin from `origin`.
pub struct ListBuilder<'a> {
    store: &'a Store,
    origin: Box<dyn FnMut() -> Origin + 'a>,
    cfg: PackListCfg,
    page: Vec<PackName>,
    last: Option<PackName>,
    /// The index entry of the first page, until a second page comes.
    first: Option<[u8; INDEX_REC]>,
    index: Option<Sorter<INDEX_REC>>,
    /// The index entries in `index` (each one is in its buffer until a run
    /// is written).
    index_n: usize,
    pages: u64,
    peak: usize,
}

impl<'a> ListBuilder<'a> {
    /// A builder with the sizes of `store.t.pack_list`.
    pub fn new(store: &'a Store, origin: Box<dyn FnMut() -> Origin + 'a>) -> Result<Self> {
        let cfg = store.t.pack_list;
        cfg.check()?;
        Ok(ListBuilder {
            store,
            origin,
            cfg,
            page: Vec::new(),
            last: None,
            first: None,
            index: None,
            index_n: 0,
            pages: 0,
            peak: 0,
        })
    }

    /// Adds a pack. The packs come in rising order of the key; a pack that
    /// comes again is added once.
    pub fn push(&mut self, p: PackName) -> Result<()> {
        if let Some(last) = self.last {
            if last == p {
                return Ok(());
            }
            if last.key >= p.key {
                return Err(bad("the packs of a pack list are not in order"));
            }
        }
        self.last = Some(p);
        self.page.push(p);
        self.note();
        if self.cfg.cut(&p.key) || self.page.len() >= self.cfg.max_entries {
            self.flush()?;
        }
        Ok(())
    }

    /// The most entries (packs of the open page and index entries in RAM)
    /// that the builder held at one time.
    pub fn peak_entries(&self) -> usize {
        self.peak
    }

    fn note(&mut self) {
        let index = self.index_n.min(self.cfg.max_entries) + usize::from(self.first.is_some());
        self.peak = self.peak.max(self.page.len() + index);
    }

    /// Writes the open page.
    fn flush(&mut self) -> Result<()> {
        let Some(head) = self.page.first().copied() else {
            return Ok(());
        };
        let mut it = self.page.iter();
        let name = store_object(self.store, (self.origin)(), ROLE_LIST_PAGE, &mut || Ok(None), &mut || {
            Ok(it.next().map(|p| (p.key.0, p.len)))
        })?;
        let mut rec = [0u8; INDEX_REC];
        rec[..ID].copy_from_slice(&head.key.0);
        rec[ID..ID + PACK_KEY].copy_from_slice(&name.key.0);
        rec[ID + PACK_KEY..ID + PACK_KEY + 8].copy_from_slice(&name.len.to_le_bytes());
        rec[ID + PACK_KEY + 8..].copy_from_slice(&(self.page.len() as u64).to_le_bytes());
        self.pages += 1;
        if self.pages == 1 {
            self.first = Some(rec);
        } else {
            let index = match &mut self.index {
                Some(s) => s,
                None => {
                    let cfg = SortCfg { chunk_records: self.cfg.max_entries, fan_in: MERGE_FAN_IN };
                    let dir = Arc::new(TmpDir::new(&self.store.scratch)?);
                    self.index.insert(Sorter::new(dir, "pack-list", cfg))
                }
            };
            if let Some(first) = self.first.take() {
                index.push(first)?;
                self.index_n += 1;
            }
            index.push(rec)?;
            self.index_n += 1;
        }
        self.note();
        self.page.clear();
        Ok(())
    }

    /// Writes the last page and, for more than one page, the index. Gives
    /// the name of the list, or `None` for a list with no pack.
    pub fn finish(mut self) -> Result<Option<SnapName>> {
        self.flush()?;
        if let Some(first) = self.first {
            return Ok(Some(name_at(&first, ID)));
        }
        let Some(index) = self.index.take() else {
            return Ok(None);
        };
        let sorted = index.finish()?;
        let mut r = sorted.reader()?;
        let mut nodes = || -> Result<Option<([u8; ID], Vec<u8>)>> {
            Ok(r.next_rec()?.map(|rec| {
                let id: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
                (id, rec[ID..].to_vec())
            }))
        };
        let name = store_object(self.store, (self.origin)(), ROLE_LIST_INDEX, &mut nodes, &mut || Ok(None))?;
        Ok(Some(name))
    }
}

/// The object name at `at` of an index entry: key 33, length u64.
fn name_at(b: &[u8], at: usize) -> SnapName {
    SnapName { key: PackKey(b[at..at + PACK_KEY].try_into().expect("33 bytes")), len: u64_at(b, at + PACK_KEY) }
}

/// A read of an object of the snap/ key space.
type Read<'a> = Box<dyn Fn(u64, &mut [u8]) -> Result<()> + Send + Sync + 'a>;

/// Opens an object of the snap/ key space. A read of at most `whole` bytes
/// takes the whole object at once. An object that is gone or damaged is
/// `Corrupt`: the commit that names it is damaged.
fn open_object<'a>(store: &'a Store, name: SnapName, whole: u64) -> Result<SnapshotReader<Read<'a>>> {
    let read: Read<'a> = Box::new(move |off: u64, buf: &mut [u8]| -> Result<()> {
        let n = store.again(|| store.packs.snap_read(name, off, buf))?;
        match n == buf.len() {
            true => Ok(()),
            false => Err(corrupt(format_args!("the object {name} is short"))),
        }
    });
    let first = if name.len <= whole { name.len } else { 0 };
    SnapshotReader::open_with(read, name.len, store.hasher, first).map_err(|e| damage(e, name))
}

/// A store error of a list object: Corrupt (or an object that is gone) is
/// the damage of the commit.
fn damage(e: Error, name: SnapName) -> Error {
    match e {
        Error::Store(s) if matches!(s.kind, ErrorKind::Corrupt | ErrorKind::NotFound) => {
            corrupt(format_args!("the pack-list object {name}: {s}"))
        }
        e => e,
    }
}

enum Pages<'a> {
    /// A page object, and whether it was read.
    One(SnapshotReader<Read<'a>>, bool),
    Index(SnapshotReader<Read<'a>>, NodeCursor),
    /// The dictionary of a snapshot object: each of its pages is a page.
    Dict(SnapshotReader<Read<'a>>, DictCursor),
}

/// Reads a pack list one page at a time: a page object, the pages of an
/// index object, or the dictionary of a snapshot object (as one page).
pub struct ListReader<'a> {
    store: &'a Store,
    pages: Pages<'a>,
    role: u8,
    last: Option<PackKey>,
    peak: usize,
}

impl<'a> ListReader<'a> {
    /// Opens the list object `name` (of any role).
    pub fn open(store: &'a Store, name: SnapName) -> Result<Self> {
        // The first read of an open has all of a small object.
        let r = open_object(store, name, 0)?;
        let role = r.role();
        let pages = match role {
            ROLE_LIST_INDEX => Pages::Index(r, NodeCursor::default()),
            // A large page is read again whole: one more read, not one for
            // each of its parts.
            ROLE_LIST_PAGE if name.len > FIRST_READ => Pages::One(open_object(store, name, WHOLE_PAGE)?, false),
            ROLE_LIST_PAGE => Pages::One(r, false),
            _ => Pages::Dict(r, DictCursor::default()),
        };
        Ok(ListReader { store, pages, role, last: None, peak: 0 })
    }

    /// The role of the list object.
    pub fn role(&self) -> u8 {
        self.role
    }

    /// The most packs that the reader held at one time.
    pub fn peak_entries(&self) -> usize {
        self.peak
    }

    /// The next page, or `None` at the end. The packs of all pages come in
    /// rising order of the key.
    pub fn next_page(&mut self) -> Result<Option<Vec<PackName>>> {
        let page = match &mut self.pages {
            Pages::One(r, done) => {
                if *done {
                    return Ok(None);
                }
                *done = true;
                dict_of(r, None)?
            }
            Pages::Index(r, c) => {
                let Some((first, _, value)) = r.next_node(c)? else {
                    return Ok(None);
                };
                if value.len() != INDEX_VALUE {
                    return Err(corrupt("a pack-list index entry"));
                }
                let name = name_at(&value, 0);
                let count = u64_at(&value, PACK_KEY + 8);
                let p = open_object(self.store, name, WHOLE_PAGE)?;
                if p.role() != ROLE_LIST_PAGE || p.pack_count() != count {
                    return Err(corrupt(format_args!("the pack-list page {name}")));
                }
                let page = dict_of(&p, Some(name))?;
                if page.first().map(|p| p.key.0) != Some(first.0) {
                    return Err(corrupt(format_args!("the pack-list page {name}")));
                }
                page
            }
            Pages::Dict(r, c) => match r.next_dict_page(c)? {
                Some(page) => page.into_iter().map(|(key, len)| PackName { key: PackKey(key.0), len }).collect(),
                None => return Ok(None),
            },
        };
        if self.last.is_some_and(|l| page.first().is_some_and(|f| f.key <= l)) {
            return Err(corrupt("the pages of a pack list are not in order"));
        }
        self.last = page.last().map(|p| p.key).or(self.last);
        self.peak = self.peak.max(page.len());
        Ok(Some(page))
    }

    /// Calls `each` with the name of each object of the list: this one, and
    /// for an index the name of each page. Reads only the index.
    pub fn objects(&mut self, me: SnapName, each: &mut dyn FnMut(SnapName)) -> Result<()> {
        each(me);
        if let Pages::Index(r, _) = &self.pages {
            let mut c = NodeCursor::default();
            while let Some((_, _, value)) = r.next_node(&mut c)? {
                if value.len() != INDEX_VALUE {
                    return Err(corrupt("a pack-list index entry"));
                }
                each(name_at(&value, 0));
            }
        }
        Ok(())
    }
}

/// The packs of the dictionary of an object, in its order.
fn dict_of<R: Fn(u64, &mut [u8]) -> Result<()>>(r: &SnapshotReader<R>, page: Option<SnapName>) -> Result<Vec<PackName>> {
    if page.is_some() && r.pack_count() > MAX_PAGE_ENTRIES as u64 {
        return Err(corrupt("a pack-list page is too long"));
    }
    let mut out = Vec::with_capacity(r.pack_count().min(MAX_PAGE_ENTRIES as u64) as usize);
    r.packs(|_, key, len| out.push(PackName { key: PackKey(key.0), len }))?;
    Ok(out)
}

/// The list object of a commit: its snapshot object (D-8), else its list.
pub fn list_of(c: &Commit) -> Option<SnapName> {
    c.snap.or(c.list)
}

/// Calls `each` with the packs of a commit, one page at a time, in rising
/// order of the key: the pages of its list object, or the dictionary of its
/// snapshot object, else the packs of its record.
pub fn commit_packs(store: &Store, c: &Commit, each: &mut dyn FnMut(&[PackName]) -> Result<()>) -> Result<()> {
    let Some(name) = list_of(c) else {
        return each(&c.packs);
    };
    let mut r = ListReader::open(store, name)?;
    if c.snap.is_some() && r.role() != ROLE_SNAP {
        return Err(corrupt(format_args!("the snapshot object {name} is not a snapshot object")));
    }
    while let Some(page) = r.next_page()? {
        each(&page)?;
    }
    Ok(())
}

/// All packs of a commit in RAM, in rising order of the key. Only for the
/// holders of a whole list that a later plan removes, and for tests.
pub fn commit_pack_vec(store: &Store, c: &Commit) -> Result<Vec<PackName>> {
    let mut out = Vec::new();
    commit_packs(store, c, &mut |page| {
        out.extend_from_slice(page);
        Ok(())
    })?;
    Ok(out)
}

/// Calls `each` with the name of each object that the pack list of a
/// commit is made of (its snapshot object, or its list object and the pages
/// of an index). Reads only an index.
pub fn commit_objects(store: &Store, c: &Commit, each: &mut dyn FnMut(SnapName)) -> Result<()> {
    if let Some(s) = c.snap {
        each(s);
    }
    match c.list {
        Some(l) if Some(l) != c.snap => ListReader::open(store, l)?.objects(l, each),
        _ => Ok(()),
    }
}
