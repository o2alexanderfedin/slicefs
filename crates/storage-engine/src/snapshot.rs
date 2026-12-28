//! The snapshot metadata object (D-09, OBJ-02): all tree nodes of one
//! published snapshot and its location table, in one byte stream.
//!
//! A [`SnapshotBuilder`] takes nodes and locations in any order and writes
//! the object to a local spool file. A [`SnapshotReader`] reads the object by
//! ranges: one read for the tail and the roots of the indexes (for a small
//! object, the whole object), then only the pages that a lookup needs.
//! The engine writes one at a tag, a seed and an explicit snapshot
//! (`snap_make`), and a reader of such a commit reads from it.
//!
//! # The parts, in order
//!
//! ```text
//! head       64 B   magic "slfssnap", format u32 (11), hash tag u8, role u8
//!                   (0 here; see below), a version u8 (0, but 1 for role
//!                   3: the version of a store index run), 1 zero byte,
//!                   page size u32, 44 zero bytes
//! node pages        sorted by node id; an entry is id 33, kind u8,
//!                   length u32, the bytes of the node
//! [node index pages, only when the node pages are above the top limit]
//! loc pages         sorted by object id; an entry is id 33, pack index u32,
//!                   offset u32, stored length u32, raw length u32, kind u8
//!                   (50 B); the pack index points into the dictionary
//! [loc index pages]
//! dict pages        the pack dictionary, sorted by pack key; an entry is
//!                   pack key 33, pack length u64 (41 B); the index of an
//!                   entry is its place in this order
//! [dict index pages]
//! roots             per part (nodes, locs, dict) in this order: its index,
//!                   or its top index when the part has index pages
//! tail      164 B   see below
//! ```
//!
//! A page holds at most the page size of raw bytes and only whole entries. A
//! page is stored as one zstd frame when that is shorter, else as it is. An
//! index entry (65 B) is: the first id of the page 33, offset u64, stored
//! length u32, raw length u32, the short hash of the stored bytes 16. An
//! index page holds `page size / 65` index entries and is never compressed;
//! a top entry has the same form and points to an index page. A part gets
//! index pages (two levels) when it has more pages than the top limit
//! ([`SnapshotCfg::top_after`], D-17: about 64,000).
//!
//! The tail, at the end of the object: per part (nodes, locs, dict) entries
//! u64, pages u64, root offset u64, root length u64, levels u8 (1 or 2); the
//! origin (writer id 16, number u64); page size u32; hash tag u8; format
//! u32; object length u64; the short hash (first 16 bytes of BLAKE3) of the
//! head, the roots and the tail up to this field; magic 8.
//!
//! # Roles
//!
//! The same form holds the pack-list objects of commits (D-10,
//! `pack_list.rs`). The role byte of the head tells the kind: 0 a snapshot
//! object (this text), 1 the index of a pack list, 2 a page of a pack list,
//! 3 a run of the store index (`store_index.rs`).
//! Role 4 ([`ROLE_INDEX_FILTER`]) is the filter of a run of the store index;
//! it is not in this form (`store_index.rs` has its bytes and its reader).
//! A run has a version byte in the head ([`INDEX_RUN_VERSION`]). A run of
//! another version gives no tail hash for any role, so this build reads it as
//! damage: the index falls back, and the collector keeps it.
//! The tail has no role byte; the tail hash covers the head, so an open finds
//! the role as the one whose head gives the hash ([`SnapshotReader::role`]).
//! A reader of a snapshot commit refuses an object of another role.
//!
//! # Checks
//!
//! The tail hash covers the head, the roots and the tail. An open that reads
//! the object by ranges does not read the head of an object longer than its
//! first read: the head has fixed bytes that follow from the tail, so the hash
//! is of the head that the object must have, and no lookup uses the head
//! bytes. A root entry has
//! the hash of the page or the index page it points to, and an index page
//! entry the hash of its page, so a changed byte anywhere in the head, an
//! index or a page gives `Corrupt`. A node read back is also checked against
//! its id (the store hash of its bytes). The bytes that a location entry
//! points to are in a pack and are checked by their hash when they are read
//! (D-10): a wrong entry is damage, never wrong bytes. Every offset and length
//! from the object is checked against the object length, the page size and
//! the index before a read or an allocation.
//!
//! # Key and origin
//!
//! The key of the object is the store hash (BLAKE3 or SHA-256) of all its
//! bytes (D-17). The builder hashes the bytes as it writes them to the spool
//! file, so the key is known at the end with no second pass. The origin in
//! the tail (writer id and number) is part of the hashed bytes: a caller can
//! make each object unique (D-16, question 2).
//!
//! # RAM
//!
//! The owner rule: no whole map in RAM. The builder holds the buffers of its
//! external sorts ([`SnapshotCfg::sort_bytes`] each, or `fan_in` read
//! buffers in a merge), one page and its compressed form, and a few file
//! buffers. Node bytes, sort runs and index entries go to scratch files in
//! the spool folder. The reader holds the roots (at most [`MAX_ROOTS`]), and
//! in a lookup at most one index page and one page; with
//! [`SnapshotReader::with_cache`] also the kept pages, up to the byte limit of
//! the cache. Both report a model of these buffers as `peak_bytes`.
//!
//! # Sizes (D-18)
//!
//! At 1B files the nodes are about 150 to 200 GB raw (an estimate, not
//! measured: inode, dir and manifest leaves), less after zstd. The location
//! table is 50 B per entry. With pages of 256 KiB, 200 GB is about 800,000
//! node pages: a two-level index with a top index of about 200 entries. One
//! object stays under the 5 TiB limit of one S3 object. A cap with more
//! than one object per snapshot is an open point for the owner (D-09).

use crate::error::{Error, Result, bad};
use crate::pack::{ID, Loc, corrupt, id_at, short_hash, u32_at, u64_at};
use object_core::ObjectId;
use object_core::extsort::{MERGE_FAN_IN, READ_BUF, SORT_CHUNK_BYTES, SortCfg, Sorter, TmpDir};
use object_core::hash::{ObjectHasher, StreamDigest};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use storage::WriterId;

/// The magic of a snapshot object (not the magic of a pack).
const MAGIC: &[u8; 8] = b"slfssnap";
/// The store format that has this object.
pub const FORMAT: u32 = 11;
/// The bytes of the head.
pub const HEAD: usize = 64;
/// The bytes of the tail.
pub const TAIL: usize = 3 * SECTION + 16 + 8 + 4 + 1 + 4 + 8 + 16 + 8;
/// The bytes of an index entry (and of a top entry).
pub const INDEX_ENTRY: usize = ID + 8 + 4 + 4 + 16;
/// The smallest and the largest page size.
pub const MIN_PAGE: usize = 256;
pub const MAX_PAGE: usize = 16 << 20;
/// The most bytes of the roots of the three parts. A reader holds them; an
/// object with more is `Corrupt`, and a builder fails before it writes more.
pub const MAX_ROOTS: u64 = 32 << 20;
/// The default page size: raw bytes of one page.
pub const PAGE_BYTES: usize = 256 << 10;
/// The default top limit (D-17): a part with more pages gets two levels.
pub const TOP_AFTER: u64 = 64_000;

/// The bytes of a part in the tail.
const SECTION: usize = 8 + 8 + 8 + 8 + 1;
/// The head of a node entry: id, kind, length.
const NODE_HEAD: usize = ID + 1 + 4;
/// A location entry: id, pack index, offset, stored, raw, kind.
pub const LOC_ENTRY: usize = ID + 4 + 4 + 4 + 4 + 1;
/// A dictionary entry: pack key, pack length.
pub const DICT_ENTRY: usize = ID + 8;
/// The bytes that the first read takes: the tail, the roots of a small
/// object, or all of it.
pub const FIRST_READ: u64 = 64 << 10;
/// The buffer of a scratch file or of the spool file.
const IO_BUF: usize = 64 << 10;

/// Sort records: a node (id, offset in the node scratch, length, kind), a
/// location by pack (pack key, pack length, id, offset, stored, raw, kind),
/// a location by id (id, pack index, offset, stored, raw, kind).
const NODE_REC: usize = ID + 8 + 4 + 1;
const PACK_REC: usize = ID + 8 + ID + 13;
const ID_REC: usize = ID + 4 + 13;

/// The tail offsets.
const T_WRITER: usize = 3 * SECTION;
const T_NUM: usize = T_WRITER + 16;
const T_PAGE: usize = T_NUM + 8;
const T_TAG: usize = T_PAGE + 4;
const T_FORMAT: usize = T_TAG + 1;
const T_LEN: usize = T_FORMAT + 4;
const T_HASH: usize = T_LEN + 8;
const T_MAGIC: usize = T_HASH + 16;

/// The role of a snapshot object; see the module text.
pub const ROLE_SNAP: u8 = 0;
/// The role of the index object of a pack list (`pack_list.rs`).
pub const ROLE_LIST_INDEX: u8 = 1;
/// The role of a page object of a pack list (`pack_list.rs`).
pub const ROLE_LIST_PAGE: u8 = 2;
/// The role of a run object of the store index (`store_index.rs`, D1): the
/// location part holds the places of the objects of one shard, the
/// dictionary part the packs that they name, and the node part is empty.
pub const ROLE_INDEX_RUN: u8 = 3;
/// The role of a filter object of the store index (`store_index.rs`, D1, D5):
/// the filter of one base shard. It is not a snapshot-form object: its bytes
/// are filter pages and a tail of its own, with this role byte in it.
pub const ROLE_INDEX_FILTER: u8 = 4;
/// The version of the form of a run of the store index, in the head of each
/// role-3 object. Any later change of the run form needs a read path or a
/// conversion for every older version (the store rule since v2.6.0).
pub const INDEX_RUN_VERSION: u8 = 1;
/// The place of the role byte in the head.
const H_ROLE: usize = 13;
/// The place of the version byte in the head (0 for the roles 0 to 2).
const H_VERSION: usize = 14;

/// The head of an object: all its bytes follow from the hash tag, the role
/// and the page size.
fn head_of(tag: u8, role: u8, page_bytes: usize) -> [u8; HEAD] {
    let mut head = [0u8; HEAD];
    head[..8].copy_from_slice(MAGIC);
    head[8..12].copy_from_slice(&FORMAT.to_le_bytes());
    head[12] = tag;
    head[H_ROLE] = role;
    if role == ROLE_INDEX_RUN {
        head[H_VERSION] = INDEX_RUN_VERSION;
    }
    head[16..20].copy_from_slice(&(page_bytes as u32).to_le_bytes());
    head
}

/// The parts, in their order in the object.
const NODES: usize = 0;
const LOCS: usize = 1;
const DICT: usize = 2;

/// Who made an object: a writer id and a number. It is part of the hashed
/// bytes, so two objects of one writer with two numbers have two keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Origin {
    pub writer: WriterId,
    pub num: u64,
}

/// The sizes of a builder.
#[derive(Clone, Copy, Debug)]
pub struct SnapshotCfg {
    /// The most raw bytes of a page ([`MIN_PAGE`] to [`MAX_PAGE`]). A node
    /// entry (38 bytes and the node) must fit in one page.
    pub page_bytes: usize,
    /// A part with more pages than this gets index pages and a top index.
    pub top_after: u64,
    /// The bytes of the buffer of each external sort.
    pub sort_bytes: usize,
    /// The most runs that one merge reads at a time.
    pub fan_in: usize,
    /// The zstd level of the pages.
    pub zstd_level: i32,
}

impl Default for SnapshotCfg {
    fn default() -> Self {
        SnapshotCfg {
            page_bytes: PAGE_BYTES,
            top_after: TOP_AFTER,
            sort_bytes: SORT_CHUNK_BYTES,
            fan_in: MERGE_FAN_IN,
            zstd_level: 1,
        }
    }
}

impl SnapshotCfg {
    fn sort<const N: usize>(&self) -> SortCfg {
        SortCfg { chunk_records: (self.sort_bytes / N).max(1), fan_in: self.fan_in }
    }

    fn check(&self) -> Result<()> {
        if !(MIN_PAGE..=MAX_PAGE).contains(&self.page_bytes) {
            return Err(bad("the snapshot page size is out of range"));
        }
        // The one-level roots of the three parts must fit in MAX_ROOTS.
        if self.top_after == 0 || self.top_after * 3 * INDEX_ENTRY as u64 > MAX_ROOTS {
            return Err(bad("the snapshot top limit is out of range"));
        }
        if self.sort_bytes < PACK_REC || self.fan_in < 2 {
            return Err(bad("the snapshot sort sizes are too small"));
        }
        if !zstd::compression_level_range().contains(&self.zstd_level) {
            return Err(bad("the zstd level is out of range"));
        }
        Ok(())
    }
}

/// The RAM model of the buffer of a sort after `pushes` records.
fn sort_ram(pushes: u64, cfg: SortCfg, n: usize) -> usize {
    pushes.min(cfg.chunk_records as u64) as usize * n
}

/// The RAM model of the end of a sort and its reader: the merge (one read
/// buffer per run, at most `fan_in`, and one write buffer), or the sorted
/// buffer when nothing spilled.
fn finish_ram(pushes: u64, cfg: SortCfg, n: usize) -> usize {
    let chunk = cfg.chunk_records as u64;
    if pushes < chunk {
        return sort_ram(pushes, cfg, n) + READ_BUF;
    }
    let runs = pushes.div_ceil(chunk);
    (runs.min(cfg.fan_in as u64) as usize + 1) * READ_BUF + READ_BUF
}

/// A scratch file for writing, then reading.
fn scratch(dir: &TmpDir, name: &str) -> Result<(PathBuf, BufWriter<File>)> {
    let path = dir.path()?.join(name);
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    Ok((path, BufWriter::with_capacity(IO_BUF, file)))
}

/// Builds a snapshot object from nodes and locations in any order, with
/// bounded RAM (see the module text).
pub struct SnapshotBuilder {
    hasher: &'static dyn ObjectHasher,
    cfg: SnapshotCfg,
    origin: Origin,
    parent: PathBuf,
    /// The scratch files of the build; removed at the end of `finish`.
    work: Arc<TmpDir>,
    /// The bytes of the nodes in the order of `add_node`.
    data: BufWriter<File>,
    data_len: u64,
    nodes: Sorter<NODE_REC>,
    node_n: u64,
    locs: Sorter<PACK_REC>,
    loc_n: u64,
    peak: usize,
    /// The role byte of the head ([`ROLE_SNAP`] unless [`SnapshotBuilder::with_role`]).
    role: u8,
}

impl SnapshotBuilder {
    /// A builder with its scratch files below `dir`. The ids it takes are of
    /// `hasher`, and the key it gives is the hash of `hasher`.
    pub fn new(dir: &Path, hasher: &'static dyn ObjectHasher, cfg: SnapshotCfg, origin: Origin) -> Result<Self> {
        cfg.check()?;
        let work = Arc::new(TmpDir::new(dir)?);
        let (_, data) = scratch(&work, "node-bytes")?;
        let nodes = Sorter::new(Arc::new(TmpDir::new(dir)?), "nodes", cfg.sort::<NODE_REC>());
        let locs = Sorter::new(Arc::new(TmpDir::new(dir)?), "locs", cfg.sort::<PACK_REC>());
        let mut b = SnapshotBuilder {
            hasher,
            cfg,
            origin,
            parent: dir.to_path_buf(),
            work,
            data,
            data_len: 0,
            nodes,
            node_n: 0,
            locs,
            loc_n: 0,
            peak: 0,
            role: ROLE_SNAP,
        };
        b.note(b.add_ram());
        Ok(b)
    }

    /// Makes the object one of another role (a run of the store index).
    pub fn with_role(mut self, role: u8) -> Self {
        self.role = role;
        self
    }

    fn note(&mut self, bytes: usize) {
        self.peak = self.peak.max(bytes);
    }

    /// The RAM model while nodes and locations come in.
    fn add_ram(&self) -> usize {
        sort_ram(self.node_n, self.cfg.sort::<NODE_REC>(), NODE_REC)
            + sort_ram(self.loc_n, self.cfg.sort::<PACK_REC>(), PACK_REC)
            + IO_BUF
    }

    /// The peak of the RAM model so far.
    pub fn peak_bytes(&self) -> usize {
        self.peak
    }

    fn check_id(&self, id: &ObjectId) -> Result<()> {
        match id.tag() == self.hasher.tag() {
            true => Ok(()),
            false => Err(bad("an id of another hash")),
        }
    }

    /// Adds a node. An id given again keeps the bytes of one of the adds.
    pub fn add_node(&mut self, id: ObjectId, kind: u8, bytes: &[u8]) -> Result<()> {
        self.check_id(&id)?;
        if NODE_HEAD + bytes.len() > self.cfg.page_bytes {
            return Err(bad("a node is longer than a snapshot page"));
        }
        self.data.write_all(bytes)?;
        let mut r = [0u8; NODE_REC];
        r[..ID].copy_from_slice(&id.0);
        r[ID..ID + 8].copy_from_slice(&self.data_len.to_le_bytes());
        r[ID + 8..ID + 12].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        r[ID + 12] = kind;
        self.data_len += bytes.len() as u64;
        self.nodes.push(r)?;
        self.node_n += 1;
        self.note(self.add_ram());
        Ok(())
    }

    /// Adds the place of an object in a pack. `loc.pack` is not used: the
    /// pack is `pack_key`, of `pack_len` bytes. An id given again keeps one of
    /// the places.
    pub fn add_location(&mut self, id: ObjectId, pack_key: ObjectId, pack_len: u64, loc: Loc) -> Result<()> {
        self.check_id(&id)?;
        self.check_id(&pack_key)?;
        if loc.end() > pack_len {
            return Err(bad("a location is outside its pack"));
        }
        let mut r = [0u8; PACK_REC];
        r[..ID].copy_from_slice(&pack_key.0);
        r[ID..ID + 8].copy_from_slice(&pack_len.to_be_bytes());
        r[ID + 8..2 * ID + 8].copy_from_slice(&id.0);
        put_loc(&mut r[2 * ID + 8..], &loc);
        self.locs.push(r)?;
        self.loc_n += 1;
        self.note(self.add_ram());
        Ok(())
    }

    /// Writes the object to a spool file and gives it with its key.
    pub fn finish(self) -> Result<Spool> {
        let SnapshotBuilder { hasher, cfg, origin, parent, work, data, data_len, nodes, node_n, locs, loc_n, mut peak, role } =
            self;
        let mut note = |bytes: usize| peak = peak.max(bytes);
        let node_sort = cfg.sort::<NODE_REC>();
        let id_sort = cfg.sort::<ID_REC>();
        let data = data.into_inner().map_err(|e| e.into_error())?;

        // Pass 1: the locations by pack key give each pack its index, and
        // the dictionary goes to a scratch file.
        let (dict_path, mut dict) = scratch(&work, "dict")?;
        let mut by_id = Sorter::<ID_REC>::new(Arc::new(TmpDir::new(&parent)?), "locs-by-id", id_sort);
        let (mut packs, mut id_n) = (0u64, 0u64);
        {
            let sorted = locs.finish()?;
            let mut r = sorted.reader()?;
            let mut last: Option<([u8; ID], u64)> = None;
            while let Some(rec) = r.next_rec()? {
                let key: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
                let len = u64::from_be_bytes(rec[ID..ID + 8].try_into().expect("8 bytes"));
                match last {
                    Some((k, l)) if k == key => {
                        if l != len {
                            return Err(bad("one pack key with two lengths"));
                        }
                    }
                    _ => {
                        if packs > u64::from(u32::MAX) {
                            return Err(bad("too many packs for one snapshot"));
                        }
                        dict.write_all(&key)?;
                        dict.write_all(&len.to_le_bytes())?;
                        packs += 1;
                        last = Some((key, len));
                    }
                }
                let mut out = [0u8; ID_REC];
                out[..ID].copy_from_slice(&rec[ID + 8..2 * ID + 8]);
                out[ID..ID + 4].copy_from_slice(&((packs - 1) as u32).to_le_bytes());
                out[ID + 4..].copy_from_slice(&rec[2 * ID + 8..]);
                by_id.push(out)?;
                id_n += 1;
            }
            note(
                sort_ram(node_n, node_sort, NODE_REC)
                    + finish_ram(loc_n, cfg.sort::<PACK_REC>(), PACK_REC)
                    + sort_ram(id_n, id_sort, ID_REC)
                    + IO_BUF,
            );
        }
        drop(dict.into_inner().map_err(|e| e.into_error())?);

        let spool_dir = Arc::new(TmpDir::new(&parent)?);
        let (path, w) = scratch(&spool_dir, "snapshot")?;
        let mut out = Out::new(w, hasher, &cfg)?;
        let head = head_of(hasher.tag(), role, cfg.page_bytes);
        out.put(&head)?;
        let mut roots: Vec<Root> = Vec::with_capacity(3);

        // The node pages, in id order. A repeated id keeps its first record.
        {
            let mut pages = Pages::new(&work, "node-index", &cfg)?;
            let sorted = nodes.finish()?;
            let mut r = sorted.reader()?;
            let mut last: Option<[u8; ID]> = None;
            while let Some(rec) = r.next_rec()? {
                let id: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
                if last == Some(id) {
                    continue;
                }
                last = Some(id);
                let off = u64_at(&rec, ID);
                let len = u32_at(&rec, ID + 8) as usize;
                if off + len as u64 > data_len {
                    return Err(Error::Corrupt("the node scratch file is short".into()));
                }
                let raw = pages.start(&mut out, &id, NODE_HEAD + len)?;
                let at = raw.len();
                raw.extend_from_slice(&id);
                raw.push(rec[ID + 12]);
                raw.extend_from_slice(&(len as u32).to_le_bytes());
                raw.resize(at + NODE_HEAD + len, 0);
                data.read_exact_at(&mut raw[at + NODE_HEAD..], off)?;
                note(finish_ram(node_n, node_sort, NODE_REC) + sort_ram(id_n, id_sort, ID_REC) + pages.ram(&out));
            }
            roots.push(pages.close(&mut out, &work, "node-top", &cfg)?);
        }
        drop(data);

        // The location pages, in id order. A repeated id keeps its first
        // record (the lowest pack index).
        {
            let mut pages = Pages::new(&work, "loc-index", &cfg)?;
            let sorted = by_id.finish()?;
            let mut r = sorted.reader()?;
            let mut last: Option<[u8; ID]> = None;
            while let Some(rec) = r.next_rec()? {
                let id: [u8; ID] = rec[..ID].try_into().expect("33 bytes");
                if last == Some(id) {
                    continue;
                }
                last = Some(id);
                pages.start(&mut out, &id, LOC_ENTRY)?.extend_from_slice(&rec);
                note(finish_ram(id_n, id_sort, ID_REC) + pages.ram(&out));
            }
            roots.push(pages.close(&mut out, &work, "loc-top", &cfg)?);
        }

        // The dictionary pages.
        {
            let mut pages = Pages::new(&work, "dict-index", &cfg)?;
            let mut r = BufReader::with_capacity(IO_BUF, File::open(&dict_path)?);
            let mut e = [0u8; DICT_ENTRY];
            for _ in 0..packs {
                r.read_exact(&mut e)?;
                let key: [u8; ID] = e[..ID].try_into().expect("33 bytes");
                pages.start(&mut out, &key, DICT_ENTRY)?.extend_from_slice(&e);
            }
            note(IO_BUF + pages.ram(&out));
            roots.push(pages.close(&mut out, &work, "dict-top", &cfg)?);
        }

        // The roots, then the tail.
        note(IO_BUF + out.ram());
        let (file, key, len) = seal(out, &head, &roots, origin, &cfg, hasher)?;
        drop(work);
        Ok(Spool { key, len, peak_bytes: peak, path, file, _dir: spool_dir })
    }
}

/// Writes the roots and the tail after the parts, and ends the spool file.
/// Gives the file, the key and the length of the object.
fn seal(
    mut out: Out,
    head: &[u8; HEAD],
    roots: &[Root],
    origin: Origin,
    cfg: &SnapshotCfg,
    hasher: &dyn ObjectHasher,
) -> Result<(File, ObjectId, u64)> {
    let roots_bytes: u64 = roots.iter().map(|r| r.len).sum();
    if roots_bytes > MAX_ROOTS {
        return Err(bad("the snapshot roots are too long; use a larger page size"));
    }
    let mut tail = [0u8; TAIL];
    let mut check = blake3::Hasher::new();
    check.update(head);
    let mut buf = vec![0u8; IO_BUF];
    for (i, root) in roots.iter().enumerate() {
        let s = &mut tail[i * SECTION..(i + 1) * SECTION];
        s[..8].copy_from_slice(&root.entries.to_le_bytes());
        s[8..16].copy_from_slice(&root.pages.to_le_bytes());
        s[16..24].copy_from_slice(&out.pos.to_le_bytes());
        s[24..32].copy_from_slice(&root.len.to_le_bytes());
        s[32] = root.levels;
        let mut f = File::open(&root.path)?;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            check.update(&buf[..n]);
            out.put(&buf[..n])?;
        }
    }
    tail[T_WRITER..T_NUM].copy_from_slice(&origin.writer.0.to_le_bytes());
    tail[T_NUM..T_PAGE].copy_from_slice(&origin.num.to_le_bytes());
    tail[T_PAGE..T_TAG].copy_from_slice(&(cfg.page_bytes as u32).to_le_bytes());
    tail[T_TAG] = hasher.tag();
    tail[T_FORMAT..T_LEN].copy_from_slice(&FORMAT.to_le_bytes());
    let len = out.pos + TAIL as u64;
    tail[T_LEN..T_HASH].copy_from_slice(&len.to_le_bytes());
    check.update(&tail[..T_HASH]);
    tail[T_HASH..T_MAGIC].copy_from_slice(&check.finalize().as_bytes()[..16]);
    tail[T_MAGIC..].copy_from_slice(MAGIC);
    out.put(&tail)?;
    let (file, key) = out.finish()?;
    Ok((file, key, len))
}

/// Gives the next node entry (id, bytes) of a sorted object, or `None`.
pub(crate) type NodeSource<'a> = dyn FnMut() -> Result<Option<([u8; ID], Vec<u8>)>> + 'a;
/// Gives the next dictionary entry (key, length) of a sorted object, or
/// `None`.
pub(crate) type DictSource<'a> = dyn FnMut() -> Result<Option<([u8; ID], u64)>> + 'a;

/// Writes an object of `role` whose parts come sorted, with no sort and no
/// node scratch file: the pack-list objects (`pack_list.rs`). `nodes` gives
/// the node entries (id, bytes; kind 0) and `dict` the dictionary entries
/// (key, length), each in strictly rising order of the id or the key, or
/// `None` at the end. The location part is empty. RAM: one page, its
/// compressed form, and the file buffers.
pub(crate) fn write_sorted(
    dir: &Path,
    hasher: &'static dyn ObjectHasher,
    cfg: &SnapshotCfg,
    origin: Origin,
    role: u8,
    nodes: &mut NodeSource<'_>,
    dict: &mut DictSource<'_>,
) -> Result<Spool> {
    cfg.check()?;
    let work = TmpDir::new(dir)?;
    let spool_dir = Arc::new(TmpDir::new(dir)?);
    let (path, w) = scratch(&spool_dir, "snapshot")?;
    let mut out = Out::new(w, hasher, cfg)?;
    let head = head_of(hasher.tag(), role, cfg.page_bytes);
    out.put(&head)?;
    let order = || bad("the entries of a sorted object are not in order");
    let mut roots: Vec<Root> = Vec::with_capacity(3);
    {
        let mut pages = Pages::new(&work, "node-index", cfg)?;
        pages.compress = false;
        let mut last: Option<[u8; ID]> = None;
        while let Some((id, bytes)) = nodes()? {
            if last.is_some_and(|l| l >= id) {
                return Err(order());
            }
            if id[0] != hasher.tag() {
                return Err(bad("an id of another hash"));
            }
            if NODE_HEAD + bytes.len() > cfg.page_bytes {
                return Err(bad("a node is longer than a snapshot page"));
            }
            last = Some(id);
            let raw = pages.start(&mut out, &id, NODE_HEAD + bytes.len())?;
            raw.extend_from_slice(&id);
            raw.push(0);
            raw.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            raw.extend_from_slice(&bytes);
        }
        roots.push(pages.close(&mut out, &work, "node-top", cfg)?);
    }
    roots.push(Pages::new(&work, "loc-index", cfg)?.close(&mut out, &work, "loc-top", cfg)?);
    {
        let mut pages = Pages::new(&work, "dict-index", cfg)?;
        pages.compress = false;
        let mut last: Option<[u8; ID]> = None;
        let mut n = 0u64;
        while let Some((key, len)) = dict()? {
            if last.is_some_and(|l| l >= key) {
                return Err(order());
            }
            n += 1;
            if n > 1 << 32 {
                return Err(bad("too many packs for one object"));
            }
            last = Some(key);
            let raw = pages.start(&mut out, &key, DICT_ENTRY)?;
            raw.extend_from_slice(&key);
            raw.extend_from_slice(&len.to_le_bytes());
        }
        roots.push(pages.close(&mut out, &work, "dict-top", cfg)?);
    }
    let (file, key, len) = seal(out, &head, &roots, origin, cfg, hasher)?;
    drop(work);
    let peak_bytes = cfg.page_bytes + zstd::zstd_safe::compress_bound(cfg.page_bytes) + 3 * IO_BUF;
    Ok(Spool { key, len, peak_bytes, path, file, _dir: spool_dir })
}

/// Writes a location (without its pack) as offset, stored, raw, kind.
fn put_loc(b: &mut [u8], loc: &Loc) {
    b[..4].copy_from_slice(&loc.off.to_le_bytes());
    b[4..8].copy_from_slice(&loc.stored.to_le_bytes());
    b[8..12].copy_from_slice(&loc.raw.to_le_bytes());
    b[12] = loc.kind;
}

/// The spool file as it is written: each byte goes to the file and to the
/// stream digest of the store hash.
struct Out {
    w: BufWriter<File>,
    digest: Box<dyn StreamDigest>,
    pos: u64,
    z: zstd::bulk::Compressor<'static>,
    zbuf: Vec<u8>,
}

impl Out {
    fn new(w: BufWriter<File>, hasher: &dyn ObjectHasher, cfg: &SnapshotCfg) -> Result<Self> {
        let z = zstd::bulk::Compressor::new(cfg.zstd_level)?;
        let zbuf = Vec::with_capacity(zstd::zstd_safe::compress_bound(cfg.page_bytes));
        Ok(Out { w, digest: hasher.stream(), pos: 0, z, zbuf })
    }

    fn ram(&self) -> usize {
        IO_BUF + self.zbuf.capacity()
    }

    fn put(&mut self, b: &[u8]) -> Result<()> {
        self.w.write_all(b)?;
        self.digest.update(b);
        self.pos += b.len() as u64;
        Ok(())
    }

    /// Writes a page (one zstd frame when shorter) and gives its index entry.
    fn page(&mut self, first: &[u8; ID], raw: &[u8], compress: bool) -> Result<[u8; INDEX_ENTRY]> {
        self.zbuf.clear();
        let small = compress
            && matches!(self.z.compress_to_buffer(raw, &mut self.zbuf), Ok(n) if n < raw.len());
        let off = self.pos;
        let zbuf = std::mem::take(&mut self.zbuf);
        let stored: &[u8] = if small { &zbuf } else { raw };
        let mut e = [0u8; INDEX_ENTRY];
        e[..ID].copy_from_slice(first);
        e[ID..ID + 8].copy_from_slice(&off.to_le_bytes());
        e[ID + 8..ID + 12].copy_from_slice(&(stored.len() as u32).to_le_bytes());
        e[ID + 12..ID + 16].copy_from_slice(&(raw.len() as u32).to_le_bytes());
        e[ID + 16..].copy_from_slice(&short_hash(stored));
        let r = self.put(stored);
        self.zbuf = zbuf;
        r.map(|()| e)
    }

    fn finish(self) -> Result<(File, ObjectId)> {
        let file = self.w.into_inner().map_err(|e| e.into_error())?;
        Ok((file, self.digest.finish()))
    }
}

/// The root of a part: its counts and the scratch file of its root bytes.
struct Root {
    entries: u64,
    pages: u64,
    levels: u8,
    path: PathBuf,
    len: u64,
}

/// The pages of one part as they are written: the open page and the index
/// entries in a scratch file.
struct Pages {
    page_bytes: usize,
    /// Pages of random keys (a pack list) are stored as they are.
    compress: bool,
    raw: Vec<u8>,
    first: [u8; ID],
    pages: u64,
    entries: u64,
    index_path: PathBuf,
    index: BufWriter<File>,
}

impl Pages {
    fn new(work: &TmpDir, name: &str, cfg: &SnapshotCfg) -> Result<Self> {
        let (index_path, index) = scratch(work, name)?;
        Ok(Pages {
            page_bytes: cfg.page_bytes,
            compress: true,
            raw: Vec::with_capacity(cfg.page_bytes),
            first: [0; ID],
            pages: 0,
            entries: 0,
            index_path,
            index,
        })
    }

    fn ram(&self, out: &Out) -> usize {
        self.raw.capacity() + IO_BUF + out.ram()
    }

    /// The open page, with room for an entry of `n` bytes with this id.
    fn start(&mut self, out: &mut Out, id: &[u8; ID], n: usize) -> Result<&mut Vec<u8>> {
        if !self.raw.is_empty() && self.raw.len() + n > self.page_bytes {
            self.flush(out)?;
        }
        if self.raw.is_empty() {
            self.first = *id;
        }
        self.entries += 1;
        Ok(&mut self.raw)
    }

    fn flush(&mut self, out: &mut Out) -> Result<()> {
        if self.raw.is_empty() {
            return Ok(());
        }
        let e = out.page(&self.first, &self.raw, self.compress)?;
        self.index.write_all(&e)?;
        self.pages += 1;
        self.raw.clear();
        Ok(())
    }

    /// Ends the part. Above the top limit, the index goes into index pages
    /// now, and the root is the top index; else the root is the index.
    fn close(mut self, out: &mut Out, work: &TmpDir, top: &str, cfg: &SnapshotCfg) -> Result<Root> {
        self.flush(out)?;
        drop(self.index.into_inner().map_err(|e| e.into_error())?);
        let root = |path, levels, len| Root { entries: self.entries, pages: self.pages, levels, path, len };
        if self.pages <= cfg.top_after {
            return Ok(root(self.index_path, 1, self.pages * INDEX_ENTRY as u64));
        }
        let per = cfg.page_bytes / INDEX_ENTRY;
        let (top_path, mut w) = scratch(work, top)?;
        let mut r = BufReader::with_capacity(IO_BUF, File::open(&self.index_path)?);
        let mut page = vec![0u8; per * INDEX_ENTRY];
        let (mut left, mut tops) = (self.pages, 0u64);
        while left > 0 {
            let n = left.min(per as u64) as usize;
            let p = &mut page[..n * INDEX_ENTRY];
            r.read_exact(p)?;
            let first: [u8; ID] = p[..ID].try_into().expect("33 bytes");
            w.write_all(&out.page(&first, p, false)?)?;
            left -= n as u64;
            tops += 1;
        }
        drop(w.into_inner().map_err(|e| e.into_error())?);
        Ok(root(top_path, 2, tops * INDEX_ENTRY as u64))
    }
}

/// A built snapshot object: a spool file and its key. The file and its
/// folder are removed when the spool is dropped.
pub struct Spool {
    /// The store hash of all bytes of the object.
    pub key: ObjectId,
    /// The bytes of the object.
    pub len: u64,
    /// The peak of the RAM model of the build.
    pub peak_bytes: usize,
    path: PathBuf,
    file: File,
    _dir: Arc<TmpDir>,
}

impl Spool {
    /// The spool file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The open spool file, for the store to read from (positional reads).
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Reads the bytes at `off` (all of `buf`).
    pub fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        if off.checked_add(buf.len() as u64).is_none_or(|end| end > self.len) {
            return Err(bad("a read past the end of the spool"));
        }
        Ok(self.file.read_exact_at(buf, off)?)
    }
}

/// One part of a read object, from the tail.
#[derive(Clone, Copy, Debug)]
struct Sec {
    entries: u64,
    pages: u64,
    /// The root bytes, as a range of `SnapshotReader::roots`.
    root: (usize, usize),
    levels: u8,
}

/// An index entry (or a top entry) of a read object.
#[derive(Clone, Copy)]
struct Entry {
    first: [u8; ID],
    off: u64,
    stored: u32,
    raw: u32,
    hash: [u8; 16],
}

fn entry_at(b: &[u8], i: usize) -> Entry {
    let at = i * INDEX_ENTRY;
    Entry {
        first: b[at..at + ID].try_into().expect("33 bytes"),
        off: u64_at(b, at + ID),
        stored: u32_at(b, at + ID + 8),
        raw: u32_at(b, at + ID + 12),
        hash: b[at + ID + 16..at + INDEX_ENTRY].try_into().expect("16 bytes"),
    }
}

/// The last of `n` entries of `b` whose first id is at most `key`.
fn last_le(b: &[u8], n: usize, key: &[u8; ID]) -> Option<usize> {
    let mut lo = 0;
    let mut hi = n;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let at = mid * INDEX_ENTRY;
        if b[at..at + ID] <= key[..] {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo.checked_sub(1)
}

/// An index page cached in a walk: its number and its bytes.
type IndexPage = Option<(u64, Arc<Vec<u8>>)>;

/// Reads a snapshot object by ranges. `read(off, buf)` fills all of `buf`
/// with the bytes of the object at `off`, or fails.
///
/// A reader is `Sync` when `read` is: many threads can look up at the same
/// time, and no lock of the reader is held over a call of `read` (#524).
pub struct SnapshotReader<R> {
    read: R,
    len: u64,
    hasher: &'static dyn ObjectHasher,
    page_bytes: usize,
    role: u8,
    origin: Origin,
    secs: [Sec; 3],
    roots: Vec<u8>,
    roots_start: u64,
    /// The whole object, when it is not longer than the first read.
    whole: Option<Vec<u8>>,
    /// The pages after their check and unpack, when the caller set a cache.
    cache: Option<crate::snap_file::PageCache>,
    peak: AtomicUsize,
}

impl<R: Fn(u64, &mut [u8]) -> Result<()>> SnapshotReader<R> {
    /// Opens an object of `len` bytes, made with `hasher`. It reads the tail
    /// and the roots (one read for a small object), and checks them.
    pub fn open(read: R, len: u64, hasher: &'static dyn ObjectHasher) -> Result<Self> {
        Self::open_with(read, len, hasher, FIRST_READ)
    }

    /// [`SnapshotReader::open`] with a first read of up to `first` bytes (at
    /// least the first read of `open`). The roots of a large object can be
    /// longer than 64 KiB; when they are in the first read, the open is one
    /// read. When they are not, a second read gets them.
    pub fn open_with(read: R, len: u64, hasher: &'static dyn ObjectHasher, first: u64) -> Result<Self> {
        Self::open_paged(read, len, hasher, first.max(FIRST_READ))
    }

    /// Opens a snapshot already copied to local scratch. A smaller first
    /// read avoids retaining the entire small object in RAM when its pages
    /// can be fetched cheaply from the local copy. The same checks apply.
    pub(crate) fn open_paged(read: R, len: u64, hasher: &'static dyn ObjectHasher, first: u64) -> Result<Self> {
        let bad = || Error::Store(corrupt("snapshot.tail"));
        if len < (HEAD + TAIL) as u64 {
            return Err(bad());
        }
        let first = len.min(first.max(TAIL as u64));
        let mut buf = vec![0u8; first as usize];
        read(len - first, &mut buf)?;
        let tail: [u8; TAIL] = buf[buf.len() - TAIL..].try_into().expect("a tail");
        let page_bytes = u32_at(&tail, T_PAGE) as usize;
        if &tail[T_MAGIC..] != MAGIC
            || u64_at(&tail, T_LEN) != len
            || u32_at(&tail, T_FORMAT) != FORMAT
            || tail[T_TAG] != hasher.tag()
            || !(MIN_PAGE..=MAX_PAGE).contains(&page_bytes)
        {
            return Err(bad());
        }
        let end = len - TAIL as u64;
        let roots_start = u64_at(&tail, 16);
        if roots_start < HEAD as u64 || roots_start > end || end - roots_start > MAX_ROOTS {
            return Err(bad());
        }
        let per_index = (page_bytes / INDEX_ENTRY) as u64;
        let mut secs = [Sec { entries: 0, pages: 0, root: (0, 0), levels: 0 }; 3];
        let mut at = roots_start;
        for (i, sec) in secs.iter_mut().enumerate() {
            let s = &tail[i * SECTION..(i + 1) * SECTION];
            let (entries, pages, off, rlen, levels) = (u64_at(s, 0), u64_at(s, 8), u64_at(s, 16), u64_at(s, 24), s[32]);
            if off != at || rlen > end - at {
                return Err(bad());
            }
            let roots = match levels {
                1 => pages,
                2 if pages > 0 => pages.div_ceil(per_index),
                _ => return Err(bad()),
            };
            let fixed = match i {
                LOCS => Some(LOC_ENTRY),
                DICT => Some(DICT_ENTRY),
                _ => None,
            };
            let pages_ok = match fixed {
                Some(e) => pages == entries.div_ceil((page_bytes / e) as u64),
                None => pages <= entries && (pages == 0) == (entries == 0),
            };
            if !pages_ok || roots.checked_mul(INDEX_ENTRY as u64) != Some(rlen) || (i == DICT && entries > 1 << 32) {
                return Err(bad());
            }
            let from = (off - roots_start) as usize;
            *sec = Sec { entries, pages, root: (from, from + rlen as usize), levels };
            at += rlen;
        }
        if at != end {
            return Err(bad());
        }
        // The roots, from the first read or in a second one.
        let rn = (end - roots_start) as usize;
        let roots = if roots_start >= len - first {
            let from = (roots_start - (len - first)) as usize;
            buf[from..from + rn].to_vec()
        } else {
            let mut r = vec![0u8; rn];
            read(roots_start, &mut r)?;
            r
        };
        // The head of an object that the first read does not hold is not
        // read: its bytes follow from the tail and the role, and no lookup
        // uses them. So the open of a large object is one read (#524, D-7).
        // The role is the one whose head gives the tail hash.
        let hashes = |role: u8| {
            let mut check = blake3::Hasher::new();
            check.update(&head_of(hasher.tag(), role, page_bytes));
            check.update(&roots);
            check.update(&tail[..T_HASH]);
            check.finalize().as_bytes()[..16] == tail[T_HASH..T_MAGIC]
        };
        let role = [ROLE_SNAP, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_INDEX_RUN].into_iter().find(|r| hashes(*r)).ok_or_else(bad)?;
        if first == len && buf[..HEAD] != head_of(hasher.tag(), role, page_bytes) {
            return Err(bad());
        }
        let origin = Origin {
            writer: WriterId(u128::from_le_bytes(tail[T_WRITER..T_NUM].try_into().expect("16 bytes"))),
            num: u64_at(&tail, T_NUM),
        };
        let whole = (first == len).then_some(buf);
        let held = roots.len() + whole.as_ref().map_or(0, Vec::len);
        Ok(SnapshotReader {
            read,
            len,
            hasher,
            page_bytes,
            role,
            origin,
            secs,
            roots,
            roots_start,
            whole,
            cache: None,
            peak: AtomicUsize::new(held),
        })
    }

    /// Keeps the pages that lookups read, after their check and unpack, up to
    /// `bytes` in all. A lookup of a kept page reads nothing; the lock of the
    /// cache covers its map and its use order, and no read.
    pub fn with_cache(mut self, bytes: usize) -> Self {
        self.cache = Some(crate::snap_file::PageCache::new(bytes));
        self
    }

    /// The bytes of the pages in the cache now (0 with no cache).
    pub fn cache_bytes(&self) -> usize {
        self.cache.as_ref().map_or(0, crate::snap_file::PageCache::bytes)
    }

    /// The role of the object: [`ROLE_SNAP`], [`ROLE_LIST_INDEX`],
    /// [`ROLE_LIST_PAGE`] or [`ROLE_INDEX_RUN`].
    pub fn role(&self) -> u8 {
        self.role
    }

    /// The origin in the tail.
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// The nodes in the object.
    pub fn node_count(&self) -> u64 {
        self.secs[NODES].entries
    }

    /// The locations in the object.
    pub fn location_count(&self) -> u64 {
        self.secs[LOCS].entries
    }

    /// The packs in the dictionary.
    pub fn pack_count(&self) -> u64 {
        self.secs[DICT].entries
    }

    /// The bytes of the roots, which the reader holds while it is open.
    pub fn root_bytes(&self) -> usize {
        self.roots.len()
    }

    /// The retained metadata and small-object copy, excluding the page cache.
    pub(crate) fn resident_bytes(&self) -> usize {
        self.roots.len() + self.whole.as_ref().map_or(0, Vec::len)
    }

    /// The peak of the RAM model of the reader: the roots (and the whole
    /// object when it is small), and the pages a call held at one time.
    pub fn peak_bytes(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    fn note(&self, transient: usize) {
        let held = self.roots.len() + self.whole.as_ref().map_or(0, Vec::len) + self.cache_bytes();
        self.peak.fetch_max(held + transient, Ordering::Relaxed);
    }

    /// The bytes at `off`; the range is checked before the allocation.
    fn get(&self, off: u64, n: usize) -> Result<Vec<u8>> {
        if off.checked_add(n as u64).is_none_or(|e| e > self.len) {
            return Err(Error::Store(corrupt("snapshot.range")));
        }
        if let Some(w) = &self.whole {
            return Ok(w[off as usize..off as usize + n].to_vec());
        }
        let mut b = vec![0u8; n];
        (self.read)(off, &mut b)?;
        Ok(b)
    }

    /// The raw bytes of the page or the index page of `e`. Its range and its
    /// sizes are checked before the read, its hash after it.
    fn fetch(&self, e: &Entry, index: bool, held: usize) -> Result<Arc<Vec<u8>>> {
        if let Some(kept) = self.cache.as_ref().and_then(|c| c.get(e.off, &e.hash)) {
            return Ok(kept);
        }
        let page = Arc::new(self.fetch_new(e, index, held)?);
        if let Some(c) = &self.cache {
            c.put(e.off, e.hash, Arc::clone(&page));
        }
        Ok(page)
    }

    fn fetch_new(&self, e: &Entry, index: bool, held: usize) -> Result<Vec<u8>> {
        let bad = || Error::Store(corrupt("snapshot.page"));
        let (stored, raw) = (e.stored as usize, e.raw as usize);
        if raw > self.page_bytes
            || stored == 0
            || stored > raw
            || (index && stored != raw)
            || e.off < HEAD as u64
            || e.off.checked_add(stored as u64).is_none_or(|end| end > self.roots_start)
        {
            return Err(bad());
        }
        let b = self.get(e.off, stored)?;
        self.note(held + stored);
        if short_hash(&b) != e.hash {
            return Err(bad());
        }
        if stored == raw {
            return Ok(b);
        }
        let p = zstd::bulk::decompress(&b, raw).map_err(|_| bad())?;
        self.note(held + stored + p.capacity());
        if p.len() != raw {
            return Err(bad());
        }
        Ok(p)
    }

    /// The index entry of page `p` of a part; an index page that it reads
    /// stays in `cache`.
    fn entry(&self, s: &Sec, p: u64, cache: &mut IndexPage) -> Result<Entry> {
        let root = &self.roots[s.root.0..s.root.1];
        if s.levels == 1 {
            return Ok(entry_at(root, p as usize));
        }
        let per = (self.page_bytes / INDEX_ENTRY) as u64;
        let q = p / per;
        if cache.as_ref().is_none_or(|(n, _)| *n != q) {
            *cache = None;
            *cache = Some((q, self.index_page(s, q)?));
        }
        let (_, page) = cache.as_ref().expect("an index page");
        Ok(entry_at(page, (p % per) as usize))
    }

    /// Index page `q` of a two-level part, checked.
    fn index_page(&self, s: &Sec, q: u64) -> Result<Arc<Vec<u8>>> {
        let per = (self.page_bytes / INDEX_ENTRY) as u64;
        let top = entry_at(&self.roots[s.root.0..s.root.1], q as usize);
        let want = (s.pages - q * per).min(per) as usize * INDEX_ENTRY;
        if top.raw as usize != want {
            return Err(Error::Store(corrupt("snapshot.index")));
        }
        let b = self.fetch(&top, true, 0)?;
        if b[..ID] != top.first {
            return Err(Error::Store(corrupt("snapshot.index")));
        }
        Ok(b)
    }

    /// The page number and the index entry of the page of a part that can
    /// hold `key`.
    fn find(&self, s: &Sec, key: &[u8; ID], cache: &mut IndexPage) -> Result<Option<(u64, Entry)>> {
        let root = &self.roots[s.root.0..s.root.1];
        let n = root.len() / INDEX_ENTRY;
        let Some(i) = last_le(root, n, key) else { return Ok(None) };
        if s.levels == 1 {
            return Ok(Some((i as u64, entry_at(root, i))));
        }
        let page = self.index_page(s, i as u64)?;
        let j = last_le(&page, page.len() / INDEX_ENTRY, key).ok_or_else(|| Error::Store(corrupt("snapshot.index")))?;
        let per = (self.page_bytes / INDEX_ENTRY) as u64;
        let e = entry_at(&page, j);
        *cache = Some((i as u64, page));
        Ok(Some((i as u64 * per + j as u64, e)))
    }

    /// The raw bytes of page `p` of part `part`, checked: it starts with the
    /// first id of its entry, and a page of fixed entries has its count.
    fn page(&self, part: usize, p: u64, e: &Entry, held: usize) -> Result<Arc<Vec<u8>>> {
        let bad = || Error::Store(corrupt("snapshot.page"));
        let s = &self.secs[part];
        let b = self.fetch(e, false, held)?;
        if b.len() < ID || b[..ID] != e.first {
            return Err(bad());
        }
        let size = match part {
            LOCS => LOC_ENTRY,
            DICT => DICT_ENTRY,
            _ => return Ok(b),
        };
        let per = (self.page_bytes / size) as u64;
        let want = (s.entries - p * per).min(per) as usize * size;
        match b.len() == want {
            true => Ok(b),
            false => Err(bad()),
        }
    }

    /// The kind and the bytes of a node, or `None` if it is not in the
    /// object. The bytes are checked against the id.
    pub fn node(&self, id: &ObjectId) -> Result<Option<(u8, Vec<u8>)>> {
        let s = self.secs[NODES];
        let mut cache = None;
        let Some((p, e)) = self.find(&s, &id.0, &mut cache)? else { return Ok(None) };
        let held = cache.as_ref().map_or(0, |(_, b)| b.len());
        let page = self.page(NODES, p, &e, held)?;
        let mut at = 0;
        while at < page.len() {
            let (eid, kind, bytes) = node_at(&page, at)?;
            at += NODE_HEAD + bytes.len();
            if eid == *id {
                if self.hasher.id(bytes) != *id {
                    return Err(Error::Store(corrupt("snapshot.node")));
                }
                return Ok(Some((kind, bytes.to_vec())));
            }
        }
        Ok(None)
    }

    /// The pack key, the pack length and the place of an object, or `None`
    /// if it is not in the object. `Loc::pack` is the index of the pack in
    /// the dictionary.
    pub fn location(&self, id: &ObjectId) -> Result<Option<(ObjectId, u64, Loc)>> {
        let Some(loc) = self.place(id)? else { return Ok(None) };
        let (key, len) = self.pack(loc.pack as u32)?;
        Ok(Some((key, len, loc)))
    }

    /// The place of an object with no read of the dictionary, or `None` if it
    /// is not in the object. `Loc::pack` is the index of the pack in the
    /// dictionary (checked against the count of the dictionary).
    pub fn place(&self, id: &ObjectId) -> Result<Option<Loc>> {
        let s = self.secs[LOCS];
        let mut cache = None;
        let Some((p, e)) = self.find(&s, &id.0, &mut cache)? else { return Ok(None) };
        let held = cache.as_ref().map_or(0, |(_, b)| b.len());
        let page = self.page(LOCS, p, &e, held)?;
        let n = page.len() / LOC_ENTRY;
        let found = (0..n).find(|i| page[i * LOC_ENTRY..i * LOC_ENTRY + ID] == id.0);
        let Some(i) = found else { return Ok(None) };
        let (_, loc) = self.loc_at(&page, i)?;
        Ok(Some(loc))
    }

    fn loc_at(&self, page: &[u8], i: usize) -> Result<(ObjectId, Loc)> {
        let at = i * LOC_ENTRY;
        let loc = Loc {
            pack: u64::from(u32_at(page, at + ID)),
            off: u32_at(page, at + ID + 4),
            stored: u32_at(page, at + ID + 8),
            raw: u32_at(page, at + ID + 12),
            kind: page[at + ID + 16],
        };
        match loc.pack < self.secs[DICT].entries {
            true => Ok((id_at(page, at), loc)),
            false => Err(Error::Store(corrupt("snapshot.location"))),
        }
    }

    /// The pack key and the pack length of dictionary entry `index`.
    pub fn pack(&self, index: u32) -> Result<(ObjectId, u64)> {
        let s = self.secs[DICT];
        if u64::from(index) >= s.entries {
            return Err(bad("no such pack in the dictionary"));
        }
        let per = (self.page_bytes / DICT_ENTRY) as u64;
        let p = u64::from(index) / per;
        let mut cache = None;
        let e = self.entry(&s, p, &mut cache)?;
        let held = cache.as_ref().map_or(0, |(_, b)| b.len());
        let page = self.page(DICT, p, &e, held)?;
        let at = (u64::from(index) % per) as usize * DICT_ENTRY;
        Ok((id_at(&page, at), u64_at(&page, at + ID)))
    }

    /// Calls `f` with the index, the key and the length of each pack of the
    /// dictionary, in order. One page is in RAM at a time.
    pub fn packs(&self, mut f: impl FnMut(u32, &ObjectId, u64)) -> Result<()> {
        let mut w = Walk::new(DICT);
        let mut i = 0u32;
        while let Some(page) = w.next(self)? {
            for at in (0..page.len()).step_by(DICT_ENTRY) {
                f(i, &id_at(&page, at), u64_at(&page, at + ID));
                i = i.wrapping_add(1);
            }
        }
        Ok(())
    }

    /// Calls `f` with each location in id order (`Loc::pack` is the index in
    /// the dictionary). One page is in RAM at a time.
    pub fn each_location(&self, mut f: impl FnMut(&ObjectId, &Loc)) -> Result<()> {
        let mut w = Walk::new(LOCS);
        while let Some(page) = w.next(self)? {
            for i in 0..page.len() / LOC_ENTRY {
                let (id, loc) = self.loc_at(&page, i)?;
                f(&id, &loc);
            }
        }
        Ok(())
    }

    /// Calls `f` with each node id in order.
    pub fn each_node_id(&self, mut f: impl FnMut(&ObjectId)) -> Result<()> {
        let mut ids = self.node_ids();
        while let Some(id) = ids.next()? {
            f(&id);
        }
        Ok(())
    }

    /// The node ids in order, as a cursor (for a merge walk of two objects).
    /// It holds one page and one index page.
    pub fn node_ids(&self) -> NodeIds<'_, R> {
        NodeIds { r: self, c: NodeCursor::default() }
    }

    /// The next node of a walk of all nodes in id order (id, kind, bytes),
    /// or `None` at the end. The cursor holds one page and one index page;
    /// the bytes are not checked against the id (the page hash checks them).
    pub fn next_node(&self, c: &mut NodeCursor) -> Result<Option<(ObjectId, u8, Vec<u8>)>> {
        Ok(self.advance(c)?.map(|(id, kind, at)| (id, kind, c.page[at].to_vec())))
    }

    /// One step of a node walk: the id, the kind and the range of the bytes
    /// in the page of the cursor.
    fn advance(&self, c: &mut NodeCursor) -> Result<Option<(ObjectId, u8, std::ops::Range<usize>)>> {
        while c.at >= c.page.len() {
            c.page = Arc::new(Vec::new());
            match c.walk.next(self)? {
                Some(p) => c.page = p,
                None => return Ok(None),
            }
            c.at = 0;
        }
        let (id, kind, bytes) = node_at(&c.page, c.at)?;
        let at = c.at + NODE_HEAD..c.at + NODE_HEAD + bytes.len();
        c.at = at.end;
        if c.last.is_some_and(|l| l >= id) {
            return Err(Error::Store(corrupt("snapshot.order")));
        }
        c.last = Some(id);
        Ok(Some((id, kind, at)))
    }
}

/// The place of a walk of the dictionary pages of an object
/// ([`SnapshotReader::next_dict_page`]).
pub struct DictCursor(Walk);

impl Default for DictCursor {
    fn default() -> Self {
        DictCursor(Walk::new(DICT))
    }
}

impl<R: Fn(u64, &mut [u8]) -> Result<()>> SnapshotReader<R> {
    /// The packs (key, length) of the next page of the dictionary, or `None`
    /// at the end. One page is in RAM at a time.
    pub fn next_dict_page(&self, c: &mut DictCursor) -> Result<Option<Vec<(ObjectId, u64)>>> {
        let Some(page) = c.0.next(self)? else { return Ok(None) };
        Ok(Some((0..page.len()).step_by(DICT_ENTRY).map(|at| (id_at(&page, at), u64_at(&page, at + ID))).collect()))
    }
}

/// The place of a walk of all nodes of an object
/// ([`SnapshotReader::next_node`]).
pub struct NodeCursor {
    walk: Walk,
    page: Arc<Vec<u8>>,
    at: usize,
    last: Option<ObjectId>,
}

impl Default for NodeCursor {
    fn default() -> Self {
        NodeCursor { walk: Walk::new(NODES), page: Arc::new(Vec::new()), at: 0, last: None }
    }
}

/// The node entry at `at` of a page: id, kind, bytes.
fn node_at(page: &[u8], at: usize) -> Result<(ObjectId, u8, &[u8])> {
    let bad = || Error::Store(corrupt("snapshot.node"));
    if page.len() - at < NODE_HEAD {
        return Err(bad());
    }
    let n = u32_at(page, at + ID + 1) as usize;
    if page.len() - at - NODE_HEAD < n {
        return Err(bad());
    }
    Ok((id_at(page, at), page[at + ID], &page[at + NODE_HEAD..at + NODE_HEAD + n]))
}

/// The pages of a part in order.
struct Walk {
    part: usize,
    p: u64,
    cache: IndexPage,
}

impl Walk {
    fn new(part: usize) -> Self {
        Walk { part, p: 0, cache: None }
    }

    fn next<R: Fn(u64, &mut [u8]) -> Result<()>>(&mut self, r: &SnapshotReader<R>) -> Result<Option<Arc<Vec<u8>>>> {
        let s = r.secs[self.part];
        if self.p >= s.pages {
            return Ok(None);
        }
        let e = r.entry(&s, self.p, &mut self.cache)?;
        let held = self.cache.as_ref().map_or(0, |(_, b)| b.len());
        let page = r.page(self.part, self.p, &e, held)?;
        self.p += 1;
        Ok(Some(page))
    }
}

/// A cursor over the node ids of an object, in order.
pub struct NodeIds<'a, R> {
    r: &'a SnapshotReader<R>,
    c: NodeCursor,
}

impl<R: Fn(u64, &mut [u8]) -> Result<()>> NodeIds<'_, R> {
    /// The next node id, or `None` at the end.
    #[allow(clippy::should_implement_trait, reason = "a fallible cursor: next gives a Result, so it is not an Iterator")]
    pub fn next(&mut self) -> Result<Option<ObjectId>> {
        Ok(self.r.advance(&mut self.c)?.map(|(id, _, _)| id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_core::hash::DEFAULT_HASHER;

    /// The bytes of an object of one location, of `role`.
    fn object(role: u8) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        let cfg = SnapshotCfg { page_bytes: 4096, ..SnapshotCfg::default() };
        let origin = Origin { writer: WriterId(1), num: 2 };
        let mut b = SnapshotBuilder::new(dir.path(), DEFAULT_HASHER, cfg, origin).unwrap().with_role(role);
        let loc = Loc { pack: 0, off: 0, stored: 10, raw: 10, kind: 0 };
        b.add_location(DEFAULT_HASHER.id(b"a"), DEFAULT_HASHER.id(b"pack"), 4096, loc).unwrap();
        let spool = b.finish().unwrap();
        let mut bytes = vec![0u8; spool.len as usize];
        spool.read_at(0, &mut bytes).unwrap();
        bytes
    }

    fn open(bytes: &[u8]) -> Result<u8> {
        let read = |off: u64, buf: &mut [u8]| -> Result<()> {
            buf.copy_from_slice(&bytes[off as usize..off as usize + buf.len()]);
            Ok(())
        };
        Ok(SnapshotReader::open(read, bytes.len() as u64, DEFAULT_HASHER)?.role())
    }

    /// A run of the store index has the version byte 1 in its head; the other
    /// roles have 0 there, as before. A run of another version, with a tail
    /// hash that fits it, does not read: this build does not know its form.
    #[test]
    fn a_run_has_a_version_byte_and_another_version_does_not_read() {
        for role in [ROLE_SNAP, ROLE_LIST_INDEX, ROLE_LIST_PAGE] {
            let b = object(role);
            assert_eq!((b[H_ROLE], b[H_VERSION]), (role, 0));
            assert_eq!(open(&b).unwrap(), role);
        }
        let mut run = object(ROLE_INDEX_RUN);
        assert_eq!((run[H_ROLE], run[H_VERSION]), (ROLE_INDEX_RUN, INDEX_RUN_VERSION));
        assert_eq!(open(&run).unwrap(), ROLE_INDEX_RUN);
        // Version 2, with the tail hash of the changed head.
        run[H_VERSION] = 2;
        let at = run.len() - TAIL;
        let roots_start = u64_at(&run[at..], 16) as usize;
        let mut check = blake3::Hasher::new();
        check.update(&run[..HEAD]);
        check.update(&run[roots_start..at]);
        check.update(&run[at..at + T_HASH]);
        let hash = check.finalize();
        run[at + T_HASH..at + T_MAGIC].copy_from_slice(&hash.as_bytes()[..16]);
        assert!(matches!(open(&run), Err(Error::Store(e)) if e.kind == storage::ErrorKind::Corrupt));
    }
}
