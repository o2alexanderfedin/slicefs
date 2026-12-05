//! The ref registry of a store (REG-01, REG-02).
//!
//! A ref names a commit: a branch, a tag, a pin or a temporary branch. The
//! registry lives outside the metadata tree. It is an in-memory
//! `BTreeMap<RefId, RefEntry>`, and its whole checkpoint is the `registry`
//! field of every `RootUpdate` record, so the head and the registry move
//! together (D1). A ref target is always a commit key (D3).
//!
//! The registry is O(refs) in RAM. This is the accepted exception to the
//! rule that daemon memory is bounded: the soft limit is about 10,000 refs
//! (measured in Phase 32).
//!
//! Two properties are reserved. `default` (value `1`, branches only, on at
//! most one ref) marks the default branch: one `RefPut` of the new default
//! moves it, and replay gives the same result because `apply_put` keeps the
//! rule. `expires` (decimal Unix seconds) is the time a ref ends; the pass
//! that removes ended refs writes an explicit `RefDel` for each, it is never
//! implied by reading a checkpoint. The registry also keeps a high-water
//! time, the highest time it has seen, in the checkpoint, so a clock that
//! goes back cannot make a ref look expired.
//!
//! Checkpoint layout (integers little endian):
//!
//! | field          | bytes                                       |
//! |----------------|---------------------------------------------|
//! | version        | 1 (`CHECKPOINT_VERSION`)                    |
//! | high water     | 8 (Unix seconds)                            |
//! | ref count      | 4                                           |
//! | per ref        | entry length (4), entry bytes; ascending id |
//!
//! Entry layout:
//!
//! | field      | bytes                                            |
//! |------------|--------------------------------------------------|
//! | id         | 16                                               |
//! | kind       | 1                                                |
//! | flags      | 1 (bit 0: has parent; other bits must be 0)      |
//! | target     | 33 (`KEY_BYTES`)                                 |
//! | created_at | 8 (Unix seconds)                                 |
//! | parent     | 33, only when flag bit 0 is set                  |
//! | prop count | 2 (at most `MAX_PROPS`)                          |
//! | per prop   | key length (1), key, value length (2), value     |
//!
//! Properties are in ascending key order. Both decoders are total: any
//! input gives a value or an error, never a panic, and no count read from
//! the input is used to allocate before it is checked against the bytes
//! left.

use std::collections::BTreeMap;
use std::fmt;

use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use thiserror::Error;

use crate::commit::{read_commit, CommitError};
use crate::gc::GcRoots;
use crate::store_io::NodeRead;

/// The 16-byte identifier of a ref (a UUID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefId(pub [u8; 16]);

impl RefId {
    /// No ref: all zero bytes. A store that no ref owns (a detached store).
    pub const NIL: RefId = RefId([0; 16]);

    /// The 16 bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// A UUIDv7 (RFC 9562): the low 48 bits of `unix_ms`, then random bits
    /// with the version (7) and variant (10) bits set. The caller gives the
    /// random bytes, so this crate reads no OS randomness.
    pub fn new_v7(unix_ms: u64, rand: [u8; 10]) -> RefId {
        let mut b = [0u8; 16];
        b[0..6].copy_from_slice(&unix_ms.to_be_bytes()[2..8]);
        b[6] = 0x70 | (rand[0] & 0x0F);
        b[7] = rand[1];
        b[8] = 0x80 | (rand[2] & 0x3F);
        b[9..16].copy_from_slice(&rand[3..10]);
        RefId(b)
    }

    /// The 32 lowercase hex digits, no hyphens: the text that an ID prefix
    /// is taken from.
    pub fn hex(&self) -> String {
        let mut s = String::with_capacity(32);
        for b in &self.0 {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 15) as usize] as char);
        }
        s
    }

    /// Parse an ID from its text: exactly the hyphenated 8-4-4-4-12 form, or
    /// exactly 32 hex digits, in either case. Anything else is `None`.
    pub fn parse(text: &str) -> Option<RefId> {
        let b = text.as_bytes();
        let mut digits = [0u8; 32];
        let mut n = 0;
        match b.len() {
            32 => {
                for &c in b {
                    digits[n] = hex_val(c)?;
                    n += 1;
                }
            }
            36 => {
                for (i, &c) in b.iter().enumerate() {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        if c != b'-' {
                            return None;
                        }
                        continue;
                    }
                    digits[n] = hex_val(c)?;
                    n += 1;
                }
            }
            _ => return None,
        }
        let mut id = [0u8; 16];
        for (i, byte) in id.iter_mut().enumerate() {
            *byte = digits[2 * i] << 4 | digits[2 * i + 1];
        }
        Some(RefId(id))
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// Longest name of a ref, in bytes (REG-04).
pub const MAX_NAME: usize = 255;

/// Why a ref name is refused (REG-04).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum NameError {
    #[error("a name must not be empty")]
    Empty,
    #[error("a name must not start with '-' (a command would read it as an option)")]
    LeadingDash,
    #[error("a name must not hold a control character")]
    Control,
    #[error("a name must be at most {MAX_NAME} bytes, this one is {len}")]
    TooLong { len: usize },
    #[error("a name must not look like a ref ID (a UUID, hyphenated or as 32 hex digits)")]
    LooksLikeId,
}

/// Check a ref name: not empty, not starting with `-`, no control
/// character, at most 255 bytes, and not the text of a ref ID (so a
/// selector never means two refs). No normalization (REG-04).
pub fn validate_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.starts_with('-') {
        return Err(NameError::LeadingDash);
    }
    if name.chars().any(char::is_control) {
        return Err(NameError::Control);
    }
    if name.len() > MAX_NAME {
        return Err(NameError::TooLong { len: name.len() });
    }
    if RefId::parse(name).is_some() {
        return Err(NameError::LooksLikeId);
    }
    Ok(())
}

/// Lowercase hyphenated UUID text: 8-4-4-4-12 hex digits.
impl fmt::Display for RefId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// Most properties of one ref.
pub const MAX_PROPS: usize = 64;
/// Longest property key, in bytes.
pub const MAX_PROP_KEY: usize = 64;
/// Longest property value, in bytes.
pub const MAX_PROP_VALUE: usize = 1024;
/// Bytes of the smallest entry: no parent, no property.
pub const MIN_ENTRY: usize = 16 + 1 + 1 + KEY_BYTES + 8 + 2;
/// The version byte that starts a checkpoint.
pub const CHECKPOINT_VERSION: u8 = 2;
/// The reserved property that marks the default branch. Its value is `1`.
pub const PROP_DEFAULT: &str = "default";
/// The reserved property that holds the end time of a ref, in decimal Unix
/// seconds.
pub const PROP_EXPIRES: &str = "expires";
/// Most refs of a registry: a hard cap above the soft limit of about 10,000
/// (measured in Phase 32). `put_ref` refuses a new ref past it. A registry of
/// this many refs of the smallest size is about 800 KB, under the checkpoint
/// cap ([`MAX_CHECKPOINT_BYTES`]).
pub const MAX_REFS: usize = 12_288;
/// Largest checkpoint, in bytes. The checkpoint is in the head record, and the
/// head record is one engine object (`Tuning::max_object`, 1 MiB), with the
/// small part of the record that comes with it. `put_ref` refuses a change past
/// it. A ref of a typical size (a name, about 100 bytes) leaves room for
/// about 10,000 refs; a ref at the property limits is about 70 KB, so about 15
/// of those reach this cap first.
///
/// Interim: the registry is moved to engine names (tags and branches) by plan
/// 41-19, and this cap goes away with the checkpoint.
pub const MAX_CHECKPOINT_BYTES: usize = 1 << 20;
/// What a change of the registry leaves free below [`MAX_CHECKPOINT_BYTES`]: the
/// fixed fields of the head record, and the owner entry that a commit adds. A
/// checkpoint of `MAX_CHECKPOINT_BYTES - CHECKPOINT_MARGIN` bytes or less
/// always fits the head record in one engine object.
pub const CHECKPOINT_MARGIN: usize = 4096;

const FLAG_PARENT: u8 = 1;

/// An error of decoding a registry record.
#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("bad registry record: {0}")]
    Bad(String),
    /// A ref names a commit that is missing or does not decode: the GC roots
    /// cannot be known, so no GC may run.
    #[error("ref {id}: its target commit {target} cannot be read: {reason}", target = target.to_hex())]
    MissingCommit { id: RefId, target: ObjectKey, reason: String },
}

fn bad<T>(what: &str) -> Result<T, RegistryError> {
    Err(RegistryError::Bad(what.to_owned()))
}

/// What a ref is.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Branch = 0,
    Tag = 1,
    Pin = 2,
    Temp = 3,
}

impl RefKind {
    pub fn from_u8(b: u8) -> Option<RefKind> {
        match b {
            0 => Some(RefKind::Branch),
            1 => Some(RefKind::Tag),
            2 => Some(RefKind::Pin),
            3 => Some(RefKind::Temp),
            _ => None,
        }
    }

    /// The word for the kind: `branch`, `tag`, `pin` or `temp`.
    pub fn name(self) -> &'static str {
        match self {
            RefKind::Branch => "branch",
            RefKind::Tag => "tag",
            RefKind::Pin => "pin",
            RefKind::Temp => "temp",
        }
    }
}

/// One ref. `target` is a commit key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefEntry {
    pub id: RefId,
    pub kind: RefKind,
    pub target: ObjectKey,
    /// Unix seconds.
    pub created_at: u64,
    pub parent: Option<ObjectKey>,
    /// String properties such as `name`.
    pub props: BTreeMap<String, String>,
}

/// A reader over a byte slice that fails instead of panicking.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes, at: 0 }
    }

    fn left(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], RegistryError> {
        if n > self.left() {
            return bad("truncated");
        }
        let s = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], RegistryError> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8, RegistryError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, RegistryError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Result<u32, RegistryError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, RegistryError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn key(&mut self) -> Result<ObjectKey, RegistryError> {
        Ok(ObjectKey(self.array()?))
    }

    fn string(&mut self, n: usize) -> Result<String, RegistryError> {
        match std::str::from_utf8(self.take(n)?) {
            Ok(s) => Ok(s.to_owned()),
            Err(_) => bad("property is not UTF-8"),
        }
    }
}

impl RefEntry {
    /// The time the ref ends, in Unix seconds: the reserved `expires`
    /// property, in decimal digits. A value that is not decimal digits (or
    /// does not fit) is `None`, which means the ref never expires: the
    /// safe side. `validate` refuses such a value on every write, but
    /// `decode` takes it (see [`RefEntry::has_bad_expires`]).
    pub fn expires_at(&self) -> Option<u64> {
        let v = self.props.get(PROP_EXPIRES)?;
        if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        v.parse().ok()
    }

    /// True when the ref has an `expires` property that is not an end time
    /// (`expires_at` is `None`). A write of such a value is refused, so only a
    /// record that was written in another way holds one. The ref never ends.
    pub fn has_bad_expires(&self) -> bool {
        self.props.contains_key(PROP_EXPIRES) && self.expires_at().is_none()
    }

    /// Check every rule of a ref that is written: the limits of
    /// [`RefEntry::decode`] and a decimal `expires` value. `put_ref` and the
    /// commands call it, so a bad `expires` value is refused on write.
    pub fn validate(&self) -> Result<(), RegistryError> {
        self.validate_layout()?;
        if self.has_bad_expires() {
            return bad("the expires property must be decimal Unix seconds");
        }
        Ok(())
    }

    /// Check the limits that `decode` enforces, so a caller can refuse an
    /// entry that the checkpoint could not hold. A bad `expires` value is not
    /// checked here: a stored bad value must never stop the store from
    /// loading, and it means "no end time".
    fn validate_layout(&self) -> Result<(), RegistryError> {
        if self.props.len() > MAX_PROPS {
            return bad("too many properties");
        }
        for (k, v) in &self.props {
            if k.is_empty() || k.len() > MAX_PROP_KEY {
                return bad("property key length");
            }
            if v.len() > MAX_PROP_VALUE {
                return bad("property value length");
            }
        }
        if let Some(v) = self.props.get(PROP_DEFAULT) {
            if self.kind != RefKind::Branch {
                return bad("the default property is only for a branch");
            }
            if v != "1" {
                return bad("the default property must be 1");
            }
        }
        Ok(())
    }

    /// The length of `encode()`, with no copy.
    pub fn encoded_len(&self) -> usize {
        let parent = if self.parent.is_some() { KEY_BYTES } else { 0 };
        MIN_ENTRY + parent + self.props.iter().map(|(k, v)| 1 + k.len() + 2 + v.len()).sum::<usize>()
    }

    /// The canonical bytes. An entry that breaks a limit of `decode` encodes
    /// to bytes that `decode` refuses. An entry with a bad `expires` value
    /// (one that a store loaded) encodes and decodes as it is.
    pub fn encode(&self) -> Vec<u8> {
        debug_assert!(self.validate_layout().is_ok());
        let mut out = Vec::with_capacity(MIN_ENTRY + KEY_BYTES);
        out.extend_from_slice(self.id.as_bytes());
        out.push(self.kind as u8);
        out.push(if self.parent.is_some() { FLAG_PARENT } else { 0 });
        out.extend_from_slice(&self.target.0);
        out.extend_from_slice(&self.created_at.to_le_bytes());
        if let Some(p) = &self.parent {
            out.extend_from_slice(&p.0);
        }
        out.extend_from_slice(&(self.props.len() as u16).to_le_bytes());
        for (k, v) in &self.props {
            out.push(k.len() as u8);
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(&(v.len() as u16).to_le_bytes());
            out.extend_from_slice(v.as_bytes());
        }
        out
    }

    /// Parse the canonical bytes. Trailing bytes are an error.
    pub fn decode(bytes: &[u8]) -> Result<RefEntry, RegistryError> {
        let mut c = Cursor::new(bytes);
        let id = RefId(c.array()?);
        let Some(kind) = RefKind::from_u8(c.u8()?) else {
            return bad("unknown ref kind");
        };
        let flags = c.u8()?;
        if flags & !FLAG_PARENT != 0 {
            return bad("unknown flag bit");
        }
        let target = c.key()?;
        let created_at = c.u64()?;
        let parent = if flags & FLAG_PARENT != 0 { Some(c.key()?) } else { None };
        let n_props = c.u16()? as usize;
        if n_props > MAX_PROPS {
            return bad("too many properties");
        }
        let mut props = BTreeMap::new();
        let mut last: Option<String> = None;
        for _ in 0..n_props {
            let klen = c.u8()? as usize;
            if klen == 0 || klen > MAX_PROP_KEY {
                return bad("property key length");
            }
            let key = c.string(klen)?;
            let vlen = c.u16()? as usize;
            if vlen > MAX_PROP_VALUE {
                return bad("property value length");
            }
            let value = c.string(vlen)?;
            if last.as_ref().is_some_and(|l| *l >= key) {
                return bad("property keys out of order");
            }
            last = Some(key.clone());
            props.insert(key, value);
        }
        if c.left() != 0 {
            return bad("trailing bytes in a ref entry");
        }
        let entry = RefEntry { id, kind, target, created_at, parent, props };
        entry.validate_layout()?;
        Ok(entry)
    }
}

/// The refs of a store, the default ref and the high-water time.
///
/// `default` is a cache: it is always the one entry that holds the reserved
/// `default` property. `high_water` only goes up and is part of the
/// checkpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    default: Option<RefId>,
    high_water: u64,
    refs: BTreeMap<RefId, RefEntry>,
}

impl Registry {
    pub fn new() -> Self {
        Registry::default()
    }

    pub fn get(&self, id: &RefId) -> Option<&RefEntry> {
        self.refs.get(id)
    }

    /// The refs in ascending id.
    pub fn iter(&self) -> impl Iterator<Item = &RefEntry> {
        self.refs.values()
    }

    pub fn len(&self) -> usize {
        self.refs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }

    /// For each ref, in `iter()` order, the length in hex digits of the
    /// shortest prefix of its ID that no other ref of the registry shares:
    /// one more than the longest prefix it shares with a neighbour (IDs are
    /// sorted, so the neighbours are the closest), at least 6 and at most
    /// 32 (D16). One pass, no allocation per pair.
    ///
    /// A selector is tried as a `name` before it is tried as a prefix (see
    /// [`Registry::resolve`]). So a prefix that is equal to the name of any
    /// ref (of any kind) is made longer, one digit at a time, until no name
    /// is equal to it: the text that a listing shows always selects the ref
    /// of its line (WR-01). The names are a set of at most `MAX_REFS`
    /// borrowed strings.
    pub fn short_prefix_lens(&self) -> Vec<usize> {
        let names: std::collections::HashSet<&str> = self.refs.values().filter_map(|e| e.props.get("name").map(String::as_str)).collect();
        self.id_prefix_lens()
            .into_iter()
            .zip(self.refs.keys())
            .map(|(mut len, id)| {
                if !names.is_empty() {
                    let hex = id.hex();
                    // At 32 digits the text is a full ID, which `resolve`
                    // reads before any name.
                    while len < 32 && names.contains(&hex[..len]) {
                        len += 1;
                    }
                }
                len
            })
            .collect()
    }

    /// The part of [`Registry::short_prefix_lens`] that looks at the IDs only.
    fn id_prefix_lens(&self) -> Vec<usize> {
        const MIN_PREFIX: usize = 6;
        let ids: Vec<&RefId> = self.refs.keys().collect();
        let common = |a: &RefId, b: &RefId| -> usize {
            let mut n = 0;
            for (x, y) in a.0.iter().zip(b.0.iter()) {
                if x == y {
                    n += 2;
                } else {
                    if x >> 4 == y >> 4 {
                        n += 1;
                    }
                    break;
                }
            }
            n
        };
        (0..ids.len())
            .map(|i| {
                let prev = if i > 0 { common(ids[i - 1], ids[i]) } else { 0 };
                let next = if i + 1 < ids.len() { common(ids[i], ids[i + 1]) } else { 0 };
                (prev.max(next) + 1).clamp(MIN_PREFIX, 32)
            })
            .collect()
    }

    pub fn default_ref(&self) -> Option<RefId> {
        self.default
    }

    /// The highest time the registry has seen, in Unix seconds: the largest
    /// `created_at` put, every `note_time` and every commit time. It never
    /// goes down.
    pub fn high_water(&self) -> u64 {
        self.high_water
    }

    /// Raise the high-water time to `t` when `t` is larger.
    pub fn note_time(&mut self, t: u64) {
        self.high_water = self.high_water.max(t);
    }

    /// The in-memory form of a default move: `Some(id)` gives the `default`
    /// property to that branch (and takes it from the previous default);
    /// another kind of ref or an absent id changes nothing. `None` removes the
    /// property from the default ref. The durable move is a `RefPut` of the
    /// entry with the property (`put_ref`), which `apply_put` replays the
    /// same way. The high-water time is not touched.
    pub fn set_default(&mut self, id: Option<RefId>) {
        match id {
            None => {
                if let Some(d) = self.default.take()
                    && let Some(e) = self.refs.get_mut(&d)
                {
                    e.props.remove(PROP_DEFAULT);
                }
            }
            Some(id) => {
                let Some(e) = self.refs.get(&id).filter(|e| e.kind == RefKind::Branch) else {
                    return;
                };
                let mut e = e.clone();
                e.props.insert(PROP_DEFAULT.to_owned(), "1".to_owned());
                self.insert_keeping_the_default_rule(e);
            }
        }
    }

    /// Add a ref, or replace the one with the same id. The high-water time
    /// rises to the entry's `created_at`. An entry with the `default`
    /// property becomes the default and the previous default entry loses the
    /// property; the default entry put without it clears the default.
    pub fn apply_put(&mut self, entry: RefEntry) {
        self.note_time(entry.created_at);
        self.insert_keeping_the_default_rule(entry);
    }

    fn insert_keeping_the_default_rule(&mut self, entry: RefEntry) {
        let id = entry.id;
        if entry.props.contains_key(PROP_DEFAULT) {
            if let Some(prev) = self.default.filter(|p| *p != id)
                && let Some(e) = self.refs.get_mut(&prev)
            {
                e.props.remove(PROP_DEFAULT);
            }
            self.default = Some(id);
        } else if self.default == Some(id) {
            self.default = None;
        }
        self.refs.insert(id, entry);
    }

    /// Remove a ref; true when there was one. Removing the default ref
    /// clears the default.
    pub fn apply_del(&mut self, id: &RefId) -> bool {
        let removed = self.refs.remove(id).is_some();
        if removed && self.default == Some(*id) {
            self.default = None;
        }
        removed
    }

    /// Change the target and the parent of each ref for which `f` returns a
    /// new key (rehash: the old-to-new map of the commits). A parent for
    /// which `f` returns `None` keeps its old key.
    pub fn remap_targets(&mut self, mut f: impl FnMut(&ObjectKey) -> Option<ObjectKey>) {
        for e in self.refs.values_mut() {
            if let Some(t) = f(&e.target) {
                e.target = t;
            }
            if let Some(p) = e.parent.as_ref().and_then(&mut f) {
                e.parent = Some(p);
            }
        }
    }

    /// The GC roots: the one root function of every GC path and of scrub
    /// (GC-01). Each ref of every kind gives its target commit (a file root:
    /// a commit is a file value) and the tree of that commit (a meta root).
    /// `mounted` is the head commit and its tree, as a pair, added last.
    /// Parents are weak: a commit's parents are never read or marked
    /// (CMT-03). A target that is missing or does not decode is an error,
    /// not a skipped root: a GC on a partial root set would delete live data.
    pub fn gc_roots(
        &self,
        mounted: Option<(&ObjectKey, &ObjectKey)>,
        io: &mut impl NodeRead,
    ) -> Result<GcRoots, RegistryError> {
        Self::collect_roots(self.refs.values(), mounted, io, |entry, e| {
            Err(RegistryError::MissingCommit { id: entry.id, target: entry.target, reason: e.to_string() })
        })
    }

    /// [`gc_roots`](Self::gc_roots) for scrub, which reports damage and
    /// goes on: a target that is missing or does not decode goes to
    /// `unreadable` and gives no root; the other refs still do. Never for a
    /// GC: a GC on a partial root set would delete live data.
    pub fn gc_roots_lenient(
        &self,
        mounted: Option<(&ObjectKey, &ObjectKey)>,
        io: &mut impl NodeRead,
        mut unreadable: impl FnMut(&RefEntry, CommitError),
    ) -> GcRoots {
        let roots = Self::collect_roots(self.refs.values(), mounted, io, |entry, e| {
            unreadable(entry, e);
            Ok::<(), std::convert::Infallible>(())
        });
        match roots {
            Ok(r) => r,
            Err(never) => match never {},
        }
    }

    /// [`gc_roots`](Self::gc_roots) for a partitioned or retried online GC:
    /// the roots of every entry of `floor`, then of every entry of `self`
    /// whose `(id, target)` is not in the floor (an unchanged ref is read
    /// once), then `mounted`. The floor is the copy taken at the first start
    /// of a GC run; a later part roots it plus the current registry, so a ref
    /// deleted during the run keeps its objects until the run ends and a ref
    /// made between parts is rooted. Same strict error as `gc_roots`.
    pub fn gc_roots_with_floor(
        &self,
        floor: &Registry,
        mounted: Option<(&ObjectKey, &ObjectKey)>,
        io: &mut impl NodeRead,
    ) -> Result<GcRoots, RegistryError> {
        let added = self.refs.values().filter(|e| floor.refs.get(&e.id).is_none_or(|f| f.target != e.target));
        Self::collect_roots(floor.refs.values().chain(added), mounted, io, |entry, e| {
            Err(RegistryError::MissingCommit { id: entry.id, target: entry.target, reason: e.to_string() })
        })
    }

    /// The roots of the entries: `bad` decides what a target that cannot be
    /// read as a commit does.
    fn collect_roots<'a, E>(
        entries: impl Iterator<Item = &'a RefEntry>,
        mounted: Option<(&ObjectKey, &ObjectKey)>,
        io: &mut impl NodeRead,
        mut bad: impl FnMut(&RefEntry, CommitError) -> Result<(), E>,
    ) -> Result<GcRoots, E> {
        let mut roots = GcRoots::default();
        for entry in entries {
            match read_commit(io, &entry.target) {
                Ok(commit) => roots.push_commit(entry.target, commit.tree),
                Err(e) => bad(entry, e)?,
            }
        }
        if let Some((commit, tree)) = mounted {
            roots.push_commit(*commit, *tree);
        }
        Ok(roots)
    }

    /// The length of `encode_checkpoint()`, with no copy.
    pub fn checkpoint_len(&self) -> usize {
        1 + 8 + 4 + self.refs.values().map(|e| 4 + e.encoded_len()).sum::<usize>()
    }

    /// The checkpoint bytes (the `registry` field of a `RootUpdate`).
    pub fn encode_checkpoint(&self) -> Vec<u8> {
        let mut out = vec![CHECKPOINT_VERSION];
        out.extend_from_slice(&self.high_water.to_le_bytes());
        out.extend_from_slice(&(self.refs.len() as u32).to_le_bytes());
        for e in self.refs.values() {
            let b = e.encode();
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(&b);
        }
        out
    }

    /// Parse a checkpoint. Any damage is an error; a caller must not skip it.
    /// A version-1 checkpoint (the old layout) is refused.
    pub fn decode_checkpoint(bytes: &[u8]) -> Result<Registry, RegistryError> {
        let mut c = Cursor::new(bytes);
        if c.u8()? != CHECKPOINT_VERSION {
            return bad("unknown checkpoint version");
        }
        let high_water = c.u64()?;
        let n_refs = c.u32()? as u64;
        // Check the count against the bytes left before any allocation.
        if n_refs * (4 + MIN_ENTRY as u64) > c.left() as u64 {
            return bad("ref count larger than the bytes");
        }
        let mut refs = BTreeMap::new();
        let mut default: Option<RefId> = None;
        let mut last: Option<RefId> = None;
        for _ in 0..n_refs {
            let len = c.u32()? as usize;
            let entry = RefEntry::decode(c.take(len)?)?;
            if last.is_some_and(|l| l >= entry.id) {
                return bad("ref ids out of order");
            }
            last = Some(entry.id);
            if entry.props.contains_key(PROP_DEFAULT) {
                if default.is_some() {
                    return bad("more than one default ref");
                }
                default = Some(entry.id);
            }
            refs.insert(entry.id, entry);
        }
        if c.left() != 0 {
            return bad("trailing bytes in a checkpoint");
        }
        Ok(Registry { default, high_water, refs })
    }
}

/// Most candidate lines that an `Ambiguous` error prints.
const MAX_CANDIDATE_LINES: usize = 20;

/// Why a ref selector did not give one ref (REG-04, D16).
#[derive(Debug, Error)]
pub enum SelectorError {
    #[error("no ref matches \"{}\"", escape_ctl(.sel))]
    NotFound { sel: String },
    #[error("\"{}\" is too short: an ID prefix needs at least 6 hex digits", escape_ctl(.sel))]
    TooShort { sel: String },
    /// More than one ref matches. `candidates` holds every match: ID, kind
    /// and name; the text lists at most 20 of them.
    #[error("{}", ambiguous_text(.sel, .candidates))]
    Ambiguous { sel: String, candidates: Vec<(RefId, RefKind, Option<String>)> },
    /// One ref matches, but of a kind that the command does not take.
    #[error("ref {id}{} is a {}; this command does not take that kind", wrong_kind_name(.name), .kind.name())]
    WrongKind { id: RefId, kind: RefKind, name: Option<String> },
}

/// `text` with every control character as an escape (a stored name can
/// predate a rule, and the selector is the user's own text).
fn escape_ctl(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn wrong_kind_name(name: &Option<String>) -> String {
    name.as_deref().map_or_else(String::new, |n| format!(" \"{}\"", escape_ctl(n)))
}

fn ambiguous_text(sel: &str, candidates: &[(RefId, RefKind, Option<String>)]) -> String {
    let mut text = format!("\"{}\" is ambiguous; it matches:", escape_ctl(sel));
    for (id, kind, name) in candidates.iter().take(MAX_CANDIDATE_LINES) {
        let name = name.as_deref().map_or_else(|| "-".to_owned(), escape_ctl);
        text.push_str(&format!("\n  {id}  {}  {name}", kind.name()));
    }
    if candidates.len() > MAX_CANDIDATE_LINES {
        text.push_str(&format!("\n  and {} more", candidates.len() - MAX_CANDIDATE_LINES));
    }
    text
}

/// The candidate line data of one entry.
fn candidate(e: &RefEntry) -> (RefId, RefKind, Option<String>) {
    (e.id, e.kind, e.props.get("name").cloned())
}

impl Registry {
    /// The one ref that `sel` names, among the kinds that `accept` takes
    /// (REG-04, D16). The order is fixed:
    ///
    /// 1. a full ID (hyphenated or 32 hex digits): that ref, or `NotFound`,
    ///    or `WrongKind`;
    /// 2. an exact `name` among the accepted kinds: one ref, or `Ambiguous`
    ///    (names may repeat); a name that only an unaccepted kind holds is
    ///    `WrongKind`;
    /// 3. a prefix of the ID of at least 6 hex digits (hyphens ignored):
    ///    one ref, or `Ambiguous`, or `WrongKind`; fewer digits are
    ///    `TooShort`.
    ///
    /// A name is tried before a prefix, so a ref named `deadbeef` is found
    /// by that name. A prefix names an ID, whatever the kind, so step 3
    /// matches over all kinds: an ID prefix that a pin shares with a branch
    /// must show as ambiguous, not pick the branch silently.
    ///
    /// Every step is one linear pass (at most `MAX_REFS` refs) and builds
    /// the hex text of an ID only inside its loop; nothing is kept.
    pub fn resolve(&self, sel: &str, accept: impl Fn(RefKind) -> bool) -> Result<&RefEntry, SelectorError> {
        let wrong = |e: &RefEntry| SelectorError::WrongKind { id: e.id, kind: e.kind, name: e.props.get("name").cloned() };
        // 1. A full ID.
        if let Some(id) = RefId::parse(sel) {
            return match self.get(&id) {
                Some(e) if accept(e.kind) => Ok(e),
                Some(e) => Err(wrong(e)),
                None => Err(SelectorError::NotFound { sel: sel.to_owned() }),
            };
        }
        // 2. An exact name.
        let mut taken: Vec<&RefEntry> = Vec::new();
        let mut other: Option<&RefEntry> = None;
        for e in self.iter().filter(|e| e.props.get("name").is_some_and(|n| n == sel)) {
            if accept(e.kind) {
                taken.push(e);
            } else if other.is_none() {
                other = Some(e);
            }
        }
        match (taken.as_slice(), other) {
            ([e], _) => return Ok(e),
            ([_, ..], _) => return Err(SelectorError::Ambiguous { sel: sel.to_owned(), candidates: taken.into_iter().map(candidate).collect() }),
            ([], Some(e)) => return Err(wrong(e)),
            ([], None) => {}
        }
        // 3. A unique prefix of the ID.
        let digits: String = sel.chars().filter(|&c| c != '-').collect();
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SelectorError::NotFound { sel: sel.to_owned() });
        }
        if digits.len() < 6 {
            return Err(SelectorError::TooShort { sel: sel.to_owned() });
        }
        let digits = digits.to_ascii_lowercase();
        let hits: Vec<&RefEntry> = self.iter().filter(|e| e.id.hex().starts_with(&digits)).collect();
        match hits.as_slice() {
            [] => Err(SelectorError::NotFound { sel: sel.to_owned() }),
            [e] if accept(e.kind) => Ok(e),
            [e] => Err(wrong(e)),
            _ => Err(SelectorError::Ambiguous { sel: sel.to_owned(), candidates: hits.into_iter().map(candidate).collect() }),
        }
    }
}

/// Longest TTL, in seconds: 3650 days (about 10 years). A larger number is
/// most likely a typo, and an absolute expiry time near `u64::MAX` could
/// overflow a later sum.
pub const MAX_TTL_SECS: u64 = 3650 * 86_400;

/// Why a TTL text is refused (PIN-01 `--ttl`).
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TtlError {
    #[error("a TTL is a number and one unit of s, m, h, d or w, for example 24h; this one is empty")]
    Empty,
    #[error("a TTL needs a unit after the number: s, m, h, d or w, for example 24h")]
    NoUnit,
    #[error("a TTL unit is one lower-case letter of s, m, h, d or w, for example 24h")]
    BadUnit,
    #[error("a TTL is a number and one unit of s, m, h, d or w, for example 24h; the number is digits only")]
    BadNumber,
    #[error("a TTL must be more than zero")]
    Zero,
    #[error("a TTL must be at most 3650 days")]
    TooLong,
}

/// Read a TTL such as `30s`, `30m`, `24h`, `7d` or `2w` into seconds. The
/// number is ASCII digits only (no sign, space or dot); the unit is one
/// lower-case letter. Zero, an overflow, and more than [`MAX_TTL_SECS`] are
/// refused. Hand-parsed: no crate. The caller turns the result into an
/// absolute time; a duration is never stored.
pub fn parse_ttl(text: &str) -> Result<u64, TtlError> {
    let unit = text.chars().next_back().ok_or(TtlError::Empty)?;
    let mult: u64 = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        'w' => 604_800,
        c if c.is_ascii_digit() => return Err(TtlError::NoUnit),
        _ => return Err(TtlError::BadUnit),
    };
    let digits = &text[..text.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TtlError::BadNumber);
    }
    let mut n: u64 = 0;
    for b in digits.bytes() {
        n = n.checked_mul(10).and_then(|n| n.checked_add(u64::from(b - b'0'))).ok_or(TtlError::TooLong)?;
    }
    let secs = n.checked_mul(mult).ok_or(TtlError::TooLong)?;
    match secs {
        0 => Err(TtlError::Zero),
        s if s > MAX_TTL_SECS => Err(TtlError::TooLong),
        s => Ok(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn entry(n: u8, kind: RefKind, parent: bool, props: usize) -> RefEntry {
        RefEntry {
            id: RefId([n; 16]),
            kind,
            target: ObjectKey::example(n as u32),
            created_at: 1_700_000_000 + n as u64,
            parent: parent.then(|| ObjectKey::example(100 + n as u32)),
            props: (0..props).map(|i| (format!("k{i}"), format!("value {i} ✓"))).collect(),
        }
    }

    /// Write `c` into a chunk store and give a reader over it.
    fn store_with(commits: &[&crate::commit::Commit]) -> (tempfile::TempDir, crate::store_io::NodeReader, Vec<ObjectKey>) {
        use std::sync::Arc;
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(chunk_store::ChunkStore::open(dir.path(), crate::refs::options()).unwrap());
        let mut w = crate::store_io::NodeWriter::new(Arc::clone(&cs));
        let keys = commits.iter().map(|c| crate::testkit::raw_commit(&mut w, c)).collect();
        w.result().unwrap();
        (dir, crate::store_io::NodeReader(cs), keys)
    }

    fn commit_of(tree: u32, parents: Vec<ObjectKey>) -> crate::commit::Commit {
        crate::commit::Commit { tree: ObjectKey::example(tree), parents, time: 1, node: [0; 16], message: None }
    }

    fn put(reg: &mut Registry, n: u8, kind: RefKind, target: ObjectKey) {
        reg.apply_put(RefEntry { target, ..entry(n, kind, false, 0) });
    }

    #[test]
    fn validate_name_refuses_the_reg04_cases() {
        assert_eq!(validate_name(""), Err(NameError::Empty));
        assert_eq!(validate_name("-x"), Err(NameError::LeadingDash));
        assert_eq!(validate_name("a\u{7}b"), Err(NameError::Control));
        assert_eq!(validate_name("a\nb"), Err(NameError::Control));
        assert_eq!(validate_name(&"a".repeat(256)), Err(NameError::TooLong { len: 256 }));
        assert_eq!(validate_name(&"a".repeat(255)), Ok(()));
        // The limit is in bytes: 128 two-byte chars are 256 bytes.
        assert_eq!(validate_name(&"é".repeat(128)), Err(NameError::TooLong { len: 256 }));
        for ok in ["main", "v1.0", "deadbeef01", "Grüße", "a-b"] {
            assert_eq!(validate_name(ok), Ok(()), "{ok}");
        }
        let id = RefId::new_v7(1_700_000_000_000, [5; 10]);
        for text in [id.to_string(), id.hex(), id.hex().to_uppercase(), id.to_string().to_uppercase()] {
            assert_eq!(validate_name(&text), Err(NameError::LooksLikeId), "{text}");
        }
        // Every refusal names its rule.
        assert!(NameError::LooksLikeId.to_string().contains("UUID"));
        assert!(NameError::TooLong { len: 256 }.to_string().contains("255"));
    }

    #[test]
    fn ref_id_text_round_trips() {
        let id = RefId::new_v7(1_700_000_000_123, [0xAB; 10]);
        assert_eq!(id.hex().len(), 32);
        assert_eq!(RefId::parse(&id.to_string()), Some(id));
        assert_eq!(RefId::parse(&id.hex()), Some(id));
        assert_eq!(RefId::parse(&id.hex().to_uppercase()), Some(id));
        assert_eq!(id.hex(), id.to_string().replace('-', ""));
        let hex = id.hex();
        assert_eq!(RefId::parse(&hex[..31]), None);
        assert_eq!(RefId::parse(&format!("{hex}0")), None);
        assert_eq!(RefId::parse(&id.to_string().replacen('-', "", 1)), None);
        let mut moved = id.to_string().into_bytes();
        moved.swap(8, 9);
        assert_eq!(RefId::parse(std::str::from_utf8(&moved).unwrap()), None);
        assert_eq!(RefId::parse(&format!("{}g", &hex[..31])), None);
        assert_eq!(RefId::parse(""), None);
        assert_eq!(RefId::parse("é".repeat(16).as_str()), None, "32 bytes that are not hex");
    }

    #[test]
    fn short_prefixes_are_unique_and_at_least_six() {
        let mut r = Registry::new();
        assert!(r.short_prefix_lens().is_empty());

        let one = RefId::new_v7(1_700_000_000_000, [1; 10]);
        r.apply_put(RefEntry { id: one, ..entry(1, RefKind::Branch, false, 0) });
        assert_eq!(r.short_prefix_lens(), vec![6]);

        // Same millisecond: the first 13 hex digits are shared.
        let two = RefId::new_v7(1_700_000_000_000, [2; 10]);
        r.apply_put(RefEntry { id: two, ..entry(2, RefKind::Branch, false, 0) });
        let lens = r.short_prefix_lens();
        assert_eq!(lens.len(), 2);
        assert!(lens.iter().all(|&l| l > 12), "{lens:?}");
        let (a, b) = (one.hex(), two.hex());
        assert_ne!(a[..lens[0]], b[..lens[0]]);
        assert_ne!(a[..lens[1]], b[..lens[1]]);

        // 50 refs of one millisecond with random tails.
        let mut r = Registry::new();
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        for n in 0..50u8 {
            let mut rand = [0u8; 10];
            for b in &mut rand {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            r.apply_put(RefEntry { id: RefId::new_v7(1_700_000_000_000, rand), ..entry(n, RefKind::Tag, false, 0) });
        }
        let ids: Vec<String> = r.iter().map(|e| e.id.hex()).collect();
        let lens = r.short_prefix_lens();
        assert_eq!(lens.len(), ids.len());
        for (i, (id, &len)) in ids.iter().zip(&lens).enumerate() {
            assert!((6..=32).contains(&len), "{len}");
            let prefix = &id[..len];
            for (j, other) in ids.iter().enumerate() {
                assert!(i == j || !other.starts_with(prefix), "{prefix} of {id} also starts {other}");
            }
            // And it is the shortest such prefix (but not under 6).
            if len > 6 {
                let shorter = &id[..len - 1];
                assert!(ids.iter().enumerate().any(|(j, o)| i != j && o.starts_with(shorter)), "{shorter} is already unique");
            }
        }
    }

    #[test]
    fn expires_at_reads_decimal_seconds_only() {
        let with = |v: &str| {
            let mut e = entry(1, RefKind::Pin, false, 0);
            e.props.insert("expires".to_owned(), v.to_owned());
            e.expires_at()
        };
        assert_eq!(with("1700000000"), Some(1_700_000_000));
        assert_eq!(with("abc"), None);
        assert_eq!(with(""), None);
        assert_eq!(with("+5"), None);
        assert_eq!(with("-5"), None);
        assert_eq!(with("99999999999999999999999"), None, "does not fit: never expires");
        assert_eq!(entry(1, RefKind::Pin, false, 0).expires_at(), None);
    }

    #[test]
    fn kind_names() {
        let names: Vec<_> = [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp].map(RefKind::name).to_vec();
        assert_eq!(names, ["branch", "tag", "pin", "temp"]);
    }

    /// One tag, one pin and one branch, two of them on one commit, and a
    /// mounted head: each commit and each tree once, in ref order, and the
    /// parents (not in the store at all) are never read.
    #[test]
    fn gc_roots_name_each_commit_and_tree_once_and_never_read_parents() {
        let gone = ObjectKey::example(900);
        let (c1, c2, c3) = (commit_of(1, vec![gone]), commit_of(2, vec![gone]), commit_of(3, vec![gone]));
        let (_dir, mut io, keys) = store_with(&[&c1, &c2, &c3]);
        let mut reg = Registry::new();
        put(&mut reg, 1, RefKind::Tag, keys[0]);
        put(&mut reg, 2, RefKind::Pin, keys[1]);
        put(&mut reg, 3, RefKind::Branch, keys[1]);
        let roots = reg.gc_roots(Some((&keys[2], &ObjectKey::example(3))), &mut io).unwrap();
        assert_eq!(roots.file_roots, keys);
        assert_eq!(roots.meta_roots, [1, 2, 3].map(ObjectKey::example));
    }

    #[test]
    fn gc_roots_refuse_a_missing_or_undecodable_target() {
        let c1 = commit_of(1, vec![]);
        let (_dir, mut io, keys) = store_with(&[&c1]);
        let mut reg = Registry::new();
        put(&mut reg, 1, RefKind::Tag, keys[0]);
        put(&mut reg, 2, RefKind::Tag, ObjectKey::example(777));
        let e = reg.gc_roots(None, &mut io).unwrap_err();
        assert!(matches!(&e, RegistryError::MissingCommit { id, .. } if *id == RefId([2; 16])), "{e}");
        assert!(e.to_string().contains(&RefId([2; 16]).to_string()), "{e}");

        // A node that is not a commit.
        let not_a_commit = crate::store_io::put_value(io.0.as_ref(), b"not a commit").unwrap();
        let mut reg = Registry::new();
        put(&mut reg, 3, RefKind::Pin, not_a_commit);
        assert!(matches!(reg.gc_roots(None, &mut io), Err(RegistryError::MissingCommit { .. })));
    }

    /// The roots of `reg` with `floor`, as (commits, trees).
    fn floor_roots(reg: &Registry, floor: &Registry, io: &mut crate::store_io::NodeReader) -> (Vec<ObjectKey>, Vec<ObjectKey>) {
        let r = reg.gc_roots_with_floor(floor, None, io).unwrap();
        (r.file_roots, r.meta_roots)
    }

    #[test]
    fn gc_roots_with_floor_adds_a_floor_only_and_a_current_only_ref() {
        let (c1, c2, c3) = (commit_of(1, vec![]), commit_of(2, vec![]), commit_of(3, vec![]));
        let (_dir, mut io, k) = store_with(&[&c1, &c2, &c3]);
        let mut floor = Registry::new();
        put(&mut floor, 1, RefKind::Tag, k[0]);
        put(&mut floor, 2, RefKind::Tag, k[1]);
        let mut cur = Registry::new();
        put(&mut cur, 1, RefKind::Tag, k[0]);
        put(&mut cur, 3, RefKind::Tag, k[2]);
        let (files, trees) = floor_roots(&cur, &floor, &mut io);
        assert_eq!(files, k);
        assert_eq!(trees, [1, 2, 3].map(ObjectKey::example));
        let r = cur.gc_roots_with_floor(&floor, Some((&k[2], &ObjectKey::example(3))), &mut io).unwrap();
        assert_eq!(r.file_roots, k, "the mounted pair is added once");
    }

    #[test]
    fn gc_roots_with_floor_keeps_both_ends_of_a_moved_ref() {
        let (c1, c2) = (commit_of(1, vec![]), commit_of(2, vec![]));
        let (_dir, mut io, k) = store_with(&[&c1, &c2]);
        let mut floor = Registry::new();
        put(&mut floor, 1, RefKind::Pin, k[0]);
        let mut cur = Registry::new();
        put(&mut cur, 1, RefKind::Pin, k[1]);
        let (files, trees) = floor_roots(&cur, &floor, &mut io);
        assert_eq!(files, k);
        assert_eq!(trees, [1, 2].map(ObjectKey::example));
    }

    #[test]
    fn gc_roots_with_floor_equal_to_the_registry_is_gc_roots() {
        let (c1, c2) = (commit_of(1, vec![]), commit_of(2, vec![]));
        let (_dir, mut io, k) = store_with(&[&c1, &c2]);
        let mut reg = Registry::new();
        put(&mut reg, 1, RefKind::Tag, k[0]);
        put(&mut reg, 2, RefKind::Branch, k[1]);
        let m = Some((&k[1], &ObjectKey::example(2)));
        let plain = reg.gc_roots(m, &mut io).unwrap();
        let floored = reg.gc_roots_with_floor(&reg.clone(), m, &mut io).unwrap();
        assert_eq!((plain.file_roots, plain.meta_roots), (floored.file_roots, floored.meta_roots));
    }

    #[test]
    fn gc_roots_with_floor_refuses_a_missing_target_in_either_part() {
        let c1 = commit_of(1, vec![]);
        let (_dir, mut io, k) = store_with(&[&c1]);
        let mut good = Registry::new();
        put(&mut good, 1, RefKind::Tag, k[0]);
        let mut bad_reg = Registry::new();
        put(&mut bad_reg, 2, RefKind::Tag, ObjectKey::example(777));
        // Missing in the floor part.
        let e = good.gc_roots_with_floor(&bad_reg, None, &mut io).unwrap_err();
        assert!(matches!(&e, RegistryError::MissingCommit { id, .. } if *id == RefId([2; 16])), "{e}");
        // Missing in the current part.
        let e = bad_reg.gc_roots_with_floor(&good, None, &mut io).unwrap_err();
        assert!(matches!(&e, RegistryError::MissingCommit { id, .. } if *id == RefId([2; 16])), "{e}");
    }

    #[test]
    fn the_lengths_match_the_encodings() {
        let mut reg = Registry::new();
        assert_eq!(reg.checkpoint_len(), reg.encode_checkpoint().len());
        for (n, (parent, props)) in [(false, 0), (true, 0), (false, 3), (true, MAX_PROPS)].into_iter().enumerate() {
            let e = entry(n as u8, RefKind::Tag, parent, props);
            assert_eq!(e.encoded_len(), e.encode().len());
            reg.apply_put(e);
        }
        assert_eq!(reg.checkpoint_len(), reg.encode_checkpoint().len());
        reg.apply_put(entry(9, RefKind::Branch, false, 1));
        reg.set_default(Some(RefId([9; 16])));
        assert_eq!(reg.default_ref(), Some(RefId([9; 16])));
        reg.note_time(5_000_000_000);
        assert_eq!(reg.checkpoint_len(), reg.encode_checkpoint().len());
    }

    #[test]
    fn display_is_a_hyphenated_uuid() {
        let id = RefId([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        assert_eq!(id.to_string(), "01234567-89ab-cdef-0123-456789abcdef");
        assert_eq!(RefId::NIL.to_string(), "00000000-0000-0000-0000-000000000000");
    }

    #[test]
    fn new_v7_matches_the_rfc_9562_example() {
        let id = RefId::new_v7(0x017F22E279B0, [0x0C, 0xC3, 0x18, 0xC4, 0xDC, 0x0C, 0x0C, 0x07, 0x39, 0x8F]);
        assert_eq!(id.to_string(), "017f22e2-79b0-7cc3-98c4-dc0c0c07398f");
    }

    #[test]
    fn new_v7_sets_version_and_variant_for_any_input() {
        for rand in [[0u8; 10], [0xFF; 10], [0xA5; 10]] {
            let id = RefId::new_v7(u64::MAX, rand);
            assert_eq!(id.0[6] >> 4, 7);
            assert_eq!(id.0[8] >> 6, 0b10);
            assert_eq!(&id.0[0..6], &[0xFF; 6]);
        }
    }

    #[test]
    fn an_entry_round_trips_for_each_kind() {
        for kind in [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp] {
            for parent in [false, true] {
                for props in [0, 3] {
                    let e = entry(7, kind, parent, props);
                    assert_eq!(RefEntry::decode(&e.encode()).unwrap(), e);
                }
            }
        }
    }

    #[test]
    fn an_entry_with_the_most_properties_round_trips() {
        let mut e = entry(1, RefKind::Tag, false, 0);
        e.props = (0..MAX_PROPS).map(|i| ("k".repeat(MAX_PROP_KEY - 3) + &format!("{i:03}"), "v".repeat(MAX_PROP_VALUE))).collect();
        assert_eq!(RefEntry::decode(&e.encode()).unwrap(), e);
    }

    /// Bytes of an entry with one property, to break one field at a time.
    fn raw(kind: u8, flags: u8, props: &[(&[u8], &[u8])], n_props: u16) -> Vec<u8> {
        let mut b = vec![5u8; 16];
        b.push(kind);
        b.push(flags);
        b.extend_from_slice(&[1u8; KEY_BYTES]);
        b.extend_from_slice(&9u64.to_le_bytes());
        b.extend_from_slice(&n_props.to_le_bytes());
        for (k, v) in props {
            b.push(k.len() as u8);
            b.extend_from_slice(k);
            b.extend_from_slice(&(v.len() as u16).to_le_bytes());
            b.extend_from_slice(v);
        }
        b
    }

    #[test]
    fn an_entry_decoder_refuses_bad_fields() {
        assert!(RefEntry::decode(&raw(0, 0, &[], 0)).is_ok());
        assert!(RefEntry::decode(&raw(4, 0, &[], 0)).is_err(), "unknown kind");
        assert!(RefEntry::decode(&raw(0, 2, &[], 0)).is_err(), "unknown flag bit");
        assert!(RefEntry::decode(&raw(0, 0, &[], 65)).is_err(), "too many props");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"", b"v")], 1)).is_err(), "key of 0 bytes");
        let long_key = [b'k'; 65];
        assert!(RefEntry::decode(&raw(0, 0, &[(&long_key, b"v")], 1)).is_err(), "key of 65 bytes");
        let long_val = vec![b'v'; 1025];
        assert!(RefEntry::decode(&raw(0, 0, &[(b"k", &long_val)], 1)).is_err(), "value of 1025 bytes");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"b", b"1"), (b"a", b"2")], 2)).is_err(), "keys out of order");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"a", b"1"), (b"a", b"2")], 2)).is_err(), "key repeated");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"k", &[0xFF, 0xFE])], 1)).is_err(), "bad UTF-8 value");
        assert!(RefEntry::decode(&raw(0, 0, &[(&[0xFF], b"v")], 1)).is_err(), "bad UTF-8 key");
        let mut trailing = raw(0, 0, &[], 0);
        trailing.push(0);
        assert!(RefEntry::decode(&trailing).is_err(), "trailing byte");
    }

    #[test]
    fn an_entry_decoder_refuses_every_truncation() {
        let b = entry(3, RefKind::Pin, true, 3).encode();
        for n in 0..b.len() {
            assert!(RefEntry::decode(&b[..n]).is_err(), "length {n}");
        }
    }

    fn registry(n: u8, with_default: bool) -> Registry {
        let mut r = Registry::new();
        for i in 1..=n {
            r.apply_put(entry(i, RefKind::Branch, i % 2 == 0, (i % 4) as usize));
        }
        if with_default && n > 0 {
            r.set_default(Some(RefId([1; 16])));
        }
        r
    }

    #[test]
    fn a_checkpoint_round_trips() {
        for n in [0u8, 1, 3] {
            for with_default in [false, true] {
                let r = registry(n, with_default);
                assert_eq!(Registry::decode_checkpoint(&r.encode_checkpoint()).unwrap(), r);
            }
        }
    }

    #[test]
    fn checkpoint_v2_layout_and_old_version_refused() {
        let mut want = vec![2u8];
        want.extend_from_slice(&[0u8; 8]);
        want.extend_from_slice(&[0u8; 4]);
        assert_eq!(Registry::new().encode_checkpoint(), want);
        assert_eq!(Registry::new().checkpoint_len(), 13);
        assert_eq!(CHECKPOINT_VERSION, 2);
        // The high-water time is the 8 bytes after the version, little endian.
        let mut r = Registry::new();
        r.note_time(0x0102_0304_0506_0708);
        let b = r.encode_checkpoint();
        assert_eq!(&b[1..9], &0x0102_0304_0506_0708u64.to_le_bytes());
        // A version-1 checkpoint (flag byte, no high water) is refused, whatever follows.
        for old in [vec![1u8, 0, 0, 0, 0, 0], vec![1u8; 13], {
            let mut v = b.clone();
            v[0] = 1;
            v
        }] {
            let e = Registry::decode_checkpoint(&old).unwrap_err().to_string();
            assert!(e.contains("unknown checkpoint version"), "{e}");
        }
    }

    #[test]
    fn a_checkpoint_decoder_refuses_every_truncation_and_an_empty_input() {
        assert!(Registry::decode_checkpoint(&[]).is_err());
        let b = registry(3, true).encode_checkpoint();
        for n in 0..b.len() {
            assert!(Registry::decode_checkpoint(&b[..n]).is_err(), "length {n}");
        }
    }

    /// A checkpoint start: the version, a zero high-water time and `n` refs.
    fn header(n: u32) -> Vec<u8> {
        let mut b = vec![CHECKPOINT_VERSION];
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&n.to_le_bytes());
        b
    }

    #[test]
    fn a_checkpoint_decoder_refuses_bad_records() {
        let good = registry(2, false).encode_checkpoint();
        // Unknown version.
        let mut b = good.clone();
        b[0] = 3;
        assert!(Registry::decode_checkpoint(&b).is_err());
        // Trailing byte.
        let mut b = good.clone();
        b.push(0);
        assert!(Registry::decode_checkpoint(&b).is_err());
        // Two refs that hold the default property.
        let with_default = |n: u8| {
            let mut e = entry(n, RefKind::Branch, false, 0);
            e.props.insert(PROP_DEFAULT.to_owned(), "1".to_owned());
            e.encode()
        };
        let mut b = header(2);
        for n in [1u8, 2] {
            let e = with_default(n);
            b.extend_from_slice(&(e.len() as u32).to_le_bytes());
            b.extend_from_slice(&e);
        }
        let e = Registry::decode_checkpoint(&b).unwrap_err().to_string();
        assert!(e.contains("more than one default"), "{e}");
        // One default is fine.
        let mut b = header(1);
        let e = with_default(1);
        b.extend_from_slice(&(e.len() as u32).to_le_bytes());
        b.extend_from_slice(&e);
        assert_eq!(Registry::decode_checkpoint(&b).unwrap().default_ref(), Some(RefId([1; 16])));
        // An entry that breaks a reserved-property rule (a default on a tag).
        let mut tag = entry(1, RefKind::Tag, false, 0);
        tag.props.insert(PROP_DEFAULT.to_owned(), "1".to_owned());
        let mut b = header(1);
        let bytes = {
            // `encode` debug-asserts `validate`; build the bytes from a branch and flip the kind.
            let mut x = tag.clone();
            x.kind = RefKind::Branch;
            let mut v = x.encode();
            v[16] = RefKind::Tag as u8;
            v
        };
        b.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        b.extend_from_slice(&bytes);
        assert!(Registry::decode_checkpoint(&b).is_err());
        // Ids out of order and repeated: build the bytes by hand.
        for order in [[2u8, 1], [1, 1]] {
            let mut b = header(2);
            for n in order {
                let e = entry(n, RefKind::Tag, false, 0).encode();
                b.extend_from_slice(&(e.len() as u32).to_le_bytes());
                b.extend_from_slice(&e);
            }
            assert!(Registry::decode_checkpoint(&b).is_err(), "{order:?}");
        }
        // An entry length past the end.
        let mut b = header(1);
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        b.extend_from_slice(&[0u8; MIN_ENTRY]);
        assert!(Registry::decode_checkpoint(&b).is_err());
        // An entry length that is longer than the entry it holds.
        let e = entry(1, RefKind::Tag, false, 0).encode();
        let mut b = header(1);
        b.extend_from_slice(&(e.len() as u32 + 1).to_le_bytes());
        b.extend_from_slice(&e);
        b.push(0);
        assert!(Registry::decode_checkpoint(&b).is_err());
        // A count larger than the bytes allow.
        let mut b = vec![CHECKPOINT_VERSION];
        b.extend_from_slice(&0u64.to_le_bytes());
        b.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(Registry::decode_checkpoint(&b).is_err());
    }

    fn branch(n: u8, default: bool) -> RefEntry {
        let mut e = entry(n, RefKind::Branch, false, 0);
        if default {
            e.props.insert(PROP_DEFAULT.to_owned(), "1".to_owned());
        }
        e
    }

    #[test]
    fn default_moves_with_apply_put_and_set_default() {
        let (a, b) = (RefId([1; 16]), RefId([2; 16]));
        let mut r = Registry::new();
        r.apply_put(branch(1, true));
        r.apply_put(branch(2, false));
        assert_eq!(r.default_ref(), Some(a));
        // One put of B with the property moves the default; A loses it.
        r.apply_put(branch(2, true));
        assert_eq!(r.default_ref(), Some(b));
        assert!(!r.get(&a).unwrap().props.contains_key(PROP_DEFAULT));
        assert!(r.get(&b).unwrap().props.contains_key(PROP_DEFAULT));
        // Replaying the same record on a copy gives the same registry.
        let mut again = Registry::new();
        again.apply_put(branch(1, true));
        again.apply_put(branch(2, false));
        again.apply_put(branch(2, true));
        assert_eq!(again, r);
        // B put without the property clears the default.
        r.apply_put(branch(2, false));
        assert_eq!(r.default_ref(), None);
        assert!(r.iter().all(|e| !e.props.contains_key(PROP_DEFAULT)));
        // apply_del of the default clears it.
        r.apply_put(branch(1, true));
        assert!(r.apply_del(&a));
        assert_eq!(r.default_ref(), None);
        // set_default moves the property the same way.
        r.apply_put(branch(1, true));
        r.set_default(Some(b));
        assert_eq!(r.default_ref(), Some(b));
        assert!(!r.get(&a).unwrap().props.contains_key(PROP_DEFAULT));
        assert_eq!(r.get(&b).unwrap().props.get(PROP_DEFAULT).map(String::as_str), Some("1"));
        // On a tag, a pin or an absent id it changes nothing.
        let mut t = Registry::new();
        t.apply_put(branch(1, true));
        t.apply_put(entry(3, RefKind::Tag, false, 0));
        t.apply_put(entry(4, RefKind::Pin, false, 0));
        let before = t.clone();
        t.set_default(Some(RefId([3; 16])));
        t.set_default(Some(RefId([4; 16])));
        t.set_default(Some(RefId([77; 16])));
        assert_eq!(t, before);
        // set_default(None) removes the property from the default entry.
        t.set_default(None);
        assert_eq!(t.default_ref(), None);
        assert!(!t.get(&a).unwrap().props.contains_key(PROP_DEFAULT));
        // set_default does not move the high-water time; apply_put does.
        let mut h = Registry::new();
        h.apply_put(branch(1, false));
        let hw = h.high_water();
        h.set_default(Some(a));
        assert_eq!(h.high_water(), hw);
    }

    #[test]
    fn reserved_properties_are_validated() {
        let with = |kind: RefKind, k: &str, v: &str| {
            let mut e = entry(1, kind, false, 0);
            e.props.insert(k.to_owned(), v.to_owned());
            e
        };
        assert!(with(RefKind::Branch, PROP_DEFAULT, "1").validate().is_ok());
        assert!(with(RefKind::Tag, PROP_DEFAULT, "1").validate().is_err(), "default on a tag");
        assert!(with(RefKind::Pin, PROP_DEFAULT, "1").validate().is_err(), "default on a pin");
        assert!(with(RefKind::Temp, PROP_DEFAULT, "1").validate().is_err(), "default on a temp branch");
        assert!(with(RefKind::Branch, PROP_DEFAULT, "0").validate().is_err(), "default 0");
        assert!(with(RefKind::Branch, PROP_DEFAULT, "").validate().is_err(), "default empty");
        assert!(with(RefKind::Pin, PROP_EXPIRES, "1700000000").validate().is_ok());
        for bad in ["abc", "", "-5", "+5", "1e9", "99999999999999999999999"] {
            assert!(with(RefKind::Pin, PROP_EXPIRES, bad).validate().is_err(), "expires {bad:?}");
        }
        // Decode refuses a bad `default`, as validate does: build the bytes of a bad
        // entry by hand. (Decode takes a bad `expires`: see the next test.)
        assert!(RefEntry::decode(&raw(1, 0, &[(b"default", b"1")], 1)).is_err(), "default on a tag");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"default", b"0")], 1)).is_err(), "default 0");
        assert!(RefEntry::decode(&raw(0, 0, &[(b"default", b"1")], 1)).is_ok());
        assert!(RefEntry::decode(&raw(2, 0, &[(b"expires", b"1700000000")], 1)).is_ok());
    }

    /// A bad stored `expires` value never stops a load: decode takes it, it
    /// means no end time, and the entry encodes again (a commit writes it in
    /// the checkpoint). A write of such a value is still refused (`validate`).
    #[test]
    fn a_bad_stored_expires_loads_and_never_ends() {
        for bad in [&b"abc"[..], b"", b"-5", b"1e9", b"99999999999999999999999"] {
            let e = RefEntry::decode(&raw(2, 0, &[(b"expires", bad)], 1)).unwrap_or_else(|err| panic!("expires {bad:?}: {err}"));
            assert_eq!(e.expires_at(), None, "expires {bad:?}");
            assert!(e.has_bad_expires(), "expires {bad:?}");
            assert!(e.validate().is_err(), "a write of expires {bad:?} is refused");
            assert_eq!(RefEntry::decode(&e.encode()).unwrap(), e);
            let mut r = Registry::new();
            r.apply_put(e.clone());
            assert_eq!(Registry::decode_checkpoint(&r.encode_checkpoint()).unwrap(), r, "expires {bad:?}");
        }
        let good = RefEntry::decode(&raw(2, 0, &[(b"expires", b"1700000000")], 1)).unwrap();
        assert!(!good.has_bad_expires());
        assert!(!entry(1, RefKind::Pin, false, 0).has_bad_expires(), "no expires");
    }

    #[test]
    fn high_water_only_rises() {
        let mut r = Registry::new();
        assert_eq!(r.high_water(), 0);
        let mut e = branch(1, false);
        e.created_at = 1000;
        r.apply_put(e);
        assert_eq!(r.high_water(), 1000);
        let mut older = branch(2, false);
        older.created_at = 500;
        r.apply_put(older);
        assert_eq!(r.high_water(), 1000, "an older entry does not lower it");
        r.note_time(900);
        assert_eq!(r.high_water(), 1000, "an older time does not lower it");
        r.note_time(2000);
        assert_eq!(r.high_water(), 2000);
        // A delete does not lower it.
        assert!(r.apply_del(&RefId([1; 16])));
        assert_eq!(r.high_water(), 2000);
        // It and the default survive an encode and decode.
        r.apply_put(branch(3, true));
        let back = Registry::decode_checkpoint(&r.encode_checkpoint()).unwrap();
        assert_eq!(back.high_water(), 2000.max(r.get(&RefId([3; 16])).unwrap().created_at));
        assert_eq!(back.default_ref(), Some(RefId([3; 16])));
        assert_eq!(back, r);
    }

    #[test]
    fn put_del_and_remap_work() {
        let mut r = registry(3, true);
        let mut changed = entry(2, RefKind::Tag, false, 0);
        changed.created_at = 5;
        r.apply_put(changed.clone());
        assert_eq!(r.len(), 3);
        assert_eq!(r.get(&RefId([2; 16])), Some(&changed));
        assert!(!r.apply_del(&RefId([42; 16])));
        assert_eq!(r.default_ref(), Some(RefId([1; 16])));
        assert!(r.apply_del(&RefId([1; 16])), "removes the default ref");
        assert_eq!(r.default_ref(), None);
        let old = ObjectKey::example(2);
        let new = ObjectKey::example(900);
        r.remap_targets(|k| (*k == old).then_some(new));
        assert_eq!(r.get(&RefId([2; 16])).unwrap().target, new);
        assert_eq!(r.get(&RefId([3; 16])).unwrap().target, ObjectKey::example(3));
        assert!(!r.is_empty());
        assert_eq!(r.iter().count(), 2);
    }

    /// Rehash: `remap_targets` maps the parent of a ref with the same map
    /// as its target. A parent that the map does not have keeps its old key
    /// (it reads as pruned), and a ref with no parent keeps none.
    #[test]
    fn remap_targets_maps_the_parent_too() {
        let mut r = Registry::new();
        let mut moved = entry(1, RefKind::Branch, false, 0);
        moved.parent = Some(ObjectKey::example(1));
        let kept = entry(2, RefKind::Branch, true, 0);
        let none = entry(3, RefKind::Pin, false, 0);
        for e in [&moved, &kept, &none] {
            r.apply_put(e.clone());
        }
        let new = ObjectKey::example(900);
        r.remap_targets(|k| (*k == ObjectKey::example(1)).then_some(new));
        let got = r.get(&RefId([1; 16])).unwrap();
        assert_eq!((got.target, got.parent), (new, Some(new)), "the target and the parent move together");
        let got = r.get(&RefId([2; 16])).unwrap();
        assert_eq!((got.target, got.parent), (kept.target, kept.parent), "a key out of the map stays");
        assert_eq!(r.get(&RefId([3; 16])).unwrap().parent, None);
    }

    fn arb_entry() -> impl Strategy<Value = RefEntry> {
        (
            any::<[u8; 16]>(),
            0u8..4,
            any::<[u8; KEY_BYTES]>(),
            any::<u64>(),
            proptest::option::of(any::<[u8; KEY_BYTES]>()),
            proptest::collection::btree_map("[a-z]{1,8}", "\\PC{0,20}", 0..5),
        )
            .prop_map(|(id, kind, target, created_at, parent, mut props)| {
                // The reserved keys have rules of their own (tested above).
                props.remove(PROP_DEFAULT);
                props.remove(PROP_EXPIRES);
                RefEntry {
                    id: RefId(id),
                    kind: RefKind::from_u8(kind).unwrap(),
                    target: ObjectKey(target),
                    created_at,
                    parent: parent.map(ObjectKey),
                    props,
                }
            })
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = RefEntry::decode(&bytes);
            let _ = Registry::decode_checkpoint(&bytes);
        }

        #[test]
        fn random_bytes_after_a_valid_header_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let mut v = header(0);
            v.truncate(9);
            v.extend_from_slice(&bytes);
            let _ = Registry::decode_checkpoint(&v);
        }

        #[test]
        fn random_registries_round_trip(
            entries in proptest::collection::vec(arb_entry(), 0..6),
            pick in any::<proptest::sample::Index>(),
            with_default in any::<bool>(),
            high_water in any::<u64>(),
        ) {
            let mut r = Registry::new();
            for e in entries {
                r.apply_put(e);
            }
            r.note_time(high_water);
            if with_default && !r.is_empty() {
                let id = r.iter().nth(pick.index(r.len())).unwrap().id;
                r.set_default(Some(id));
            }
            prop_assert!(r.iter().filter(|e| e.props.contains_key(PROP_DEFAULT)).count() <= 1);
            prop_assert_eq!(r.default_ref().is_some(), r.iter().any(|e| e.props.contains_key(PROP_DEFAULT)));
            prop_assert_eq!(Registry::decode_checkpoint(&r.encode_checkpoint()).unwrap(), r);
        }
    }

    /// A ref whose ID starts with `lead` (the rest zero) and holds `name`.
    fn at(lead: &[u8], kind: RefKind, name: Option<&str>) -> RefEntry {
        let mut id = [0u8; 16];
        id[..lead.len()].copy_from_slice(lead);
        let mut e = RefEntry { id: RefId(id), ..entry(1, kind, false, 0) };
        if let Some(n) = name {
            e.props.insert("name".to_owned(), n.to_owned());
        }
        e
    }

    fn registry_of(entries: Vec<RefEntry>) -> Registry {
        let mut r = Registry::new();
        for e in entries {
            r.apply_put(e);
        }
        r
    }

    fn branches(k: RefKind) -> bool {
        k == RefKind::Branch
    }

    fn any_kind(_: RefKind) -> bool {
        true
    }

    #[test]
    fn resolve_full_id() {
        let b = at(&[1, 2, 3], RefKind::Branch, Some("main"));
        let p = at(&[9, 9, 9], RefKind::Pin, None);
        let r = registry_of(vec![b.clone(), p.clone()]);
        for text in [b.id.to_string(), b.id.hex(), b.id.hex().to_uppercase()] {
            assert_eq!(r.resolve(&text, branches).unwrap().id, b.id, "{text}");
        }
        let missing = RefId([7; 16]);
        assert!(matches!(r.resolve(&missing.to_string(), any_kind), Err(SelectorError::NotFound { .. })));
        assert!(matches!(r.resolve(&missing.hex(), any_kind), Err(SelectorError::NotFound { .. })));
        match r.resolve(&p.id.to_string(), branches) {
            Err(SelectorError::WrongKind { id, kind, name }) => {
                assert_eq!((id, kind, name), (p.id, RefKind::Pin, None));
            }
            other => panic!("a pin where only branches are taken: {other:?}"),
        }
        assert_eq!(r.resolve(&p.id.hex(), any_kind).unwrap().id, p.id);
    }

    #[test]
    fn resolve_name_over_accepted_kinds() {
        let r = registry_of(vec![
            at(&[1], RefKind::Branch, Some("main")),
            at(&[2], RefKind::Branch, Some("x")),
            at(&[3], RefKind::Branch, Some("x")),
            at(&[4], RefKind::Branch, Some("both")),
            at(&[5], RefKind::Pin, Some("both")),
            at(&[6], RefKind::Pin, Some("only-pin")),
        ]);
        assert_eq!(r.resolve("main", branches).unwrap().id.0[0], 1);
        // Two accepted refs of one name: ambiguous, with both full IDs.
        let err = r.resolve("x", branches).unwrap_err();
        let SelectorError::Ambiguous { candidates, .. } = &err else { panic!("two branches named x: {err:?}") };
        assert_eq!(candidates.len(), 2);
        let text = err.to_string();
        assert!(text.contains("ambiguous"), "{text}");
        for c in candidates {
            assert!(text.contains(&c.0.to_string()), "{text}");
            assert_eq!(c.1, RefKind::Branch);
            assert_eq!(c.2.as_deref(), Some("x"));
        }
        assert!(text.contains("branch  x"), "{text}");
        // A branch and a pin of one name: the accepted kind wins.
        assert_eq!(r.resolve("both", branches).unwrap().id.0[0], 4);
        assert!(matches!(r.resolve("both", any_kind), Err(SelectorError::Ambiguous { .. })));
        // A name that only a pin holds, when only branches are taken.
        let err = r.resolve("only-pin", branches).unwrap_err();
        assert!(matches!(err, SelectorError::WrongKind { kind: RefKind::Pin, .. }), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("is a pin") && text.contains("\"only-pin\""), "{text}");
        assert!(matches!(r.resolve("nobody", branches), Err(SelectorError::NotFound { .. })));
        assert!(matches!(r.resolve("", branches), Err(SelectorError::NotFound { .. })));
        assert!(matches!(r.resolve("-", branches), Err(SelectorError::NotFound { .. })));
    }

    #[test]
    fn resolve_name_before_prefix() {
        let named = at(&[1], RefKind::Branch, Some("deadbeef01"));
        let by_id = at(&[0xde, 0xad, 0xbe, 0xef, 0x01], RefKind::Branch, None);
        let r = registry_of(vec![named.clone(), by_id.clone()]);
        // The text is a name first, although it is also an ID prefix.
        assert_eq!(r.resolve("deadbeef01", branches).unwrap().id, named.id);
        // Not a name, so it is read as a prefix.
        assert_eq!(r.resolve("deadbeef0", branches).unwrap().id, by_id.id);
    }

    /// WR-01: a shown prefix never equals a ref name, so the selector gives
    /// back the ref of the listing line, also when names look like IDs.
    #[test]
    fn shown_prefixes_are_never_a_name() {
        let target = at(&[0x01, 0x95, 0xf3, 0xa2, 0x77], RefKind::Branch, None);
        let r = registry_of(vec![
            target.clone(),
            at(&[0x10], RefKind::Branch, Some("0195f3")),
            at(&[0x20], RefKind::Tag, Some("0195f3a")),
            at(&[0x30], RefKind::Pin, Some("0195f3a2")),
            // Not equal to a prefix: no effect.
            at(&[0x40], RefKind::Pin, Some("0195F3A27")),
            at(&[0x50], RefKind::Pin, Some("0195f3a2-7")),
        ]);
        let lens = r.short_prefix_lens();
        let shown: Vec<(&RefEntry, usize)> = r.iter().zip(lens).collect();
        let (_, len) = shown.iter().find(|(e, _)| e.id == target.id).unwrap();
        assert_eq!(*len, 9, "past the names 0195f3, 0195f3a and 0195f3a2");
        for (e, len) in &shown {
            let prefix = &e.id.hex()[..*len];
            assert!(r.iter().all(|o| o.props.get("name").map(String::as_str) != Some(prefix)), "{prefix} is a name");
            assert_eq!(r.resolve(prefix, any_kind).unwrap().id, e.id, "{prefix}");
            let kind = e.kind;
            assert_eq!(r.resolve(prefix, |k| k == kind).unwrap().id, e.id, "{prefix} with only the kind {}", kind.name());
        }
        // Name before prefix (D16) still holds for a selector that a user types.
        assert_eq!(r.resolve("0195f3", any_kind).unwrap().props.get("name").map(String::as_str), Some("0195f3"));
    }

    #[test]
    fn resolve_prefix_rules() {
        let x = at(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab], RefKind::Branch, Some("x"));
        let y = at(&[0x01, 0x23, 0x45, 0xff], RefKind::Branch, Some("y"));
        let z = at(&[0xaa, 0xaa, 0xaa], RefKind::Pin, None);
        let w = at(&[0xbb, 0xbb, 0xbb, 0x11], RefKind::Branch, None);
        let v = at(&[0xbb, 0xbb, 0xbb, 0x22], RefKind::Pin, None);
        let r = registry_of(vec![x.clone(), y, z.clone(), w, v]);
        // Unique, also with hyphens, upper case, and across the first hyphen.
        for sel in ["0123456789", "0123456789ab", "01234567-89ab", "01234567-89", "0123456789AB", "01234567-89AB"] {
            assert_eq!(r.resolve(sel, branches).unwrap().id, x.id, "{sel}");
        }
        // Two IDs share the first 6 digits.
        let err = r.resolve("012345", branches).unwrap_err();
        assert!(matches!(&err, SelectorError::Ambiguous { candidates, .. } if candidates.len() == 2), "{err:?}");
        // 5 digits are too short, whatever matches.
        assert!(matches!(r.resolve("01234", branches), Err(SelectorError::TooShort { .. })));
        assert!(matches!(r.resolve("0123-4", branches), Err(SelectorError::TooShort { .. })));
        assert!(r.resolve("01234", branches).unwrap_err().to_string().contains("6 hex digits"));
        // Nothing matches.
        assert!(matches!(r.resolve("ffffff", branches), Err(SelectorError::NotFound { .. })));
        assert!(matches!(r.resolve("0123456789abcdef0", branches), Err(SelectorError::NotFound { .. })));
        // A prefix of a kind that is not taken.
        let err = r.resolve("aaaaaa", branches).unwrap_err();
        assert!(matches!(err, SelectorError::WrongKind { id, kind: RefKind::Pin, .. } if id == z.id), "{err:?}");
        assert_eq!(r.resolve("aaaaaa", any_kind).unwrap().id, z.id);
        // A prefix that a pin shares with a branch is ambiguous even when
        // only branches are taken.
        let err = r.resolve("bbbbbb", branches).unwrap_err();
        let SelectorError::Ambiguous { candidates, .. } = &err else { panic!("bbbbbb: {err:?}") };
        assert_eq!(candidates.iter().map(|c| c.1).collect::<Vec<_>>(), [RefKind::Branch, RefKind::Pin]);
        // Text that is not hex and not a name.
        assert!(matches!(r.resolve("012345z", branches), Err(SelectorError::NotFound { .. })));
    }

    #[test]
    fn ambiguous_lists_candidates_and_caps_the_list() {
        let entries: Vec<RefEntry> = (0..25u8).map(|n| at(&[0xcc, 0xcc, 0xcc, n], RefKind::Branch, (n == 0).then_some("first"))).collect();
        let r = registry_of(entries);
        let err = r.resolve("cccccc", branches).unwrap_err();
        let SelectorError::Ambiguous { candidates, .. } = &err else { panic!("{err:?}") };
        assert_eq!(candidates.len(), 25);
        let text = err.to_string();
        assert!(text.starts_with("\"cccccc\" is ambiguous; it matches:"), "{text}");
        assert_eq!(text.lines().filter(|l| l.contains("branch")).count(), 20, "{text}");
        assert!(text.ends_with("and 5 more"), "{text}");
        // The 20 shown are the first 20 in ID order, the first one named.
        assert!(text.contains("branch  first"), "{text}");
        assert!(text.contains(&candidates[19].0.to_string()) && !text.contains(&candidates[20].0.to_string()), "{text}");
        // 20 matches fit without the "more" line.
        let r20 = registry_of((0..20u8).map(|n| at(&[0xcc, 0xcc, 0xcc, n], RefKind::Branch, None)).collect());
        let text = r20.resolve("cccccc", branches).unwrap_err().to_string();
        assert_eq!(text.lines().count(), 21, "{text}");
        assert!(!text.contains("more"), "{text}");
    }

    #[test]
    fn selector_errors_escape_control_characters() {
        let r = registry_of(vec![at(&[1], RefKind::Pin, Some("a\nb\u{7}"))]);
        let text = r.resolve("a\nb\u{7}", branches).unwrap_err().to_string();
        assert!(!text.chars().any(char::is_control), "{text:?}");
        assert!(text.contains("a\\nb\\u{7}"), "{text:?}");
        let text = r.resolve("zz\tz", branches).unwrap_err().to_string();
        assert!(!text.chars().any(char::is_control), "{text:?}");
    }

    #[test]
    fn parse_ttl_accepts_each_unit() {
        for (text, secs) in [("30s", 30), ("30m", 1800), ("24h", 86_400), ("7d", 604_800), ("2w", 1_209_600), ("3650d", 315_360_000), ("1s", 1), ("007s", 7)] {
            assert_eq!(parse_ttl(text), Ok(secs), "{text}");
        }
        assert_eq!(MAX_TTL_SECS, 315_360_000);
        assert_eq!(parse_ttl("521w"), Ok(521 * 604_800));
    }

    #[test]
    fn parse_ttl_refuses_bad_text() {
        for (text, err) in [
            ("", TtlError::Empty),
            ("0s", TtlError::Zero),
            ("000d", TtlError::Zero),
            ("10", TtlError::NoUnit),
            ("5x", TtlError::BadUnit),
            ("5M", TtlError::BadUnit),
            ("5H", TtlError::BadUnit),
            ("5é", TtlError::BadUnit),
            ("m", TtlError::BadNumber),
            ("-5m", TtlError::BadNumber),
            ("+5m", TtlError::BadNumber),
            (" 5m", TtlError::BadNumber),
            ("5 m", TtlError::BadNumber),
            ("5m ", TtlError::BadUnit),
            ("1.5h", TtlError::BadNumber),
            ("5mm", TtlError::BadNumber),
            ("3651d", TtlError::TooLong),
            ("315360001s", TtlError::TooLong),
            ("522w", TtlError::TooLong),
            ("99999999999999999999s", TtlError::TooLong),
            ("18446744073709551615w", TtlError::TooLong),
        ] {
            assert_eq!(parse_ttl(text), Err(err), "{text:?}");
        }
        // Every refusal shows the accepted form or the limit.
        assert!(TtlError::BadUnit.to_string().contains("24h"));
        assert!(TtlError::NoUnit.to_string().contains("24h"));
        assert!(TtlError::TooLong.to_string().contains("3650"));
    }
}
