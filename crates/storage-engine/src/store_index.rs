//! The store index (#709): a lookup from an object id to the pack that has it,
//! so that a branch open reads no pack table.
//!
//! The index is advisory. A store may have no index, or an incomplete one (an
//! older build adds packs and writes no entry), so a miss is never proof that
//! an object is absent, and a hit is only a pack to look at: the writer reads
//! the table of the named pack before it counts the hit (see `Writer`).
//!
//! # Objects
//!
//! A *run* is a snapshot-form object ([`crate::snapshot`]) with the role
//! [`ROLE_INDEX_RUN`]. Its location part holds one entry (50 bytes: id, pack
//! index, offset, stored length, raw length, kind) for each object of the run,
//! its dictionary part the packs that the entries name (41 bytes each), and
//! its node part is empty. Pages are [`RUN_PAGE_BYTES`] of raw bytes. A run is
//! stored in `snap/` with `snap_write`, under the hash of its bytes, with an
//! origin (writer id, number) so that the floor rule of the collector keeps a
//! run that its writer has written and no key names yet.
//!
//! # Keys
//!
//! The names of the runs are keys of [`Space::Index`]; each is written once:
//!
//! - the **round manifest** `m-<n:016x>` where `n` is `u64::MAX` minus the
//!   build number, so the newest manifest sorts first and `list(prefix "m-",
//!   limit 1)` gives it. Only the collector writes it, after all the runs it
//!   names are durable. The value is one byte of format version
//!   ([`VERSION`], 1), one byte `bits`, and then for each of the `2^bits`
//!   shards the name of its run and the name of its filter: a key of 33 bytes
//!   and a length of 8 bytes (little endian), twice, 82 bytes in all. A name
//!   of 33 zero bytes and length 0 means none (a shard with no entry has no
//!   run; a filter is written by a later build). The length of the value must
//!   be `2 + 82 * 2^bits`, and `bits` is at most [`MAX_BITS`].
//!
//!   **Versions.** A reader that sees another version does not fail and does
//!   not trust the value: the manifest is absent for it, and the open falls
//!   back to the full refresh. The collector does not delete, overwrite or
//!   shadow it: with a newest manifest of an unknown version it builds no
//!   index and keeps every run object. Any later change of this value needs a
//!   read path or a conversion for every older version (the store rule since
//!   v2.6.0): a new version is added next to this one, never in its place.
//! - the **delta key** `d-<run hex 66>-<len:016x>`: it names a run object that
//!   one commit wrote. The text names the object, so a LIST gives it with no
//!   GET.
//!
//! The shard of an id is the first `bits` bits of its digest, the bytes after
//! the tag byte ([`shard_of`]). The order of ids is then also the order of
//! shards. A build picks `bits` so that a shard run is about a target size
//! ([`shard_bits`]).
//!
//! # Filters
//!
//! Each run of a base shard has a *filter* object (role
//! [`ROLE_INDEX_FILTER`], D5): the bloom filter of Phase 62 (`index.rs`) with
//! 10 bits and 7 probes for each id, in parts of 4 KiB. It is not a
//! snapshot-form object. Its bytes:
//!
//! ```text
//! pages     P x 4096 B: 4080 bytes of filter bits, then the short hash (the
//!           first 16 bytes of BLAKE3) of those bits
//! tail      68 B: version u8 (FILTER_VERSION, 1), role u8 (4), hash tag u8,
//!           shard bits u8, writer id u128, number u64, ids u64, pages u64
//!           (P), the short hash of the tail bytes before it, magic
//!           "slfsfilt"; numbers are little endian
//! ```
//!
//! The part of an id is `part_of` of `index.rs` over its digest with the
//! shard bits shifted out (all ids of a shard have the same first bits), and
//! its 7 bits in the part are `probes` of `index.rs`. The object is stored in
//! `snap/` under the store hash of all its bytes, with the origin in the
//! tail, so the collector reads its origin as it reads that of a run. Any
//! later change of the form needs a read path or a conversion for every older
//! version (the store rule since v2.6.0). A reader fetches a filter whole (1
//! GET) on the first lookup in its shard into one scratch file of the index
//! handle, and reads its pages through a page cache with a byte budget. A
//! filter that is gone or damaged is no filter: the lookup reads the run.

use crate::error::{Error, Result, bad, corrupt};
use crate::index::{BITS, HASH, PAGE, PART_BITS, PageCache, part_of, probes};
use crate::pack::{Loc, short_hash, u64_at};
use crate::snap_file::SnapFile;
use crate::snapshot::{LOC_ENTRY, Origin, ROLE_INDEX_FILTER, ROLE_INDEX_RUN, SnapshotBuilder, SnapshotCfg};
use crate::store::Store;
use object_core::ObjectId;
use object_core::extsort::TmpDir;
use object_core::hash::ObjectHasher;
use std::collections::HashMap;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use storage::{ErrorKind, PACK_KEY, PackKey, PackName, Scratch, SnapName, Space, TempScratch, WriterId};

/// The raw bytes of a page of a run (D9): 327 entries of 50 bytes.
pub const RUN_PAGE_BYTES: usize = 16 << 10;
/// The format version of the value of a round manifest (the first byte).
pub const VERSION: u8 = 1;
/// The most shards bits of a manifest: 65,536 shards, a value of about 5 MB.
pub const MAX_BITS: u8 = 16;
/// The bytes of a name in a manifest: a key and a length.
const NAME_BYTES: usize = PACK_KEY + 8;
/// The bytes of a shard in a manifest: the name of its run and of its filter.
const SHARD_BYTES: usize = 2 * NAME_BYTES;
/// The prefix of the keys of the round manifests.
pub const MANIFEST_PREFIX: &str = "m-";
/// The prefix of the keys of the commit deltas.
pub const DELTA_PREFIX: &str = "d-";
/// The most delta keys that one open lists: one LIST page. (The cap of D7
/// and the fall back above it come with a later plan.)
pub const DELTA_LIST: usize = 1000;
/// The default target size of a shard run (D4): a build picks `bits` so that
/// a run is about this size.
pub const SHARD_TARGET: u64 = 32 << 20;
/// The format version of a filter object (a byte of its tail).
pub const FILTER_VERSION: u8 = 1;
/// The magic at the end of a filter object.
const FILTER_MAGIC: &[u8; 8] = b"slfsfilt";
/// The bytes of the tail of a filter object.
pub const FILTER_TAIL: usize = 4 + 16 + 8 + 8 + 8 + HASH + 8;
/// The bytes of filter bits in a page of a filter object.
const PART_BYTES: usize = PAGE - HASH;
/// The tail offsets of a filter object.
const F_WRITER: usize = 4;
const F_NUM: usize = F_WRITER + 16;
const F_IDS: usize = F_NUM + 8;
const F_PAGES: usize = F_IDS + 8;
const F_HASH: usize = F_PAGES + 8;
const F_MAGIC: usize = F_HASH + HASH;
const _: () = assert!(F_MAGIC + 8 == FILTER_TAIL && PART_BITS == (PART_BYTES * 8) as u64);

/// The key of the round manifest of build `n`: the newest build sorts first.
pub fn manifest_key(n: u64) -> String {
    format!("{MANIFEST_PREFIX}{:016x}", u64::MAX - n)
}

/// The build number of a manifest key, or `None` for any other text.
pub fn parse_manifest_key(key: &str) -> Option<u64> {
    let hex = key.strip_prefix(MANIFEST_PREFIX)?;
    let digits_ok = hex.len() == 16 && hex.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    let inverse = digits_ok.then(|| u64::from_str_radix(hex, 16).ok()).flatten()?;
    Some(u64::MAX - inverse)
}

/// The key of the delta object `name`.
pub fn delta_key(name: SnapName) -> String {
    format!("{DELTA_PREFIX}{}-{:016x}", name.key, name.len)
}

/// The object that a delta key names, or `None` for any other text.
pub fn parse_delta_key(key: &str) -> Option<SnapName> {
    let rest = key.strip_prefix(DELTA_PREFIX)?;
    let (hex, len) = rest.split_once('-')?;
    let digits_ok = len.len() == 16 && len.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
    let len = digits_ok.then(|| u64::from_str_radix(len, 16).ok()).flatten()?;
    Some(SnapName { key: PackKey::parse(hex)?, len })
}

/// The shard of an id for a manifest of `bits` bits: the first `bits` bits of
/// its digest. 0 for `bits` 0.
pub fn shard_of(id: &ObjectId, bits: u8) -> usize {
    if bits == 0 {
        return 0;
    }
    let digest = u64::from_be_bytes(id.0[1..9].try_into().expect("8 bytes"));
    (digest >> (64 - u32::from(bits))) as usize
}

/// The shard bits of a base of about `entries` entries, so that a run is
/// about `target` bytes (50 bytes for each entry): 0 for one shard, at most
/// [`MAX_BITS`].
pub fn shard_bits(entries: u64, target: u64) -> u8 {
    let shards = entries.saturating_mul(LOC_ENTRY as u64).div_ceil(target.max(1)).max(1);
    let bits = 64 - (shards - 1).leading_zeros();
    bits.min(u32::from(MAX_BITS)) as u8
}

/// The filter part of `id` in a filter of `parts` parts for a manifest of
/// `bits` bits: `part_of` over the digest with the shard bits shifted out.
fn filter_part(id: &ObjectId, bits: u8, parts: u64) -> u64 {
    let digest = u64::from_be_bytes(id.0[1..9].try_into().expect("8 bytes"));
    let mut local = *id;
    local.0[1..9].copy_from_slice(&(digest << bits).to_be_bytes());
    part_of(&local, parts)
}

/// The bloom filter of one shard, while a build makes it: all its pages in
/// RAM (about 1.25 bytes for each id), the page hashes still zero.
struct FilterBuilder {
    bits: u8,
    parts: u64,
    ids: u64,
    pages: Vec<u8>,
}

impl FilterBuilder {
    /// A filter sized for about `expected` ids (10 bits for each).
    fn new(bits: u8, expected: u64) -> Self {
        let parts = expected.saturating_mul(BITS).div_ceil(PART_BITS).max(1);
        FilterBuilder { bits, parts, ids: 0, pages: vec![0; parts as usize * PAGE] }
    }

    fn add(&mut self, id: &ObjectId) {
        let at = filter_part(id, self.bits, self.parts) as usize * PAGE;
        for (byte, mask) in probes(id) {
            self.pages[at + byte] |= mask;
        }
        self.ids += 1;
    }

    /// The bytes of the object: the pages with their hashes, and the tail.
    fn bytes(mut self, tag: u8, origin: Origin) -> Vec<u8> {
        for page in self.pages.chunks_exact_mut(PAGE) {
            let hash = short_hash(&page[..PART_BYTES]);
            page[PART_BYTES..].copy_from_slice(&hash);
        }
        let mut tail = [0u8; FILTER_TAIL];
        tail[..4].copy_from_slice(&[FILTER_VERSION, ROLE_INDEX_FILTER, tag, self.bits]);
        tail[F_WRITER..F_NUM].copy_from_slice(&origin.writer.0.to_le_bytes());
        tail[F_NUM..F_IDS].copy_from_slice(&origin.num.to_le_bytes());
        tail[F_IDS..F_PAGES].copy_from_slice(&self.ids.to_le_bytes());
        tail[F_PAGES..F_HASH].copy_from_slice(&self.parts.to_le_bytes());
        let hash = short_hash(&tail[..F_HASH]);
        tail[F_HASH..F_MAGIC].copy_from_slice(&hash);
        tail[F_MAGIC..].copy_from_slice(FILTER_MAGIC);
        self.pages.extend_from_slice(&tail);
        self.pages
    }

    /// Stores the object under the store hash of its bytes.
    fn write(self, store: &Store, origin: Origin) -> Result<SnapName> {
        let bytes = self.bytes(store.hasher.tag(), origin);
        let name = SnapName { key: PackKey(store.hasher.id(&bytes).0), len: bytes.len() as u64 };
        let dir = TmpDir::new(&store.scratch)?;
        let path = dir.path()?.join("filter");
        let mut file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        file.write_all(&bytes)?;
        drop(bytes);
        match store.packs.snap_write(name, &file) {
            Ok(()) => Ok(name),
            // The tail has the origin in it, and an origin is used one time.
            Err(e) if e.kind == ErrorKind::AlreadyExists => {
                Err(corrupt(format_args!("the index filter {name} is there before its write")))
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// What the tail of a filter object says: its origin, its shard bits and its
/// pages. `Corrupt` for a tail that is not the tail of a filter of this
/// version and hash, or that does not fit the object length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FilterTail {
    pub(crate) origin: Origin,
    pub(crate) bits: u8,
    pub(crate) ids: u64,
    pub(crate) pages: u64,
}

impl FilterTail {
    pub(crate) fn parse(tail: &[u8; FILTER_TAIL], len: u64, hasher: &dyn ObjectHasher) -> Result<FilterTail> {
        let bad = || corrupt("the tail of an index filter does not read");
        let pages = u64_at(tail, F_PAGES);
        let ids = u64_at(tail, F_IDS);
        let fits = pages
            .checked_mul(PAGE as u64)
            .and_then(|b| b.checked_add(FILTER_TAIL as u64))
            .is_some_and(|b| b == len);
        if &tail[F_MAGIC..] != FILTER_MAGIC
            || short_hash(&tail[..F_HASH]) != tail[F_HASH..F_MAGIC]
            || tail[..3] != [FILTER_VERSION, ROLE_INDEX_FILTER, hasher.tag()]
            || tail[3] > MAX_BITS
            || pages == 0
            || !fits
            || ids > pages * PART_BITS
        {
            return Err(bad());
        }
        let origin = Origin {
            writer: WriterId(u128::from_le_bytes(tail[F_WRITER..F_NUM].try_into().expect("16 bytes"))),
            num: u64_at(tail, F_NUM),
        };
        Ok(FilterTail { origin, bits: tail[3], ids, pages })
    }

    /// The tail of the filter object `name`, from one ranged read of its
    /// last bytes. The collector reads the origin of a filter with it.
    pub(crate) fn read(read: impl Fn(u64, &mut [u8]) -> Result<()>, len: u64, hasher: &dyn ObjectHasher) -> Result<FilterTail> {
        if len < (PAGE + FILTER_TAIL) as u64 {
            return Err(corrupt("an index filter is too short"));
        }
        let mut tail = [0u8; FILTER_TAIL];
        read(len - FILTER_TAIL as u64, &mut tail)?;
        FilterTail::parse(&tail, len, hasher)
    }
}

/// The run and the filter of one shard of a manifest. `None`: there is none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shard {
    pub run: Option<SnapName>,
    pub filter: Option<SnapName>,
}

/// The objects of one build of the base: `2^bits` shards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub bits: u8,
    pub shards: Vec<Shard>,
}

fn put_name(out: &mut Vec<u8>, name: Option<SnapName>) {
    match name {
        Some(n) => {
            out.extend_from_slice(&n.key.0);
            out.extend_from_slice(&n.len.to_le_bytes());
        }
        None => out.extend_from_slice(&[0; NAME_BYTES]),
    }
}

/// The name in `b` (`NAME_BYTES` bytes): `Ok(None)` for none, `Err` for a key
/// of zeros with a length or a length of 0 with a key.
fn take_name(b: &[u8]) -> std::result::Result<Option<SnapName>, ()> {
    let key: [u8; PACK_KEY] = b[..PACK_KEY].try_into().expect("33 bytes");
    let len = u64::from_le_bytes(b[PACK_KEY..NAME_BYTES].try_into().expect("8 bytes"));
    match (key == [0; PACK_KEY], len == 0) {
        (true, true) => Ok(None),
        (false, false) => Ok(Some(SnapName { key: PackKey(key), len })),
        _ => Err(()),
    }
}

impl Manifest {
    /// The bytes of the value.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + SHARD_BYTES * self.shards.len());
        out.push(VERSION);
        out.push(self.bits);
        for s in &self.shards {
            put_name(&mut out, s.run);
            put_name(&mut out, s.filter);
        }
        out
    }

    /// The manifest of a value, or `None` when the value is not one: another
    /// version (see [`Manifest::is_unknown_version`]), no `bits` byte, `bits`
    /// above [`MAX_BITS`], a length that does not fit `bits`, or a name that
    /// is half none.
    pub fn from_bytes(b: &[u8]) -> Option<Manifest> {
        let (&version, rest) = b.split_first()?;
        if version != VERSION {
            return None;
        }
        let (&bits, rest) = rest.split_first()?;
        if bits > MAX_BITS || rest.len() != SHARD_BYTES << bits {
            return None;
        }
        let mut shards = Vec::with_capacity(rest.len() / SHARD_BYTES);
        for s in rest.chunks_exact(SHARD_BYTES) {
            let run = take_name(&s[..NAME_BYTES]).ok()?;
            let filter = take_name(&s[NAME_BYTES..]).ok()?;
            shards.push(Shard { run, filter });
        }
        Some(Manifest { bits, shards })
    }

    /// True for a value whose first byte is another version than this build
    /// knows: it may be a good manifest of a newer build, so the collector
    /// must not delete or shadow what it names.
    pub fn is_unknown_version(b: &[u8]) -> bool {
        b.first().is_some_and(|v| *v != VERSION)
    }

    /// Each object that the manifest names (a run or a filter).
    pub fn objects(&self) -> impl Iterator<Item = SnapName> + '_ {
        self.shards.iter().flat_map(|s| [s.run, s.filter]).flatten()
    }
}

/// The newest round manifest: its build number and its value, or `None` when
/// the store has none, or when the newest key or value is damaged (the index
/// is advisory, so a damaged manifest is no manifest). It makes one LIST and
/// one GET of a value. A manifest that was removed between the two is looked
/// for again one time.
pub(crate) fn newest(store: &Store) -> Result<Option<(u64, Manifest)>> {
    Ok(match newest_checked(store)? {
        Newest::Manifest(n, m) => Some((n, m)),
        Newest::Absent | Newest::UnknownVersion => None,
    })
}

/// What the newest manifest key of a store holds.
pub(crate) enum Newest {
    /// No manifest, or one that does not read (damaged).
    Absent,
    /// A manifest of this version.
    Manifest(u64, Manifest),
    /// A value of another version: not read, and not to be deleted.
    UnknownVersion,
}

/// [`newest`] that tells a value of an unknown version from no manifest.
pub(crate) fn newest_checked(store: &Store) -> Result<Newest> {
    for _ in 0..2 {
        let Some((key, n)) = newest_key(store)? else {
            return Ok(Newest::Absent);
        };
        if let Some((value, _)) = store.get(Space::Index, &key)? {
            if Manifest::is_unknown_version(&value) {
                return Ok(Newest::UnknownVersion);
            }
            return Ok(Manifest::from_bytes(&value).map_or(Newest::Absent, |m| Newest::Manifest(n, m)));
        }
    }
    Ok(Newest::Absent)
}

/// The key of the newest manifest and its build number: one LIST. `None` when
/// there is no key, or when the first key is no manifest key.
fn newest_key(store: &Store) -> Result<Option<(String, u64)>> {
    let list = store.again(|| store.values.list(Space::Index, MANIFEST_PREFIX, None, 1))?;
    let Some((key, _)) = list.into_iter().next() else {
        return Ok(None);
    };
    Ok(parse_manifest_key(&key).map(|n| (key, n)))
}

/// Writes the manifest of build `n`, once. `CollectorBusy` when the key is
/// there: another collector wrote it.
pub(crate) fn publish(store: &Store, n: u64, manifest: &Manifest) -> Result<()> {
    match storage::swap_sure(&*store.values, Space::Index, &manifest_key(n), None, &manifest.to_bytes()) {
        Ok(_) => Ok(()),
        Err(e) if e.kind == ErrorKind::CasConflict => Err(Error::CollectorBusy),
        Err(e) => Err(e.into()),
    }
}

/// The number of an origin for each run object that a build writes.
pub type NextOrigin<'a> = dyn FnMut() -> Result<Origin> + 'a;

/// Writes the runs of a base: the entries come in rising order of the id, and
/// each shard that has entries gets one run object, and with
/// [`RunWriter::with_filters`] one filter object after it. One run and one
/// filter are built at a time, so the RAM does not grow with the entries.
pub struct RunWriter<'a> {
    store: &'a Store,
    bits: u8,
    origin: &'a mut NextOrigin<'a>,
    cfg: SnapshotCfg,
    shards: Vec<Shard>,
    open: Option<(usize, SnapshotBuilder, Option<FilterBuilder>)>,
    last: Option<ObjectId>,
    entries: u64,
    /// The ids that a filter of one shard is sized for; `None`: no filters.
    filter_ids: Option<u64>,
}

impl<'a> RunWriter<'a> {
    /// A writer of `2^bits` shards. `origin` gives the origin of each run.
    pub fn new(store: &'a Store, bits: u8, origin: &'a mut NextOrigin<'a>) -> Result<Self> {
        if bits > MAX_BITS {
            return Err(bad("the shard bits of the store index are too many"));
        }
        let cfg = SnapshotCfg { page_bytes: RUN_PAGE_BYTES, ..store.t.snapshot };
        Ok(RunWriter {
            store,
            bits,
            origin,
            cfg,
            shards: vec![Shard::default(); 1 << bits],
            open: None,
            last: None,
            entries: 0,
            filter_ids: None,
        })
    }

    /// Writes a filter object for each run, sized for `entries` entries in
    /// all (an upper bound is good: more bits for each id).
    pub fn with_filters(mut self, entries: u64) -> Self {
        self.filter_ids = Some(entries.div_ceil(1 << self.bits));
        self
    }

    /// Adds the place of `id`: in `pack`, at `loc`. The ids come in strictly
    /// rising order.
    pub fn push(&mut self, id: ObjectId, pack: PackName, loc: Loc) -> Result<()> {
        if self.last.is_some_and(|l| l >= id) {
            return Err(bad("the ids of a store index run are not in rising order"));
        }
        self.last = Some(id);
        let shard = shard_of(&id, self.bits);
        if self.open.as_ref().is_some_and(|(s, _, _)| *s != shard) {
            self.close()?;
        }
        if self.open.is_none() {
            let origin = (self.origin)()?;
            let b = SnapshotBuilder::new(&self.store.scratch, self.store.hasher, self.cfg, origin)?;
            let filter = self.filter_ids.map(|n| FilterBuilder::new(self.bits, n));
            self.open = Some((shard, b.with_role(ROLE_INDEX_RUN), filter));
        }
        let (_, b, filter) = self.open.as_mut().expect("an open run");
        b.add_location(id, ObjectId(pack.key.0), pack.len, loc)?;
        if let Some(f) = filter {
            f.add(&id);
        }
        self.entries += 1;
        Ok(())
    }

    /// The entries that were pushed.
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// Stores the open run object, and then its filter.
    fn close(&mut self) -> Result<()> {
        let Some((shard, b, filter)) = self.open.take() else {
            return Ok(());
        };
        let spool = b.finish()?;
        let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
        match self.store.packs.snap_write(name, spool.file()) {
            Ok(()) => {}
            // The key has the origin in it, and an origin is used one time.
            Err(e) if e.kind == ErrorKind::AlreadyExists => {
                return Err(corrupt(format_args!("the index run {name} is there before its write")));
            }
            Err(e) => return Err(e.into()),
        }
        self.shards[shard].run = Some(name);
        if let Some(f) = filter {
            let origin = (self.origin)()?;
            self.shards[shard].filter = Some(f.write(self.store, origin)?);
        }
        Ok(())
    }

    /// Stores the last run, and gives the manifest. The caller writes it
    /// ([`publish`]) when all the objects of the build are durable.
    pub fn finish(mut self) -> Result<Manifest> {
        self.close()?;
        Ok(Manifest { bits: self.bits, shards: self.shards })
    }
}

/// The sizes of the reader of a store index. The defaults are small and fixed:
/// the RAM of an index is at most `open_runs * page_cache` bytes of pages,
/// the roots of the open runs, and `filter_cache` bytes of filter pages. Each
/// listed delta that reads adds `max(delta_cache / deltas, 16 KiB)` bytes of
/// pages and its roots, a delta of at most 64 KiB is whole in RAM, and each
/// holds one open file. So the deltas that an open reads must stay well below
/// the open-file limit of the process (256 on macOS by default): the cap of
/// D7 does that (a later plan). The filters and the deltas are on the local
/// disk.
#[derive(Clone, Copy, Debug)]
pub struct IndexCfg {
    /// The most run objects that are open at one time.
    pub open_runs: usize,
    /// The bytes of the page cache of each open run.
    pub page_cache: usize,
    /// The bytes of the one page cache of all filters of the handle.
    pub filter_cache: usize,
    /// The bytes of the page caches of all deltas of the handle.
    pub delta_cache: usize,
}

impl Default for IndexCfg {
    fn default() -> Self {
        IndexCfg { open_runs: 8, page_cache: 1 << 20, filter_cache: 1 << 20, delta_cache: 1 << 20 }
    }
}

/// The name of the one scratch file of the filters of a handle.
const FILTERS: &str = "filters";

/// The filter of a shard in the scratch file of a handle.
#[derive(Clone, Copy)]
enum FilterAt {
    /// A thread fetches it now; the others read the run.
    Loading,
    /// At `base` in the file, with `parts` parts.
    Ready { base: u64, parts: u64 },
    /// Gone or damaged: the lookups read the run.
    Dead,
}

/// The filters of a handle: one scratch file on the local disk, which grows
/// by each filter that a lookup fetches.
struct Filters {
    scratch: Option<Arc<TempScratch>>,
    end: u64,
    at: HashMap<usize, FilterAt>,
}

/// What a lookup found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    /// The pack that the entry names, and the place in it. A pack to look
    /// at, not proof: the caller reads its table.
    Found(PackName, Loc),
    /// The index has no entry. This is not proof that the object is absent.
    Miss,
    /// The run of the shard is gone or damaged. It was dropped and counted;
    /// the index may be older than the store.
    Lost,
}

/// An open store index: a manifest, and the runs that lookups opened.
pub struct StoreIndex {
    store: Store,
    /// The build number of the manifest.
    number: u64,
    manifest: Manifest,
    cfg: IndexCfg,
    /// The open runs by shard, the last used at the end.
    runs: Mutex<Vec<(usize, Arc<SnapFile>)>>,
    /// The runs that were gone or damaged.
    damaged: AtomicU64,
    /// The reads of run objects from the backend.
    reads: Arc<AtomicU64>,
    /// The shards whose run was found gone or damaged: a lookup there is a
    /// miss with no request. A newer manifest has its own handle.
    dead: Vec<AtomicBool>,
    filters: Mutex<Filters>,
    /// The pages of the filters, by (shard, offset in the file).
    filter_pages: PageCache,
    /// The fetches of filter objects from the backend.
    filter_fetches: AtomicU64,
    /// The lookups that a filter answered with "no".
    filter_no: AtomicU64,
    /// The lookups that read a run.
    run_lookups: AtomicU64,
    /// The delta objects that the open listed.
    delta_names: Vec<SnapName>,
    /// The deltas that read, newest first, after the first lookup.
    deltas: Mutex<Option<Arc<[Arc<SnapFile>]>>>,
    /// The reads of delta objects from the backend.
    delta_reads: Arc<AtomicU64>,
}

/// The delta objects whose keys a LIST of the store gives (at most
/// [`DELTA_LIST`]). A key that does not parse is skipped.
fn list_deltas(store: &Store) -> Result<Vec<SnapName>> {
    let list = store.again(|| store.values.list(Space::Index, DELTA_PREFIX, None, DELTA_LIST))?;
    Ok(list.into_iter().filter_map(|(key, _)| parse_delta_key(&key)).collect())
}

/// Writes the delta of one commit (D6): one unsharded run object of
/// `entries`, which come in strictly rising order of the id, with `origin`,
/// and then its create-once key (D2). The value of the key is empty: its text
/// names the object. `None` with no entry: nothing is written.
/// `AlreadyExists` when the object is there (an origin is used one time), or
/// when the key is there with another value. A key that is there with the
/// same (empty) value names this object, so that is no error. A key that
/// fails leaves an object that no key names, which the collector removes
/// when the origin is below the floor of its writer.
pub fn write_delta(store: &Store, origin: Origin, entries: impl IntoIterator<Item = (ObjectId, PackName, Loc)>) -> Result<Option<SnapName>> {
    let cfg = SnapshotCfg { page_bytes: RUN_PAGE_BYTES, ..store.t.snapshot };
    let mut builder: Option<SnapshotBuilder> = None;
    let mut last: Option<ObjectId> = None;
    for (id, pack, loc) in entries {
        if last.is_some_and(|l| l >= id) {
            return Err(bad("the ids of a store index delta are not in rising order"));
        }
        last = Some(id);
        let b = match &mut builder {
            Some(b) => b,
            None => builder.insert(SnapshotBuilder::new(&store.scratch, store.hasher, cfg, origin)?.with_role(ROLE_INDEX_RUN)),
        };
        b.add_location(id, ObjectId(pack.key.0), pack.len, loc)?;
    }
    let Some(b) = builder else {
        return Ok(None);
    };
    let spool = b.finish()?;
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    store.packs.snap_write(name, spool.file())?;
    match storage::swap_sure(&*store.values, Space::Index, &delta_key(name), None, &[]) {
        Ok(_) => Ok(Some(name)),
        Err(e) if e.kind == ErrorKind::CasConflict => {
            Err(storage::StoreError::new(ErrorKind::AlreadyExists, "the key of a store index delta").into())
        }
        Err(e) => Err(e.into()),
    }
}

/// True for an error that says that an object is gone or damaged.
fn is_damage(e: &Error) -> bool {
    match e {
        Error::Corrupt(_) => true,
        Error::Store(s) => matches!(s.kind, ErrorKind::Corrupt | ErrorKind::NotFound),
        _ => false,
    }
}

impl StoreIndex {
    /// Opens the newest manifest of the store: one LIST and one GET of a
    /// value, then one LIST of the delta keys, and no read of a run or a
    /// delta. `None` when the store has no manifest (and then no delta is
    /// listed).
    pub fn open(store: &Store, cfg: IndexCfg) -> Result<Option<StoreIndex>> {
        let Some((number, manifest)) = newest(store)? else {
            return Ok(None);
        };
        let deltas = list_deltas(store)?;
        Ok(Some(StoreIndex::of(store, cfg, number, manifest, deltas)))
    }

    /// The newest manifest when its build number is above `than`: one LIST,
    /// and a GET of the value and a LIST of the delta keys only when it is
    /// newer. `None` otherwise (also when the newest manifest does not
    /// read).
    pub fn open_newer(store: &Store, cfg: IndexCfg, than: u64) -> Result<Option<StoreIndex>> {
        let Some((key, number)) = newest_key(store)? else {
            return Ok(None);
        };
        if number <= than {
            return Ok(None);
        }
        let Some((value, _)) = store.get(Space::Index, &key)? else {
            return Ok(None);
        };
        let Some(manifest) = Manifest::from_bytes(&value) else {
            return Ok(None);
        };
        let deltas = list_deltas(store)?;
        Ok(Some(StoreIndex::of(store, cfg, number, manifest, deltas)))
    }

    fn of(store: &Store, cfg: IndexCfg, number: u64, manifest: Manifest, delta_names: Vec<SnapName>) -> StoreIndex {
        let dead = (0..manifest.shards.len()).map(|_| AtomicBool::new(false)).collect();
        StoreIndex {
            store: store.clone(),
            number,
            manifest,
            cfg,
            runs: Mutex::new(Vec::new()),
            damaged: AtomicU64::new(0),
            reads: Arc::new(AtomicU64::new(0)),
            dead,
            filters: Mutex::new(Filters { scratch: None, end: 0, at: HashMap::new() }),
            filter_pages: PageCache::new(cfg.filter_cache),
            filter_fetches: AtomicU64::new(0),
            filter_no: AtomicU64::new(0),
            run_lookups: AtomicU64::new(0),
            delta_names,
            deltas: Mutex::new(None),
            delta_reads: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The delta objects that the open listed (also those that do not read).
    pub fn deltas(&self) -> usize {
        self.delta_names.len()
    }

    /// The reads of delta objects from the backend since the open: one GET
    /// for each delta, at the first lookup.
    pub fn delta_fetches(&self) -> u64 {
        self.delta_reads.load(Ordering::Relaxed)
    }

    /// The fetches of filter objects from the backend since the open: one
    /// GET each.
    pub fn filter_fetches(&self) -> u64 {
        self.filter_fetches.load(Ordering::Relaxed)
    }

    /// The lookups that a filter answered with "no" (no run read).
    pub fn filter_no(&self) -> u64 {
        self.filter_no.load(Ordering::Relaxed)
    }

    /// The lookups that read a run (a filter said "maybe", or there was
    /// none).
    pub fn run_lookups(&self) -> u64 {
        self.run_lookups.load(Ordering::Relaxed)
    }

    /// The bytes of the filter pages in RAM.
    pub fn filter_cache_bytes(&self) -> usize {
        self.filter_pages.bytes()
    }

    /// The build number of the manifest.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The runs that were gone or damaged since the open.
    pub fn damaged(&self) -> u64 {
        self.damaged.load(Ordering::Relaxed)
    }

    /// The reads of run objects from the backend since the open: one for each
    /// open of a run (a whole copy, or the ranged read of its tail).
    pub fn run_reads(&self) -> u64 {
        self.reads.load(Ordering::Relaxed)
    }

    /// The runs that are open now.
    pub fn open_runs(&self) -> usize {
        self.runs.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// The bytes of the page caches of the open runs.
    pub fn cache_bytes(&self) -> usize {
        let runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        runs.iter().map(|(_, r)| r.reader.cache_bytes()).sum()
    }

    /// Looks `id` up in the run of its shard. The run opens at the first
    /// lookup, and at most `open_runs` stay open. A run that is gone or
    /// damaged gives [`Probe::Lost`] one time (and is counted); the shard then
    /// answers [`Probe::Miss`] with no request. An error of the backend is an
    /// error.
    pub fn lookup(&self, id: &ObjectId) -> Result<Probe> {
        if let Some(found) = self.in_deltas(id)? {
            return Ok(found);
        }
        let shard = shard_of(id, self.manifest.bits);
        let Some(name) = self.manifest.shards[shard].run else {
            return Ok(Probe::Miss);
        };
        // A run that was lost: no request, and the entries are not known.
        if self.dead[shard].load(Ordering::Relaxed) {
            return Ok(Probe::Miss);
        }
        if let Some(filter) = self.manifest.shards[shard].filter
            && !self.maybe(shard, filter, id)?
        {
            self.filter_no.fetch_add(1, Ordering::Relaxed);
            return Ok(Probe::Miss);
        }
        self.run_lookups.fetch_add(1, Ordering::Relaxed);
        let run = match self.run(shard, name) {
            Ok(r) => r,
            Err(e) if is_damage(&e) => return Ok(self.lose(shard)),
            Err(e) => return Err(e),
        };
        match run.reader.location(id) {
            Ok(Some((key, len, loc))) => Ok(Probe::Found(PackName { key: PackKey(key.0), len }, loc)),
            Ok(None) => Ok(Probe::Miss),
            Err(e) if is_damage(&e) => Ok(self.lose(shard)),
            Err(e) => Err(e),
        }
    }

    /// The entry of `id` in the deltas, newest first. A delta that is gone or
    /// damaged is dropped and counted; it does not make a shard dead.
    fn in_deltas(&self, id: &ObjectId) -> Result<Option<Probe>> {
        if self.delta_names.is_empty() {
            return Ok(None);
        }
        let deltas = self.open_deltas()?;
        for delta in deltas.iter() {
            match delta.reader.location(id) {
                Ok(Some((key, len, loc))) => return Ok(Some(Probe::Found(PackName { key: PackKey(key.0), len }, loc))),
                Ok(None) => {}
                Err(e) if is_damage(&e) => self.drop_delta(delta),
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    /// The deltas that read, newest first: each is read whole one time (one
    /// GET) at the first call. The order is by the number of the origin, the
    /// highest first, then by the key: the numbers of one writer rise, and
    /// those of two writers do not say which is newer. An error of the
    /// backend is an error, and a later lookup tries again.
    fn open_deltas(&self) -> Result<Arc<[Arc<SnapFile>]>> {
        let mut state = self.deltas.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(open) = &*state {
            return Ok(Arc::clone(open));
        }
        let cache = (self.cfg.delta_cache / self.delta_names.len()).max(RUN_PAGE_BYTES);
        let mut open = Vec::with_capacity(self.delta_names.len());
        let mut damaged = 0;
        for name in &self.delta_names {
            match SnapFile::open_with(&self.store, *name, cache, Some(Arc::clone(&self.delta_reads))) {
                Ok(f) if f.reader.role() == ROLE_INDEX_RUN => open.push((f.reader.origin(), *name, Arc::new(f))),
                Ok(_) => damaged += 1,
                Err(e) if is_damage(&e) => damaged += 1,
                Err(e) => return Err(e),
            }
        }
        self.damaged.fetch_add(damaged, Ordering::Relaxed);
        open.sort_by(|a, b| b.0.num.cmp(&a.0.num).then(b.0.writer.cmp(&a.0.writer)).then(a.1.key.cmp(&b.1.key)));
        let open: Arc<[Arc<SnapFile>]> = open.into_iter().map(|(_, _, f)| f).collect();
        *state = Some(Arc::clone(&open));
        Ok(open)
    }

    /// Drops a delta that gave damage at a lookup, and counts it.
    fn drop_delta(&self, delta: &Arc<SnapFile>) {
        let mut state = self.deltas.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(open) = &*state
            && open.iter().any(|d| Arc::ptr_eq(d, delta))
        {
            *state = Some(open.iter().filter(|d| !Arc::ptr_eq(d, delta)).cloned().collect());
            self.damaged.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The open run of a shard, opened now when it is not.
    fn run(&self, shard: usize, name: SnapName) -> Result<Arc<SnapFile>> {
        {
            let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = runs.iter().position(|(s, _)| *s == shard) {
                let used = runs.remove(at);
                let run = Arc::clone(&used.1);
                runs.push(used);
                return Ok(run);
            }
        }
        // No lock during the read of the backend. Two threads that open the
        // same run both read it, and one copy stays.
        let run = Arc::new(SnapFile::open_with(&self.store, name, self.cfg.page_cache, Some(Arc::clone(&self.reads)))?);
        if run.reader.role() != ROLE_INDEX_RUN {
            return Err(corrupt(format_args!("the object {name} is not an index run")));
        }
        let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = runs.iter().position(|(s, _)| *s == shard) {
            return Ok(Arc::clone(&runs[at].1));
        }
        runs.push((shard, Arc::clone(&run)));
        if runs.len() > self.cfg.open_runs.max(1) {
            runs.remove(0);
        }
        Ok(run)
    }

    /// False when the filter of the shard says that `id` is not in its run.
    /// A filter that is gone or damaged says "maybe" (and is counted); an
    /// error of the backend is an error.
    fn maybe(&self, shard: usize, name: SnapName, id: &ObjectId) -> Result<bool> {
        let Some((scratch, base, parts)) = self.filter(shard, name)? else {
            return Ok(true);
        };
        let at = base + filter_part(id, self.manifest.bits, parts) * PAGE as u64;
        let load = || -> storage::Result<Arc<[u8]>> {
            let mut page = vec![0u8; PAGE];
            scratch.read(FILTERS, at, &mut page)?;
            if short_hash(&page[..PART_BYTES]) != page[PART_BYTES..] {
                return Err(crate::pack::corrupt("a page of an index filter"));
            }
            Ok(page.into())
        };
        let all = |page: &[u8]| probes(id).all(|(byte, mask)| page[byte] & mask != 0);
        match self.filter_pages.with((shard as u64, at), load, all) {
            Ok(maybe) => Ok(maybe),
            Err(e) => {
                let e = Error::from(e);
                if !is_damage(&e) {
                    return Err(e);
                }
                self.filter_dead(shard);
                Ok(true)
            }
        }
    }

    /// Marks the filter of a shard gone or damaged, and counts it.
    fn filter_dead(&self, shard: usize) {
        let mut filters = self.filters.lock().unwrap_or_else(|e| e.into_inner());
        filters.at.insert(shard, FilterAt::Dead);
        self.damaged.fetch_add(1, Ordering::Relaxed);
    }

    /// The place of the filter of a shard in the scratch file, fetched now
    /// when it is not there. `None`: it is gone or damaged, or another thread
    /// fetches it now.
    fn filter(&self, shard: usize, name: SnapName) -> Result<Option<(Arc<TempScratch>, u64, u64)>> {
        let (scratch, base) = {
            let mut filters = self.filters.lock().unwrap_or_else(|e| e.into_inner());
            match filters.at.get(&shard) {
                Some(FilterAt::Ready { base, parts }) => {
                    let scratch = Arc::clone(filters.scratch.as_ref().expect("a filter is in the file"));
                    return Ok(Some((scratch, *base, *parts)));
                }
                Some(FilterAt::Loading | FilterAt::Dead) => return Ok(None),
                None => {}
            }
            // A length that no filter has, or a filter larger than an object
            // that is read whole: no GET, and no room in the file.
            let fits = name.len >= (PAGE + FILTER_TAIL) as u64
                && (name.len - FILTER_TAIL as u64).is_multiple_of(PAGE as u64)
                && name.len <= self.store.t.snapshot_whole_max;
            if !fits {
                drop(filters);
                self.filter_dead(shard);
                return Ok(None);
            }
            if filters.scratch.is_none() {
                let scratch = TempScratch::new(&self.store.scratch);
                scratch.create(FILTERS)?;
                filters.scratch = Some(Arc::new(scratch));
            }
            let base = filters.end;
            filters.end += name.len;
            filters.at.insert(shard, FilterAt::Loading);
            (Arc::clone(filters.scratch.as_ref().expect("the file of the filters")), base)
        };
        // No lock during the read of the backend.
        match self.fetch_filter(&scratch, base, name) {
            Ok(tail) if tail.bits == self.manifest.bits => {
                let mut filters = self.filters.lock().unwrap_or_else(|e| e.into_inner());
                filters.at.insert(shard, FilterAt::Ready { base, parts: tail.pages });
                Ok(Some((scratch, base, tail.pages)))
            }
            // A filter of other shard bits places its ids in other parts.
            Ok(_) => {
                self.filter_dead(shard);
                Ok(None)
            }
            Err(e) if is_damage(&e) => {
                self.filter_dead(shard);
                Ok(None)
            }
            Err(e) => {
                // A later lookup tries again.
                self.filters.lock().unwrap_or_else(|e| e.into_inner()).at.remove(&shard);
                Err(e)
            }
        }
    }

    /// Copies the filter object `name` to `base` in the scratch file (one
    /// GET), and reads its tail there.
    fn fetch_filter(&self, scratch: &TempScratch, base: u64, name: SnapName) -> Result<FilterTail> {
        self.store.again(|| {
            self.filter_fetches.fetch_add(1, Ordering::Relaxed);
            self.store.packs.snap_copy(name, &mut |off, piece| {
                if off.checked_add(piece.len() as u64).is_none_or(|end| end > name.len) {
                    return Err(crate::pack::corrupt("a piece past the end of an index filter"));
                }
                scratch.write(FILTERS, base + off, piece)
            })
        })?;
        let mut tail = [0u8; FILTER_TAIL];
        scratch.read(FILTERS, base + name.len - FILTER_TAIL as u64, &mut tail)?;
        FilterTail::parse(&tail, name.len, self.store.hasher)
    }

    /// Drops the run of a shard, counts it, and marks the shard: later
    /// lookups there answer with a miss and make no request.
    fn lose(&self, shard: usize) -> Probe {
        self.dead[shard].store(true, Ordering::Relaxed);
        self.runs.lock().unwrap_or_else(|e| e.into_inner()).retain(|(s, _)| *s != shard);
        self.damaged.fetch_add(1, Ordering::Relaxed);
        Probe::Lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use object_core::hash::DEFAULT_HASHER;
    use storage::{Values, WriterId};
    use storage::mem_shared::MemShared;

    fn store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        (Store::new(m.clone(), m, dir.path().to_path_buf()), dir)
    }

    fn id(n: u64) -> ObjectId {
        // Hashes: spread over all shards.
        DEFAULT_HASHER.id(&n.to_le_bytes())
    }

    fn pack(n: u8) -> PackName {
        let mut key = [0u8; PACK_KEY];
        key[0] = DEFAULT_HASHER.tag();
        key[1] = n;
        PackName { key: PackKey(key), len: 100_000 }
    }

    fn loc(n: u64) -> Loc {
        Loc { pack: 0, off: (n % 50_000) as u32, stored: 64, raw: 128, kind: 1 }
    }

    /// `n` ids in rising order, each with the pack `n % 3`.
    fn entries(n: u64) -> Vec<(ObjectId, PackName, Loc)> {
        let mut v: Vec<_> = (0..n).map(|k| (id(k), pack((k % 3) as u8), loc(k))).collect();
        v.sort_by_key(|e| e.0);
        v
    }

    fn write(store: &Store, bits: u8, all: &[(ObjectId, PackName, Loc)]) -> Manifest {
        let num = AtomicU64::new(0);
        let mut origin = || Ok(Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) });
        let mut w = RunWriter::new(store, bits, &mut origin).unwrap();
        for (i, p, l) in all {
            w.push(*i, *p, *l).unwrap();
        }
        assert_eq!(w.entries(), all.len() as u64);
        w.finish().unwrap()
    }

    #[test]
    fn manifest_keys_sort_newest_first_and_parse_back() {
        assert_eq!(manifest_key(0), "m-ffffffffffffffff");
        assert_eq!(manifest_key(u64::MAX), "m-0000000000000000");
        assert!(manifest_key(7) < manifest_key(6));
        for n in [0, 1, 255, 1 << 40, u64::MAX] {
            assert_eq!(parse_manifest_key(&manifest_key(n)), Some(n));
        }
        for bad in ["", "m-", "m-fff", "m-FFFFFFFFFFFFFFFF", "m-gfffffffffffffff", "x-ffffffffffffffff", "m-ffffffffffffffff0", "d-ffffffffffffffff"] {
            assert_eq!(parse_manifest_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn delta_keys_name_their_object_and_parse_back() {
        let name = SnapName { key: pack(0xab).key, len: 0x1234 };
        let key = delta_key(name);
        assert_eq!(key.len(), 2 + 66 + 1 + 16);
        assert!(key.starts_with(&format!("d-{:02x}ab", DEFAULT_HASHER.tag())) && key.ends_with("-0000000000001234"), "{key}");
        assert_eq!(parse_delta_key(&key), Some(name));
        storage::check_key("test", &key).unwrap();
        let hex = name.key.to_string();
        for bad in [
            String::new(),
            "d-".to_string(),
            format!("m-{hex}-0000000000001234"),
            format!("d-{hex}"),
            format!("d-{hex}-1234"),
            format!("d-{hex}-000000000000123g"),
            format!("d-{}-0000000000001234", hex.to_uppercase()),
            format!("d-{}-0000000000001234", &hex[2..]),
            format!("d-{hex}-0000000000001234-0"),
        ] {
            assert_eq!(parse_delta_key(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_shard_is_the_leading_bits_of_the_digest() {
        let mut a = [0u8; 33];
        a[0] = 1;
        a[1] = 0b1010_0000;
        let a = ObjectId(a);
        assert_eq!(shard_of(&a, 0), 0);
        assert_eq!(shard_of(&a, 1), 1);
        assert_eq!(shard_of(&a, 3), 0b101);
        assert_eq!(shard_of(&a, 16), 0b1010_0000_0000_0000);
        // The tag byte does not count.
        let mut b = a.0;
        b[0] = 2;
        assert_eq!(shard_of(&ObjectId(b), 3), 0b101);
    }

    #[test]
    fn a_manifest_round_trips_and_refuses_a_wrong_value() {
        let shards = vec![
            Shard { run: Some(SnapName { key: pack(1).key, len: 500 }), filter: None },
            Shard::default(),
            Shard { run: Some(SnapName { key: pack(2).key, len: 700 }), filter: Some(SnapName { key: pack(3).key, len: 90 }) },
            Shard::default(),
        ];
        let m = Manifest { bits: 2, shards };
        let bytes = m.to_bytes();
        assert_eq!(bytes.len(), 2 + 82 * 4);
        assert_eq!(&bytes[..2], &[VERSION, 2], "the version, then bits");
        assert_eq!(Manifest::from_bytes(&bytes), Some(m.clone()));
        assert_eq!(m.objects().count(), 3);
        // The size of a manifest of 16 shards, from the design page.
        assert_eq!(Manifest { bits: 4, shards: vec![Shard::default(); 16] }.to_bytes().len(), 1314);
        let wrong = |f: &dyn Fn(&mut Vec<u8>)| {
            let mut b = bytes.clone();
            f(&mut b);
            assert_eq!(Manifest::from_bytes(&b), None);
        };
        assert_eq!(Manifest::from_bytes(&[]), None);
        wrong(&|b| b.truncate(b.len() - 1));
        wrong(&|b| b.push(0));
        wrong(&|b| b[1] = 3);
        wrong(&|b| b[1] = MAX_BITS + 1);
        // A key with length 0, and a length with no key.
        wrong(&|b| b[2 + PACK_KEY..2 + NAME_BYTES].fill(0));
        wrong(&|b| b[2 + 2 * SHARD_BYTES..2 + 2 * SHARD_BYTES + PACK_KEY].fill(0));
        // Bits above the most, with the length that fits them: still refused.
        let mut huge = vec![VERSION, MAX_BITS + 1];
        huge.resize(2 + (SHARD_BYTES << (MAX_BITS + 1)), 0);
        assert_eq!(Manifest::from_bytes(&huge), None);
        // Another version, also with a length that fits: no manifest, and it
        // is called unknown (a newer build may have written it).
        for version in [0, 2, 255] {
            let mut b = bytes.clone();
            b[0] = version;
            assert_eq!(Manifest::from_bytes(&b), None);
            assert!(Manifest::is_unknown_version(&b));
        }
        assert!(!Manifest::is_unknown_version(&bytes) && !Manifest::is_unknown_version(&[]));
        // The old form (no version byte) is not this one.
        assert_eq!(Manifest::from_bytes(&bytes[1..]), None);
    }

    #[test]
    fn a_run_writer_and_a_reader_find_each_entry_in_one_shard() {
        let (store, _dir) = store();
        let all = entries(700);
        let m = write(&store, 0, &all);
        assert_eq!(m.shards.len(), 1);
        publish(&store, 3, &m).unwrap();
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().expect("a manifest");
        assert_eq!(ix.number(), 3);
        assert_eq!(ix.manifest(), &m);
        assert_eq!(ix.run_reads(), 0, "the open reads no run");
        for (i, p, l) in &all {
            match ix.lookup(i).unwrap() {
                Probe::Found(got, at) => assert_eq!((got, at.off, at.stored, at.raw, at.kind), (*p, l.off, l.stored, l.raw, l.kind)),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(ix.run_reads(), 1, "one run, one read");
        assert_eq!(ix.lookup(&id(1_000_000)).unwrap(), Probe::Miss);
        assert_eq!(ix.damaged(), 0);
        assert!(ix.cache_bytes() > 0 && ix.cache_bytes() <= IndexCfg::default().page_cache);
    }

    #[test]
    fn shards_hold_their_ids_and_the_open_runs_stay_bounded() {
        let (store, _dir) = store();
        let all = entries(900);
        let m = write(&store, 3, &all);
        assert_eq!(m.shards.len(), 8);
        assert!(m.shards.iter().all(|s| s.run.is_some() && s.filter.is_none()), "{m:?}");
        publish(&store, 1, &m).unwrap();
        let cfg = IndexCfg { open_runs: 2, page_cache: 64 << 10, ..IndexCfg::default() };
        let ix = StoreIndex::open(&store, cfg).unwrap().unwrap();
        for (i, p, _) in &all {
            assert!(matches!(ix.lookup(i).unwrap(), Probe::Found(got, _) if got == *p));
            assert!(ix.open_runs() <= 2);
        }
        assert!(ix.run_reads() >= 8, "each run was opened");
        // An id of another shard that is not in the run: a miss.
        assert_eq!(ix.lookup(&id(5_000_000)).unwrap(), Probe::Miss);
    }

    #[test]
    fn a_shard_with_no_entry_has_no_run_and_misses() {
        let (store, _dir) = store();
        // Two ids only: most of the 8 shards are empty.
        let all = entries(2);
        let m = write(&store, 3, &all);
        assert!(m.shards.iter().filter(|s| s.run.is_none()).count() >= 6);
        publish(&store, 1, &m).unwrap();
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap();
        let empty = (0..10_000u64).map(id).find(|i| m.shards[shard_of(i, 3)].run.is_none()).unwrap();
        assert_eq!(ix.lookup(&empty).unwrap(), Probe::Miss);
        assert_eq!(ix.run_reads(), 0);
        assert_eq!(StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap().damaged(), 0);
    }

    /// Filters of 4 parts in 4 shards: the ids of a shard spread over all
    /// parts (the shard bits are shifted out), every id is found, and absent
    /// ids read a run at about the false-positive rate of 10 bits and 7
    /// probes for each id (0.82%, derived).
    #[test]
    fn filters_of_many_parts_answer_at_their_rate() {
        let (store, _dir) = store();
        let all = entries(52_224);
        let num = AtomicU64::new(0);
        let mut origin = || Ok(Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) });
        let mut w = RunWriter::new(&store, 2, &mut origin).unwrap().with_filters(all.len() as u64);
        for (i, p, l) in &all {
            w.push(*i, *p, *l).unwrap();
        }
        let m = w.finish().unwrap();
        publish(&store, 1, &m).unwrap();
        for (k, shard) in m.shards.iter().enumerate() {
            let name = shard.filter.expect("a filter");
            assert_eq!(name.len, (4 * PAGE + FILTER_TAIL) as u64, "4 parts");
            let parts: std::collections::BTreeSet<u64> =
                all.iter().filter(|e| shard_of(&e.0, 2) == k).map(|e| filter_part(&e.0, 2, 4)).collect();
            assert_eq!(parts.len(), 4, "shard {k}: the ids spread over all parts");
        }
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap();
        for (i, p, _) in &all {
            assert!(matches!(ix.lookup(i).unwrap(), Probe::Found(got, _) if got == *p));
        }
        let before = ix.run_lookups();
        for k in 0..10_000u64 {
            assert_eq!(ix.lookup(&id(10_000_000 + k)).unwrap(), Probe::Miss);
        }
        let false_maybe = ix.run_lookups() - before;
        eprintln!("store-index filter 10000 absent ids: {false_maybe} run lookups (0.82% = 82 derived)");
        assert!((30..=160).contains(&false_maybe), "{false_maybe}");
        assert_eq!((ix.filter_fetches(), ix.damaged()), (4, 0));
        assert!(ix.filter_cache_bytes() <= IndexCfg::default().filter_cache);
    }

    #[test]
    fn shard_bits_give_the_shards_of_the_design_page() {
        // About 32 MiB for each run: 1, 16, 256 and 2,048 shards at 5K, 10M,
        // 100M and 1B ids (D4); at most MAX_BITS.
        let bits = |n: u64| shard_bits(n, SHARD_TARGET);
        assert_eq!([bits(0), bits(5_037), bits(10_000_000), bits(100_000_000), bits(1_000_000_000)], [0, 0, 4, 8, 11]);
        assert_eq!(shard_bits(u64::MAX, 1), MAX_BITS);
        assert_eq!(shard_bits(10, 0), 9, "a target of 0 is 1 byte");
    }

    #[test]
    fn the_run_writer_refuses_ids_out_of_order_and_too_many_bits() {
        let (store, _dir) = store();
        let num = AtomicU64::new(0);
        let mut origin = || Ok(Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) });
        assert!(RunWriter::new(&store, MAX_BITS + 1, &mut origin).is_err());
        let mut origin = || Ok(Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) });
        let mut w = RunWriter::new(&store, 0, &mut origin).unwrap();
        let all = entries(2);
        w.push(all[1].0, all[1].1, all[1].2).unwrap();
        assert!(matches!(w.push(all[0].0, all[0].1, all[0].2), Err(Error::BadInput(_))));
        assert!(matches!(w.push(all[1].0, all[1].1, all[1].2), Err(Error::BadInput(_))), "an id twice");
    }

    #[test]
    fn a_run_that_is_there_before_its_write_is_an_error() {
        // The key has the origin in it, and an origin is used one time.
        let (store, _dir) = store();
        let all = entries(10);
        write(&store, 0, &all);
        let num = AtomicU64::new(0);
        let mut origin = || Ok(Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) });
        let mut w = RunWriter::new(&store, 0, &mut origin).unwrap();
        for (i, p, l) in &all {
            w.push(*i, *p, *l).unwrap();
        }
        assert!(matches!(w.finish(), Err(Error::Corrupt(_))));
    }

    #[test]
    fn a_store_with_no_or_a_damaged_manifest_has_no_index() {
        let (store, _dir) = store();
        assert!(StoreIndex::open(&store, IndexCfg::default()).unwrap().is_none());
        assert!(newest(&store).unwrap().is_none());
        // A key that is no manifest key: no index.
        storage::swap_sure(&*store.values, Space::Index, "m-x", None, b"junk").unwrap();
        assert!(StoreIndex::open(&store, IndexCfg::default()).unwrap().is_none());
        store.values.remove(Space::Index, "m-x").unwrap();
        // A manifest key with a value that is no manifest: no index.
        storage::swap_sure(&*store.values, Space::Index, &manifest_key(1), None, b"junk").unwrap();
        assert!(StoreIndex::open(&store, IndexCfg::default()).unwrap().is_none());
        // The same key twice is a conflict: another collector wrote it.
        let m = Manifest { bits: 0, shards: vec![Shard::default()] };
        assert!(matches!(publish(&store, 1, &m), Err(Error::CollectorBusy)));
        publish(&store, 2, &m).unwrap();
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap();
        assert_eq!(ix.number(), 2, "the newest key wins");
    }

    #[test]
    fn a_manifest_that_went_between_the_list_and_the_get_gives_no_index() {
        // The list shows the key, the value is not there, in both looks.
        struct Vanishing(Arc<MemShared>);
        impl storage::Values for Vanishing {
            fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, storage::Version)>> {
                match space {
                    Space::Index => Ok(None),
                    _ => self.0.get(space, key),
                }
            }
            fn swap(&self, s: Space, k: &str, e: Option<&storage::Version>, n: &[u8]) -> storage::Result<storage::Version> {
                self.0.swap(s, k, e, n)
            }
            fn remove(&self, s: Space, k: &str) -> storage::Result<()> {
                self.0.remove(s, k)
            }
            fn remove_if(&self, s: Space, k: &str, v: &storage::Version) -> storage::Result<()> {
                self.0.remove_if(s, k, v)
            }
            fn list(&self, s: Space, p: &str, a: Option<&str>, l: usize) -> storage::Result<Vec<(String, u64)>> {
                self.0.list(s, p, a, l)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let store = Store::new(m.clone(), Arc::new(Vanishing(m.clone())), dir.path().to_path_buf());
        m.swap(Space::Index, &manifest_key(1), None, &Manifest { bits: 0, shards: vec![Shard::default()] }.to_bytes()).unwrap();
        assert!(newest(&store).unwrap().is_none());
    }

    #[test]
    fn a_run_that_is_gone_or_damaged_is_dropped_and_counted() {
        let (store, _dir) = store();
        let all = entries(300);
        let m = write(&store, 0, &all);
        publish(&store, 1, &m).unwrap();
        let name = m.shards[0].run.unwrap();
        // Gone.
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap();
        store.packs.snap_remove(&[name]).unwrap();
        assert_eq!(ix.lookup(&all[0].0).unwrap(), Probe::Lost);
        assert_eq!(ix.damaged(), 1);
        assert_eq!(ix.open_runs(), 0);
        // The shard is dead: a miss, with no read and no second count.
        let reads = ix.run_reads();
        assert_eq!(ix.lookup(&all[1].0).unwrap(), Probe::Miss);
        assert_eq!((ix.damaged(), ix.run_reads()), (1, reads));
        // A newer manifest is a new handle; the same or an older one is none.
        assert!(StoreIndex::open_newer(&store, IndexCfg::default(), 1).unwrap().is_none());
        assert!(StoreIndex::open_newer(&store, IndexCfg::default(), 5).unwrap().is_none());
        publish(&store, 2, &m).unwrap();
        let newer = StoreIndex::open_newer(&store, IndexCfg::default(), 1).unwrap().expect("newer");
        assert_eq!(newer.number(), 2);
        assert!(StoreIndex::open_newer(&store, IndexCfg::default(), 2).unwrap().is_none());
        // A newer key with junk in it is no manifest.
        storage::swap_sure(&*store.values, Space::Index, &manifest_key(9), None, b"junk").unwrap();
        assert!(StoreIndex::open_newer(&store, IndexCfg::default(), 2).unwrap().is_none());
        // Another run in its place: an ordinary snapshot object under a
        // manifest of the index is refused (the wrong role).
        let (store, _dir) = store_with_snapshot_object();
        let ix = StoreIndex::open(&store.0, IndexCfg::default()).unwrap().unwrap();
        assert_eq!(ix.lookup(&id(1)).unwrap(), Probe::Lost);
        assert_eq!(ix.damaged(), 1);
    }

    /// A store whose manifest names a snapshot object of role 0.
    fn store_with_snapshot_object() -> ((Store,), tempfile::TempDir) {
        let (store, dir) = store();
        let num = AtomicU64::new(0);
        let origin = Origin { writer: WriterId(7), num: num.fetch_add(1, Ordering::Relaxed) };
        let mut b = SnapshotBuilder::new(&store.scratch, store.hasher, SnapshotCfg { page_bytes: RUN_PAGE_BYTES, ..store.t.snapshot }, origin).unwrap();
        b.add_location(id(1), ObjectId(pack(1).key.0), 100_000, loc(1)).unwrap();
        let spool = b.finish().unwrap();
        let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
        store.packs.snap_write(name, spool.file()).unwrap();
        let m = Manifest { bits: 0, shards: vec![Shard { run: Some(name), filter: None }] };
        publish(&store, 1, &m).unwrap();
        ((store,), dir)
    }

    #[test]
    fn a_run_with_a_changed_page_is_lost() {
        // The object is whole in the store, with one byte of a page changed:
        // the check of the page hash gives damage at the first lookup.
        let dir = tempfile::tempdir().unwrap();
        let all = entries(300);
        let m = Arc::new(MemShared::new());
        let store = Store::new(m.clone(), m.clone(), dir.path().to_path_buf());
        let manifest = write(&store, 0, &all);
        let name = manifest.shards[0].run.unwrap();
        let mut bytes = vec![0u8; name.len as usize];
        assert_eq!(store.packs.snap_read(name, 0, &mut bytes).unwrap(), bytes.len());
        // The first page starts right after the 64-byte head.
        bytes[70] ^= 0xff;
        let other = SnapName { key: PackKey(store.hasher.id(&bytes).0), len: name.len };
        let f = tempfile::tempfile().unwrap();
        std::os::unix::fs::FileExt::write_all_at(&f, &bytes, 0).unwrap();
        store.packs.snap_write(other, &f).unwrap();
        let bad = Manifest { bits: 0, shards: vec![Shard { run: Some(other), filter: None }] };
        publish(&store, 1, &bad).unwrap();
        let ix = StoreIndex::open(&store, IndexCfg::default()).unwrap().unwrap();
        assert_eq!(ix.lookup(&all[0].0).unwrap(), Probe::Lost);
        assert_eq!(ix.damaged(), 1);
    }
}
