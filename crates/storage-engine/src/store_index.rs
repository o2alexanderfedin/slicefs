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
use crate::index::{BITS, HASH, PAGE, PART_BITS, part_of, probes};
use crate::pack::{ID, Loc, short_hash, u64_at};
use crate::snap_file::{SnapFile, SnapRead};
use crate::snapshot::{FIRST_READ, LOC_ENTRY, Origin, ROLE_INDEX_FILTER, ROLE_INDEX_RUN, SnapshotBuilder, SnapshotCfg, SnapshotReader};
use crate::store::{Store, Tuning};
use object_core::ObjectId;
use object_core::extsort::{SortCfg, SortedFile, Sorter, TmpDir};
use object_core::hash::ObjectHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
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
/// Create-once advisory repair requests from scrub. Older builds ignore
/// these keys; a new collector removes only requests included in its cut.
pub(crate) const REPAIR_PREFIX: &str = "r-";

/// Recognize only this version's immutable repair request keys.
pub(crate) fn is_repair_key(key: &str) -> bool {
    key.strip_prefix(REPAIR_PREFIX).is_some_and(|suffix| {
        suffix.len() == 32 && suffix.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The most delta keys that one round of the collector merges: one LIST
/// page. (A branch open reads at most `Tuning::index_keys_max` keys.)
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
        for page in self.pages.as_chunks_mut::<PAGE>().0 {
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
        for s in rest.as_chunks::<SHARD_BYTES>().0 {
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

/// True when the store has a manifest that this build reads (one LIST and
/// one GET), as a branch open sees it: a writer then writes its deltas
/// (D12). A manifest of an unknown version or a damaged one is no manifest,
/// so no delta is written under it.
pub(crate) fn has_manifest(store: &Store) -> Result<bool> {
    Ok(newest(store)?.is_some())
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

/// The sizes of the reader of a store index, from [`Tuning`]
/// ([`IndexCfg::of`]). RAM: at most `open_runs` open runs, each with its
/// roots and `page_cache` bytes of pages; the deltas with their roots and
/// `max(delta_cache / deltas, 16 KiB)` bytes of pages each. A delta in the
/// local scratch retains only the roots and, at most, a 4 KiB whole copy. Local disk: one scratch file for the deltas
/// (each delta is copied there whole, one GET) and one for the filter pages,
/// of at most `filter_disk` bytes. So the deltas of a handle hold one open
/// file in all, and the filters one.
#[derive(Clone, Copy, Debug)]
pub struct IndexCfg {
    /// The most run objects that are open at one time.
    pub open_runs: usize,
    /// The bytes of the page cache of each open run.
    pub page_cache: usize,
    /// The bytes of the page caches of all deltas of the handle.
    pub delta_cache: usize,
    /// The most delta keys that an open reads (`Tuning::index_keys_max`):
    /// above it the store has too many deltas for this handle
    /// ([`Opened::TooManyDeltas`]).
    pub keys_max: usize,
    /// The bytes of filter pages on the local disk
    /// (`Tuning::index_filter_disk`). 0: no filter is read.
    pub filter_disk: u64,
}

/// The most fetches of one kind that a handle shares at one time; a fetch
/// above it runs alone (see [`Flights`]).
const FLIGHTS_MAX: usize = 1024;

impl IndexCfg {
    /// The sizes of the reader from the tuning of a store: half of
    /// `index_page_cache` for the pages of the open runs (an equal part
    /// each), half for the pages of the deltas.
    pub fn of(t: &Tuning) -> IndexCfg {
        let open_runs = 8;
        IndexCfg {
            open_runs,
            page_cache: t.index_page_cache / 2 / open_runs,
            delta_cache: t.index_page_cache / 2,
            keys_max: t.index_keys_max,
            filter_disk: t.index_filter_disk,
        }
    }
}

impl Default for IndexCfg {
    fn default() -> Self {
        IndexCfg::of(&Tuning::default())
    }
}

/// Additional delta-open workers across all handles in this process. The
/// demand caller is never admitted through this pool; it can always progress
/// even when other mounts own every helper slot.
const DELTA_HELPERS_MAX: usize = 16;
static DELTA_HELPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct DeltaHelpers(usize);

impl DeltaHelpers {
    fn claim(want: usize) -> Self {
        let prior = DELTA_HELPERS.try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
            Some(used + want.min(DELTA_HELPERS_MAX - used))
        }).expect("the delta helper reservation always succeeds");
        Self(want.min(DELTA_HELPERS_MAX - prior))
    }
}

impl Drop for DeltaHelpers {
    fn drop(&mut self) {
        DELTA_HELPERS.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// The names of the scratch files of a handle.
const FILTERS: &str = "filters";
const DELTAS: &str = "deltas";

/// One fetch that many lookups wait for: the first caller fetches, the
/// others wait for its result.
struct Shared<V> {
    done: Mutex<Option<std::result::Result<V, Error>>>,
    ready: Condvar,
}

/// The fetches in flight of one kind, by key (single flight, #716): a
/// lookup that needs a page that another lookup fetches now waits for that
/// fetch and gets its result; on an error, each of them gets the error, and
/// a later lookup fetches again (no result is kept here, and no retry is
/// added). At most [`FLIGHTS_MAX`] keys are in the table; a fetch above it
/// runs alone.
struct Flights<K, V> {
    map: Mutex<HashMap<K, Arc<Shared<V>>>>,
    /// The lookups that waited for the fetch of another one.
    waits: Arc<AtomicU64>,
}

/// The leader of a fetch: on each way out (also a panic) it gives its
/// result to the waiters, and takes its key out of the table.
struct Lead<'a, K: Hash + Eq, V> {
    flights: &'a Flights<K, V>,
    key: Option<K>,
    shared: Arc<Shared<V>>,
}

impl<K: Hash + Eq, V> Lead<'_, K, V> {
    fn end(&mut self, r: std::result::Result<V, Error>) {
        if let Some(key) = self.key.take() {
            lock(&self.flights.map).remove(&key);
        }
        *lock(&self.shared.done) = Some(r);
        self.shared.ready.notify_all();
    }
}

impl<K: Hash + Eq, V> Drop for Lead<'_, K, V> {
    fn drop(&mut self) {
        if self.key.is_some() {
            self.end(Err(corrupt("a shared fetch of the store index ended with no answer")));
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<K: Hash + Eq + Clone, V: Clone> Flights<K, V> {
    fn new(waits: Arc<AtomicU64>) -> Self {
        Flights { map: Mutex::new(HashMap::new()), waits }
    }

    /// The result of `fetch` for `key`: fetched now, or the result of the
    /// fetch of the same key that another thread runs now.
    fn run(&self, key: K, fetch: impl FnOnce() -> Result<V>) -> Result<V> {
        let shared = {
            let mut map = lock(&self.map);
            match map.get(&key) {
                Some(s) => Err(Arc::clone(s)),
                None if map.len() >= FLIGHTS_MAX => return fetch(),
                None => {
                    let s = Arc::new(Shared { done: Mutex::new(None), ready: Condvar::new() });
                    map.insert(key.clone(), Arc::clone(&s));
                    Ok(s)
                }
            }
        };
        match shared {
            Ok(shared) => {
                let mut lead = Lead { flights: self, key: Some(key), shared };
                let r = fetch();
                lead.end(match &r {
                    Ok(v) => Ok(v.clone()),
                    Err(e) => Err(e.copy()),
                });
                r
            }
            Err(shared) => {
                self.waits.fetch_add(1, Ordering::SeqCst);
                let mut done = lock(&shared.done);
                while done.is_none() {
                    done = shared.ready.wait(done).unwrap_or_else(|e| e.into_inner());
                }
                match done.as_ref().expect("a result") {
                    Ok(v) => Ok(v.clone()),
                    Err(e) => Err(e.copy()),
                }
            }
        }
    }
}

/// The ranged reads of index objects in flight, by object, offset and
/// length.
type RangeFlights = Flights<(PackKey, u64, usize), Arc<Vec<u8>>>;

/// The filter of a shard: its page count, or gone or damaged.
#[derive(Clone, Copy)]
enum FilterAt {
    /// The tail was read: the filter has this many pages.
    Ready(u64),
    /// Gone or damaged: the lookups read the run.
    Dead,
}

/// The filter pages of a handle on the local disk: one scratch file of
/// slots of 4 KiB, at most `max` of them. When all slots are taken, the
/// oldest page goes. The lock of the handle covers each read and write of
/// the file, so a slot is never read while another page goes into it.
struct FilterDisk {
    dir: std::path::PathBuf,
    scratch: Option<TempScratch>,
    slots: HashMap<(usize, u64), u64>,
    order: VecDeque<(usize, u64)>,
    /// The slots that were given out: the file is this many pages long.
    used: u64,
    /// Given-out slots whose page was dropped (it did not check or read, or
    /// its write failed): a later put uses them first (IN-05 of the phase 57
    /// review), so local damage does not shrink the cache.
    free: Vec<u64>,
    max: u64,
}

impl FilterDisk {
    /// The page of `key` when it is kept and checks against its hash. A page
    /// that does not check is dropped, and a later fetch puts it again.
    fn get(&mut self, key: (usize, u64)) -> Result<Option<Arc<[u8]>>> {
        let (Some(scratch), Some(slot)) = (&self.scratch, self.slots.get(&key).copied()) else {
            return Ok(None);
        };
        let mut page = vec![0u8; PAGE];
        if let Err(e) = scratch.read(FILTERS, slot * PAGE as u64, &mut page) {
            self.drop_slot(key, slot);
            return Err(e.into());
        }
        if short_hash(&page[..PART_BYTES]) != page[PART_BYTES..] {
            self.drop_slot(key, slot);
            return Ok(None);
        }
        Ok(Some(page.into()))
    }

    /// Keeps the page of `key`, in a free slot or in the slot of the oldest
    /// page. Nothing when the budget has no slot.
    fn put(&mut self, key: (usize, u64), page: &[u8]) -> Result<()> {
        if self.max == 0 || self.slots.contains_key(&key) {
            return Ok(());
        }
        if self.scratch.is_none() {
            let scratch = TempScratch::new(&self.dir);
            scratch.create(FILTERS)?;
            self.scratch = Some(scratch);
        }
        let slot = if let Some(slot) = self.free.pop() {
            slot
        } else if self.used < self.max {
            self.used += 1;
            self.used - 1
        } else {
            let Some(old) = self.order.pop_front() else { return Ok(()) };
            self.slots.remove(&old).expect("the slot of a kept page")
        };
        if let Err(e) = self.scratch.as_ref().expect("the file of the filters").write(FILTERS, slot * PAGE as u64, page) {
            self.free.push(slot);
            return Err(e.into());
        }
        self.slots.insert(key, slot);
        self.order.push_back(key);
        Ok(())
    }

    /// Drops the page of `key` and frees its slot.
    fn drop_slot(&mut self, key: (usize, u64), slot: u64) {
        self.slots.remove(&key);
        self.order.retain(|k| *k != key);
        self.free.push(slot);
    }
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

/// What an open of the store index found ([`StoreIndex::open_capped`]).
pub enum Opened {
    /// No manifest that this build reads.
    Absent,
    /// A manifest and at most `keys_max` delta keys.
    Index(Box<StoreIndex>),
    /// A manifest, and more delta keys than `keys_max`: the caller lists all
    /// packs (the full refresh). The store has an index all the same, so a
    /// writer writes its deltas.
    TooManyDeltas,
}

/// The counts of the reads of a handle. The read functions of its runs and
/// deltas share them.
#[derive(Default)]
struct Reads {
    /// GETs of run objects (the open, and each ranged read of a page).
    runs: Arc<AtomicU64>,
    /// Bytes of those GETs.
    run_bytes: Arc<AtomicU64>,
    /// GETs of filter objects (the tail, and each page).
    filters: AtomicU64,
    /// Bytes of those GETs.
    filter_bytes: AtomicU64,
    /// GETs of delta objects (one whole copy each, or ranged reads of a long
    /// one).
    deltas: Arc<AtomicU64>,
    /// Bytes of the ranged reads of long deltas (a whole copy is not
    /// counted here).
    delta_bytes: Arc<AtomicU64>,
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
    /// The runs, filters and deltas that were gone or damaged.
    damaged: AtomicU64,
    reads: Arc<Reads>,
    /// The shards whose run was found gone or damaged: a lookup there is a
    /// miss with no request. A newer manifest has its own handle.
    dead: Vec<AtomicBool>,
    /// The filters whose tail was read, or that are dead, by shard.
    filters: Mutex<HashMap<usize, FilterAt>>,
    /// The filter pages on the local disk.
    filter_disk: Mutex<FilterDisk>,
    /// The lookups that a filter answered with "no".
    filter_no: AtomicU64,
    /// The errors of the local caches (the filter pages on the disk, the
    /// copies of the deltas). Each is a miss of the cache, not an error of
    /// a lookup (WR-06 of the phase 57 review).
    cache_errors: AtomicU64,
    /// The lookups that read a run.
    run_lookups: AtomicU64,
    /// The delta objects that the open listed.
    delta_names: Vec<SnapName>,
    /// The deltas that read, newest first, after the first lookup.
    deltas: Mutex<Option<Arc<[Arc<SnapFile>]>>>,
    /// The lookups that waited for the fetch of another lookup.
    waits: Arc<AtomicU64>,
    /// Single flight of the opens of runs, by shard.
    run_opens: Flights<usize, Arc<SnapFile>>,
    /// Single flight of the ranged reads of runs, by object, offset and
    /// length.
    run_pages: Arc<RangeFlights>,
    /// Single flight of the tails of filters, by shard.
    filter_tails: Flights<usize, FilterTail>,
    /// Single flight of the pages of filters, by shard and page.
    filter_pages: Flights<(usize, u64), Arc<[u8]>>,
}

/// The delta objects whose keys a LIST of the store gives, in pages of at
/// most `Tuning::page` keys. `None` when there are more than `max` keys (any
/// key of the prefix counts, also one that does not parse); a key that does
/// not parse is skipped.
fn list_deltas(store: &Store, max: usize) -> Result<Option<Vec<SnapName>>> {
    let mut names = Vec::new();
    let mut keys = 0usize;
    let mut after: Option<String> = None;
    loop {
        // Saturating: `usize::MAX` is a natural value for "no cap".
        let want = max.saturating_sub(keys).saturating_add(1).min(store.t.page.max(1));
        let page = store.again(|| store.values.list(Space::Index, DELTA_PREFIX, after.as_deref(), want))?;
        let end = page.len() < want;
        keys += page.len();
        after = page.last().map(|k| k.0.clone());
        names.extend(page.into_iter().filter_map(|(key, _)| parse_delta_key(&key)));
        if keys > max {
            return Ok(None);
        }
        if end {
            return Ok(Some(names));
        }
    }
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
    write_delta_from(store, origin, entries.into_iter().map(Ok))
}

/// [`write_delta`] of entries that can fail to read (the sort file of a
/// [`DeltaLog`]). An error of an entry ends the write before the object and
/// its key are written (WR-05 of the phase 57 review): a delta that is cut
/// short is never published.
fn write_delta_from(store: &Store, origin: Origin, entries: impl IntoIterator<Item = Result<(ObjectId, PackName, Loc)>>) -> Result<Option<SnapName>> {
    let cfg = SnapshotCfg { page_bytes: RUN_PAGE_BYTES, ..store.t.snapshot };
    let mut builder: Option<SnapshotBuilder> = None;
    let mut last: Option<ObjectId> = None;
    for entry in entries {
        let (id, pack, loc) = entry?;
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

/// Maximum inputs and total serialized input bytes of one maintenance pass.
/// Small deltas are merged in size tiers instead of rewriting a large run
/// for each small commit.
const COMPACT_FAN_IN: usize = 16;
const COMPACT_MIN: usize = 8;
const COMPACT_BYTES: u64 = 64 << 20;

/// The result of one bounded delta-only maintenance pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexCompaction {
    /// Delta keys removed after the replacement was published.
    pub merged: usize,
    /// Input object bytes (not actual transfer).
    pub input_bytes: u64,
    /// Serialized bytes of the replacement run.
    pub output_bytes: u64,
}

/// Select one similarly sized group from a bounded list. Oversized inputs
/// are left for a normal collector rebuild. No pack table is read.
fn compact_group(names: impl IntoIterator<Item = SnapName>) -> Vec<SnapName> {
    let mut tiers: std::collections::BTreeMap<u32, Vec<SnapName>> = std::collections::BTreeMap::new();
    for name in names {
        if name.len == 0 || name.len > COMPACT_BYTES / COMPACT_MIN as u64 {
            continue;
        }
        let group = tiers.entry(name.len.ilog2()).or_default();
        if group.len() < COMPACT_FAN_IN {
            group.push(name);
        }
    }
    for (_, mut group) in tiers {
        group.sort_by_key(|n| n.len);
        let mut bytes = 0u64;
        group.retain(|n| {
            if bytes + n.len > COMPACT_BYTES {
                false
            } else {
                bytes += n.len;
                true
            }
        });
        if group.len() >= COMPACT_MIN {
            return group;
        }
    }
    Vec::new()
}

/// Merges one batch with the collector ownership held by the caller.
/// Publication is create-once and precedes all input key removals. Old
/// snapshot objects are deliberately left for GC: an open handle may
/// still have listed them. Any input error leaves all source keys intact.
pub(crate) fn compact_deltas(store: &Store, origin: Origin, beat: &mut dyn FnMut(bool) -> Result<()>) -> Result<IndexCompaction> {
    if newest(store)?.is_none() {
        return Ok(IndexCompaction::default());
    }
    let page = store.again(|| store.values.list(Space::Index, DELTA_PREFIX, None, DELTA_LIST))?;
    let group = compact_group(page.into_iter().filter_map(|(key, _)| parse_delta_key(&key)));
    if group.is_empty() {
        return Ok(IndexCompaction::default());
    }
    store.load_bad_copies()?;
    let mut log = DeltaLog::default();
    for &name in &group {
        beat(false)?;
        let f = SnapFile::open_with(store, name, RUN_PAGE_BYTES * 4, None)?;
        if f.reader.role() != ROLE_INDEX_RUN {
            return Err(corrupt("a delta key does not name a run"));
        }
        // Read only index pages. Errors in either the location or dictionary
        // pages abort the entire batch; never publish a truncated merge.
        let mut result = Ok(());
        let mut entries = 0usize;
        f.reader.each_location(|id, loc| {
            if result.is_err() {
                return;
            }
            result = (|| -> Result<()> {
                if entries.is_multiple_of(1024) {
                    beat(false)?;
                }
                entries += 1;
                let (key, len) = f.reader.pack(loc.pack as u32)?;
                let pack = PackName { key: PackKey(key.0), len };
                log.add(store, pack, &[(*id, *loc)]);
                Ok(())
            })();
        })?;
        result?;
        if entries == 0 {
            return Err(corrupt("an empty index delta"));
        }
    }
    beat(true)?;
    let Some(replacement) = log.write_compact(store, origin)? else {
        return Err(corrupt("the compacted index delta is empty"));
    };
    // Fence again after publication. If the collector took over while the
    // sort or upload was running, the replacement is merely an extra hint;
    // the input keys are not removed by this process.
    beat(true)?;
    for name in &group {
        beat(false)?;
        store.again(|| store.values.remove(Space::Index, &delta_key(*name)))?;
    }
    Ok(IndexCompaction {
        merged: group.len(),
        input_bytes: group.iter().map(|n| n.len).sum(),
        output_bytes: replacement.len,
    })
}

/// Result of checking the current base and listed delta objects by their
/// content-addressed names. The diagnostic list is bounded by the caller.
#[derive(Debug, Default)]
pub struct IndexScrub {
    /// Number of referenced index objects checked.
    pub checked: u64,
    /// Damaged or missing objects, or a malformed current manifest.
    pub damaged: u64,
    /// At most the caller's requested number of diagnostic messages.
    pub messages: Vec<String>,
    /// A newer manifest version or concurrent maintenance made the cut
    /// unsuitable. No damage is reported for objects that may have moved.
    pub deferred: bool,
    /// A repair request was durably published for the next full collector.
    pub repair_requested: bool,
}

/// Recompute the whole object's tagged hash with bounded memory, including
/// bytes not otherwise reached by a location lookup (such as filter pages).
/// The store's hasher, not a hard-coded hash algorithm, names each object.
fn verify_index_object(store: &Store, name: SnapName) -> Result<()> {
    if name.len == 0 {
        return Err(corrupt("an empty store index object"));
    }
    let mut hasher = store.hasher.stream();
    let mut offset = 0u64;
    let mut buf = vec![0u8; name.len.min(8 << 20) as usize];
    while offset < name.len {
        let n = (name.len - offset).min(buf.len() as u64) as usize;
        let got = store.again(|| store.packs.snap_read(name, offset, &mut buf[..n]))?;
        if got != n {
            return Err(corrupt(format_args!("short index object {name}")));
        }
        hasher.update(&buf[..n]);
        offset += n as u64;
    }
    if hasher.finish().0 != name.key.0 {
        return Err(corrupt(format_args!("store index object {name} does not match its key")));
    }
    Ok(())
}

/// Scrub only the current base and the commit deltas. This is advisory
/// metadata: a concurrent GC or compactor can remove the objects we listed.
/// Compare the ownership state before and after and discard such a raced
/// scan instead of reporting false corruption. A writable scrub requests a
/// rebuild; a read-only scrub reports the damage without writing anything.
pub fn scrub_index(store: &Store, repair: bool, max_messages: usize) -> Result<IndexScrub> {
    let before = store.gc_state()?;
    if before.as_ref().is_some_and(|(gc, _)| gc.owner != 0) {
        return Ok(IndexScrub { deferred: true, ..IndexScrub::default() });
    }
    let mut report = IndexScrub::default();
    let Some((key, _)) = newest_key(store)? else {
        return Ok(report);
    };
    let Some((value, _)) = store.get(Space::Index, &key)? else {
        return Ok(IndexScrub { deferred: true, ..IndexScrub::default() });
    };
    if Manifest::is_unknown_version(&value) {
        return Ok(IndexScrub { deferred: true, ..IndexScrub::default() });
    }
    if let Some(manifest) = Manifest::from_bytes(&value) {
        let mut check = |name: SnapName| -> Result<()> {
            report.checked += 1;
            match verify_index_object(store, name) {
                Ok(()) => Ok(()),
                Err(e) if is_damage(&e) => {
                    report.damaged += 1;
                    if report.messages.len() < max_messages {
                        report.messages.push(format!("store index {name}: {e}"));
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        };
        for name in manifest.objects() {
            check(name)?;
        }
        // Page through delta keys rather than retaining all names in memory.
        store.keys(Space::Index, DELTA_PREFIX, &mut |key, _| {
            if let Some(name) = parse_delta_key(&key) {
                check(name)?;
            }
            Ok(())
        })?;
    } else {
        report.damaged += 1;
        if max_messages > 0 {
            report.messages.push(format!("store index manifest {key}: invalid value"));
        }
    }
    let after = store.gc_state()?;
    if before.as_ref().map(|(_, v)| v) != after.as_ref().map(|(_, v)| v) {
        return Ok(IndexScrub { deferred: true, ..IndexScrub::default() });
    }
    if repair && report.damaged != 0 {
        let key = format!("{REPAIR_PREFIX}{:032x}", store.random()?);
        storage::swap_sure(&*store.values, Space::Index, &key, None, &[])?;
        report.repair_requested = true;
    }
    Ok(report)
}

/// The bytes of a record of a [`DeltaLog`]: id, pack key, pack length,
/// offset, stored length, raw length, kind.
const DREC: usize = ID + PACK_KEY + 8 + 4 + 4 + 4 + 1;

/// The entries of the packs that a writer stored since its last commit, for
/// the delta of the next commit (D6, D11): an external sort with a fixed
/// buffer (`SnapshotCfg::sort_bytes`), so the RAM does not grow with the
/// entries. A write that fails marks the log broken: the next delta is not
/// written (it is counted as failed), and the commit goes on.
#[derive(Default)]
pub(crate) struct DeltaLog {
    sorter: Option<Sorter<DREC>>,
    broken: bool,
}

impl DeltaLog {
    /// Adds the entries of the pack `pack`.
    pub(crate) fn add(&mut self, store: &Store, pack: PackName, entries: &[(ObjectId, Loc)]) {
        if self.broken {
            return;
        }
        let done = (|| -> Result<()> {
            let sorter = match &mut self.sorter {
                Some(s) => s,
                None => {
                    let cfg = SortCfg { chunk_records: (store.t.snapshot.sort_bytes / DREC).max(1), fan_in: store.t.snapshot.fan_in };
                    self.sorter.insert(Sorter::new(Arc::new(TmpDir::new(&store.scratch)?), "delta", cfg))
                }
            };
            for (id, l) in entries {
                let mut r = [0u8; DREC];
                r[..ID].copy_from_slice(&id.0);
                r[ID..ID + PACK_KEY].copy_from_slice(&pack.key.0);
                let mut at = ID + PACK_KEY;
                for (n, w) in [(pack.len, 8), (u64::from(l.off), 4), (u64::from(l.stored), 4), (u64::from(l.raw), 4)] {
                    r[at..at + w].copy_from_slice(&n.to_be_bytes()[8 - w..]);
                    at += w;
                }
                r[at] = l.kind;
                sorter.push(r)?;
            }
            Ok(())
        })();
        if done.is_err() {
            self.broken = true;
            self.sorter = None;
        }
    }

    /// True when no entry was added (and no add failed).
    pub(crate) fn is_empty(&self) -> bool {
        self.sorter.is_none() && !self.broken
    }

    /// Writes the delta of the log with `origin` ([`write_delta`]): the
    /// entries in the order of the id, the first entry of an id that is in
    /// two packs. `None` with no entry. An error when an add failed: then
    /// nothing is written.
    pub(crate) fn write(self, store: &Store, origin: Origin) -> Result<Option<SnapName>> {
        if self.broken {
            return Err(Error::Io(std::io::Error::other("a write of the delta log of the writer failed")));
        }
        let Some(sorter) = self.sorter else {
            return Ok(None);
        };
        write_sorted(store, origin, &sorter.finish()?)
    }

    /// Maintenance can encounter two different copies of an ID written by
    /// independent writers. Prefer a candidate scrub has not marked bad;
    /// retain a bad candidate only when no better candidate was supplied.
    fn write_compact(self, store: &Store, origin: Origin) -> Result<Option<SnapName>> {
        if self.broken {
            return Err(Error::Io(std::io::Error::other("a write of the delta compaction log failed")));
        }
        let Some(sorter) = self.sorter else {
            return Ok(None);
        };
        let sorted = sorter.finish()?;
        let mut reader = sorted.reader()?;
        let mut pending = None;
        let entries = std::iter::from_fn(|| {
            let first = match pending.take() {
                Some(r) => r,
                None => match reader.next_rec() {
                    Ok(Some(r)) => r,
                    Ok(None) => return None,
                    Err(e) => return Some(Err(e.into())),
                },
            };
            let mut chosen = delta_record(&first);
            loop {
                match reader.next_rec() {
                    Ok(Some(r)) => {
                        let candidate = delta_record(&r);
                        if candidate.0 != chosen.0 {
                            pending = Some(r);
                            break;
                        }
                        if store.bad.has(&chosen.0, &chosen.1.key) && !store.bad.has(&candidate.0, &candidate.1.key) {
                            chosen = candidate;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => return Some(Err(e.into())),
                }
            }
            Some(Ok(chosen))
        });
        write_delta_from(store, origin, entries)
    }
}

/// The delta of the sorted records of a [`DeltaLog`] ([`DeltaLog::write`]).
fn write_sorted(store: &Store, origin: Origin, sorted: &SortedFile<DREC>) -> Result<Option<SnapName>> {
    let mut reader = sorted.reader()?;
    let mut last: Option<ObjectId> = None;
    // A read error is an entry of the stream: it ends the write with no
    // object and no key (WR-05).
    let entries = std::iter::from_fn(|| loop {
        let r = match reader.next_rec() {
            Ok(Some(r)) => r,
            Ok(None) => return None,
            Err(e) => return Some(Err(e.into())),
        };
        let (id, pack, loc) = delta_record(&r);
        if last == Some(id) {
            continue;
        }
        last = Some(id);
        return Some(Ok((id, pack, loc)));
    });
    write_delta_from(store, origin, entries)
}

/// Decodes a fixed-size record of the delta sorter.
fn delta_record(r: &[u8; DREC]) -> (ObjectId, PackName, Loc) {
    let id = ObjectId(r[..ID].try_into().expect("an id"));
    let pack = PackName { key: PackKey(r[ID..ID + PACK_KEY].try_into().expect("a key")), len: u64_be(r, ID + PACK_KEY, 8) };
    let at = ID + PACK_KEY + 8;
    let loc = Loc {
        pack: 0,
        off: u64_be(r, at, 4) as u32,
        stored: u64_be(r, at + 4, 4) as u32,
        raw: u64_be(r, at + 8, 4) as u32,
        kind: r[at + 12],
    };
    (id, pack, loc)
}

/// The big-endian number of `w` bytes at `at`.
fn u64_be(r: &[u8], at: usize, w: usize) -> u64 {
    let mut b = [0u8; 8];
    b[8 - w..].copy_from_slice(&r[at..at + w]);
    u64::from_be_bytes(b)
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
    /// listed), or more delta keys than `cfg.keys_max`.
    pub fn open(store: &Store, cfg: IndexCfg) -> Result<Option<StoreIndex>> {
        Ok(match Self::open_capped(store, cfg)? {
            Opened::Index(ix) => Some(*ix),
            Opened::Absent | Opened::TooManyDeltas => None,
        })
    }

    /// [`StoreIndex::open`] that tells a store with too many delta keys
    /// (more than `cfg.keys_max`, research R14) from a store with no index.
    pub fn open_capped(store: &Store, cfg: IndexCfg) -> Result<Opened> {
        let Some((number, manifest)) = newest(store)? else {
            return Ok(Opened::Absent);
        };
        Ok(match list_deltas(store, cfg.keys_max)? {
            Some(deltas) => Opened::Index(Box::new(StoreIndex::of(store, cfg, number, manifest, deltas))),
            None => Opened::TooManyDeltas,
        })
    }

    /// The newest manifest when its build number is above `than`: one LIST,
    /// and a GET of the value and a LIST of the delta keys only when it is
    /// newer. `None` otherwise (also when the newest manifest does not
    /// read, or when the store has more delta keys than `cfg.keys_max`).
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
        let Some(deltas) = list_deltas(store, cfg.keys_max)? else {
            return Ok(None);
        };
        Ok(Some(StoreIndex::of(store, cfg, number, manifest, deltas)))
    }

    fn of(store: &Store, cfg: IndexCfg, number: u64, manifest: Manifest, delta_names: Vec<SnapName>) -> StoreIndex {
        let dead = (0..manifest.shards.len()).map(|_| AtomicBool::new(false)).collect();
        let waits = Arc::new(AtomicU64::new(0));
        StoreIndex {
            store: store.clone(),
            number,
            manifest,
            cfg,
            runs: Mutex::new(Vec::new()),
            damaged: AtomicU64::new(0),
            reads: Arc::new(Reads::default()),
            dead,
            filters: Mutex::new(HashMap::new()),
            filter_disk: Mutex::new(FilterDisk {
                dir: store.scratch.clone(),
                scratch: None,
                slots: HashMap::new(),
                order: VecDeque::new(),
                used: 0,
                free: Vec::new(),
                max: cfg.filter_disk / PAGE as u64,
            }),
            filter_no: AtomicU64::new(0),
            cache_errors: AtomicU64::new(0),
            run_lookups: AtomicU64::new(0),
            delta_names,
            deltas: Mutex::new(None),
            run_opens: Flights::new(Arc::clone(&waits)),
            run_pages: Arc::new(Flights::new(Arc::clone(&waits))),
            filter_tails: Flights::new(Arc::clone(&waits)),
            filter_pages: Flights::new(Arc::clone(&waits)),
            waits,
        }
    }

    /// The delta objects that the open listed (also those that do not read).
    pub fn deltas(&self) -> usize {
        self.delta_names.len()
    }

    /// The reads of delta objects from the backend since the open: one GET
    /// for each delta, at the first lookup.
    pub fn delta_fetches(&self) -> u64 {
        self.reads.deltas.load(Ordering::Relaxed)
    }

    /// The GETs of filter objects since the open: one ranged GET of the tail
    /// of each filter that a lookup used, and one of each page of 4 KiB that
    /// a lookup needed and the local disk did not have.
    pub fn filter_fetches(&self) -> u64 {
        self.reads.filters.load(Ordering::Relaxed)
    }

    /// The bytes of the GETs of [`StoreIndex::filter_fetches`].
    pub fn filter_bytes(&self) -> u64 {
        self.reads.filter_bytes.load(Ordering::Relaxed)
    }

    /// The lookups that a filter answered with "no" (no run read).
    pub fn filter_no(&self) -> u64 {
        self.filter_no.load(Ordering::Relaxed)
    }

    /// The errors of the local caches of this handle: a filter page that did
    /// not read from or write to the local disk, or a delta that did not
    /// copy to the local disk (it is then read by ranges).
    pub fn cache_errors(&self) -> u64 {
        self.cache_errors.load(Ordering::Relaxed)
    }

    /// The lookups that read a run (a filter said "maybe", or there was
    /// none).
    pub fn run_lookups(&self) -> u64 {
        self.run_lookups.load(Ordering::Relaxed)
    }

    /// The bytes of the filter pages on the local disk.
    pub fn filter_cache_bytes(&self) -> u64 {
        lock(&self.filter_disk).slots.len() as u64 * PAGE as u64
    }

    /// The lookups that waited for a fetch of another lookup (single flight)
    /// since the open.
    pub fn flight_waits(&self) -> u64 {
        self.waits.load(Ordering::SeqCst)
    }

    /// The build number of the manifest.
    pub fn number(&self) -> u64 {
        self.number
    }

    /// The manifest.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The runs, filters and deltas that were gone or damaged since the
    /// open (each one time).
    pub fn damaged(&self) -> u64 {
        self.damaged.load(Ordering::Relaxed)
    }

    /// The reads of run objects from the backend since the open: the ranged
    /// read of the tail and roots at the open of a run (the whole run when it
    /// is not longer than that read), and one ranged read of each page that
    /// a lookup needed.
    pub fn run_reads(&self) -> u64 {
        self.reads.runs.load(Ordering::Relaxed)
    }

    /// The bytes of the reads of [`StoreIndex::run_reads`].
    pub fn run_bytes(&self) -> u64 {
        self.reads.run_bytes.load(Ordering::Relaxed)
    }

    /// The runs that are open now.
    pub fn open_runs(&self) -> usize {
        lock(&self.runs).len()
    }

    /// The bytes of the page caches of the open runs and of the deltas.
    pub fn cache_bytes(&self) -> usize {
        let runs: usize = lock(&self.runs).iter().map(|(_, r)| r.reader.cache_bytes()).sum();
        let deltas: usize = lock(&self.deltas).as_ref().map_or(0, |d| d.iter().map(|f| f.reader.cache_bytes()).sum());
        runs + deltas
    }

    /// The total retained roots and small-object copies of open deltas
    /// (not the page caches, scratch disk usage or process RSS).
    pub fn delta_resident_bytes(&self) -> usize {
        lock(&self.deltas).as_ref().map_or(0, |d| d.iter().map(|f| f.reader.resident_bytes()).sum())
    }

    /// Looks `id` up in the deltas, and then in the run of its shard. The run
    /// opens at the first lookup, and at most `open_runs` stay open. A run
    /// that is gone or damaged gives [`Probe::Lost`] one time (and is
    /// counted); the shard then answers [`Probe::Miss`] with no request. An
    /// error of the backend is an error.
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

    /// The deltas that read, newest first: each is copied whole one time (one
    /// GET) at the first call into the one scratch file of the deltas of
    /// this handle (a delta longer than `Tuning::snapshot_whole_max` is read
    /// by ranges). The order is by the number of the origin, the highest
    /// first, then by the key: the numbers of one writer rise, and those of
    /// two writers do not say which is newer. An error of the backend is an
    /// error, and a later lookup tries again.
    fn open_deltas(&self) -> Result<Arc<[Arc<SnapFile>]>> {
        let mut state = lock(&self.deltas);
        if let Some(open) = &*state {
            return Ok(Arc::clone(open));
        }
        let cache = (self.cfg.delta_cache / self.delta_names.len()).max(RUN_PAGE_BYTES);
        let scratch = Arc::new(TempScratch::new(&self.store.scratch));
        // Reserve disjoint offsets before starting any read. All workers
        // use the same unnamed scratch file, so the descriptor count remains
        // constant even with hundreds of delta keys.
        let mut end = if self.delta_names.iter().any(|n| n.len <= self.store.t.snapshot_whole_max) {
            match scratch.create(DELTAS) {
                Ok(()) => Some(0u64),
                Err(_) => {
                    self.cache_errors.fetch_add(1, Ordering::Relaxed);
                    None
                }
            }
        } else {
            None
        };
        let offsets: Vec<_> = self.delta_names.iter().map(|name| {
            if name.len > self.store.t.snapshot_whole_max {
                return None;
            }
            let at = end?;
            end = at.checked_add(name.len);
            end.map(|_| at)
        }).collect();
        let threads = self.store.t.parallel.max(1).min(self.delta_names.len());
        let helpers = DeltaHelpers::claim(threads.saturating_sub(1));
        let one = |name: SnapName, at: Option<u64>| {
            match self.open_delta(&scratch, at, name, cache) {
                Ok(f) if f.reader.role() == ROLE_INDEX_RUN => Ok(Some((f.reader.origin(), name, Arc::new(f)))),
                Ok(_) => Ok(None),
                Err(e) if is_damage(&e) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let mut open = Vec::with_capacity(self.delta_names.len());
        let mut damaged = 0;
        let mut accept = |found| {
            match found {
                Some(f) => open.push(f),
                None => damaged += 1,
            }
        };
        if helpers.0 == 0 {
            for (&name, &at) in self.delta_names.iter().zip(&offsets) {
                accept(one(name, at)?);
            }
        } else {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let failed = AtomicBool::new(false);
            let work = || -> Result<Vec<_>> {
                let mut found = Vec::new();
                while !failed.load(Ordering::Relaxed) {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&name) = self.delta_names.get(i) else { break };
                    match one(name, offsets[i]) {
                        Ok(f) => found.push(f),
                        Err(e) => {
                            failed.store(true, Ordering::Relaxed);
                            return Err(e);
                        }
                    }
                }
                Ok(found)
            };
            // The caller owns one lane; other mounts cannot stall its open.
            // All helpers are scoped and joined before the handle publishes
            // the opened deltas or releases their process-wide reservations.
            std::thread::scope(|sc| -> Result<()> {
                let jobs: Vec<_> = (0..helpers.0).map(|_| sc.spawn(&work)).collect();
                for f in work()? {
                    accept(f);
                }
                for job in jobs {
                    for f in job.join().expect("a delta-open helper panicked")? {
                        accept(f);
                    }
                }
                Ok(())
            })?;
        }
        self.damaged.fetch_add(damaged, Ordering::Relaxed);
        open.sort_by(|a, b| b.0.num.cmp(&a.0.num).then(b.0.writer.cmp(&a.0.writer)).then(a.1.key.cmp(&b.1.key)));
        let open: Arc<[Arc<SnapFile>]> = open.into_iter().map(|(_, _, f)| f).collect();
        *state = Some(Arc::clone(&open));
        Ok(open)
    }

    /// Opens one delta: a copy at its reserved offset in the shared scratch
    /// file, or ranged reads of a long one or one whose local copy fails.
    fn open_delta(&self, scratch: &Arc<TempScratch>, at: Option<u64>, name: SnapName, cache: usize) -> Result<SnapFile> {
        let copied = self.copy_delta(scratch, at, name)?;
        let read: SnapRead = match copied {
            Some(base) => {
                let scratch = Arc::clone(scratch);
                Box::new(move |off, buf| Ok(scratch.read(DELTAS, base + off, buf)?))
            }
            None => self.ranged(name, Arc::clone(&self.reads.deltas), Arc::clone(&self.reads.delta_bytes)),
        };
        let reader = if copied.is_some() {
            SnapshotReader::open_paged(read, name.len, self.store.hasher, 4096)?
        } else {
            SnapshotReader::open_with(read, name.len, self.store.hasher, FIRST_READ)?
        };
        Ok(SnapFile { reader: reader.with_cache(cache) })
    }

    /// Copies the delta `name` whole (one GET) at its disjoint reserved
    /// offset. No offset, or a local write error, falls back to ranges.
    /// An error of the backend is an error.
    fn copy_delta(&self, scratch: &TempScratch, at: Option<u64>, name: SnapName) -> Result<Option<u64>> {
        let Some(at) = at else { return Ok(None) };
        let local = AtomicBool::new(false);
        let copied = self.store.again(|| {
            self.reads.deltas.fetch_add(1, Ordering::Relaxed);
            self.store.packs.snap_copy(name, &mut |off, piece| {
                if off.checked_add(piece.len() as u64).is_none_or(|e| e > name.len) {
                    return Err(crate::pack::corrupt("a piece past the end of an index delta"));
                }
                scratch.write(DELTAS, at + off, piece).inspect_err(|_| local.store(true, Ordering::Relaxed))
            })
        });
        match copied {
            Ok(()) => Ok(Some(at)),
            Err(_) if local.load(Ordering::Relaxed) => {
                self.cache_errors.fetch_add(1, Ordering::Relaxed);
                Ok(None)
            }
            Err(e) => Err(e.into()),
        }
    }

    /// A read function of the object `name` by ranges of the backend: each
    /// read is one GET, counted in `gets` (and its bytes in `bytes`), and
    /// the concurrent reads of the same range share one GET.
    fn ranged(&self, name: SnapName, gets: Arc<AtomicU64>, bytes: Arc<AtomicU64>) -> SnapRead {
        let store = self.store.clone();
        let flights = Arc::clone(&self.run_pages);
        Box::new(move |off, buf| {
            let len = buf.len();
            let got = flights.run((name.key, off, len), || {
                let mut b = vec![0u8; len];
                let n = store.again(|| {
                    gets.fetch_add(1, Ordering::Relaxed);
                    bytes.fetch_add(len as u64, Ordering::Relaxed);
                    store.packs.snap_read(name, off, &mut b)
                })?;
                match n == len {
                    true => Ok(Arc::new(b)),
                    false => Err(corrupt(format_args!("the index object {name} is short"))),
                }
            })?;
            buf.copy_from_slice(&got);
            Ok(())
        })
    }

    /// Drops a delta that gave damage at a lookup, and counts it.
    fn drop_delta(&self, delta: &Arc<SnapFile>) {
        let mut state = lock(&self.deltas);
        if let Some(open) = &*state
            && open.iter().any(|d| Arc::ptr_eq(d, delta))
        {
            *state = Some(open.iter().filter(|d| !Arc::ptr_eq(d, delta)).cloned().collect());
            self.damaged.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The open run of a shard, opened now when it is not. The open reads
    /// the tail and the roots of the run by one ranged read (the whole run
    /// when it is short), and a lookup reads one page by a ranged read; the
    /// lookups of other threads that need the same open or page wait for
    /// that read (single flight).
    fn run(&self, shard: usize, name: SnapName) -> Result<Arc<SnapFile>> {
        {
            let mut runs = lock(&self.runs);
            if let Some(at) = runs.iter().position(|(s, _)| *s == shard) {
                let used = runs.remove(at);
                let run = Arc::clone(&used.1);
                runs.push(used);
                return Ok(run);
            }
        }
        // No lock during the read of the backend.
        let run = self.run_opens.run(shard, || {
            let read = self.ranged(name, Arc::clone(&self.reads.runs), Arc::clone(&self.reads.run_bytes));
            let reader = SnapshotReader::open_with(read, name.len, self.store.hasher, FIRST_READ)?;
            if reader.role() != ROLE_INDEX_RUN {
                return Err(corrupt(format_args!("the object {name} is not an index run")));
            }
            Ok(Arc::new(SnapFile { reader: reader.with_cache(self.cfg.page_cache) }))
        })?;
        let mut runs = lock(&self.runs);
        if let Some(at) = runs.iter().position(|(s, _)| *s == shard) {
            return Ok(Arc::clone(&runs[at].1));
        }
        runs.push((shard, Arc::clone(&run)));
        if runs.len() > self.cfg.open_runs.max(1) {
            runs.remove(0);
        }
        Ok(run)
    }

    /// False when the filter of the shard says that `id` is not in its run:
    /// one ranged GET of the tail of the filter at its first use, and one of
    /// the page of 4 KiB that holds the bits of `id` when the local disk does
    /// not keep it. A filter that is gone or damaged says "maybe" (and is
    /// counted one time); an error of the backend is an error. With no disk
    /// budget no filter is read.
    fn maybe(&self, shard: usize, name: SnapName, id: &ObjectId) -> Result<bool> {
        if self.cfg.filter_disk == 0 {
            return Ok(true);
        }
        let Some(pages) = self.filter_tail(shard, name)? else {
            return Ok(true);
        };
        let page = filter_part(id, self.manifest.bits, pages);
        let Some(bits) = self.filter_page(shard, name, page)? else {
            return Ok(true);
        };
        Ok(probes(id).all(|(byte, mask)| bits[byte] & mask != 0))
    }

    /// The page count of the filter of a shard: its tail is read one time
    /// (one ranged GET of 68 bytes). `None`: the filter is gone or damaged.
    fn filter_tail(&self, shard: usize, name: SnapName) -> Result<Option<u64>> {
        match lock(&self.filters).get(&shard) {
            Some(FilterAt::Ready(pages)) => return Ok(Some(*pages)),
            Some(FilterAt::Dead) => return Ok(None),
            None => {}
        }
        // A length that no filter has: no GET.
        if name.len < (PAGE + FILTER_TAIL) as u64 || !(name.len - FILTER_TAIL as u64).is_multiple_of(PAGE as u64) {
            self.filter_dead(shard);
            return Ok(None);
        }
        let read = |off: u64, buf: &mut [u8]| -> Result<()> { self.filter_read(name, off, buf) };
        let tail = self.filter_tails.run(shard, || FilterTail::read(read, name.len, self.store.hasher));
        match tail {
            // A filter of other shard bits places its ids in other parts.
            Ok(t) if t.bits == self.manifest.bits => {
                lock(&self.filters).entry(shard).or_insert(FilterAt::Ready(t.pages));
                Ok(Some(t.pages))
            }
            Ok(_) => {
                self.filter_dead(shard);
                Ok(None)
            }
            Err(e) if is_damage(&e) => {
                self.filter_dead(shard);
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// The page `page` of the filter of a shard: from the local disk, or
    /// fetched now by one ranged GET of 4 KiB, checked against its hash and
    /// kept on the disk. `None`: the page does not check (the filter is
    /// dead).
    ///
    /// The local disk is a cache: an error there is a miss of the cache,
    /// counted in `cache_errors`, not an error of the lookup (WR-06).
    fn filter_page(&self, shard: usize, name: SnapName, page: u64) -> Result<Option<Arc<[u8]>>> {
        match lock(&self.filter_disk).get((shard, page)) {
            Ok(Some(bits)) => return Ok(Some(bits)),
            Ok(None) => {}
            Err(_) => {
                self.cache_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
        let got = self.filter_pages.run((shard, page), || {
            let mut b = vec![0u8; PAGE];
            self.filter_read(name, page * PAGE as u64, &mut b)?;
            if short_hash(&b[..PART_BYTES]) != b[PART_BYTES..] {
                return Err(corrupt("a page of an index filter"));
            }
            let b: Arc<[u8]> = b.into();
            if lock(&self.filter_disk).put((shard, page), &b).is_err() {
                self.cache_errors.fetch_add(1, Ordering::Relaxed);
            }
            Ok(b)
        });
        match got {
            Ok(b) => Ok(Some(b)),
            Err(e) if is_damage(&e) => {
                self.filter_dead(shard);
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// One ranged GET of a filter object, counted with its bytes.
    fn filter_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<()> {
        let n = self.store.again(|| {
            self.reads.filters.fetch_add(1, Ordering::Relaxed);
            self.reads.filter_bytes.fetch_add(buf.len() as u64, Ordering::Relaxed);
            self.store.packs.snap_read(name, off, buf)
        })?;
        match n == buf.len() {
            true => Ok(()),
            false => Err(corrupt("an index filter is short")),
        }
    }

    /// Marks the filter of a shard gone or damaged, and counts it one time.
    fn filter_dead(&self, shard: usize) {
        if !matches!(lock(&self.filters).insert(shard, FilterAt::Dead), Some(FilterAt::Dead)) {
            self.damaged.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Drops the run of a shard, counts it one time, and marks the shard:
    /// later lookups there answer with a miss and make no request.
    fn lose(&self, shard: usize) -> Probe {
        if !self.dead[shard].swap(true, Ordering::Relaxed) {
            self.damaged.fetch_add(1, Ordering::Relaxed);
        }
        lock(&self.runs).retain(|(s, _)| *s != shard);
        Probe::Lost
    }

    /// The bytes that the deltas read by ranges since the open (a whole copy
    /// is not counted).
    pub fn delta_bytes(&self) -> u64 {
        self.reads.delta_bytes.load(Ordering::Relaxed)
    }
}

/// The page of the filter of a shard that holds the bits of `id`, for a
/// manifest of `bits` shard bits and a filter of `pages` pages. Tests use it
/// to pick ids of other pages.
pub fn filter_page_of(id: &ObjectId, bits: u8, pages: u64) -> u64 {
    filter_part(id, bits, pages)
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

    /// A filter page that checks: its bits and their short hash.
    fn filter_bytes(seed: u8) -> Vec<u8> {
        let mut page = vec![seed; PAGE];
        let h = short_hash(&page[..PART_BYTES]);
        page[PART_BYTES..].copy_from_slice(&h);
        page
    }

    /// WR-05 of the phase 57 review, at the `DeltaLog`: its records spill to
    /// a sort file on the local disk; a read error of that file (here the
    /// file is cut after 3 records) gives an error, and no object and no key
    /// is written. The old stream ended at the error and wrote a delta of 3
    /// entries.
    #[test]
    fn a_delta_log_whose_sort_file_fails_writes_no_delta() {
        let (mut s, dir) = store();
        s.t.snapshot.sort_bytes = 4 * DREC;
        let mut log = DeltaLog::default();
        let all: Vec<(ObjectId, Loc)> = (0..20).map(|k| (id(k), loc(k))).collect();
        log.add(&s, pack(1), &all);
        assert!(!log.broken);
        let sorted = log.sorter.take().expect("a sorter").finish().unwrap();
        assert_eq!(sorted.len(), 20);
        // The one sort file that is left under the scratch folder.
        let mut files = Vec::new();
        let mut todo = vec![dir.path().to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() { todo.push(path) } else { files.push(path) }
            }
        }
        assert_eq!(files.len(), 1, "{files:?}");
        std::fs::OpenOptions::new().write(true).open(&files[0]).unwrap().set_len(3 * DREC as u64).unwrap();
        let origin = Origin { writer: WriterId(9), num: 3 };
        assert!(matches!(write_sorted(&s, origin, &sorted), Err(Error::Io(_))));
        assert!(s.values.list(Space::Index, DELTA_PREFIX, None, 10).unwrap().is_empty(), "no key");
        let mut objects = 0;
        s.packs.snap_each(&mut |_| {
            objects += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(objects, 0, "no object");
    }

    /// IN-05 of the phase 57 review: a page that does not check frees its
    /// slot, so the cache of 2 slots still keeps 2 pages after it.
    #[test]
    fn a_damaged_filter_page_frees_its_slot() {
        let dir = tempfile::tempdir().unwrap();
        let mut disk = FilterDisk { dir: dir.path().to_path_buf(), scratch: None, slots: HashMap::new(), order: VecDeque::new(), used: 0, free: Vec::new(), max: 2 };
        disk.put((0, 0), &filter_bytes(1)).unwrap();
        // Local damage of slot 0.
        disk.scratch.as_ref().unwrap().write(FILTERS, 0, &[0xee; 16]).unwrap();
        assert!(disk.get((0, 0)).unwrap().is_none(), "a damaged page is dropped");
        disk.put((0, 1), &filter_bytes(2)).unwrap();
        disk.put((0, 2), &filter_bytes(3)).unwrap();
        assert_eq!(disk.get((0, 1)).unwrap().as_deref(), Some(&filter_bytes(2)[..]));
        assert_eq!(disk.get((0, 2)).unwrap().as_deref(), Some(&filter_bytes(3)[..]));
        assert_eq!(disk.used, 2);
    }

    /// WR-05 of the phase 57 review: an entry that does not read (a read
    /// error of the local sort file of a `DeltaLog`) ends the write of the
    /// delta with that error, and no object and no key is written. The same
    /// entries with no error give one delta and its key.
    #[test]
    fn a_delta_stream_that_fails_writes_no_object_and_no_key() {
        let (s, _dir) = store();
        let all = entries(50);
        let origin = Origin { writer: WriterId(9), num: 1 };
        let cut = all.iter().enumerate().map(|(k, e)| match k {
            25 => Err(Error::Io(std::io::Error::other("a read error of the sort file"))),
            _ => Ok(*e),
        });
        assert!(matches!(write_delta_from(&s, origin, cut), Err(Error::Io(_))));
        assert!(s.values.list(Space::Index, DELTA_PREFIX, None, 10).unwrap().is_empty(), "no key");
        let mut objects = 0;
        s.packs.snap_each(&mut |_| {
            objects += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(objects, 0, "no object");
        let name = write_delta_from(&s, Origin { num: 2, ..origin }, all.iter().map(|e| Ok(*e))).unwrap().expect("a delta");
        assert_eq!(s.values.list(Space::Index, DELTA_PREFIX, None, 10).unwrap().len(), 1);
        assert!(parse_delta_key(&delta_key(name)).is_some());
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
        // The tail of each of the 4 filters and each of their 16 pages, one
        // ranged GET each; the local disk keeps every page.
        assert_eq!((ix.filter_fetches(), ix.damaged()), (4 + 16, 0));
        assert_eq!(ix.filter_bytes(), 4 * FILTER_TAIL as u64 + 16 * PAGE as u64);
        assert_eq!(ix.filter_cache_bytes(), 16 * PAGE as u64);
    }

    #[test]
    fn a_full_table_of_flights_fetches_alone_and_a_lost_leader_wakes_its_waiters() {
        // Above FLIGHTS_MAX keys a fetch runs alone: no wait, no entry.
        let f: Flights<u64, u64> = Flights::new(Arc::new(AtomicU64::new(0)));
        {
            let mut map = lock(&f.map);
            for k in 0..FLIGHTS_MAX as u64 {
                map.insert(k, Arc::new(Shared { done: Mutex::new(None), ready: Condvar::new() }));
            }
        }
        assert_eq!(f.run(u64::MAX, || Ok(7)).unwrap(), 7);
        assert_eq!(lock(&f.map).len(), FLIGHTS_MAX);
        // A leader that unwinds gives its waiters an error and frees its key.
        let f: Arc<Flights<u64, u64>> = Arc::new(Flights::new(Arc::new(AtomicU64::new(0))));
        let (started, go) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
        std::thread::scope(|sc| {
            let leader = sc.spawn(|| {
                f.run(1, || {
                    started.wait();
                    go.wait();
                    panic!("the fetch of the test ends");
                })
            });
            started.wait();
            let waiter = sc.spawn(|| f.run(1, || Ok(9)));
            while f.waits.load(Ordering::SeqCst) == 0 {
                std::thread::yield_now();
            }
            go.wait();
            assert!(leader.join().is_err());
            assert!(matches!(waiter.join().unwrap(), Err(Error::Corrupt(_))));
        });
        assert!(lock(&f.map).is_empty());
        assert_eq!(f.run(1, || Ok(3)).unwrap(), 3, "a later fetch runs again");
    }

    #[test]
    fn a_delta_log_writes_its_ids_once_in_order() {
        let (store, _dir) = store();
        let mut log = DeltaLog::default();
        assert!(log.is_empty());
        let all = entries(40);
        let (a, b) = all.split_at(20);
        let strip = |e: &[(ObjectId, PackName, Loc)]| e.iter().map(|(i, _, l)| (*i, *l)).collect::<Vec<_>>();
        // The second pack repeats an id of the first one: the delta has it
        // once, with the first pack in the order of the records.
        let mut again = strip(b);
        again.push((a[0].0, a[0].2));
        log.add(&store, pack(1), &strip(a));
        log.add(&store, pack(2), &again);
        let name = log.write(&store, Origin { writer: WriterId(5), num: 1 }).unwrap().unwrap();
        let f = SnapFile::open(&store, name).unwrap();
        assert_eq!(f.reader.location_count(), 40);
        for (i, _, l) in &all {
            let (_, _, got) = f.reader.location(i).unwrap().unwrap();
            assert_eq!((got.off, got.stored, got.raw, got.kind), (l.off, l.stored, l.raw, l.kind));
        }
        // An empty log writes nothing; a broken one is an error.
        assert_eq!(DeltaLog::default().write(&store, Origin { writer: WriterId(5), num: 2 }).unwrap(), None);
        let broken = DeltaLog { sorter: None, broken: true };
        assert!(!broken.is_empty());
        assert!(broken.write(&store, Origin { writer: WriterId(5), num: 3 }).is_err());
    }

    #[test]
    fn compacted_delta_prefers_a_copy_not_marked_bad() {
        let (store, _dir) = store();
        let id = id(1);
        let mut log = DeltaLog::default();
        log.add(&store, pack(1), &[(id, loc(1))]);
        log.add(&store, pack(2), &[(id, loc(2))]);
        store.bad.add(id, pack(1).key);
        let name = log.write_compact(&store, Origin { writer: WriterId(5), num: 1 }).unwrap().unwrap();
        let f = SnapFile::open(&store, name).unwrap();
        let (key, _, got) = f.reader.location(&id).unwrap().unwrap();
        assert_eq!(key.0, pack(2).key.0);
        assert_eq!(got.off, 2);
    }

    #[test]
    fn delta_compaction_group_is_bounded_and_size_tiered() {
        let make = |n, len| SnapName { key: pack(n).key, len };
        let group = compact_group((0..32).map(|n| make(n, 1024)));
        assert_eq!(group.len(), COMPACT_FAN_IN);
        assert!(compact_group((0..8).map(|n| make(n, (COMPACT_BYTES / COMPACT_MIN as u64) + 1))).is_empty());
        assert!(compact_group((0..7).map(|n| make(n, 1024))).is_empty());
        let group = compact_group((0..16).map(|n| make(n, 6 << 20)));
        assert_eq!(group.len(), 10);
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
