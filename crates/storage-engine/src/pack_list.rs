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
//! depend only on the keys.
//!
//! # Shared pages
//!
//! Two consecutive commits share the pages that did not change (D-10):
//! [`ListBuilder::merge`] makes the list of a commit from the list of the
//! head and the packs that come in and go. It names a page of the head again
//! when no pack of its key range changed and a page of the new list starts
//! where it starts. It reads and writes again only the pages with a change,
//! up to the next page start that the two lists have in common, and it writes
//! a new index. When no page changed, the new list is the list of the head.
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
//! [`INDEX_BUFFER`] index entries (more go to a file in the scratch folder).
//! A merge holds one more page of the base (two for the dictionary of a
//! snapshot object). A [`ListReader`] holds one page of packs, and for an
//! index the roots and one page of index entries.

use crate::error::{Error, Result, bad, corrupt};
use crate::pack::{ID, u64_at};
use crate::record::Commit;
use crate::snapshot::{self, DictCursor, DictSource, FIRST_READ, NodeCursor, NodeSource, Origin, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_SNAP, SnapshotReader};
use crate::store::Store;
use object_core::extsort::TmpDir;
use std::fs::File;
use std::io::{BufReader, Read as _, Seek as _, SeekFrom, Write as _};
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
/// The most index entries that a builder holds in RAM. The entries come in
/// the order of the packs, so more go to a file with no sort.
pub const INDEX_BUFFER: usize = 32;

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
    nodes: &mut NodeSource<'_>,
    dict: &mut DictSource<'_>,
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
    /// The first pack key of a page that was named again: the next pack
    /// must come after it.
    after: Option<PackKey>,
    /// The index entry of the first page, until a second page comes.
    first: Option<[u8; INDEX_REC]>,
    index: Option<IndexSpool>,
    pages: u64,
    /// The objects that the builder wrote.
    written: u64,
    peak: usize,
}

/// The index entries of a list that is built, in their order: at most
/// [`INDEX_BUFFER`] in RAM, the others in a file.
struct IndexSpool {
    _dir: TmpDir,
    file: File,
    buf: Vec<[u8; INDEX_REC]>,
    n: u64,
}

impl IndexSpool {
    fn new(store: &Store) -> Result<Self> {
        let dir = TmpDir::new(&store.scratch)?;
        let file = File::options().read(true).write(true).create_new(true).open(dir.path()?.join("pack-list-index"))?;
        Ok(IndexSpool { _dir: dir, file, buf: Vec::with_capacity(INDEX_BUFFER), n: 0 })
    }

    fn push(&mut self, rec: [u8; INDEX_REC]) -> Result<()> {
        self.buf.push(rec);
        self.n += 1;
        if self.buf.len() >= INDEX_BUFFER {
            self.spill()?;
        }
        Ok(())
    }

    fn spill(&mut self) -> Result<()> {
        for rec in self.buf.drain(..) {
            self.file.write_all(&rec)?;
        }
        Ok(())
    }

    /// The entries in RAM.
    fn held(&self) -> usize {
        self.buf.len()
    }

    /// Reads the entries back, in their order.
    fn finish(mut self) -> Result<(TmpDir, BufReader<File>, u64)> {
        self.spill()?;
        self.file.seek(SeekFrom::Start(0))?;
        Ok((self._dir, BufReader::new(self.file), self.n))
    }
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
            after: None,
            first: None,
            index: None,
            pages: 0,
            written: 0,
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
        if self.after.is_some_and(|a| a >= p.key) {
            return Err(bad("the packs of a pack list are not in order"));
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

    /// The entries that the builder holds now.
    fn held(&self) -> usize {
        self.page.len() + self.index.as_ref().map_or(0, IndexSpool::held) + usize::from(self.first.is_some())
    }

    fn note(&mut self) {
        self.peak = self.peak.max(self.held());
    }

    /// Adds a page that is stored already, by its index entry: its first
    /// pack key, its name and its count of packs. The open page must be
    /// empty, and the packs of the page come after the packs before it.
    fn reuse(&mut self, first: PackKey, name: SnapName, count: u64) -> Result<()> {
        if !self.page.is_empty() || self.last.is_some_and(|l| l.key >= first) || self.after.is_some_and(|a| a >= first) {
            return Err(bad("a shared page of a pack list is not at a page start"));
        }
        self.after = Some(first);
        self.last = None;
        self.add_page(index_rec(first, name, count))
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
        self.written += 1;
        let rec = index_rec(head.key, name, self.page.len() as u64);
        self.page.clear();
        self.add_page(rec)
    }

    /// Adds the index entry of a page.
    fn add_page(&mut self, rec: [u8; INDEX_REC]) -> Result<()> {
        self.pages += 1;
        if self.pages == 1 {
            self.first = Some(rec);
        } else {
            let index = match &mut self.index {
                Some(s) => s,
                None => self.index.insert(IndexSpool::new(self.store)?),
            };
            if let Some(first) = self.first.take() {
                index.push(first)?;
            }
            index.push(rec)?;
        }
        self.note();
        Ok(())
    }

    /// Writes the last page and, for more than one page, the index. Gives
    /// the name of the list, or `None` for a list with no pack.
    pub fn finish(self) -> Result<Option<SnapName>> {
        Ok(self.end()?.0)
    }

    /// [`ListBuilder::finish`], and the count of the objects that the
    /// builder wrote.
    fn end(mut self) -> Result<(Option<SnapName>, u64)> {
        self.flush()?;
        if let Some(first) = self.first {
            return Ok((Some(name_at(&first, ID)), self.written));
        }
        let Some(index) = self.index.take() else {
            return Ok((None, self.written));
        };
        let (_dir, mut r, mut left) = index.finish()?;
        let mut nodes = || -> Result<Option<([u8; ID], Vec<u8>)>> {
            if left == 0 {
                return Ok(None);
            }
            left -= 1;
            let mut rec = [0u8; INDEX_REC];
            r.read_exact(&mut rec)?;
            let id: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
            Ok(Some((id, rec[ID..].to_vec())))
        };
        let name = store_object(self.store, (self.origin)(), ROLE_LIST_INDEX, &mut nodes, &mut || Ok(None))?;
        Ok((Some(name), self.written + 1))
    }

    /// The list of `base` with the packs of `added` and without the packs of
    /// `removed` (D-10). Both come in rising order of the key, each pack one
    /// time. `base` is a list object, or a snapshot object whose dictionary
    /// is the list (D-8), or `None` for no pack.
    ///
    /// The merge walks the base in the order of the keys. A page of an index
    /// with no pack of `added` or `removed` in its key range (from its first
    /// key to the first key of the next page) is named again with no read of
    /// its packs, when the new list has a page start there. A page with a
    /// change is read, and its packs go to the new list with the cut rule,
    /// up to the next start of a page that the two lists have in common. A
    /// page whose packs do not change is named again too, also when packs are
    /// added after its last pack in its key range (#836): a build ends the
    /// page there too. An added pack that the page has already is no change. The pages of a
    /// snapshot object have no name, so the first list after a snapshot
    /// commit writes all its pages. When no page changed, the result is
    /// `base` itself and nothing is written.
    ///
    /// It holds at most one page of the base (two for the pages of a
    /// snapshot object), the open page and the index buffer of the builder.
    pub fn merge(
        store: &'a Store,
        origin: Box<dyn FnMut() -> Origin + 'a>,
        base: Option<SnapName>,
        added: &[PackName],
        removed: &[PackName],
    ) -> Result<Merged> {
        for set in [added, removed] {
            if set.windows(2).any(|w| w[0].key >= w[1].key) {
                return Err(bad("the packs of a list merge are not in order"));
            }
        }
        let gone = |p: &PackName| removed.binary_search_by(|r| r.key.cmp(&p.key)).is_ok_and(|i| removed[i] == *p);
        let mut b = ListBuilder::new(store, origin)?;
        let mut peak = 0usize;
        let mut reused = 0u64;
        let mut base_pages = 0u64;
        let mut add = 0usize;
        if let Some(name) = base {
            let mut r = ListReader::open(store, name)?;
            let mut cur = r.next_ref()?;
            while let Some(page) = cur.take() {
                base_pages += 1;
                let next = r.next_ref()?;
                let end = next.as_ref().map(|n| n.first);
                let in_range = |k: &PackKey| end.is_none_or(|e| *k < e);
                let held = page.held() + next.as_ref().map_or(0, PageRef::held);
                // The packs that come before the page.
                while let Some(p) = added.get(add).filter(|p| p.key < page.first) {
                    if !gone(p) {
                        b.push(*p)?;
                        peak = peak.max(b.held() + held);
                    }
                    add += 1;
                }
                let to = add + added[add..].partition_point(|p| in_range(&p.key));
                let from = removed.partition_point(|p| p.key < page.first);
                let changed = to > add || removed.get(from).is_some_and(|p| in_range(&p.key));
                let start = b.page.is_empty();
                match (page.name, start && !changed) {
                    (Some(n), true) => {
                        b.reuse(page.first, n, page.count)?;
                        reused += 1;
                    }
                    _ => {
                        let (first, name, count) = (page.first, page.name, page.count);
                        let packs = r.load(page)?;
                        let held = packs.len() + next.as_ref().map_or(0, PageRef::held);
                        let merged = || Merge { packs: &packs, adds: &added[add..to], gone: &gone, i: 0, j: 0 };
                        // The added packs of the range up to the last pack
                        // of the page end at `upto`. The page keeps its packs
                        // when these added packs (an added pack that the page
                        // has already counts once) and the removed packs
                        // leave its packs the same (#836). A build from a
                        // page start ends this page where it ends when it is
                        // closed (at a cut key or at max_entries).
                        let last = packs.last().map(|p| p.key);
                        let upto = add + added[add..to].partition_point(|p| last.is_some_and(|l| p.key <= l));
                        let kept = || Merge { packs: &packs, adds: &added[add..upto], gone: &gone, i: 0, j: 0 }.eq(packs.iter().copied());
                        let closed = last.is_some_and(|l| b.cfg.cut(&l)) || packs.len() >= b.cfg.max_entries;
                        match name {
                            Some(n) if start && merged().eq(packs.iter().copied()) => {
                                b.reuse(first, n, count)?;
                                reused += 1;
                            }
                            // The page keeps its packs: it is named again,
                            // and the packs after it start the next page.
                            Some(n) if start && closed && kept() => {
                                b.reuse(first, n, count)?;
                                reused += 1;
                                for p in added[upto..to].iter().filter(|p| !gone(p)) {
                                    b.push(*p)?;
                                    peak = peak.max(b.held() + held);
                                }
                            }
                            _ => {
                                for p in merged() {
                                    b.push(p)?;
                                    peak = peak.max(b.held() + held);
                                }
                            }
                        }
                    }
                }
                peak = peak.max(b.held() + held);
                add = to;
                cur = next;
            }
        }
        for p in added[add..].iter().filter(|p| !gone(p)) {
            b.push(*p)?;
            peak = peak.max(b.held());
        }
        if base.is_some() && b.written == 0 && b.page.is_empty() && b.pages == base_pages && reused == base_pages {
            // Each page of the base, in its order, and no other page.
            return Ok(Merged { list: base, written: 0, reused, peak });
        }
        let (list, written) = b.end()?;
        Ok(Merged { list, written, reused, peak })
    }
}

/// The result of [`ListBuilder::merge`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Merged {
    /// The new list, or `None` for no pack.
    pub list: Option<SnapName>,
    /// The objects that the merge wrote (pages and index).
    pub written: u64,
    /// The pages of the base that the new list names again.
    pub reused: u64,
    /// The most entries (packs of pages and index entries) that the merge
    /// held at one time.
    pub peak: usize,
}

/// The packs of a page of the base with the added packs of its key range,
/// without the removed packs, in the order of the keys.
struct Merge<'m, G: Fn(&PackName) -> bool> {
    packs: &'m [PackName],
    adds: &'m [PackName],
    gone: &'m G,
    i: usize,
    j: usize,
}

impl<G: Fn(&PackName) -> bool> Iterator for Merge<'_, G> {
    type Item = PackName;

    fn next(&mut self) -> Option<PackName> {
        loop {
            let p = match (self.packs.get(self.i), self.adds.get(self.j)) {
                (None, None) => return None,
                (Some(a), Some(b)) if a.key == b.key => {
                    self.j += 1;
                    self.i += 1;
                    *a
                }
                (Some(a), Some(b)) if a.key < b.key => {
                    self.i += 1;
                    *a
                }
                (Some(a), None) => {
                    self.i += 1;
                    *a
                }
                (_, Some(b)) => {
                    self.j += 1;
                    *b
                }
            };
            if !(self.gone)(&p) {
                return Some(p);
            }
        }
    }
}

/// An index entry: the first pack key of the page, the key of the page
/// object, its length, its count of packs.
fn index_rec(first: PackKey, name: SnapName, count: u64) -> [u8; INDEX_REC] {
    let mut rec = [0u8; INDEX_REC];
    rec[..ID].copy_from_slice(&first.0);
    rec[ID..ID + PACK_KEY].copy_from_slice(&name.key.0);
    rec[ID + PACK_KEY..ID + PACK_KEY + 8].copy_from_slice(&name.len.to_le_bytes());
    rec[ID + PACK_KEY + 8..].copy_from_slice(&count.to_le_bytes());
    rec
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
    name: SnapName,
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
        Ok(ListReader { store, name, pages, role, last: None, peak: 0 })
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
        match self.next_ref()? {
            Some(r) => self.load(r).map(Some),
            None => Ok(None),
        }
    }

    /// The next page as a reference: for an index, its entry, with no read
    /// of the page; for a page object or the pages of a snapshot object,
    /// its packs too. An empty page of a snapshot object is skipped.
    fn next_ref(&mut self) -> Result<Option<PageRef>> {
        let page = match &mut self.pages {
            Pages::One(r, done) => {
                if *done {
                    return Ok(None);
                }
                *done = true;
                let packs = dict_of(r, None)?;
                (Some(self.name), packs)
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
                return Ok(Some(PageRef { first: PackKey(first.0), name: Some(name), count, packs: None }));
            }
            Pages::Dict(r, c) => loop {
                match r.next_dict_page(c)? {
                    Some(page) if page.is_empty() => continue,
                    Some(page) => break (None, page.into_iter().map(|(key, len)| PackName { key: PackKey(key.0), len }).collect()),
                    None => return Ok(None),
                }
            },
        };
        let (name, packs): (Option<SnapName>, Vec<PackName>) = page;
        let Some(first) = packs.first().map(|p| p.key) else {
            return Ok(None);
        };
        Ok(Some(PageRef { first, name, count: packs.len() as u64, packs: Some(packs) }))
    }

    /// The packs of a page that [`ListReader::next_ref`] gave. A page of an
    /// index is read and checked against its entry.
    fn load(&mut self, r: PageRef) -> Result<Vec<PackName>> {
        let page = match r.packs {
            Some(packs) => packs,
            None => {
                let name = r.name.expect("a page of an index has a name");
                let p = open_object(self.store, name, WHOLE_PAGE)?;
                if p.role() != ROLE_LIST_PAGE || p.pack_count() != r.count {
                    return Err(corrupt(format_args!("the pack-list page {name}")));
                }
                let page = dict_of(&p, Some(name))?;
                if page.first().map(|p| p.key) != Some(r.first) {
                    return Err(corrupt(format_args!("the pack-list page {name}")));
                }
                page
            }
        };
        if self.last.is_some_and(|l| page.first().is_some_and(|f| f.key <= l)) {
            return Err(corrupt("the pages of a pack list are not in order"));
        }
        self.last = page.last().map(|p| p.key).or(self.last);
        self.peak = self.peak.max(page.len());
        Ok(page)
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

/// A page of a list in a merge: its first pack key, its name (`None` for a
/// page of a snapshot object), its count of packs, and its packs when they
/// were read.
struct PageRef {
    first: PackKey,
    name: Option<SnapName>,
    count: u64,
    packs: Option<Vec<PackName>>,
}

impl PageRef {
    /// The packs that it holds in RAM.
    fn held(&self) -> usize {
        self.packs.as_ref().map_or(0, Vec::len)
    }
}

/// The packs of `want` (in rising order of the key) that the list `list`
/// holds. It reads only the pages whose key range holds a pack of `want`.
pub fn find_in(store: &Store, list: SnapName, want: &[PackName]) -> Result<Vec<PackName>> {
    let mut found = Vec::new();
    if want.is_empty() {
        return Ok(found);
    }
    let mut r = ListReader::open(store, list)?;
    let mut cur = r.next_ref()?;
    let mut at = 0usize;
    while let Some(page) = cur.take() {
        let next = r.next_ref()?;
        let end = next.as_ref().map(|n| n.first);
        at += want[at..].partition_point(|p| p.key < page.first);
        let to = at + want[at..].partition_point(|p| end.is_none_or(|e| p.key < e));
        if to > at {
            let packs = r.load(page)?;
            found.extend(want[at..to].iter().filter(|p| packs.binary_search(p).is_ok()));
        }
        at = to;
        if at == want.len() {
            break;
        }
        cur = next;
    }
    Ok(found)
}

/// All packs of the list `base` with `added` and without `removed` (each in
/// rising order of the key), in RAM. Only for the build of a snapshot
/// object, which holds the packs of its dictionary (`snap_make`).
pub fn changed_vec(store: &Store, base: Option<SnapName>, added: &[PackName], removed: &[PackName]) -> Result<Vec<PackName>> {
    let gone = |p: &PackName| removed.binary_search(p).is_ok();
    let mut packs = Vec::new();
    if let Some(name) = base {
        let mut r = ListReader::open(store, name)?;
        while let Some(page) = r.next_page()? {
            packs.extend_from_slice(&page);
        }
    }
    let mut out: Vec<PackName> = Merge { packs: &packs, adds: added, gone: &gone, i: 0, j: 0 }.collect();
    out.shrink_to_fit();
    Ok(out)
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
/// snapshot object. A commit with neither has no pack.
pub fn commit_packs(store: &Store, c: &Commit, each: &mut dyn FnMut(&[PackName]) -> Result<()>) -> Result<()> {
    let Some(name) = list_of(c) else {
        return Ok(());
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
