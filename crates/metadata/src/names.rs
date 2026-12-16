//! SliceFS refs on engine names.
//!
//! A SliceFS branch is an engine branch, and a SliceFS tag is an engine tag.
//! A pin is an engine tag named `pin/<uuid>`, and a temporary branch is an
//! engine branch named `tmp/<uuid>`. The prefixes `pin/`, `tmp/` and `sys/`
//! are reserved ([`check_user_name`]); `sys/` is for the store itself (the
//! format tag, the marker of a rehash). The engine keeps the names, so a
//! change of a ref is durable at the one swap of its record, and another
//! machine lists the names with no journal replay.
//!
//! The properties of a ref are written once, when the ref is made, in the
//! note of its engine commit ([`Props`]): its ID, its kind, its name, the time
//! it was made, the time it ends (`expires`), the ref it came from (`parent`),
//! and free text properties. A writer of a branch copies the note of its head
//! into each new commit (`DictMetadataStore::attach_refs`), so a branch keeps
//! its properties. A note holds no object key: a copy of a store to another
//! hash (`slicefs rehash`) copies it as it is.
//!
//! The root of each engine commit of a branch, tag or pin is one
//! `slicefs-commit-v1` object (kind `K_COMMIT`).
//!
//! # Note layout
//!
//! Integers are little endian.
//!
//! | field | bytes |
//! |---|---|
//! | version | 1 (`NOTE_VERSION`) |
//! | id | 16 |
//! | kind | 1 |
//! | flags | 1 (bit 0: name, bit 1: expires, bit 2: parent; other bits must be 0) |
//! | created_at | 8 (Unix seconds) |
//! | name | length (1), bytes; only with bit 0 |
//! | expires | 8 (Unix seconds); only with bit 1 |
//! | parent | 16; only with bit 2 |
//! | property count | 2 (at most `MAX_PROPS`) |
//! | per property | key length (1), key, value length (2), value; keys in ascending order |
//!
//! The decoder is total: any bytes give a value or an error, never a panic, and
//! no count in the bytes is used to allocate before it is checked against the
//! bytes left. A note is at most [`MAX_NOTE`] bytes.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use chunk_store::{ChunkStore, ObjectId};
use slicefs_traits::key::ObjectKey;
use storage_engine::{BranchLog, Commit, LogHome, OnWait, Reader, Store, Take, Writer};
use thiserror::Error;

use crate::kinds::K_COMMIT;
use crate::refs::SliceRefs;
use crate::store::{DictMetadataStore, RefsInit};
use crate::store_io::{NodeReader, StoreIo};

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
    #[error("the prefixes pin/, tmp/ and sys/ are reserved")]
    Reserved,
}

/// The prefixes of engine names that SliceFS keeps for itself: `pin/` for
/// pins (tags), `tmp/` for temporary branches, `sys/` for the store (the
/// format tag and the marker of a rehash).
pub const RESERVED_PREFIXES: [&str; 3] = ["pin/", "tmp/", "sys/"];

/// [`validate_name`], and the name must not start with a reserved prefix: a
/// name that a user gives to a new branch or tag. Nobody can make a fake pin
/// or replace `sys/format` with it.
pub fn check_user_name(name: &str) -> Result<(), NameError> {
    validate_name(name)?;
    if RESERVED_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return Err(NameError::Reserved);
    }
    Ok(())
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

/// Most properties of one ref.
pub const MAX_PROPS: usize = 64;
/// Longest property key, in bytes.
pub const MAX_PROP_KEY: usize = 64;
/// Longest property value, in bytes.
pub const MAX_PROP_VALUE: usize = 1024;
/// The version byte that starts a note.
pub const NOTE_VERSION: u8 = 1;
/// Largest note, in bytes. A note is in each commit record of a branch, so it
/// stays small: a name, the times and a few properties are about 100 bytes.
pub const MAX_NOTE: usize = 8192;

const FLAG_NAME: u8 = 1;
const FLAG_EXPIRES: u8 = 2;
const FLAG_PARENT: u8 = 4;

/// The part of the error of reading or writing a note.
#[derive(Debug, Error)]
pub enum PropsError {
    #[error("bad ref note: {0}")]
    Bad(String),
}

fn bad<T>(what: &str) -> Result<T, PropsError> {
    Err(PropsError::Bad(what.to_owned()))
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

    fn take(&mut self, n: usize) -> Result<&'a [u8], PropsError> {
        if n > self.left() {
            return bad("truncated");
        }
        let s = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], PropsError> {
        let mut a = [0u8; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }

    fn u8(&mut self) -> Result<u8, PropsError> {
        Ok(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Result<u16, PropsError> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, PropsError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn string(&mut self, n: usize) -> Result<String, PropsError> {
        match std::str::from_utf8(self.take(n)?) {
            Ok(s) => Ok(s.to_owned()),
            Err(_) => bad("property is not UTF-8"),
        }
    }
}

/// The properties of a ref: the content of the note of its engine commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Props {
    pub id: RefId,
    pub kind: RefKind,
    /// The name that the user gave. For a branch or a tag it is the engine
    /// name. A pin or a temporary branch can have one too (the engine name is
    /// `pin/<uuid>` or `tmp/<uuid>`).
    pub name: Option<String>,
    /// Unix seconds.
    pub created_at: u64,
    /// The time the ref ends, in Unix seconds. SliceFS deletes a pin or a
    /// temporary branch after it (`slicefs gc`, a mount start).
    pub expires: Option<u64>,
    /// The ref that this one was made from (a clone, a pin of another ref).
    pub parent: Option<RefId>,
    /// Free text properties.
    pub user: BTreeMap<String, String>,
}

impl Props {
    /// The properties of a new ref with no name, end time, parent or free
    /// property.
    pub fn new(id: RefId, kind: RefKind, created_at: u64) -> Props {
        Props { id, kind, name: None, created_at, expires: None, parent: None, user: BTreeMap::new() }
    }

    /// Check every limit that `decode` enforces.
    pub fn validate(&self) -> Result<(), PropsError> {
        if self.user.len() > MAX_PROPS {
            return bad("too many properties");
        }
        for (k, v) in &self.user {
            if k.is_empty() || k.len() > MAX_PROP_KEY {
                return bad("property key length");
            }
            if v.len() > MAX_PROP_VALUE {
                return bad("property value length");
            }
        }
        if self.name.as_ref().is_some_and(|n| n.is_empty() || n.len() > MAX_NAME) {
            return bad("name length");
        }
        Ok(())
    }

    /// The canonical bytes. A set of properties over a limit is an error.
    pub fn encode(&self) -> Result<Vec<u8>, PropsError> {
        self.validate()?;
        let mut flags = 0;
        for (on, bit) in [(self.name.is_some(), FLAG_NAME), (self.expires.is_some(), FLAG_EXPIRES), (self.parent.is_some(), FLAG_PARENT)] {
            if on {
                flags |= bit;
            }
        }
        let mut out = vec![NOTE_VERSION];
        out.extend_from_slice(self.id.as_bytes());
        out.push(self.kind as u8);
        out.push(flags);
        out.extend_from_slice(&self.created_at.to_le_bytes());
        if let Some(n) = &self.name {
            out.push(n.len() as u8);
            out.extend_from_slice(n.as_bytes());
        }
        if let Some(t) = self.expires {
            out.extend_from_slice(&t.to_le_bytes());
        }
        if let Some(p) = &self.parent {
            out.extend_from_slice(p.as_bytes());
        }
        out.extend_from_slice(&(self.user.len() as u16).to_le_bytes());
        for (k, v) in &self.user {
            out.push(k.len() as u8);
            out.extend_from_slice(k.as_bytes());
            out.extend_from_slice(&(v.len() as u16).to_le_bytes());
            out.extend_from_slice(v.as_bytes());
        }
        if out.len() > MAX_NOTE {
            return bad(&format!("the note is {} bytes, the most is {MAX_NOTE}", out.len()));
        }
        Ok(out)
    }

    /// Reads the canonical bytes. Trailing bytes are an error.
    pub fn decode(bytes: &[u8]) -> Result<Props, PropsError> {
        if bytes.len() > MAX_NOTE {
            return bad("the note is too long");
        }
        let mut c = Cursor::new(bytes);
        if c.u8()? != NOTE_VERSION {
            return bad("unknown version");
        }
        let id = RefId(c.array()?);
        let Some(kind) = RefKind::from_u8(c.u8()?) else {
            return bad("unknown ref kind");
        };
        let flags = c.u8()?;
        if flags & !(FLAG_NAME | FLAG_EXPIRES | FLAG_PARENT) != 0 {
            return bad("unknown flag bit");
        }
        let created_at = c.u64()?;
        let name = if flags & FLAG_NAME != 0 {
            let n = c.u8()? as usize;
            Some(c.string(n)?)
        } else {
            None
        };
        let expires = if flags & FLAG_EXPIRES != 0 { Some(c.u64()?) } else { None };
        let parent = if flags & FLAG_PARENT != 0 { Some(RefId(c.array()?)) } else { None };
        let n_props = c.u16()? as usize;
        if n_props > MAX_PROPS {
            return bad("too many properties");
        }
        let mut user = BTreeMap::new();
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
            user.insert(key, value);
        }
        if c.left() != 0 {
            return bad("trailing bytes in a ref note");
        }
        let props = Props { id, kind, name, created_at, expires, parent, user };
        props.validate()?;
        Ok(props)
    }
}

/// One ref as the engine has it.
#[derive(Clone, Debug)]
pub struct RefInfo {
    pub kind: RefKind,
    /// The name in the engine: the user name, the UUID text, `pin/<uuid>` or `tmp/<uuid>`.
    pub engine_name: String,
    pub id: RefId,
    pub props: Props,
    /// The engine commit that the ref names now. Its record holds no pack
    /// list (D-10): only the name of its list object or of its snapshot
    /// object, so a listing of every ref does not grow with the packs. An
    /// engine call that needs the packs opens the ref by its name (a held
    /// reader reads the list).
    pub head: Commit,
    /// Why the note does not read, or `None`. A damaged ref is listed, with
    /// the ID that its name gives (or `RefId::NIL`) and no other property.
    pub damaged: Option<String>,
}

impl RefInfo {
    /// The commit object that the ref names: the root of its engine commit.
    pub fn commit_key(&self) -> ObjectKey {
        ObjectKey(self.head.root.0)
    }

    /// The name that the user gave, if any.
    pub fn name(&self) -> Option<&str> {
        self.props.name.as_deref()
    }

    /// The time the ref ends, if it has one.
    pub fn expires_at(&self) -> Option<u64> {
        self.props.expires
    }
}

/// Why a ref selector did not give one ref (D16).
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

/// Most candidate lines that an `Ambiguous` error prints.
const MAX_CANDIDATE_LINES: usize = 20;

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

fn candidate(e: &RefInfo) -> (RefId, RefKind, Option<String>) {
    (e.id, e.kind, e.props.name.clone())
}

/// The one ref of `refs` (sorted by ID) that `sel` names, among the kinds that
/// `accept` takes (D16). The order is fixed:
///
/// 1. a full ID (hyphenated or 32 hex digits): that ref, or `NotFound`, or
///    `WrongKind`;
/// 2. an exact name among the accepted kinds: one ref, or `Ambiguous` (a
///    branch and a tag can have the same name); a name that only an
///    unaccepted kind holds is `WrongKind`;
/// 3. a prefix of the ID of at least 6 hex digits (hyphens ignored): one ref,
///    or `Ambiguous`, or `WrongKind`; fewer digits are `TooShort`.
///
/// A name is tried before a prefix, so a ref named `deadbeef` is found by that
/// name. A prefix names an ID, whatever the kind, so step 3 matches over all
/// kinds.
pub fn select<'a>(refs: &'a [RefInfo], sel: &str, accept: impl Fn(RefKind) -> bool) -> Result<&'a RefInfo, SelectorError> {
    let wrong = |e: &RefInfo| SelectorError::WrongKind { id: e.id, kind: e.kind, name: e.props.name.clone() };
    if let Some(id) = RefId::parse(sel) {
        return match refs.iter().find(|e| e.id == id) {
            Some(e) if accept(e.kind) => Ok(e),
            Some(e) => Err(wrong(e)),
            None => Err(SelectorError::NotFound { sel: sel.to_owned() }),
        };
    }
    let mut taken: Vec<&RefInfo> = Vec::new();
    let mut other: Option<&RefInfo> = None;
    for e in refs.iter().filter(|e| e.props.name.as_deref() == Some(sel)) {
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
    let digits: String = sel.chars().filter(|&c| c != '-').collect();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(SelectorError::NotFound { sel: sel.to_owned() });
    }
    if digits.len() < 6 {
        return Err(SelectorError::TooShort { sel: sel.to_owned() });
    }
    let digits = digits.to_ascii_lowercase();
    let hits: Vec<&RefInfo> = refs.iter().filter(|e| e.id.hex().starts_with(&digits)).collect();
    match hits.as_slice() {
        [] => Err(SelectorError::NotFound { sel: sel.to_owned() }),
        [e] if accept(e.kind) => Ok(e),
        [e] => Err(wrong(e)),
        _ => Err(SelectorError::Ambiguous { sel: sel.to_owned(), candidates: hits.into_iter().map(candidate).collect() }),
    }
}

/// For each ref of `refs` (sorted by ID), the length in hex digits of the
/// shortest prefix of its ID that no other ref shares: one more than the longest
/// prefix it shares with a neighbour, at least 6 and at most 32 (D16). A prefix
/// that equals the name of any ref is made longer, one digit at a time, so the
/// text that a listing shows always selects the ref of its line.
pub fn short_prefix_lens(refs: &[RefInfo]) -> Vec<usize> {
    const MIN_PREFIX: usize = 6;
    let names: std::collections::HashSet<&str> = refs.iter().filter_map(|e| e.props.name.as_deref()).collect();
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
    (0..refs.len())
        .map(|i| {
            let prev = if i > 0 { common(&refs[i - 1].id, &refs[i].id) } else { 0 };
            let next = if i + 1 < refs.len() { common(&refs[i].id, &refs[i + 1].id) } else { 0 };
            let mut len = (prev.max(next) + 1).clamp(MIN_PREFIX, 32);
            if !names.is_empty() {
                let hex = refs[i].id.hex();
                while len < 32 && names.contains(&hex[..len]) {
                    len += 1;
                }
            }
            len
        })
        .collect()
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

// ── The ref map ───────────────────────────────────────────────────────────────

/// Why a ref command failed.
#[derive(Debug, Error)]
pub enum RefError {
    #[error(transparent)]
    Name(#[from] NameError),
    #[error(transparent)]
    Props(#[from] PropsError),
    #[error(transparent)]
    Select(#[from] SelectorError),
    #[error("the name {0} is taken: a ref has this name, or it was deleted and the collector has not freed the name yet")]
    NameTaken(String),
    #[error("{0} is held by a writer (a mount): unmount it first")]
    Busy(String),
    #[error("{0}")]
    Failed(String),
}

fn engine_err(e: storage_engine::Error, name: &str) -> RefError {
    match e {
        storage_engine::Error::NameTaken => RefError::NameTaken(name.to_owned()),
        storage_engine::Error::BranchBusy => RefError::Busy(format!("the branch {name}")),
        e => RefError::Failed(e.to_string()),
    }
}

/// The ID and the clock of one command: read once by the caller (this crate
/// reads no OS randomness), so every record of the command has the same time.
#[derive(Clone, Copy, Debug)]
pub struct Fresh {
    /// Unix milliseconds.
    pub ms: u64,
    pub rand: [u8; 10],
}

impl Fresh {
    /// The ID of the ref that the command makes with this value. A call that
    /// gives an existing tag (D-6, [`RefMap::tag`]) gives another ID.
    pub fn id(&self) -> RefId {
        RefId::new_v7(self.ms, self.rand)
    }
    fn secs(&self) -> u64 {
        self.ms / 1000
    }
}

/// One step of [`RefMap::log`].
pub enum LogItem {
    /// A commit that was read.
    Commit(ObjectKey, crate::commit::Commit),
    /// A parent that is gone: the end of the chain. The collector frees a
    /// parent that no ref holds (parents are weak links).
    Gone(ObjectKey),
}

/// The refs of a store, as the engine has them.
///
/// It holds a [`Store`] (the one that `ChunkStore::prepare` gave, so it has the
/// hash and the sizes of the store) and the options of a front over it.
pub struct RefMap {
    store: Store,
    opts: chunk_store::Options,
    dir: PathBuf,
    node_id: [u8; 16],
    salt: Option<[u8; 32]>,
    /// The journal home of this machine, to end the leases of dead writers
    /// ([`RefMap::end_dead`]). None: a lease counts as live until another one ends it.
    lease_home: Option<Arc<dyn LogHome + Send + Sync>>,
    on_wait: Option<OnWait>,
}

/// Names per page of a listing.
const PAGE: usize = 256;

/// The kind of the ref that has the engine `name` in the space of branches
/// (`branch`) or of tags, or `None` for a name that is not a ref (`sys/`).
fn kind_of(branch: bool, name: &str) -> Option<RefKind> {
    match (branch, name) {
        (_, n) if n.starts_with("sys/") => None,
        (true, n) if n.starts_with("tmp/") => Some(RefKind::Temp),
        (true, _) => Some(RefKind::Branch),
        (false, n) if n.starts_with("pin/") => Some(RefKind::Pin),
        (false, _) => Some(RefKind::Tag),
    }
}

impl RefMap {
    /// The map of a store. `store` is the engine store that `ChunkStore::prepare`
    /// made, `opts` the options of a front over it (hash, profile, `SliceRefs`),
    /// `dir` the store directory, `node_id` the node line of the header (every
    /// commit object carries it), and `salt` the boundary salt of the header.
    pub fn new(store: Store, opts: chunk_store::Options, dir: PathBuf, node_id: [u8; 16], salt: Option<[u8; 32]>) -> RefMap {
        RefMap { store, opts, dir, node_id, salt, lease_home: None, on_wait: None }
    }

    /// The same map, with the journal home of this machine. With it, the map
    /// ends the lease of a branch whose writer is dead ([`RefMap::end_dead`]);
    /// `on_wait` gets the progress of the watch that a restart needs.
    pub fn with_lease_home(mut self, home: Arc<dyn LogHome + Send + Sync>, on_wait: Option<OnWait>) -> RefMap {
        self.lease_home = Some(home);
        self.on_wait = on_wait;
        self
    }

    /// The engine store.
    pub fn store(&self) -> &Store {
        &self.store
    }

    fn each_name(&self, branch: bool, prefix: &str, f: &mut dyn FnMut(&str) -> Result<(), RefError>) -> Result<(), RefError> {
        let mut after: Option<String> = None;
        loop {
            let page = if branch {
                self.store.list_branches(prefix, after.as_deref(), PAGE)
            } else {
                self.store.list_tags(prefix, after.as_deref(), PAGE)
            }
            .map_err(|e| RefError::Failed(e.to_string()))?;
            for name in &page {
                f(name)?;
            }
            if page.len() < PAGE {
                return Ok(());
            }
            after = page.last().cloned();
        }
    }

    /// The ref with the engine name `name`, from the space of branches or of
    /// tags. `None`: no such name now, or a branch with no commit, or a name
    /// that is not a ref (`sys/`).
    fn info(&self, branch: bool, name: &str) -> Result<Option<RefInfo>, RefError> {
        let Some(kind) = kind_of(branch, name) else {
            return Ok(None);
        };
        let head = match if branch { self.store.branch(name) } else { self.store.tag(name) } {
            Ok(c) => c,
            Err(storage_engine::Error::NotFound) => return Ok(None),
            Err(e) => return Err(RefError::Failed(format!("the ref {name}: {e}"))),
        };
        let (props, damaged) = match Props::decode(&head.note) {
            Ok(p) if p.kind == kind => (p, None),
            Ok(p) => {
                let why = format!("its note says {}, its name says {}", p.kind.name(), kind.name());
                (fallback(kind, name), Some(why))
            }
            Err(e) => (fallback(kind, name), Some(e.to_string())),
        };
        Ok(Some(RefInfo { kind, engine_name: name.to_owned(), id: props.id, props, head, damaged }))
    }

    /// The refs of the kinds in `kinds`, in the order of their IDs (a damaged
    /// ref, which has no ID in its note, takes the ID of its name or `NIL`).
    pub fn list(&self, kinds: &[RefKind]) -> Result<Vec<RefInfo>, RefError> {
        let want = |k| kinds.contains(&k);
        let mut out = Vec::new();
        let mut scan = |branch: bool, prefix: &str| {
            self.each_name(branch, prefix, &mut |name| {
                if let Some(info) = self.info(branch, name)?
                    && want(info.kind)
                {
                    out.push(info);
                }
                Ok(())
            })
        };
        if want(RefKind::Branch) {
            scan(true, "")?;
        } else if want(RefKind::Temp) {
            scan(true, "tmp/")?;
        }
        if want(RefKind::Tag) {
            scan(false, "")?;
        } else if want(RefKind::Pin) {
            scan(false, "pin/")?;
        }
        out.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.engine_name.cmp(&b.engine_name)));
        Ok(out)
    }

    /// Every kind.
    pub fn list_all(&self) -> Result<Vec<RefInfo>, RefError> {
        self.list(&[RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp])
    }

    /// The one ref that `sel` names (see [`select`]), among the kinds that
    /// `accept` takes.
    pub fn resolve(&self, sel: &str, accept: impl Fn(RefKind) -> bool) -> Result<RefInfo, RefError> {
        let all = self.list_all()?;
        Ok(select(&all, sel, accept)?.clone())
    }

    /// True when a writer holds the lease of the branch `info` now (a mount).
    /// A tag or a pin has no writer.
    pub fn is_leased(&self, info: &RefInfo) -> bool {
        matches!(info.kind, RefKind::Branch | RefKind::Temp) && self.store.branch_leased(&info.engine_name).unwrap_or(false)
    }

    /// The writer that holds the lease of the branch `info` now (a mount, or an
    /// offline command). `None` for a tag or a pin, for a branch with no lease,
    /// and for a branch that cannot be read. The lease is not proved alive: a
    /// dead writer shows until an open or the collector ends its lease.
    pub fn writer(&self, info: &RefInfo) -> Option<storage_engine::WriterId> {
        if !matches!(info.kind, RefKind::Branch | RefKind::Temp) {
            return None;
        }
        self.store.branch_writer(&info.engine_name).ok().flatten()
    }

    /// Ends the leases of the branches among `infos` whose writers are dead
    /// (the rule of the open of a branch, see `BranchLog::end_dead_leases`; one
    /// watch serves all of them). True for each ref that has no writer after the
    /// call: a tag, a pin, a branch with no lease, and a branch whose lease was
    /// ended. False: a writer holds it, or no proof says that it is dead. With
    /// no journal home, a lease counts as live: true only when there is none.
    pub fn end_dead(&self, infos: &[&RefInfo]) -> Result<Vec<bool>, RefError> {
        self.end_leases(infos, true)
    }

    /// [`RefMap::end_dead`] with row 1 only (the rule of the collector): a
    /// lease of another boot stays, with no watch (`BranchLog::end_dead_leases_now`).
    pub fn end_dead_now(&self, infos: &[&RefInfo]) -> Result<Vec<bool>, RefError> {
        self.end_leases(infos, false)
    }

    fn end_leases(&self, infos: &[&RefInfo], watch: bool) -> Result<Vec<bool>, RefError> {
        let mut out = vec![true; infos.len()];
        let branches: Vec<usize> = (0..infos.len()).filter(|n| matches!(infos[*n].kind, RefKind::Branch | RefKind::Temp)).collect();
        let Some(home) = &self.lease_home else {
            for n in branches {
                out[n] = !self.is_leased(infos[n]);
            }
            return Ok(out);
        };
        let names: Vec<&str> = branches.iter().map(|n| infos[*n].engine_name.as_str()).collect();
        let ended = match watch {
            true => BranchLog::end_dead_leases(&self.store, &names, &**home, Some(self.node_id), self.on_wait.clone()),
            false => BranchLog::end_dead_leases_now(&self.store, &names, &**home, Some(self.node_id)),
        }
        .map_err(|e| RefError::Failed(e.to_string()))?;
        for (n, done) in branches.into_iter().zip(ended) {
            out[n] = done;
        }
        Ok(out)
    }

    fn get(&self, kind: RefKind, engine_name: &str) -> Result<RefInfo, RefError> {
        self.info(matches!(kind, RefKind::Branch | RefKind::Temp), engine_name)?
            .ok_or_else(|| RefError::Failed(format!("the ref {engine_name} was made, and cannot be read")))
    }

    /// A reader of the commit that `info` names, with a hold: the collector
    /// keeps the commit while the reader lives, also when the ref is deleted.
    /// The caller closes it after the call that needs the hold has returned.
    fn hold(&self, info: &RefInfo) -> Result<Reader, RefError> {
        match info.kind {
            RefKind::Branch | RefKind::Temp => Reader::open_branch(&self.store, &info.engine_name, true),
            RefKind::Tag | RefKind::Pin => Reader::open_tag(&self.store, &info.engine_name, true),
        }
        .map_err(|e| RefError::Failed(format!("the ref {}: {e}", info.engine_name)))
    }

    /// A read-only front over the commit that `info` names, with a hold. The
    /// caller closes it (`ChunkStore::close`).
    pub fn open_front(&self, info: &RefInfo) -> Result<Arc<ChunkStore>, RefError> {
        let reader = self.hold(info)?;
        let cs = ChunkStore::on_reader(self.store.clone(), reader, chunk_store::Options { read_only: true, ..self.opts.clone() })
            .map_err(|e| RefError::Failed(e.to_string()))?;
        Ok(Arc::new(cs))
    }

    /// Makes a branch with an empty root directory and no parent. `name` is the
    /// engine name (else the ID text). The branch exists with its commit when
    /// this returns; a name that is taken (also a deleted one, until the
    /// collector frees it) is `NameTaken`, and nothing is made.
    pub fn create_branch(&self, name: Option<&str>, user: BTreeMap<String, String>, expires: Option<u64>, fresh: Fresh) -> Result<RefInfo, RefError> {
        let props = self.new_props(RefKind::Branch, name, user, expires, None, fresh)?;
        let engine_name = engine_name_of(&props);
        self.make_branch(&engine_name, &props)?;
        self.get(RefKind::Branch, &engine_name)
    }

    /// Makes a temporary branch `tmp/<uuid>` with an empty root directory, for a
    /// store that needs a temporary branch with no commit to start from. A mount
    /// of a commit uses [`RefMap::fork_temp`].
    pub fn create_temp(&self, expires: Option<u64>, fresh: Fresh) -> Result<RefInfo, RefError> {
        let props = self.new_props(RefKind::Temp, None, BTreeMap::new(), expires, None, fresh)?;
        let engine_name = format!("tmp/{}", props.id);
        self.make_branch(&engine_name, &props)?;
        self.get(RefKind::Temp, &engine_name)
    }

    /// Makes a temporary branch `tmp/<uuid>` whose first commit is `commit`, a
    /// commit of the history of `from`. No object is copied (`adopt_commit`).
    /// The head of `from` is held, so its packs stay until the new name has
    /// them. An older commit has no hold: a writer of the new ref pins each
    /// object of its closure (`adopt_older`); a commit that is not whole is
    /// refused. `from` is the parent of the new ref; `expires` is its end time
    /// in Unix seconds (the expiry pass removes it then, unless a mount holds it).
    pub fn fork_temp(&self, commit: ObjectKey, from: &RefInfo, expires: Option<u64>, fresh: Fresh) -> Result<RefInfo, RefError> {
        let props = self.new_props(RefKind::Temp, None, BTreeMap::new(), expires, Some(from.id), fresh)?;
        let engine_name = format!("tmp/{}", props.id);
        self.adopt_commit(from, commit, true, false, &engine_name, &props)?;
        self.get(RefKind::Temp, &engine_name)
    }

    fn new_props(&self, kind: RefKind, name: Option<&str>, user: BTreeMap<String, String>, expires: Option<u64>, parent: Option<RefId>, fresh: Fresh) -> Result<Props, RefError> {
        if let Some(n) = name {
            check_user_name(n)?;
        }
        let props = Props { id: fresh.id(), kind, name: name.map(str::to_owned), created_at: fresh.secs(), expires, parent, user };
        props.validate()?;
        Ok(props)
    }

    /// The new branch `engine_name` with one commit of an empty tree.
    fn make_branch(&self, engine_name: &str, props: &Props) -> Result<(), RefError> {
        let note = props.encode()?;
        let writer = Writer::open_branch_new(&self.store, engine_name, &mut |_, _| Ok(())).map_err(|e| engine_err(e, engine_name))?;
        let cs = Arc::new(ChunkStore::on_branch(self.store.clone(), writer, self.opts.clone()).map_err(|e| RefError::Failed(e.to_string()))?);
        let made = self.empty_commit(&cs, &note);
        let closed = cs.close().map_err(|e| RefError::Failed(format!("closing the new branch {engine_name} failed: {e}")));
        match made.and(closed) {
            Ok(()) => Ok(()),
            Err(e) => {
                // A branch with no commit would keep the name: free the lease
                // and delete it (the name is free again after the grace time).
                let _ = self.store.delete_branch(engine_name);
                Err(e)
            }
        }
    }

    fn empty_commit(&self, cs: &Arc<ChunkStore>, note: &[u8]) -> Result<(), RefError> {
        let io = Arc::new(Mutex::new(StoreIo::new(&self.dir, Arc::clone(cs)).with_tree_salt(self.salt)));
        let meta = DictMetadataStore::new(io);
        meta.attach_refs(RefsInit { node_id: self.node_id, head: None, note: note.to_vec() });
        let key = meta.commit_head().map_err(|e| RefError::Failed(format!("the commit of the empty tree failed: {e}")))?;
        cs.commit_plain(ObjectId(key.0), K_COMMIT, note).map_err(|e| RefError::Failed(format!("the first commit of the new branch failed: {e}")))?;
        Ok(())
    }

    /// Makes a branch (or, with `kind` `Tag`, a tag) at the last commit of
    /// `src`, with `src` as its parent. No object is copied: the new name
    /// takes the packs of the commit that a hold of the source keeps.
    ///
    /// A tag gets a snapshot metadata object, as each tag does (#525); a
    /// branch stays plain. A tag name that a tag of the same tree has already
    /// is a success, and gives that tag (D-6, see [`RefMap::same_tree_tag`]).
    pub fn clone_ref(&self, src: &RefInfo, kind: RefKind, name: Option<&str>, fresh: Fresh) -> Result<RefInfo, RefError> {
        if !matches!(kind, RefKind::Branch | RefKind::Tag) {
            return Err(RefError::Failed("a clone is a branch or a tag".into()));
        }
        let props = self.new_props(kind, name, BTreeMap::new(), None, Some(src.id), fresh)?;
        let engine_name = engine_name_of(&props);
        let reader = self.hold(src)?;
        let root = reader.commit().root;
        let made = props.encode().map_err(RefError::from).and_then(|note| {
            let branch = kind == RefKind::Branch;
            let adopt = || self.adopt(&reader, root, reader.commit().kind, branch, !branch, &engine_name, &note);
            match branch {
                true => adopt().map(|()| None),
                false => {
                    let tree = tree_of(&reader, &ObjectKey(root.0))?;
                    self.same_or_new(&engine_name, &tree, adopt)
                }
            }
        });
        let _ = reader.close();
        match made? {
            Some(existing) => Ok(existing),
            None => self.get(kind, &engine_name),
        }
    }

    /// D-6 (Phase 49): a tag name that is taken is a success when it is the
    /// name of a live tag whose commit has the tree `tree`: then this gives
    /// that tag. `None` when the name is free, is of a deleted tag (also in
    /// its grace time, when the name stays taken), is of a ref of another
    /// kind, or names a commit of another tree. It reads the commit object of
    /// the tag only, with no walk of its tree.
    pub fn same_tree_tag(&self, engine_name: &str, tree: &ObjectKey) -> Result<Option<RefInfo>, RefError> {
        match self.taken_tag(engine_name, tree)? {
            Taken::Same(info) => Ok(Some(*info)),
            Taken::Free | Taken::Other => Ok(None),
        }
    }

    /// #621: the live root that has the tree `tree`, which an unnamed seed
    /// gives instead of a new tag. Such a root is what a seed makes: a tag,
    /// or a branch whose last commit has a snapshot object (a seed made it),
    /// and its note reads. A deleted ref is not listed. A pin or a temporary
    /// branch does not count: it is no published snapshot, and the expiry
    /// pass deletes it at its end time. A branch that a writer holds now (a
    /// mount) does not count: the writer can change its tree at any time.
    /// With `view`, the commit must also link a view whose root is `view`.
    ///
    /// The order is fixed: the tags first (a tag never changes), then the
    /// branches, each kind from the lowest ID (the oldest). It reads the
    /// commit object of each root in that order until one matches, with no
    /// walk of a tree. A root whose commit does not read (deleted or moved
    /// during the look) is passed over: then a new tag is made.
    pub fn same_tree_root(&self, tree: &ObjectKey, view: Option<&ObjectKey>) -> Result<Option<RefInfo>, RefError> {
        self.first_of_tree(&[RefKind::Tag, RefKind::Branch], tree, view)
    }

    /// #623: the oldest live tag whose commit has the tree `tree` (its view
    /// is not compared): the tag that the note of a new tag of that tree
    /// names. The same look as [`RefMap::same_tree_root`], for tags only:
    /// from the lowest ID, one commit-object read per tag until one matches,
    /// no walk of a tree; a damaged tag, or a tag whose commit does not read,
    /// is passed over.
    pub fn oldest_tag_of_tree(&self, tree: &ObjectKey) -> Result<Option<RefInfo>, RefError> {
        self.first_of_tree(&[RefKind::Tag], tree, None)
    }

    /// The first live root of the kinds `kinds` (in that order, each from the
    /// lowest ID) whose commit has the tree `tree`, and with `view` a view of
    /// the root `view` (see [`RefMap::same_tree_root`]).
    fn first_of_tree(&self, kinds: &[RefKind], tree: &ObjectKey, view: Option<&ObjectKey>) -> Result<Option<RefInfo>, RefError> {
        for &kind in kinds {
            let branch = kind == RefKind::Branch;
            for info in self.list(&[kind])? {
                if info.damaged.is_some() || (branch && (info.head.snap.is_none() || self.is_leased(&info))) {
                    continue;
                }
                let reader = match branch {
                    true => Reader::open_branch(&self.store, &info.engine_name, false),
                    false => Reader::open_tag(&self.store, &info.engine_name, false),
                };
                let Ok(reader) = reader else {
                    continue;
                };
                let theirs = commit_of(&reader, &ObjectKey(reader.commit().root.0));
                let _ = reader.close();
                let Ok(theirs) = theirs else {
                    continue;
                };
                if theirs.tree == *tree && view.is_none_or(|v| theirs.view.as_ref().is_some_and(|w| w.root == *v)) {
                    return Ok(Some(info));
                }
            }
        }
        Ok(None)
    }

    /// What holds the tag name `engine_name` now (#623). `Free`: the tag
    /// space has no record of the name. `Tag`: a live tag
    /// whose note and commit object read, with that commit object (its tree
    /// and view). `Taken`: every other holder: a deleted tag whose name the
    /// collector has not freed yet (its grace time), a `pin/` name, or a tag
    /// that was deleted during the look. A tag whose note does not read (or
    /// names another kind), or whose commit object is missing, damaged or no
    /// commit, is a `Failed` error that names the tag (damage of the store,
    /// not a taken name), and so is a backend error. It reads the commit object of the tag only,
    /// with no walk of its tree, and takes no hold. A `sys/` name is `Free` here: it is no ref, and
    /// [`check_user_name`] refuses it before a caller gets here.
    pub fn look_tag(&self, engine_name: &str) -> Result<TagLook, RefError> {
        let Some(info) = self.info(false, engine_name)? else {
            // A deleted tag in its grace time holds its name: a publish of
            // the name would fail after the build.
            let held = kind_of(false, engine_name).is_some() && self.store.name_held(engine_name).map_err(|e| engine_err(e, engine_name))?;
            return Ok(if held { TagLook::Taken } else { TagLook::Free });
        };
        if info.kind != RefKind::Tag {
            return Ok(TagLook::Taken);
        }
        // A note that does not read is damage of the store too.
        if let Some(why) = &info.damaged {
            return Err(RefError::Failed(format!("the tag {engine_name}: its note does not read: {why}")));
        }
        let reader = match Reader::open_tag(&self.store, engine_name, false) {
            Ok(r) => r,
            // It was deleted after the look: the name stays taken.
            Err(storage_engine::Error::NotFound) => return Ok(TagLook::Taken),
            Err(e) => return Err(RefError::Failed(format!("the tag {engine_name}: {e}"))),
        };
        let key = info.commit_key();
        let got = reader.get(&ObjectId(key.0));
        let _ = reader.close();
        // A commit object that is missing, damaged or no commit is damage of
        // the store: an error that names the tag, not a taken name.
        let bytes = got.map_err(|e| RefError::Failed(format!("the tag {engine_name}: its commit {} cannot be read: {e}", key.to_hex())))?;
        let commit = crate::commit::Commit::decode(&bytes)
            .map_err(|e| RefError::Failed(format!("the tag {engine_name}: the object {} is not a commit: {e}", key.to_hex())))?;
        Ok(TagLook::Tag(Box::new(info), Box::new(commit)))
    }

    /// What the live tag `engine_name` is to a new tag of the tree `tree`:
    /// [`RefMap::look_tag`], with the tree of the tag compared.
    fn taken_tag(&self, engine_name: &str, tree: &ObjectKey) -> Result<Taken, RefError> {
        Ok(match self.look_tag(engine_name)? {
            TagLook::Free => Taken::Free,
            TagLook::Tag(info, commit) if commit.tree == *tree => Taken::Same(info),
            TagLook::Tag(..) | TagLook::Taken => Taken::Other,
        })
    }

    /// The D-6 rule around `make`, which makes the tag `engine_name` of the
    /// tree `tree`. A live tag of the name is looked at first, so nothing is
    /// built for a taken name: the same tree gives that tag, another tree is
    /// `NameTaken`. A tag that `make` finds taken (made meanwhile) gets the
    /// same look. `None`: `make` made the tag.
    fn same_or_new(&self, engine_name: &str, tree: &ObjectKey, make: impl FnOnce() -> Result<(), RefError>) -> Result<Option<RefInfo>, RefError> {
        match self.taken_tag(engine_name, tree)? {
            Taken::Same(info) => return Ok(Some(*info)),
            Taken::Other => return Err(RefError::NameTaken(engine_name.to_owned())),
            Taken::Free => {}
        }
        match make() {
            Ok(()) => Ok(None),
            Err(RefError::NameTaken(n)) => match self.taken_tag(engine_name, tree)? {
                Taken::Same(info) => Ok(Some(*info)),
                Taken::Free | Taken::Other => Err(RefError::NameTaken(n)),
            },
            Err(e) => Err(e),
        }
    }

    /// Makes a pin (`pin/<uuid>`) at the commit `commit`, which the history of
    /// `from` holds (the head of `from`, or an older commit of it). `expires`
    /// is the end time in Unix seconds.
    pub fn pin(&self, commit: ObjectKey, from: &RefInfo, name: Option<&str>, expires: Option<u64>, fresh: Fresh) -> Result<RefInfo, RefError> {
        let props = self.new_props(RefKind::Pin, name, BTreeMap::new(), expires, Some(from.id), fresh)?;
        let engine_name = format!("pin/{}", props.id);
        self.adopt_commit(from, commit, false, false, &engine_name, &props)?;
        self.get(RefKind::Pin, &engine_name)
    }

    /// Makes a tag at the commit `commit` of the history of `from`. `name` is
    /// the engine name (`None`: the text of the ID). The tag commit gets a
    /// snapshot metadata object (D-16: a tag is a published snapshot; a pin
    /// is not).
    ///
    /// D-6 (Phase 49): a name that a live tag of the same tree has is a
    /// success, and gives that tag (its ID is not the one of `fresh`); a name
    /// of another tree, or of a deleted tag in its grace time, is
    /// `NameTaken`. Nothing is made for a taken name.
    pub fn tag(&self, name: Option<&str>, commit: ObjectKey, from: &RefInfo, fresh: Fresh) -> Result<RefInfo, RefError> {
        let props = self.new_props(RefKind::Tag, name, BTreeMap::new(), None, Some(from.id), fresh)?;
        let engine_name = engine_name_of(&props);
        match self.adopt_commit(from, commit, false, true, &engine_name, &props)? {
            Some(existing) => Ok(existing),
            None => self.get(RefKind::Tag, &engine_name),
        }
    }

    /// Checks that `commit` reads from a hold of `from` and that the root
    /// record of its tree is there, then makes the name. `snapshot`: a tag
    /// with a snapshot metadata object.
    ///
    /// A tag with a snapshot object (`snapshot`) has the D-6 rule of
    /// [`RefMap::tag`]: `Some` is the live tag of the same tree that has the
    /// name already, and nothing is made.
    #[allow(clippy::too_many_arguments, reason = "the ref, the commit and what the engine makes of it")]
    fn adopt_commit(&self, from: &RefInfo, commit: ObjectKey, branch: bool, snapshot: bool, engine_name: &str, props: &Props) -> Result<Option<RefInfo>, RefError> {
        let reader = self.hold(from)?;
        let checked = (|| {
            let bytes = reader
                .get(&ObjectId(commit.0))
                .map_err(|e| RefError::Failed(format!("the commit {} is not in the history of {} that the store still holds: {e}", commit.to_hex(), from.engine_name)))?;
            let c = crate::commit::Commit::decode(&bytes).map_err(|e| RefError::Failed(format!("the object {} is not a commit: {e}", commit.to_hex())))?;
            reader.get(&ObjectId(c.tree.0)).map_err(|e| RefError::Failed(format!("the tree of the commit {} cannot be read: {e}", commit.to_hex())))?;
            Ok::<_, RefError>(c)
        })();
        let note = props.encode();
        let made = checked.and_then(|c| {
            let note = note?;
            let make = || {
                // The head of the source is held whole by the engine (B17).
                if commit == from.commit_key() {
                    return self.adopt(&reader, ObjectId(commit.0), K_COMMIT, branch, snapshot, engine_name, &note);
                }
                self.adopt_older(from, commit, &c.tree, branch, snapshot, engine_name, &note)
            };
            match !branch && snapshot {
                true => self.same_or_new(engine_name, &c.tree, make),
                false => make().map(|()| None),
            }
        });
        let _ = reader.close();
        made
    }

    /// The engine step of a pin, a tag or a temporary branch of an older commit
    /// of the history of `from` (not its head).
    ///
    /// No hold keeps an older commit: the collector seeds only the root of a
    /// held commit, and parents are weak links. So the objects that only the
    /// older commit reaches are dead to a collector round, and a round that
    /// read the roots and the leases before the new name is there could delete
    /// them after a check (WR-03 of the Phase 41 review). Here a writer of the
    /// new ref pins each object of the closure of the commit (a closure walk,
    /// one path of nodes at a time, through a hold of `from`): a pin is a hit
    /// of the writer, so each round keeps its pack (the writer answers with it),
    /// and a pack that a round has condemned or doomed already gives no hit.
    /// Then the writer publishes the tag, or makes the first commit of the new
    /// branch, with the packs of its hits. A commit that is not whole, or whose
    /// packs a round is taking away, is refused, and nothing is made.
    #[allow(clippy::too_many_arguments, reason = "the ref, the commit and what the engine makes of it")]
    fn adopt_older(&self, from: &RefInfo, commit: ObjectKey, tree: &ObjectKey, branch: bool, snapshot: bool, engine_name: &str, note: &[u8]) -> Result<(), RefError> {
        let front = self.open_front(from)?;
        let w = match branch {
            true => Writer::open_branch_new(&self.store, engine_name, &mut |_, _| Ok(())).map_err(|e| engine_err(e, engine_name)),
            false => Writer::open(&self.store).map_err(|e| RefError::Failed(e.to_string())),
        };
        let w = match w {
            Ok(w) => w,
            Err(e) => {
                let _ = front.close();
                return Err(e);
            }
        };
        // The same rule as the renew loop of a mount: half of `renew`, so that
        // the record changes in each watch of `renew + poll` also when a renewal
        // is late (WR-01). The time is the clock of the store.
        let every = self.store.t.renew_every();
        let clock = Arc::clone(&self.store.clock);
        let mut renewed = clock.now();
        let kept = crate::closure::keep_closure(&front, &commit, tree, &mut |id| {
            // A long walk answers the rounds of the collector and keeps the lease.
            if clock.now().saturating_sub(renewed) >= every {
                w.renew().map_err(chunk_store::engine::map_err)?;
                renewed = clock.now();
            }
            match w.pin(id) {
                Ok(()) => Ok(true),
                Err(storage_engine::Error::Missing(_)) => Ok(false),
                Err(e) => Err(chunk_store::engine::map_err(e)),
            }
        })
        .map_err(|e| RefError::Failed(format!("the commit {} is not whole in the store: {e}", commit.to_hex())));
        let _ = front.close();
        let root = ObjectId(commit.0);
        let made = kept.and_then(|()| {
            let done = match (branch, snapshot) {
                (true, _) => w.commit(root, K_COMMIT, note),
                (false, true) => w.publish_with_snapshot(engine_name, root, K_COMMIT, note, &SliceRefs),
                (false, false) => w.publish(engine_name, root, K_COMMIT, note),
            };
            done.map(drop).map_err(|e| engine_err(e, engine_name))
        });
        let closed = w.close().map_err(|e| RefError::Failed(format!("closing the writer of {engine_name} failed: {e}")));
        if branch && made.is_err() {
            // A branch with no commit would keep the name: delete it (the name
            // is free again after the grace time).
            let _ = self.store.delete_branch(engine_name);
        }
        made.and(closed)
    }

    /// The engine step of a clone, a pin and a tag: a branch from a held
    /// reader (`branch`), or a tag (with a snapshot object for `snapshot`).
    /// `reader` must stay open until it returns.
    #[allow(clippy::too_many_arguments, reason = "the source, the commit and what the engine makes of it")]
    fn adopt(&self, reader: &Reader, root: ObjectId, kind: u8, branch: bool, snapshot: bool, engine_name: &str, note: &[u8]) -> Result<(), RefError> {
        if kind != K_COMMIT {
            return Err(RefError::Failed(format!("the root of the commit has the kind {kind}, not {K_COMMIT}")));
        }
        if branch {
            let take = Take::plain();
            let w = Writer::open_branch_from(&self.store, engine_name, reader, root, kind, note, &mut |_, _| Ok(()), &take).map_err(|e| engine_err(e, engine_name))?;
            w.close().map_err(|e| RefError::Failed(format!("closing the new branch {engine_name} failed: {e}")))
        } else {
            let w = Writer::open_bare(&self.store).map_err(|e| RefError::Failed(e.to_string()))?;
            let made = match snapshot {
                true => w.publish_from_with_snapshot(engine_name, reader, root, kind, note, &SliceRefs),
                false => w.publish_from(engine_name, reader, root, kind, note),
            };
            let made = made.map(|_| ()).map_err(|e| engine_err(e, engine_name));
            let closed = w.close().map_err(|e| RefError::Failed(format!("closing the tag writer failed: {e}")));
            made.and(closed)
        }
    }

    /// A copier of refs into this map from another store (`slicefs rehash`).
    /// `holder` is the engine name of a branch of this store whose last commit
    /// holds every object that the copied refs name: the copied refs take its
    /// packs. The copier holds that commit until [`RefCopy::close`].
    pub fn copier(&self, holder: &str) -> Result<RefCopy<'_>, RefError> {
        let reader = Reader::open_branch(&self.store, holder, true).map_err(|e| RefError::Failed(format!("the branch {holder}: {e}")))?;
        Ok(RefCopy { map: self, reader })
    }

    /// Deletes a ref. A branch that a writer holds is `Busy`; the lease of a
    /// dead writer is ended first ([`RefMap::end_dead`]), when the map has a
    /// journal home. The name stays taken until a collector run frees it after
    /// its grace time.
    pub fn delete(&self, info: &RefInfo) -> Result<(), RefError> {
        if self.lease_home.is_some() && matches!(info.kind, RefKind::Branch | RefKind::Temp) {
            // A failure or a false leaves the lease: the delete then says Busy.
            let _ = self.end_dead(&[info]);
        }
        match info.kind {
            RefKind::Branch | RefKind::Temp => self.store.delete_branch(&info.engine_name),
            RefKind::Tag | RefKind::Pin => self.store.delete_tag(&info.engine_name),
        }
        .map_err(|e| engine_err(e, &info.engine_name))
    }

    /// The first-parent chain of the commit that `info` names, newest first,
    /// handed to `f` one commit at a time (the memory does not depend on the
    /// length). `f` returns `true` to go on and `false` to stop. A parent that
    /// is gone ends the chain with `LogItem::Gone`; the commit that the ref
    /// names must be there, else it is an error.
    pub fn log(&self, info: &RefInfo, f: &mut dyn FnMut(LogItem) -> Result<bool, RefError>) -> Result<(), RefError> {
        let cs = self.open_front(info)?;
        let walked = (|| {
            let mut reader = NodeReader(Arc::clone(&cs));
            let mut key = info.commit_key();
            let mut first = true;
            loop {
                if !cs.contains(&ObjectId(key.0)) {
                    if first {
                        return Err(RefError::Failed(format!("the commit {} of {} is not in the store; run slicefs scrub", key.to_hex(), info.engine_name)));
                    }
                    return f(LogItem::Gone(key)).map(drop);
                }
                match crate::commit::read_commit(&mut reader, &key) {
                    Ok(c) => {
                        let next = c.parents.first().copied();
                        if !f(LogItem::Commit(key, c))? {
                            return Ok(());
                        }
                        match next {
                            Some(p) => key = p,
                            None => return Ok(()),
                        }
                        first = false;
                    }
                    Err(crate::commit::CommitError::Missing { .. }) if !first => return f(LogItem::Gone(key)).map(drop),
                    Err(e) => return Err(RefError::Failed(format!("the commit {} is in the store but does not read: {e}", key.to_hex()))),
                }
            }
        })();
        let _ = cs.close();
        walked
    }
}

/// The result of one [`RefCopy::copy`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Copied {
    /// The ref was made.
    Made,
    /// The name was there, with this commit and these properties (an earlier,
    /// unfinished run made it).
    Same,
    /// The name is there with another commit or other properties: nothing was
    /// changed.
    Differs,
}

/// Copies refs of another store into a [`RefMap`], with their names and
/// properties as they are (see [`RefMap::copier`]).
pub struct RefCopy<'a> {
    map: &'a RefMap,
    reader: Reader,
}

impl RefCopy<'_> {
    /// Makes the ref `src` of the other store here: the same engine name, the
    /// note of `src` as it is (it holds no object key), at the commit object
    /// `commit` (the copy of the commit of `src`). A branch, a tag or a pin is
    /// copied; a temporary branch is not a kept ref. A tag gets a new snapshot
    /// object, made from the objects of this store (D-06: no key of the hash
    /// of the source stays); a branch and a pin get none. A name that is there
    /// is not changed: it is [`Copied::Same`] or [`Copied::Differs`].
    pub fn copy(&self, src: &RefInfo, commit: ObjectKey) -> Result<Copied, RefError> {
        let branch = match src.kind {
            RefKind::Branch => true,
            RefKind::Tag | RefKind::Pin => false,
            RefKind::Temp => return Err(RefError::Failed(format!("{} is a temporary branch: it is not copied", src.engine_name))),
        };
        if let Some(there) = self.map.info(branch, &src.engine_name)? {
            let same = there.commit_key() == commit && there.head.note == src.head.note;
            return Ok(if same { Copied::Same } else { Copied::Differs });
        }
        let snapshot = src.kind == RefKind::Tag;
        self.map.adopt(&self.reader, ObjectId(commit.0), K_COMMIT, branch, snapshot, &src.engine_name, &src.head.note)?;
        Ok(Copied::Made)
    }

    /// Lets go of the held commit.
    pub fn close(self) -> Result<(), RefError> {
        self.reader.close().map_err(|e| RefError::Failed(format!("closing the held commit failed: {e}")))
    }
}

/// The engine name of a new branch or tag: its name, else the text of its ID.
fn engine_name_of(props: &Props) -> String {
    props.name.clone().unwrap_or_else(|| props.id.to_string())
}

/// What holds a tag name ([`RefMap::look_tag`]).
#[derive(Debug)]
pub enum TagLook {
    /// The tag space has no record of the name.
    Free,
    /// A live tag, with its decoded commit object (tree and view).
    Tag(Box<RefInfo>, Box<crate::commit::Commit>),
    /// Any other holder: a deleted tag in its grace time, a `pin/` name, or
    /// a tag deleted during the look.
    Taken,
}

/// What the live tag of a name is to a new tag of a tree (D-6).
enum Taken {
    /// The tag space has no record of the name.
    Free,
    /// A live tag of the same tree.
    Same(Box<RefInfo>),
    /// A ref of another kind or of another tree.
    Other,
}

/// The tree of the commit object `commit`, read through `reader`.
fn tree_of(reader: &Reader, commit: &ObjectKey) -> Result<ObjectKey, RefError> {
    Ok(commit_of(reader, commit)?.tree)
}

/// The commit object `commit`, read through `reader`.
fn commit_of(reader: &Reader, commit: &ObjectKey) -> Result<crate::commit::Commit, RefError> {
    let bytes = reader.get(&ObjectId(commit.0)).map_err(|e| RefError::Failed(format!("the commit {} cannot be read: {e}", commit.to_hex())))?;
    crate::commit::Commit::decode(&bytes).map_err(|e| RefError::Failed(format!("the object {} is not a commit: {e}", commit.to_hex())))
}

/// The properties of a ref whose note does not read: the ID that its name
/// gives, and the name of a branch or a tag.
fn fallback(kind: RefKind, engine_name: &str) -> Props {
    let bare = engine_name.strip_prefix("pin/").or_else(|| engine_name.strip_prefix("tmp/")).unwrap_or(engine_name);
    let id = RefId::parse(bare);
    let mut p = Props::new(id.unwrap_or(RefId::NIL), kind, 0);
    if id.is_none() && matches!(kind, RefKind::Branch | RefKind::Tag) {
        p.name = Some(engine_name.to_owned()).filter(|n| n.len() <= MAX_NAME);
    }
    p
}

impl fmt::Debug for RefMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RefMap").field("dir", &self.dir).finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(n: u8) -> Props {
        let mut p = Props::new(RefId([n; 16]), RefKind::Branch, 1_700_000_000 + u64::from(n));
        p.name = Some(format!("name {n} ✓"));
        p.expires = Some(1_800_000_000);
        p.parent = Some(RefId([n.wrapping_add(1); 16]));
        p.user = (0..3).map(|i| (format!("k{i}"), format!("value {i} ✓"))).collect();
        p
    }

    fn info(n: u8, kind: RefKind, name: Option<&str>) -> RefInfo {
        let mut p = Props::new(RefId([n; 16]), kind, 1);
        p.name = name.map(str::to_owned);
        let head = Commit { mark: 0, number: 1, root: ObjectId([0; slicefs_traits::key::KEY_BYTES]), kind: K_COMMIT, note: Vec::new(), cover: None, snap: None, list: None };
        RefInfo { kind, engine_name: name.unwrap_or("x").to_owned(), id: p.id, props: p, head, damaged: None }
    }

    #[test]
    fn a_note_round_trips_with_and_without_each_field() {
        let full = props(3);
        assert_eq!(Props::decode(&full.encode().unwrap()).unwrap(), full);
        let bare = Props::new(RefId([9; 16]), RefKind::Pin, 5);
        assert_eq!(Props::decode(&bare.encode().unwrap()).unwrap(), bare);
        for kind in [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp] {
            let p = Props { kind, ..props(4) };
            assert_eq!(Props::decode(&p.encode().unwrap()).unwrap(), p);
        }
        let most = Props { user: (0..MAX_PROPS).map(|i| (format!("k{i:03}"), "v".repeat(100))).collect(), ..props(5) };
        assert_eq!(Props::decode(&most.encode().unwrap()).unwrap(), most);
    }

    #[test]
    fn a_note_over_a_limit_is_refused_on_write() {
        let too_many = Props { user: (0..=MAX_PROPS).map(|i| (format!("k{i:03}"), String::new())).collect(), ..props(1) };
        assert!(too_many.encode().is_err());
        let long_key = Props { user: [("k".repeat(MAX_PROP_KEY + 1), String::new())].into(), ..props(1) };
        assert!(long_key.encode().is_err());
        let long_value = Props { user: [("k".to_owned(), "v".repeat(MAX_PROP_VALUE + 1))].into(), ..props(1) };
        assert!(long_value.encode().is_err());
        let empty_key = Props { user: [(String::new(), "v".into())].into(), ..props(1) };
        assert!(empty_key.encode().is_err());
        // Each value is within its limit, and the whole is over the cap.
        let big = Props { user: (0..MAX_PROPS).map(|i| (format!("k{i:03}"), "v".repeat(MAX_PROP_VALUE))).collect(), ..props(1) };
        assert!(big.encode().unwrap_err().to_string().contains("the most is"));
    }

    #[test]
    fn a_bad_note_is_an_error_and_never_a_panic() {
        let good = props(2).encode().unwrap();
        for n in 0..good.len() {
            assert!(Props::decode(&good[..n]).is_err(), "short {n}");
        }
        let mut long = good.clone();
        long.push(0);
        assert!(Props::decode(&long).is_err(), "a trailing byte");
        let mut bad_version = good.clone();
        bad_version[0] = 9;
        assert!(Props::decode(&bad_version).is_err());
        let mut bad_kind = good.clone();
        bad_kind[17] = 9;
        assert!(Props::decode(&bad_kind).is_err());
        let mut bad_flag = good.clone();
        bad_flag[18] = 0x80;
        assert!(Props::decode(&bad_flag).is_err());
        assert!(Props::decode(&vec![0; MAX_NOTE + 1]).is_err());
        // Any one byte changed gives a value or an error.
        for at in 0..good.len() {
            for v in [0u8, 1, 0xff] {
                let mut b = good.clone();
                b[at] = v;
                let _ = Props::decode(&b);
            }
        }
        // Properties in the wrong order, and a count over the cap.
        let mut order = Props::new(RefId([1; 16]), RefKind::Tag, 1).encode().unwrap();
        let at = order.len() - 2;
        order[at..].copy_from_slice(&2u16.to_le_bytes());
        for (k, v) in [("b", "1"), ("a", "2")] {
            order.push(k.len() as u8);
            order.extend_from_slice(k.as_bytes());
            order.extend_from_slice(&(v.len() as u16).to_le_bytes());
            order.extend_from_slice(v.as_bytes());
        }
        assert!(Props::decode(&order).is_err(), "keys out of order");
        let mut count = Props::new(RefId([1; 16]), RefKind::Tag, 1).encode().unwrap();
        let at = count.len() - 2;
        count[at..].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(Props::decode(&count).is_err(), "a count over the cap");
    }

    #[test]
    fn user_names_with_a_reserved_prefix_are_refused() {
        for name in ["pin/x", "tmp/x", "sys/format", "pin/", "sys/rehash-done"] {
            assert_eq!(check_user_name(name), Err(NameError::Reserved), "{name}");
        }
        assert!(NameError::Reserved.to_string().contains("the prefixes pin/, tmp/ and sys/ are reserved"));
        for ok in ["main", "feature/x", "pins", "tmpfile", "systems/a"] {
            assert_eq!(check_user_name(ok), Ok(()), "{ok}");
        }
        assert_eq!(check_user_name(""), Err(NameError::Empty));
    }

    #[test]
    fn the_kind_of_a_name_comes_from_its_space_and_prefix() {
        assert_eq!(kind_of(true, "main"), Some(RefKind::Branch));
        assert_eq!(kind_of(true, "tmp/a"), Some(RefKind::Temp));
        assert_eq!(kind_of(false, "v1"), Some(RefKind::Tag));
        assert_eq!(kind_of(false, "pin/a"), Some(RefKind::Pin));
        assert_eq!(kind_of(false, "sys/format"), None);
        assert_eq!(kind_of(true, "sys/x"), None);
    }

    #[test]
    fn a_selector_takes_a_full_id_a_name_or_a_prefix_in_that_order() {
        let refs = vec![info(0x10, RefKind::Branch, Some("main")), info(0x20, RefKind::Tag, Some("main")), info(0x30, RefKind::Pin, None), info(0x31, RefKind::Pin, None)];
        let any = |_| true;
        assert_eq!(select(&refs, &refs[2].id.to_string(), any).unwrap().id, refs[2].id);
        assert!(matches!(select(&refs, &RefId([7; 16]).to_string(), any), Err(SelectorError::NotFound { .. })));
        assert!(matches!(select(&refs, "main", any), Err(SelectorError::Ambiguous { .. })));
        assert_eq!(select(&refs, "main", |k| k == RefKind::Tag).unwrap().id, refs[1].id);
        assert!(matches!(select(&refs, "main", |k| k == RefKind::Pin), Err(SelectorError::WrongKind { .. })));
        assert!(matches!(select(&refs, "abc", any), Err(SelectorError::TooShort { .. })));
        assert!(matches!(select(&refs, "zzzzzzz", any), Err(SelectorError::NotFound { .. })));
        assert_eq!(select(&refs, "10101010", any).unwrap().id, refs[0].id);
        assert!(select(&refs, "30303030", any).is_ok());
        // A prefix that two refs share is ambiguous; the text lists them.
        let same = vec![info(0x40, RefKind::Pin, None), info(0x40, RefKind::Tag, Some("x"))];
        let e = select(&same, "404040", any).unwrap_err().to_string();
        assert!(e.contains("is ambiguous") && e.contains("pin") && e.contains("tag"), "{e}");
    }

    #[test]
    fn shown_prefixes_are_unique_at_least_six_and_never_a_name() {
        let mut refs: Vec<RefInfo> = (0u8..8).map(|n| info(n * 16, RefKind::Pin, None)).collect();
        refs.sort_by_key(|r| r.id);
        assert!(short_prefix_lens(&refs).iter().all(|&l| l == 6));
        // Two IDs that share 9 digits need 10.
        let mut a = RefId([0x55; 16]);
        let mut b = a;
        b.0[4] = 0x56;
        a.0[15] = 1;
        let near = vec![info(0, RefKind::Pin, None), info(0, RefKind::Pin, None)];
        let near: Vec<RefInfo> = near.into_iter().zip([a, b]).map(|(mut r, id)| { r.id = id; r.props.id = id; r }).collect();
        assert_eq!(short_prefix_lens(&near), vec![10, 10]);
        // A name that equals a prefix makes it longer.
        let hex = refs[0].id.hex();
        refs[1].props.name = Some(hex[..6].to_owned());
        assert_eq!(short_prefix_lens(&refs)[0], 7);
    }

    #[test]
    fn a_name_that_is_a_ref_id_is_refused() {
        let id = RefId::new_v7(1_700_000_000_000, [5; 10]);
        for text in [id.to_string(), id.hex()] {
            assert_eq!(check_user_name(&text), Err(NameError::LooksLikeId));
        }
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
    fn kind_names() {
        let names: Vec<_> = [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp].map(RefKind::name).to_vec();
        assert_eq!(names, ["branch", "tag", "pin", "temp"]);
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
