//! The store header: the text file `<store>/FORMAT`.
//!
//! The first line names the store format (`slicefs-store 10 ...`). Each
//! later line is one item: the store setting `node <hex>` (the random ID of
//! the store, 16 bytes, with the incompat flag `refs`), the store setting
//! `hash <name>` (the write
//! hash), the store setting `chunks <min> <avg> <max>` (the chunk profile,
//! with the ro_compat flag `chunk-profile`), the store setting
//! `boundary-salt <hex>` (the key of the boundary hash of the metadata
//! trees, with the ro_compat flag `boundary-salt`), or a feature flag `<class> <name> <release>`, where the class is
//! `compat`, `ro_compat` or `incompat` and the release is the lowest SliceFS
//! release that knows the flag (shown in messages, never compared).
//!
//! The open decision ([`decide`]) collects the flags first. The strongest
//! unknown flag decides: an unknown incompat flag refuses the store, an
//! unknown ro_compat flag gives read-only access (a write is refused), an
//! unknown compat flag changes nothing. A line of an unknown kind is
//! allowed only next to an unknown flag (it belongs to that feature).

use std::io::Read;
use std::path::Path;

use chunk_store::{ChunkProfile, ObjectHasher, DEFAULT_HASHER};

/// The header file in the store root.
pub const FORMAT_FILE: &str = "FORMAT";
/// The store format number that this build reads and writes.
pub const FORMAT_NUMBER: u32 = 10;
/// The first line that this build writes.
pub const FORMAT: &str = "slicefs-store 10 (engine store: header with feature flags, commits and refs)\n";
/// The largest header that [`read`] accepts, in bytes.
pub const MAX_HEADER: usize = 64 * 1024;
/// The ro_compat flag of a store with a non-default chunk profile (the
/// line `chunks <min> <avg> <max>`): an older build reads such a store, but
/// would write it with another profile.
pub const CHUNK_PROFILE_FLAG: &str = "chunk-profile";
/// The release word of the `chunk-profile` flag: the first release that
/// writes it. Tests use this constant, never its text.
pub const CHUNK_PROFILE_RELEASE: &str = "v2.3";
/// The incompat flag of a store that has, or had, objects with SHA-256 IDs
/// (tag 0x12): an older build cannot verify them, so it must not open the
/// store.
pub const HASH_SHA256_FLAG: &str = "hash-sha256";
/// The release word of the `hash-sha256` flag, as
/// [`CHUNK_PROFILE_RELEASE`]. Tests use this constant, never its text.
pub const HASH_SHA256_RELEASE: &str = "v2.3";
/// The ro_compat flag of a store with a boundary salt (the line
/// `boundary-salt <hex>`): a build that does not know the flag can read the
/// metadata trees (reading does not use the salt), but must not write them,
/// because it would cut them with another rule.
pub const BOUNDARY_SALT_FLAG: &str = "boundary-salt";
/// The release word of the `boundary-salt` flag: the first release that
/// writes it. Tests use this constant, never its text.
pub const BOUNDARY_SALT_RELEASE: &str = "v2.4";
/// The incompat flag of a store with a ref registry (the line `node <hex>`
/// goes with it): a build that does not know refs would not see them, and
/// its GC would free what they keep alive, so it must not open the store.
pub const REFS_FLAG: &str = "refs";
/// The release word of the `refs` flag: the first release that writes it.
/// Tests use this constant, never its text.
pub const REFS_RELEASE: &str = "v2.5";
/// The incompat flag of a store that keeps its objects in the engine spaces
/// (`pack/`, `name/`, `branch/` and the others), not in the chunk-store pack
/// files of older formats. Every format 10 header has it; an older build must
/// not open the store.
pub const ENGINE_FLAG: &str = "engine";
/// The release word of the `engine` flag: the first release that writes it
/// (the milestone v2.5). Tests use this constant, never its text.
pub const ENGINE_RELEASE: &str = "v2.5";
/// The marker file of a finished rehash copy (`slicefs rehash SRC DST`), in
/// the root of the new store. It is written last, so a copy that has a
/// `rehash-of` line and no such file is not done and does not open.
pub const REHASH_DONE_FILE: &str = "REHASH-DONE";
/// The feature flags that this build knows (Phase 22: `chunk-profile`;
/// Phase 23: `hash-sha256`; Phase 25: `boundary-salt`; Phase 31: `refs`; Phase 41:
/// `engine`). Add
/// a name here with the rule of docs/design/store-format.md.
pub const KNOWN_FLAGS: &[&str] = &[CHUNK_PROFILE_FLAG, HASH_SHA256_FLAG, BOUNDARY_SALT_FLAG, REFS_FLAG, ENGINE_FLAG];

/// The flag that a store needs before it holds objects of `hasher`
/// (`None`: no flag). The one place that says which hash needs a flag.
pub fn hash_flag(hasher: &dyn ObjectHasher) -> Option<Flag> {
    (hasher.tag() == chunk_store::hash::Sha256.tag()).then(|| Flag {
        class: Class::Incompat,
        name: HASH_SHA256_FLAG.to_string(),
        release: HASH_SHA256_RELEASE.to_string(),
    })
}

/// The header of a new store with the node ID `node`, whose new objects use
/// `hasher` (the default chunk profile).
pub fn marker(hasher: &dyn ObjectHasher, node: [u8; 16]) -> String {
    marker_with(hasher, ChunkProfile::DEFAULT, node)
}

/// The header of a new store with the node ID `node`, the write hash
/// `hasher` and the chunk profile `profile`. The first line is followed by
/// the line `node <hex>`, the incompat flag `refs` and the incompat flag
/// `engine`, then the line `hash <name>`. A non-default profile
/// adds the line `chunks <min> <avg> <max>` (bytes) and its ro_compat flag;
/// the default profile adds nothing. A hash that needs a flag
/// ([`hash_flag`]: SHA-256) gets its flag line right after the hash line.
pub fn marker_with(hasher: &dyn ObjectHasher, profile: ChunkProfile, node: [u8; 16]) -> String {
    marker_with_salt(hasher, profile, None, node)
}

/// [`marker_with`] and, for `Some(salt)`, the line `boundary-salt <hex>`
/// and its ro_compat flag after the chunks lines. `None` adds nothing: the
/// default store has no salt.
pub fn marker_with_salt(hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>, node: [u8; 16]) -> String {
    let mut s = format!(
        "{FORMAT}node {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\nhash {}\n",
        node_hex(&node),
        hasher.name()
    );
    if let Some(f) = hash_flag(hasher) {
        s.push_str(&format!("{} {} {}\n", f.class.word(), f.name, f.release));
    }
    if profile != ChunkProfile::DEFAULT {
        s.push_str(&format!("chunks {} {} {}\n", profile.min(), profile.avg(), profile.max()));
        s.push_str(&format!("ro_compat {CHUNK_PROFILE_FLAG} {CHUNK_PROFILE_RELEASE}\n"));
    }
    if let Some(salt) = salt {
        s.push_str(&format!("boundary-salt {}\n", salt_hex(&salt)));
        s.push_str(&format!("ro_compat {BOUNDARY_SALT_FLAG} {BOUNDARY_SALT_RELEASE}\n"));
    }
    s
}

/// The header of the new store of `slicefs rehash`: [`marker_with_salt`] and
/// the line `rehash-of <node>`. `node` is the node ID of the old store: the
/// commit objects of the copy carry it, so the copy keeps it as its own.
pub fn marker_copy(hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>, node: [u8; 16]) -> String {
    format!("{}rehash-of {}\n", marker_with_salt(hasher, profile, salt, node), node_hex(&node))
}

/// The 64 lowercase hex digits of a boundary salt.
pub fn salt_hex(salt: &[u8; 32]) -> String {
    use std::fmt::Write;
    salt.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The salt of a word of exactly 64 characters, each in `0-9` or `a-f`
/// (`None` for anything else: uppercase, another length, other characters).
pub fn parse_salt_hex(word: &str) -> Option<[u8; 32]> {
    let b = word.as_bytes();
    if b.len() != 64 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = digit(b[2 * i])? << 4 | digit(b[2 * i + 1])?;
    }
    Some(out)
}

/// The 32 lowercase hex digits of a node ID.
pub fn node_hex(node: &[u8; 16]) -> String {
    use std::fmt::Write;
    node.iter().fold(String::with_capacity(32), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The node ID of a word of exactly 32 characters, each in `0-9` or `a-f`
/// (`None` for anything else).
pub fn parse_node_hex(word: &str) -> Option<[u8; 16]> {
    let b = word.as_bytes();
    if b.len() != 32 {
        return None;
    }
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = digit(b[2 * i])? << 4 | digit(b[2 * i + 1])?;
    }
    Some(out)
}

/// The class of a feature flag: what a build that does not know the flag
/// does with the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// It reads and writes the store.
    Compat,
    /// It reads the store, but does not write it.
    RoCompat,
    /// It does not open the store.
    Incompat,
}

impl Class {
    /// The first word of a flag line of this class.
    pub fn word(self) -> &'static str {
        match self {
            Class::Compat => "compat",
            Class::RoCompat => "ro_compat",
            Class::Incompat => "incompat",
        }
    }

    /// The class of the first word of a line (`None`: not a flag line).
    pub fn from_word(w: &str) -> Option<Class> {
        Class::from_word_bytes(w.as_bytes())
    }

    /// The class of the bytes of the first word of a line (`None`: not a
    /// flag line). Part of the byte-level core that Kani proves.
    pub fn from_word_bytes(w: &[u8]) -> Option<Class> {
        match w {
            b"compat" => Some(Class::Compat),
            b"ro_compat" => Some(Class::RoCompat),
            b"incompat" => Some(Class::Incompat),
            _ => None,
        }
    }
}

/// A feature flag: its class, its name and the lowest release that knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    pub class: Class,
    pub name: String,
    pub release: String,
}

/// One line of the header after the first line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// `node <32 lowercase hex>`: the random ID of the store; every commit
    /// object carries it (a setting; it always comes with the incompat flag
    /// `refs`).
    Node([u8; 16]),
    /// `hash <name>`: the write hash of the store (a setting, not a flag).
    Hash(String),
    /// `chunks <min> <avg> <max>`: the FastCDC profile of the store, in
    /// bytes (a setting; it always comes with the ro_compat flag
    /// `chunk-profile`).
    Chunks(ChunkProfile),
    /// `boundary-salt <64 lowercase hex>`: the key of the boundary hash of
    /// the metadata trees (a setting; it always comes with the ro_compat
    /// flag `boundary-salt`).
    BoundarySalt([u8; 32]),
    /// `<class> <name> <release>`.
    Flag(Flag),
    /// `rehash-of <32 lowercase hex>`: this store is a copy that `slicefs
    /// rehash` writes from the store with that node ID. The store opens only
    /// when the copy is done (the file [`REHASH_DONE_FILE`] is there).
    RehashOf([u8; 16]),
    /// A line of a kind that this build does not know, as it is.
    Other(String),
}

/// A parsed header: the format number, the first line, and every later
/// line in its order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub format: u32,
    pub first: String,
    pub lines: Vec<Line>,
}

impl Header {
    /// The node ID of the store (`None`: no `node` line).
    pub fn node(&self) -> Option<[u8; 16]> {
        self.lines.iter().find_map(|l| match l {
            Line::Node(n) => Some(*n),
            _ => None,
        })
    }

    /// The node ID of the store that this store is a rehash copy of (`None`:
    /// no `rehash-of` line, the store is no copy).
    pub fn rehash_of(&self) -> Option<[u8; 16]> {
        self.lines.iter().find_map(|l| match l {
            Line::RehashOf(n) => Some(*n),
            _ => None,
        })
    }

    /// The name of the write hash (`None`: no hash line).
    pub fn hash(&self) -> Option<&str> {
        self.lines.iter().find_map(|l| match l {
            Line::Hash(name) => Some(name.as_str()),
            _ => None,
        })
    }

    /// The chunk profile (`None`: no `chunks` line, the default profile).
    pub fn chunk_profile(&self) -> Option<ChunkProfile> {
        self.lines.iter().find_map(|l| match l {
            Line::Chunks(p) => Some(*p),
            _ => None,
        })
    }

    /// The boundary salt (`None`: no `boundary-salt` line, no salt).
    pub fn boundary_salt(&self) -> Option<[u8; 32]> {
        self.lines.iter().find_map(|l| match l {
            Line::BoundarySalt(s) => Some(*s),
            _ => None,
        })
    }

    /// The feature flags, in their order.
    pub fn flags(&self) -> impl Iterator<Item = &Flag> {
        self.lines.iter().filter_map(|l| match l {
            Line::Flag(f) => Some(f),
            _ => None,
        })
    }

    /// The header text: the first line and every later line in its order,
    /// each with a line end.
    pub fn to_text(&self) -> String {
        let mut s = format!("{}\n", self.first);
        for l in &self.lines {
            match l {
                Line::Node(n) => s.push_str(&format!("node {}\n", node_hex(n))),
                Line::Hash(name) => s.push_str(&format!("hash {name}\n")),
                Line::Chunks(p) => s.push_str(&format!("chunks {} {} {}\n", p.min(), p.avg(), p.max())),
                Line::BoundarySalt(salt) => s.push_str(&format!("boundary-salt {}\n", salt_hex(salt))),
                Line::Flag(f) => s.push_str(&format!("{} {} {}\n", f.class.word(), f.name, f.release)),
                Line::RehashOf(n) => s.push_str(&format!("rehash-of {}\n", node_hex(n))),
                Line::Other(text) => s.push_str(&format!("{text}\n")),
            }
        }
        s
    }
}

/// What the caller does with the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Read only: never writes the store.
    Read,
    /// A command that writes the store.
    Write,
    /// A mount: it writes when the store allows it, else it mounts read-only.
    Mount,
}

/// The open decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    /// Read and write.
    ReadWrite,
    /// Read only, because of this unknown ro_compat flag (the first one).
    ReadOnly(Flag),
}

impl Access {
    /// True for [`Access::ReadWrite`].
    pub fn is_read_write(&self) -> bool {
        matches!(self, Access::ReadWrite)
    }
}

/// The result of [`check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// The header (`None`: the store has no header yet).
    pub header: Option<Header>,
    pub access: Access,
}

// ── Messages ──────────────────────────────────────────────────────────────────
//
// Each text is one `format!` literal on one line (docs/design/store-format.md
// lists them).

fn msg_no_header(store: &Path) -> String {
    let store = store.display();
    format!("{store} has data but no store header (the file FORMAT is missing). This SliceFS does not open a store with no header.")
}

/// The refusal of a store of a format below [`FORMAT_NUMBER`]. It names the
/// number and says that no tool converts the store.
fn msg_older(store: &Path, n: u32) -> String {
    let (store, known) = (store.display(), FORMAT_NUMBER);
    format!("{store}: store format {n} is not supported: this SliceFS reads format {known}, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).")
}

/// The refusal of a store of an interim build: a format 8 header, but the
/// root record fields are flat maps, not prolly trees (M19).
pub fn msg_interim_flat_maps(store: &Path) -> String {
    let store = store.display();
    format!("{store} was made by a development build of SliceFS (flat metadata maps). This SliceFS reads store format 10 only, and no migration tool exists. Copy the files into a new store with the steps in docs/user/upgrade.md.")
}

fn msg_newer(store: &Path, n: u32) -> String {
    let (store, known) = (store.display(), FORMAT_NUMBER);
    format!("{store} was made by a newer SliceFS (store format {n}). This SliceFS reads store format {known} only.")
}

fn msg_unknown_format(store: &Path, line: &str) -> String {
    let store = store.display();
    format!("{store}: unknown store format {line:?}")
}

fn msg_incompat(store: &Path, name: &str, release: &str) -> String {
    let store = store.display();
    format!("{store} uses the feature {name}, which needs SliceFS {release} or later. This SliceFS cannot open it.")
}

/// The line that a mount prints when it mounts the store read-only.
pub fn msg_mount_read_only(store: &Path, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("Mounting read-only: {store} uses the feature {name}, which needs SliceFS {release} or later to write.")
}

/// A write command (or a writable load) on a store with the unknown
/// ro_compat flag `flag`.
pub fn msg_ro_write(store: &Path, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("{store} uses the feature {name}, which needs SliceFS {release} or later to write. This SliceFS can only read it.")
}

/// `--hash` on a ro_compat mount.
pub fn msg_ro_hash(store: &Path, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("{store} can only be mounted read-only (feature {name} needs SliceFS {release} or later to write), so --hash cannot change its write hash.")
}

/// A ro_compat mount of a store whose write log has `n` records to replay.
pub fn msg_log_pending(store: &Path, n: usize, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("{store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later.")
}

/// A ro_compat mount of a store with `mount.lock`.
pub fn msg_lock_present(store: &Path, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("{store}/mount.lock exists: the last mount did not end cleanly, or a mount runs now. This SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later) and cannot replay the write log.")
}

/// `--chunk-profile want` on a store whose recorded profile is `have`.
pub fn msg_profile_differs(store: &Path, have: ChunkProfile, want: ChunkProfile) -> String {
    let store = store.display();
    format!("{store} has the chunk profile {have}; --chunk-profile {want} is another profile. The chunk profile of a store is fixed when the store is made.")
}

/// `--hash want` on a store whose recorded hash is `have`.
pub fn msg_hash_differs(store: &Path, have: &str, want: &str) -> String {
    let store = store.display();
    format!("{store} has the hash {have}; --hash {want} is another hash. The hash of a store is fixed when the store is made: copy the store with `slicefs rehash --to {want}`.")
}

/// `--boundary-salt want` on a store that has no salt (`has_salt` false) or
/// another salt.
pub fn msg_salt_differs(store: &Path, has_salt: bool, want: &str) -> String {
    let store = store.display();
    let have = if has_salt { "a boundary salt" } else { "no boundary salt" };
    format!("{store} has {have}; --boundary-salt {want} is another salt. The boundary salt of a store is fixed when the store is made.")
}

/// The refusal of a rehash copy that is not done: every open of the new store
/// is refused until the same command ends the copy.
pub fn msg_copy_not_done(store: &Path) -> String {
    format!("the copy of rehash into {} is not done: run the same slicefs rehash command again", store.display())
}

fn msg_bad_line(store: &Path, k: usize, reason: &str, line: &str) -> String {
    let store = store.display();
    format!("{store}/FORMAT line {k}: {reason}: {line:?}")
}

fn msg_too_large(store: &Path) -> String {
    let store = store.display();
    format!("{store}/FORMAT is larger than 64 KiB; it is not a SliceFS store header.")
}

fn msg_not_text(store: &Path) -> String {
    let store = store.display();
    format!("{store}/FORMAT is not UTF-8 text; it is not a SliceFS store header.")
}

fn refuse(msg: String) -> std::io::Error {
    std::io::Error::other(msg)
}

// ── Read, parse, decide ───────────────────────────────────────────────────────

/// Read the header text of `store` (`None`: no header file). Reads at most
/// [`MAX_HEADER`] + 1 bytes: a larger file or one that is not UTF-8 is an
/// error.
pub fn read(store: &Path) -> std::io::Result<Option<String>> {
    let f = match std::fs::File::open(store.join(FORMAT_FILE)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    f.take(MAX_HEADER as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_HEADER {
        return Err(refuse(msg_too_large(store)));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, msg_not_text(store)))
}

/// Parse the header text of `store`. The first line must be
/// `slicefs-store <n>` with an optional free text after one space; the
/// number is parsed (the free text is not compared). A number below or
/// above [`FORMAT_NUMBER`] is refused, and the other lines are not read
/// (another format can have any layout). Every later line is kept in its
/// order: `hash <name>` (at most one), `chunks <min> <avg> <max>` (at most
/// one; see [`parse_chunks`]), a flag line `<class> <name>
/// <release>` (see [`valid_name_bytes`] and [`valid_release_bytes`]; a name once in
/// the whole header), or a line of another kind. The `chunks` line and the
/// flag [`CHUNK_PROFILE_FLAG`] come together or not at all, and that flag is
/// ro_compat (an older build that does not know it opens the store
/// read-only and keeps the `chunks` line as a line of its feature). A
/// `hash sha256` line needs the flag [`HASH_SHA256_FLAG`], and that flag is
/// incompat; the flag with no `hash sha256` line is valid (the store can
/// still hold SHA-256 objects after the write hash went back). The `node
/// <32 lowercase hex>` line (at most one) and the flag [`REFS_FLAG`] come
/// together, the flag is incompat, and a format 10 header has both. A format
/// 10 header also has the incompat flag [`ENGINE_FLAG`].
pub fn parse(store: &Path, text: &str) -> std::io::Result<Header> {
    let mut pieces: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        pieces.pop();
    }
    let first = pieces.first().copied().unwrap_or("");
    let format = first_line_number(first.as_bytes()).ok_or_else(|| refuse(msg_unknown_format(store, first)))?;
    match format {
        // Every older store has the one refusal: its number, and no tool.
        n if n < FORMAT_NUMBER => return Err(refuse(msg_older(store, n))),
        n if n > FORMAT_NUMBER => return Err(refuse(msg_newer(store, n))),
        _ => {}
    }
    let mut lines: Vec<Line> = Vec::new();
    for (i, &line) in pieces.iter().enumerate().skip(1) {
        let bad = |reason: &str| refuse(msg_bad_line(store, i + 1, reason, line));
        let words: Vec<&str> = line.split(' ').collect();
        let parsed = match (words[0], Class::from_word_bytes(words[0].as_bytes())) {
            ("hash", _) if words.len() == 2 => {
                if lines.iter().any(|l| matches!(l, Line::Hash(_))) {
                    return Err(bad("two hash lines"));
                }
                Line::Hash(words[1].to_string())
            }
            ("node", _) => {
                if lines.iter().any(|l| matches!(l, Line::Node(_))) {
                    return Err(bad("two node lines"));
                }
                let node = if words.len() == 2 { parse_node_hex(words[1]) } else { None };
                Line::Node(node.ok_or_else(|| bad("bad node line"))?)
            }
            ("rehash-of", _) => {
                if lines.iter().any(|l| matches!(l, Line::RehashOf(_))) {
                    return Err(bad("two rehash-of lines"));
                }
                let node = if words.len() == 2 { parse_node_hex(words[1]) } else { None };
                Line::RehashOf(node.ok_or_else(|| bad("bad rehash-of line"))?)
            }
            ("chunks", _) => {
                if lines.iter().any(|l| matches!(l, Line::Chunks(_))) {
                    return Err(bad("two chunks lines"));
                }
                Line::Chunks(parse_chunks(&words).ok_or_else(|| bad("bad chunks line"))?)
            }
            ("boundary-salt", _) => {
                if lines.iter().any(|l| matches!(l, Line::BoundarySalt(_))) {
                    return Err(bad("two boundary-salt lines"));
                }
                let salt = if words.len() == 2 { parse_salt_hex(words[1]) } else { None };
                Line::BoundarySalt(salt.ok_or_else(|| bad("bad boundary-salt line"))?)
            }
            (_, Some(class)) => {
                if words.len() != 3 || !valid_name_bytes(words[1].as_bytes()) || !valid_release_bytes(words[2].as_bytes()) {
                    return Err(bad("bad feature flag line"));
                }
                let name = words[1];
                if lines.iter().any(|l| matches!(l, Line::Flag(f) if f.name == name)) {
                    return Err(bad(&format!("the feature {name} is listed twice")));
                }
                Line::Flag(Flag { class, name: name.to_string(), release: words[2].to_string() })
            }
            _ => Line::Other(line.to_string()),
        };
        lines.push(parsed);
    }
    // The `chunks` line and the `chunk-profile` flag come as a pair, and the
    // flag is ro_compat. Index `j` of `lines` is line `j + 2` of the text.
    let bad_at = |j: usize, reason: &str| refuse(msg_bad_line(store, j + 2, reason, pieces[j + 1]));
    let chunks_at = lines.iter().position(|l| matches!(l, Line::Chunks(_)));
    let flag_at = lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == CHUNK_PROFILE_FLAG));
    match (chunks_at, flag_at) {
        (Some(j), None) => return Err(bad_at(j, "chunks line with no chunk-profile flag")),
        (None, Some(j)) => return Err(bad_at(j, "chunk-profile flag with no chunks line")),
        (Some(_), Some(j)) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::RoCompat) => {
            return Err(bad_at(j, "the feature chunk-profile must be ro_compat"));
        }
        _ => {}
    }
    // The `boundary-salt` line and flag come as a pair too, and the flag is
    // ro_compat.
    let salt_at = lines.iter().position(|l| matches!(l, Line::BoundarySalt(_)));
    let flag_at = lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == BOUNDARY_SALT_FLAG));
    match (salt_at, flag_at) {
        (Some(j), None) => return Err(bad_at(j, "boundary-salt line with no boundary-salt flag")),
        (None, Some(j)) => return Err(bad_at(j, "boundary-salt flag with no boundary-salt line")),
        (Some(_), Some(j)) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::RoCompat) => {
            return Err(bad_at(j, "the feature boundary-salt must be ro_compat"));
        }
        _ => {}
    }
    // The `node` line and the `refs` flag come as a pair, and the flag is
    // incompat. A format 9 header has both: this build has no format 9 store
    // without refs.
    let node_at = lines.iter().position(|l| matches!(l, Line::Node(_)));
    let flag_at = lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == REFS_FLAG));
    match (node_at, flag_at) {
        (Some(j), None) => return Err(bad_at(j, "node line with no refs flag")),
        (None, Some(j)) => return Err(bad_at(j, "refs flag with no node line")),
        (Some(_), Some(j)) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::Incompat) => {
            return Err(bad_at(j, "the feature refs must be incompat"));
        }
        (None, None) => return Err(refuse(msg_bad_line(store, 1, "a format 10 header needs a node line", first))),
        _ => {}
    }
    // The `engine` flag is in every format 10 header, and it is incompat.
    match lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == ENGINE_FLAG)) {
        None => return Err(refuse(msg_bad_line(store, 1, "a format 10 header needs the engine flag", first))),
        Some(j) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::Incompat) => {
            return Err(bad_at(j, "the feature engine must be incompat"));
        }
        Some(_) => {}
    }
    // A `hash sha256` line needs the `hash-sha256` flag, and the flag is
    // incompat. The flag with no such line is valid: the store can still
    // hold SHA-256 objects after the write hash went back.
    let sha256 = chunk_store::hash::Sha256.name();
    let hash_at = lines.iter().position(|l| matches!(l, Line::Hash(n) if n == sha256));
    let flag_at = lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == HASH_SHA256_FLAG));
    match (hash_at, flag_at) {
        (Some(j), None) => return Err(bad_at(j, "hash sha256 with no hash-sha256 flag")),
        (_, Some(j)) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::Incompat) => {
            return Err(bad_at(j, "the feature hash-sha256 must be incompat"));
        }
        _ => {}
    }
    Ok(Header { format, first: first.to_string(), lines })
}

/// The profile of the words of a `chunks` line: exactly three sizes after
/// the word, ASCII digits only, each a u32, that [`ChunkProfile::new`]
/// accepts (so a bad profile on disk never reaches FastCDC).
fn parse_chunks(words: &[&str]) -> Option<ChunkProfile> {
    let [_, min, avg, max] = words else { return None };
    let size = |w: &str| if !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) { w.parse::<u32>().ok() } else { None };
    ChunkProfile::new(size(min)?, size(avg)?, size(max)?).ok()
}

// The byte-level core of `parse`: `valid_name_bytes`, `valid_release_bytes`,
// `first_line_number` and `Class::from_word_bytes`. Kani proves these free of
// panic and overflow (`mod proofs`). `parse` itself (str splitting, messages
// with `format!`) is not proven end to end: str-level harnesses did not finish
// in 150 s (21.2 research). It is covered by these proofs and its unit tests.

/// A flag name: 1 to 64 bytes of `a-z`, `0-9` and `-`, a letter or digit at
/// each end, no `--`.
fn valid_name_bytes(b: &[u8]) -> bool {
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    (1..=64).contains(&b.len())
        && b.iter().all(|&c| alnum(c) || c == b'-')
        && alnum(b[0])
        && alnum(b[b.len() - 1])
        && !b.windows(2).any(|w| w == b"--")
}

/// A release: 1 to 32 visible ASCII bytes (no space). It is shown in
/// messages, never compared.
fn valid_release_bytes(b: &[u8]) -> bool {
    (1..=32).contains(&b.len()) && b.iter().all(|c| c.is_ascii_graphic())
}

/// The format number of a first line `slicefs-store <digits>[ <free text>]`:
/// the bytes after the prefix up to the first space (or the end), digits
/// only, at most `u32::MAX` (else `None`).
fn first_line_number(first: &[u8]) -> Option<u32> {
    let rest = first.strip_prefix(b"slicefs-store ")?;
    let number = rest.split(|&b| b == b' ').next().unwrap_or(rest);
    if number.is_empty() || !number.iter().all(u8::is_ascii_digit) {
        return None;
    }
    number.iter().try_fold(0u32, |v, &d| v.checked_mul(10)?.checked_add(u32::from(d - b'0')))
}

/// The open decision for a parsed header. The unknown flags are the flags
/// whose name is not in [`KNOWN_FLAGS`]. An unknown incompat flag refuses
/// (any `want`). Else the first unknown ro_compat flag gives read-only
/// access, and refuses `Want::Write`. Else, when no flag is unknown, a line
/// of an unknown kind is an error. Else read and write.
pub fn decide(store: &Path, header: &Header, want: Want) -> std::io::Result<Access> {
    // A rehash copy that is not done never opens: its head may name objects
    // that are not written yet.
    if header.rehash_of().is_some() && !store.join(REHASH_DONE_FILE).exists() {
        return Err(refuse(msg_copy_not_done(store)));
    }
    decide_flags(store, header, want)
}

/// The part of [`decide`] that reads the flags (and not the done rule of a
/// rehash copy): `slicefs rehash` opens the copy that it writes with it.
fn decide_flags(store: &Path, header: &Header, want: Want) -> std::io::Result<Access> {
    let unknown: Vec<&Flag> = header.flags().filter(|f| !KNOWN_FLAGS.contains(&f.name.as_str())).collect();
    let incompat: Vec<String> = unknown
        .iter()
        .filter(|f| f.class == Class::Incompat)
        .map(|f| msg_incompat(store, &f.name, &f.release))
        .collect();
    if !incompat.is_empty() {
        return Err(refuse(incompat.join(" ")));
    }
    if let Some(flag) = unknown.iter().find(|f| f.class == Class::RoCompat) {
        if want == Want::Write {
            return Err(refuse(msg_ro_write(store, flag)));
        }
        return Ok(Access::ReadOnly((*flag).clone()));
    }
    if unknown.is_empty() {
        let other = header.lines.iter().enumerate().find_map(|(i, l)| match l {
            Line::Other(text) => Some((i + 2, text)),
            _ => None,
        });
        if let Some((k, text)) = other {
            return Err(refuse(msg_bad_line(store, k, "unknown setting", text)));
        }
    }
    Ok(Access::ReadWrite)
}

/// The one check of the store header: read it, parse it, decide.
///
/// No header: a store with data (an entry in `pack/` or `segments/`) is
/// refused, for every `want`. A store with no data is new: with
/// `Want::Write` it gets a new header ([`create`]) and the check goes on
/// with it; with `Want::Read` or `Want::Mount` nothing is written and the
/// access is read and write (`header: None`; a mount needs `segments/`, and
/// `load_store` refuses a store with no committed state).
pub fn check(store: &Path, want: Want) -> std::io::Result<Opened> {
    check_with(store, want, DEFAULT_HASHER, ChunkProfile::DEFAULT, None)
}

/// [`check`], where a new store gets the header of `hasher` (`--hash`) and
/// `profile` (`--chunk-profile`) and `salt` (`--boundary-salt`). The salt
/// is used only for the header of a new store.
pub fn check_with(store: &Path, want: Want, hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>) -> std::io::Result<Opened> {
    let text = match read(store)? {
        Some(text) => text,
        None if has_data(store)? => return Err(refuse(msg_no_header(store))),
        None if want == Want::Write => {
            match create_with(store, hasher, profile, salt) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            read(store)?.ok_or_else(|| refuse(format!("{}/FORMAT is missing after its write", store.display())))?
        }
        None => return Ok(Opened { header: None, access: Access::ReadWrite }),
    };
    let header = parse(store, &text)?;
    let access = decide(store, &header, want)?;
    Ok(Opened { header: Some(header), access })
}

/// The header of the new store of a rehash copy, for the command that writes
/// the copy. The flags are decided as for a write ([`Want::Write`]); the
/// done rule of [`decide`] is not applied, because the copy is not done yet.
/// A store with no `rehash-of` line is an error.
pub fn check_copy_target(store: &Path) -> std::io::Result<Header> {
    let text = read(store)?.ok_or_else(|| refuse(msg_no_header(store)))?;
    let header = parse(store, &text)?;
    if header.rehash_of().is_none() {
        return Err(refuse(format!("{} is not a copy that slicefs rehash writes (its FORMAT has no rehash-of line)", store.display())));
    }
    decide_flags(store, &header, Want::Write)?;
    Ok(header)
}

/// True when `pack/` or `segments/` of `store` has an entry (a missing or
/// empty directory is no data). Reads one entry of each, not the full list.
fn has_data(store: &Path) -> std::io::Result<bool> {
    for dir in ["pack", "segments"] {
        match std::fs::read_dir(store.join(dir)) {
            Ok(mut entries) => {
                if entries.next().transpose()?.is_some() {
                    return Ok(true);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

// ── Store lock ────────────────────────────────────────────────────────────────

/// A `flock` on the store directory, held until the drop. A read-only
/// mount holds it shared for its life (it writes nothing to the store, so
/// it makes no `mount.lock`); a writable mount holds it exclusive for its
/// life (taken before `mount.lock`, released after it); a command that
/// needs no live mount (offline gc, seed, rehash)
/// holds it exclusive while it runs.
/// The lock is on the directory and not on FORMAT, because a header
/// rewrite replaces the FORMAT file. A file system with no `flock` gives no
/// lock (the commands run as before).
#[derive(Debug)]
pub struct StoreLock {
    _dir: Option<Flock>,
}

/// An open file for a `flock`. The drop unlocks the file before it closes
/// it. A `flock` belongs to the open file handle, and a child process that
/// another thread of this process starts gets a copy of each open handle.
/// The child keeps that copy until its exec ends (on a busy host a spawn
/// was seen to take 2 s). A close alone leaves the lock to that copy, so the
/// next take of the lock fails with "in use". The unlock frees the lock at
/// once, also while a copy of the handle lives. An unlock of a handle that
/// holds no lock does nothing, so a failed take or a probe drops it safely.
#[derive(Debug)]
pub(crate) struct Flock(pub(crate) std::fs::File);

impl Drop for Flock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Take the store lock of `store`, shared or exclusive, without blocking.
/// `Ok(None)` when another holder keeps it for more than `LOCK_RETRY`.
///
/// A real holder, such as a live mount, keeps the lock, and the caller is
/// refused after the short retry. Each holder of this process releases its
/// lock with an unlock ([`Flock`]), so a copy of a handle in a child process
/// does not give a false "held".
fn try_store_lock(store: &Path, shared: bool) -> std::io::Result<Option<StoreLock>> {
    const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(250);
    const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(10);
    let dir = Flock(std::fs::File::open(store)?);
    let start = std::time::Instant::now();
    loop {
        let r = if shared { dir.0.try_lock_shared() } else { dir.0.try_lock() };
        match r {
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_POLL),
            r => return lock_result(dir, r),
        }
    }
}

fn lock_result(dir: Flock, r: Result<(), std::fs::TryLockError>) -> std::io::Result<Option<StoreLock>> {
    match r {
        Ok(()) => Ok(Some(StoreLock { _dir: Some(dir) })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => Ok(Some(StoreLock { _dir: None })),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// The shared store lock of a read-only mount. Refused while a writable
/// mount or a command that writes (offline gc, seed or rehash)
/// holds it.
pub fn lock_read_mount(store: &Path) -> std::io::Result<StoreLock> {
    try_store_lock(store, true)?.ok_or_else(|| {
        refuse(format!("{} is in use: it is mounted to write, or a command that writes it (gc, seed or rehash) runs now. Mount it when that mount or command ends.", store.display()))
    })
}

/// The exclusive store lock of a command that needs no live mount.
/// Refused while a mount (or another such command) holds it.
pub fn lock_offline(store: &Path) -> std::io::Result<StoreLock> {
    try_store_lock(store, false)?.ok_or_else(|| {
        refuse(format!("{} is in use: it is mounted, or another command (gc, seed or rehash) runs now. Unmount it or let that command end first.", store.display()))
    })
}

/// The exclusive store lock of a root or pin command (`ctl::mode`), with
/// the retry of [`lock_offline`]. `Ok(None)` when another holder keeps it:
/// the caller then decides by the server lock of a mount, not by a text.
pub(crate) fn try_lock_offline(store: &Path) -> std::io::Result<Option<StoreLock>> {
    try_store_lock(store, false)
}

/// The exclusive store lock of a writable mount, held for the life of the
/// daemon (#201). Refused while another mount or a command that needs no
/// live mount holds it; then `mount.lock` belongs to that holder and is
/// not touched.
pub fn lock_write_mount(store: &Path) -> std::io::Result<StoreLock> {
    try_store_lock(store, false)?.ok_or_else(|| {
        refuse(format!("{} is in use: it is mounted, or a command (gc, seed or rehash) runs now. Unmount it or let that command end first.", store.display()))
    })
}

/// True when a read-only mount (or a command that writes) holds the store
/// lock of `store` now. Takes the exclusive lock and drops it at once.
pub fn store_lock_held(store: &Path) -> bool {
    matches!(try_store_lock(store, false), Ok(None))
}

// ── Write ─────────────────────────────────────────────────────────────────────

/// Make the header of a new store: the first step of a new store, before
/// `pack/` or `segments/` exist. Makes the store directory if needed and
/// writes [`marker`]`(DEFAULT_HASHER, node)` durably, with a new random node ID. Refuses (`AlreadyExists`)
/// when FORMAT exists; the file stays as it is. Safe for parallel creates:
/// the header is written to a temp file of its own, synced, and installed
/// with a hard link, which never replaces a FORMAT that another create
/// installed first. Tests that build a store with `StoreIo::open` or
/// `ChunkStore::open` call it first.
pub fn create(store: &Path) -> std::io::Result<()> {
    create_with(store, DEFAULT_HASHER, ChunkProfile::DEFAULT, None)
}

/// [`create`] with the header [`marker_with_salt`]`(hasher, profile, salt, node)`.
fn create_with(store: &Path, hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>) -> std::io::Result<()> {
    std::fs::create_dir_all(store)?;
    let node = crate::content::random_bytes::<16>()?;
    install_new(store, &marker_with_salt(hasher, profile, salt, node))
}

/// Install `text` as the new FORMAT of `store` (see [`create`]).
fn install_new(store: &Path, text: &str) -> std::io::Result<()> {
    let format = store.join(FORMAT_FILE);
    if format.exists() {
        return Err(already_exists(store));
    }
    let tmp = write_tmp(store, text)?;
    let linked = match std::fs::hard_link(&tmp, &format) {
        // A file system with no hard links: the rename of before (it can
        // replace a header that a parallel create wrote at the same time).
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists && !format.exists() => std::fs::rename(&tmp, &format),
        r => r,
    };
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(already_exists(store)),
        Err(e) => Err(e),
        Ok(()) => std::fs::File::open(store)?.sync_all(),
    }
}

/// Make the header of the new store of `slicefs rehash` ([`marker_copy`])
/// durably, before `pack/` or `segments/` exist. Refuses (`AlreadyExists`)
/// when FORMAT exists, as [`create`] does.
pub fn create_copy(store: &Path, hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>, node: [u8; 16]) -> std::io::Result<()> {
    std::fs::create_dir_all(store)?;
    install_new(store, &marker_copy(hasher, profile, salt, node))
}

/// Write the file [`REHASH_DONE_FILE`] of `store` durably: a synced temp file
/// renamed into place, then a sync of the directory. The last step of a copy.
pub fn write_done(store: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = store.join(format!("{REHASH_DONE_FILE}.tmp.{}", std::process::id()));
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(b"done\n")?;
        f.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, store.join(REHASH_DONE_FILE))) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::File::open(store)?.sync_all()
}

fn already_exists(store: &Path) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("{}/FORMAT exists", store.display()))
}

/// Write `header` as the header of `store`, durably (see [`write_text`]).
pub fn write_header(store: &Path, header: &Header) -> std::io::Result<()> {
    write_text(store, &header.to_text())
}

/// Write `text` as the header of `store` durably: a synced temp file
/// renamed over the old header, then a sync of the directory. A power loss
/// leaves the old header or the new one, never an empty or torn file.
fn write_text(store: &Path, text: &str) -> std::io::Result<()> {
    let tmp = write_tmp(store, text)?;
    if let Err(e) = std::fs::rename(&tmp, store.join(FORMAT_FILE)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::File::open(store)?.sync_all()
}

/// Write `text` to a new temp file in `store` and sync it. The name
/// (`FORMAT.tmp.<pid>.<n>`) is unique to this process and this call, so two
/// writers never write the same temp file. On an error the file is removed.
fn write_tmp(store: &Path, text: &str) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = store.join(format!("{FORMAT_FILE}.tmp.{}.{n}", std::process::id()));
    let written = std::fs::File::options().write(true).create_new(true).open(&tmp).and_then(|mut f| {
        f.write_all(text.as_bytes())?;
        f.sync_all()
    });
    match written {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy of the handle of the store lock, as a child process that
    /// another thread starts holds until its exec ends, does not keep the
    /// lock after the drop: the next take works at once.
    #[test]
    fn a_copy_of_the_handle_does_not_keep_the_store_lock() {
        let d = tempfile::TempDir::new().unwrap();
        let lock = lock_offline(d.path()).unwrap();
        let copy = lock._dir.as_ref().unwrap().0.try_clone().unwrap();
        drop(lock);
        let t = std::time::Instant::now();
        lock_offline(d.path()).expect("the lock is free after the drop");
        assert!(t.elapsed() < std::time::Duration::from_millis(100), "no retry: {:?}", t.elapsed());
        drop(copy);
    }

    /// A store path for the parse and decide tests (no file is read).
    const STORE: &str = "store";
    /// The node of the test headers, and the lines that every format 9
    /// header has after its first line.
    const NODE: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    const NODE_HEX: &str = "000102030405060708090a0b0c0d0e0f";
    const NODES: &str = "node 000102030405060708090a0b0c0d0e0f\nincompat refs v2.5\nincompat engine v2.5\n";
    /// The first line and [`NODES`]: the start of every test header (so
    /// the line numbers in the messages are 2 more than the line of a
    /// setting in the text after it).
    const FORMAT: &str = "slicefs-store 10 (engine store: header with feature flags, commits and refs)\nnode 000102030405060708090a0b0c0d0e0f\nincompat refs v2.5\nincompat engine v2.5\n";
    const HASH: &str = "hash blake3-256\n";
    const RO: &str = "ro_compat test-ro-feature r-test\n";
    const COMPAT: &str = "compat test-compat-feature r-test\n";
    const INCOMPAT: &str = "incompat test-new-feature r-test\n";
    const ALL: [Want; 3] = [Want::Read, Want::Write, Want::Mount];

    fn decide_text(text: &str, want: Want) -> std::io::Result<Access> {
        let store = Path::new(STORE);
        decide(store, &parse(store, text)?, want)
    }

    /// A child process that another thread starts holds a copy of the lock's
    /// directory handle for a moment. The unlock at the drop ([`Flock`])
    /// frees the lock also while that copy lives, so an immediate re-lock is
    /// never refused.
    #[test]
    fn a_relock_is_not_refused_while_another_thread_spawns_processes() {
        let d = tempfile::tempdir().unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spawner = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = std::process::Command::new("true").status();
                }
            })
        };
        let refused = (0..300).filter(|_| lock_offline(d.path()).is_err()).count();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        spawner.join().unwrap();
        assert_eq!(refused, 0, "re-locks refused while another thread spawns");
    }

    fn ro_flag() -> Flag {
        Flag { class: Class::RoCompat, name: "test-ro-feature".to_string(), release: "r-test".to_string() }
    }

    /// WR-01: two parallel creates of the same new store both succeed and
    /// agree on one full header; no temp file stays.
    #[test]
    fn two_parallel_creates_of_a_new_store_agree() {
        for _ in 0..20 {
            let d = tempfile::tempdir().unwrap();
            let store = d.path().join("store");
            let go = std::sync::Arc::new(std::sync::Barrier::new(2));
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    let (store, go) = (store.clone(), std::sync::Arc::clone(&go));
                    std::thread::spawn(move || {
                        go.wait();
                        check(&store, Want::Write).map(|o| o.access).map_err(|e| e.to_string())
                    })
                })
                .collect();
            for t in threads {
                assert_eq!(t.join().unwrap(), Ok(Access::ReadWrite));
            }
            let text = read(&store).unwrap().unwrap();
            assert_eq!(text, marker(DEFAULT_HASHER, parse(&store, &text).unwrap().node().unwrap()));
            let names: Vec<_> = std::fs::read_dir(&store).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(names, [FORMAT_FILE], "only FORMAT is in the store");
        }
    }

    /// FMT-01, [Durable first]: a new store gets the format-9 header with a
    /// random node ID; `create` makes the header only, and never writes over a
    /// header.
    #[test]
    fn a_new_store_gets_a_header() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("store");
        crate::content::open(&store).unwrap();
        let text = read(&store).unwrap().expect("FORMAT exists");
        let h = parse(&store, &text).unwrap();
        let node = h.node().expect("a node line");
        assert_eq!(text, marker(DEFAULT_HASHER, node));
        assert_eq!(text, format!("slicefs-store 10 (engine store: header with feature flags, commits and refs)\nnode {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\n{HASH}", node_hex(&node)));
        assert_eq!((h.format, h.flags().count(), h.hash()), (10, 2, Some("blake3-256")));

        let other = d.path().join("other");
        create(&other).unwrap();
        let other_text = read(&other).unwrap().unwrap();
        assert_eq!(other_text, marker(DEFAULT_HASHER, parse(&other, &other_text).unwrap().node().unwrap()));
        assert_ne!(other_text, text, "each store gets its own node ID");
        assert!(!other.join("pack").exists() && !other.join("segments").exists(), "create makes no pack/ and no segments/");
        let kept = format!("{other_text}{COMPAT}");
        std::fs::write(other.join(FORMAT_FILE), &kept).unwrap();
        let err = create(&other).expect_err("a second create is refused");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(read(&other).unwrap(), Some(kept), "the header is the same");
    }

    /// [Number parse]: the number of the first line is parsed; its free text
    /// is not compared.
    #[test]
    fn the_number_is_parsed_not_the_line() {
        let h = parse(Path::new(STORE), &format!("slicefs-store 10 other free text\n{NODES}{HASH}")).unwrap();
        assert_eq!(h.format, 10);
        assert_eq!(decide(Path::new(STORE), &h, Want::Write).unwrap(), Access::ReadWrite);
        assert_eq!(parse(Path::new(STORE), &format!("slicefs-store 10\n{NODES}")).unwrap().format, 10);
        let err = parse(Path::new(STORE), &format!("slicefs-store x\n{HASH}")).expect_err("x").to_string();
        assert!(err.contains("unknown store format") && err.contains("slicefs-store x"), "{err}");
        let err = parse(Path::new(STORE), &format!("slicefs-store 11 (x)\n{HASH}")).expect_err("11").to_string();
        assert!(err.contains("newer SliceFS (store format 11)") && err.contains("reads store format 10 only"), "{err}");
    }

    /// [Flags]: an unknown ro_compat flag gives read-only access; a write is
    /// refused with the name and the release.
    #[test]
    fn unknown_ro_compat_is_read_only() {
        let text = format!("{FORMAT}{HASH}{RO}");
        for want in [Want::Read, Want::Mount] {
            assert_eq!(decide_text(&text, want).unwrap(), Access::ReadOnly(ro_flag()), "{want:?}");
        }
        let err = decide_text(&text, Want::Write).expect_err("a write is refused").to_string();
        assert!(err.contains("test-ro-feature") && err.contains("r-test") && err.contains("can only read"), "{err}");
    }

    /// [Flags]: an unknown compat flag changes nothing.
    #[test]
    fn unknown_compat_is_read_write() {
        let text = format!("{FORMAT}{HASH}{COMPAT}");
        for want in ALL {
            assert_eq!(decide_text(&text, want).unwrap(), Access::ReadWrite, "{want:?}");
        }
    }

    /// [Incompat], [Parse order]: an unknown incompat flag refuses every
    /// `Want`, also next to a ro_compat flag (the strongest flag decides).
    #[test]
    fn unknown_incompat_is_refused_by_the_decision() {
        for text in [format!("{FORMAT}{HASH}{INCOMPAT}"), format!("{FORMAT}{HASH}{RO}{INCOMPAT}")] {
            for want in ALL {
                let err = decide_text(&text, want).expect_err("refused").to_string();
                assert!(err.contains("test-new-feature") && err.contains("r-test") && err.contains("cannot open"), "{want:?}: {err}");
            }
        }
    }

    /// [Parse order]: a line of an unknown kind is refused when no flag is
    /// unknown, and allowed (and kept in its place) next to an unknown flag.
    #[test]
    fn an_unknown_line_needs_an_unknown_flag() {
        let line = "chunk-profile 16 64 256";
        let err = decide_text(&format!("{FORMAT}{line}\n"), Want::Read).expect_err("refused").to_string();
        assert!(err.contains("FORMAT line 5: unknown setting") && err.contains(line), "{err}");
        let text = format!("{FORMAT}{line}\n{COMPAT}");
        assert_eq!(decide_text(&text, Want::Write).unwrap(), Access::ReadWrite);
        assert_eq!(parse(Path::new(STORE), &text).unwrap().to_text(), text, "the line stays in its place");
        assert_eq!(decide_text(&format!("{FORMAT}{line}\n{RO}"), Want::Mount).unwrap(), Access::ReadOnly(ro_flag()));
    }

    /// [Flags]: a flag line has three words.
    #[test]
    fn a_flag_line_has_three_words() {
        let err = parse(Path::new(STORE), &format!("{FORMAT}{HASH}ro_compat test-ro-feature\n")).expect_err("refused").to_string();
        assert!(err.contains("line 6: bad feature flag line"), "{err}");
    }

    /// [New store]: data (an entry in `pack/` or `segments/`) and no header
    /// is refused for every `Want`; with no data, only `Want::Write` writes
    /// the header.
    #[test]
    fn data_and_no_header_is_refused() {
        for dir in ["pack", "segments"] {
            let d = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(d.path().join(dir)).unwrap();
            std::fs::write(d.path().join(dir).join("x"), b"").unwrap();
            for want in ALL {
                let err = check(d.path(), want).expect_err("refused").to_string();
                assert!(err.contains("FORMAT is missing") && err.contains("no store header"), "{dir} {want:?}: {err}");
            }
            assert!(!d.path().join(FORMAT_FILE).exists(), "{dir}: no header is written");
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("pack")).unwrap();
        std::fs::create_dir_all(d.path().join("segments")).unwrap();
        for want in [Want::Read, Want::Mount] {
            assert_eq!(check(d.path(), want).unwrap(), Opened { header: None, access: Access::ReadWrite }, "{want:?}");
            assert!(!d.path().join(FORMAT_FILE).exists(), "{want:?} writes nothing");
        }
        assert!(check(d.path(), Want::Write).unwrap().header.is_some());
        let text = read(d.path()).unwrap().unwrap();
        assert_eq!(text, marker(DEFAULT_HASHER, parse(d.path(), &text).unwrap().node().unwrap()));
    }

    /// [Number]: every format below 10 gets one text: it names the number and
    /// says that no migration tool exists. Above 10 the newer-SliceFS text;
    /// another first line `unknown store format`. The lines after another
    /// number are not read.
    #[test]
    fn older_and_newer_formats_are_refused() {
        let cases = [
            ("slicefs-store 4 (file content in packs)", "store format 4 is not supported"),
            ("slicefs-store 5 (metadata and file content in packs)", "store format 5 is not supported"),
            ("slicefs-store 6 (metadata and file content in packs, tagged object IDs)", "store format 6 is not supported"),
            ("slicefs-store 7 (store header with feature flags)", "store format 7 is not supported"),
            ("slicefs-store 8 (store header with feature flags, prolly metadata maps)", "store format 8 is not supported"),
            ("slicefs-store 9 (store header with feature flags, commits and refs)", "store format 9 is not supported"),
            ("slicefs-store 11 (x)", "newer SliceFS (store format 11)"),
            ("slicefs-store", "unknown store format"),
            ("slicefs-store +7", "unknown store format"),
            ("hello", "unknown store format"),
        ];
        for (first, want) in cases {
            let err = parse(Path::new(STORE), &format!("{first}\nany other layout\n")).expect_err(first).to_string();
            assert!(err.contains(want), "{first}: {err}");
            if want.contains("is not supported") {
                assert!(err.contains("this SliceFS reads format 10") && err.contains("no migration tool exists"), "{first}: {err}");
            }
        }
    }

    /// [Flags]: a name is 1 to 64 of `a-z`, `0-9`, `-` (a letter or digit at
    /// each end, no `--`); a release is 1 to 32 visible ASCII characters.
    #[test]
    fn flag_names_and_releases_follow_the_grammar() {
        let flag = |name: &str, release: &str| parse(Path::new(STORE), &format!("{FORMAT}{HASH}compat {name} {release}\n"));
        let long = "a".repeat(65);
        for name in ["Test-x", "-a", "a-", "a--b", "a_b", long.as_str()] {
            let err = flag(name, "r-test").expect_err(name).to_string();
            assert!(err.contains("line 6: bad feature flag line"), "{name}: {err}");
        }
        for release in ["r".repeat(33), "r\u{1}t".to_string()] {
            let err = flag("test-x", &release).expect_err("release").to_string();
            assert!(err.contains("line 6: bad feature flag line"), "{release:?}: {err}");
        }
        assert!(flag(&"a".repeat(64), &"r".repeat(32)).is_ok());
        assert!(flag("test-x2", "r-test").is_ok());
    }

    /// [Flags]: one name appears once in the whole header.
    #[test]
    fn a_flag_is_listed_once() {
        for class in ["compat", "ro_compat"] {
            let text = format!("{FORMAT}compat test-x r-test\n{class} test-x r-test\n");
            let err = parse(Path::new(STORE), &text).expect_err(class).to_string();
            assert!(err.contains("line 6: the feature test-x is listed twice"), "{class}: {err}");
        }
    }

    /// [Hash line]: at most one `hash` line.
    #[test]
    fn one_hash_line_at_most() {
        let err = parse(Path::new(STORE), &format!("{FORMAT}{HASH}{HASH}")).expect_err("refused").to_string();
        assert!(err.contains("line 6: two hash lines"), "{err}");
    }

    /// The `chunk-profile` flag line of this build.
    fn profile_flag(class: &str) -> String {
        format!("{class} {CHUNK_PROFILE_FLAG} {CHUNK_PROFILE_RELEASE}\n")
    }

    /// [Chunks line]: the `chunks` line and the ro_compat `chunk-profile`
    /// flag come together or not at all (M9 with the line number).
    #[test]
    fn a_chunks_line_needs_the_flag_and_the_flag_needs_the_line() {
        let chunks = "chunks 16384 65536 262144\n";
        let ro = profile_flag("ro_compat");
        let cases = [
            (format!("{FORMAT}{HASH}{chunks}"), "line 6: chunks line with no chunk-profile flag"),
            (format!("{FORMAT}{HASH}{ro}"), "line 6: chunk-profile flag with no chunks line"),
            (format!("{FORMAT}{HASH}{chunks}{}", profile_flag("compat")), "line 7: the feature chunk-profile must be ro_compat"),
            (format!("{FORMAT}{HASH}{}{chunks}", profile_flag("incompat")), "line 6: the feature chunk-profile must be ro_compat"),
            (format!("{FORMAT}{HASH}{chunks}{ro}{chunks}"), "line 8: two chunks lines"),
        ];
        for (text, want) in cases {
            let err = parse(Path::new(STORE), &text).expect_err(want).to_string();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    /// The `hash-sha256` flag line of this build, of the class `class`.
    fn sha256_flag(class: &str) -> String {
        format!("{class} {HASH_SHA256_FLAG} {HASH_SHA256_RELEASE}\n")
    }

    /// D-11: a `hash sha256` line with no `hash-sha256` flag is M9 at the
    /// hash line.
    #[test]
    fn hash_sha256_needs_the_incompat_flag() {
        let err = parse(Path::new(STORE), &format!("{FORMAT}hash sha256\n")).expect_err("refused").to_string();
        assert!(err.contains("line 5: hash sha256 with no hash-sha256 flag"), "{err}");
    }

    /// D-11: the `hash-sha256` flag is incompat (M9 at the flag line).
    #[test]
    fn the_hash_sha256_flag_must_be_incompat() {
        for (class, k) in [("ro_compat", 6), ("compat", 6)] {
            let text = format!("{FORMAT}hash sha256\n{}", sha256_flag(class));
            let err = parse(Path::new(STORE), &text).expect_err(class).to_string();
            assert!(err.contains(&format!("line {k}: the feature hash-sha256 must be incompat")), "{class}: {err}");
        }
        let text = format!("{FORMAT}{}{HASH}", sha256_flag("compat"));
        let err = parse(Path::new(STORE), &text).expect_err("compat flag, no sha256 line").to_string();
        assert!(err.contains("line 5: the feature hash-sha256 must be incompat"), "{err}");
    }

    /// D-11: the flag with no `hash sha256` line is valid (the store may
    /// still hold SHA-256 objects after the hash went back).
    #[test]
    fn the_hash_sha256_flag_without_the_line_is_valid() {
        let text = format!("{FORMAT}{HASH}{}", sha256_flag("incompat"));
        let h = parse(Path::new(STORE), &text).unwrap();
        assert_eq!(h.hash(), Some("blake3-256"));
        assert_eq!(decide(Path::new(STORE), &h, Want::Write).unwrap(), Access::ReadWrite);
        assert_eq!(h.to_text(), text);
    }

    /// D-11: the header of a new SHA-256 store has the flag right after the
    /// hash line; the default header does not change.
    #[test]
    fn marker_of_sha256_has_the_flag() {
        let sha = chunk_store::hasher_by_name("sha256").unwrap();
        assert_eq!(marker(sha, NODE), format!("{FORMAT}hash sha256\n{}", sha256_flag("incompat")));
        assert_eq!(marker(DEFAULT_HASHER, NODE), format!("{FORMAT}{HASH}"));
        let h = parse(Path::new(STORE), &marker(sha, NODE)).unwrap();
        assert_eq!(h.flags().cloned().collect::<Vec<_>>(), [
                Flag { class: Class::Incompat, name: REFS_FLAG.to_string(), release: REFS_RELEASE.to_string() },
                Flag { class: Class::Incompat, name: ENGINE_FLAG.to_string(), release: ENGINE_RELEASE.to_string() },
                hash_flag(sha).unwrap()
            ]
        );
    }

    /// T-41-58: the `rehash-of` line names the node of the source store; the
    /// header of a rehash copy round-trips, and every open decision refuses
    /// it until the file `REHASH-DONE` is there. A copy is never refused
    /// because of the line itself.
    #[test]
    fn a_rehash_copy_is_refused_until_it_is_done() {
        let d = tempfile::tempdir().unwrap();
        let sha = &chunk_store::hash::Sha256;
        let text = marker_copy(sha, ChunkProfile::DEFAULT, None, NODE);
        assert!(text.ends_with(&format!("rehash-of {NODE_HEX}\n")), "{text}");
        let h = parse(d.path(), &text).unwrap();
        assert_eq!((h.rehash_of(), h.node(), h.hash()), (Some(NODE), Some(NODE), Some("sha256")));
        assert_eq!(h.to_text(), text, "the line is kept in its place");
        for want in ALL {
            let e = decide(d.path(), &h, want).unwrap_err().to_string();
            assert!(e.contains("is not done: run the same slicefs rehash command again"), "{want:?}: {e}");
        }
        // The command that writes the copy decides the flags only.
        std::fs::write(d.path().join(FORMAT_FILE), &text).unwrap();
        assert_eq!(check_copy_target(d.path()).unwrap(), h);
        write_done(d.path()).unwrap();
        for want in ALL {
            assert_eq!(decide(d.path(), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
        }
        assert!(!d.path().join(format!("{REHASH_DONE_FILE}.tmp.{}", std::process::id())).exists(), "no temp file is left");
    }

    /// A store that is no copy has no `rehash-of` line and is no target of a
    /// copy; a bad or a second `rehash-of` line is M9; a copy with an unknown
    /// incompat flag is refused by the command that writes it.
    #[test]
    fn the_rehash_of_line_is_checked() {
        let store = Path::new(STORE);
        let plain = format!("{FORMAT}{HASH}");
        assert_eq!(parse(store, &plain).unwrap().rehash_of(), None);
        for (line, why) in [
            ("rehash-of\n", "line 6: bad rehash-of line"),
            ("rehash-of 00\n", "line 6: bad rehash-of line"),
            ("rehash-of 000102030405060708090A0B0C0D0E0F\n", "line 6: bad rehash-of line"),
            ("rehash-of 000102030405060708090a0b0c0d0e0f x\n", "line 6: bad rehash-of line"),
        ] {
            let e = parse(store, &format!("{FORMAT}{HASH}{line}")).unwrap_err().to_string();
            assert!(e.contains(why), "{line:?}: {e}");
        }
        let two = format!("{FORMAT}{HASH}rehash-of {NODE_HEX}\nrehash-of {NODE_HEX}\n");
        assert!(parse(store, &two).unwrap_err().to_string().contains("line 7: two rehash-of lines"));

        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FORMAT_FILE), &plain).unwrap();
        let e = check_copy_target(d.path()).unwrap_err().to_string();
        assert!(e.contains("is not a copy that slicefs rehash writes"), "{e}");
        let unknown = format!("{FORMAT}{HASH}{INCOMPAT}rehash-of {NODE_HEX}\n");
        std::fs::write(d.path().join(FORMAT_FILE), unknown).unwrap();
        assert!(check_copy_target(d.path()).unwrap_err().to_string().contains("test-new-feature"));
    }

    /// [Chunks line]: a `chunks` line has three sizes in decimal digits
    /// that `ChunkProfile::new` accepts; anything else is M9, never a panic.
    #[test]
    fn a_bad_chunks_line_is_refused() {
        let ro = profile_flag("ro_compat");
        for line in [
            "chunks 16384 65536",
            "chunks 16384 65536 262144 1",
            "chunks +16384 65536 262144",
            "chunks 16384 65536 0x40000",
            "chunks 12288 24576 49152",
            "chunks 65536 16384 262144",
            "chunks 32 256 1024",
            "chunks 4096 8192 33554432",
            "chunks 8192 16384 67108864",
            "chunks 16384 65536 99999999999",
        ] {
            let err = parse(Path::new(STORE), &format!("{FORMAT}{HASH}{line}\n{ro}")).expect_err(line).to_string();
            assert!(err.contains("line 6: bad chunks line"), "{line}: {err}");
        }
    }

    /// [Chunks line]: a header with a profile opens read and write for
    /// every `Want` (the flag is known here) and writes back byte for byte.
    #[test]
    fn a_profile_header_round_trips() {
        let (chunks, ro) = ("chunks 16384 65536 262144\n", profile_flag("ro_compat"));
        for text in [format!("{FORMAT}{HASH}{chunks}{ro}"), format!("{FORMAT}{HASH}{ro}{chunks}")] {
            let h = parse(Path::new(STORE), &text).unwrap();
            assert_eq!(h.chunk_profile(), Some(ChunkProfile::new(16384, 65536, 262144).unwrap()));
            for want in ALL {
                assert_eq!(decide(Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
            }
            assert_eq!(h.to_text(), text);
        }
        let h = parse(Path::new(STORE), &format!("{FORMAT}{HASH}chunks 4096 8192 32768\n{ro}")).unwrap();
        assert_eq!(h.chunk_profile(), Some(ChunkProfile::DEFAULT));
    }

    const SALT: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    /// The `boundary-salt` flag line of this build, of the class `class`.
    fn salt_flag(class: &str) -> String {
        format!("{class} {BOUNDARY_SALT_FLAG} {BOUNDARY_SALT_RELEASE}\n")
    }

    /// D-10: a salt line is two words, the second 64 lowercase hex digits;
    /// anything else is M9 `bad boundary-salt line`, a second line is M9
    /// `two boundary-salt lines`.
    #[test]
    fn boundary_salt_line_errors() {
        let ro = salt_flag("ro_compat");
        let short = &SALT[..63];
        let long = format!("{SALT}0");
        let upper = SALT.to_uppercase();
        let non_hex = format!("g{}", &SALT[1..]);
        let lines = [
            "boundary-salt".to_string(),
            "boundary-salt ".to_string(),
            format!("boundary-salt {short}"),
            format!("boundary-salt {long}"),
            format!("boundary-salt {upper}"),
            format!("boundary-salt {non_hex}"),
            format!("boundary-salt {SALT} {SALT}"),
            format!("boundary-salt {SALT} x"),
        ];
        for line in lines {
            let err = parse(Path::new(STORE), &format!("{FORMAT}{HASH}{line}\n{ro}")).expect_err(&line).to_string();
            assert!(err.contains("line 6: bad boundary-salt line"), "{line:?}: {err}");
        }
        let two = format!("{FORMAT}{HASH}boundary-salt {SALT}\n{ro}boundary-salt {SALT}\n");
        let err = parse(Path::new(STORE), &two).expect_err("two lines").to_string();
        assert!(err.contains("line 8: two boundary-salt lines"), "{err}");
    }

    /// D-10: the salt line and the `boundary-salt` flag come together or
    /// not at all, and the flag is ro_compat (M9 with the line number); a
    /// valid pair parses, opens read and write and writes back as it is.
    #[test]
    fn boundary_salt_pairing() {
        let line = format!("boundary-salt {SALT}\n");
        let cases = [
            (format!("{FORMAT}{HASH}{line}"), "line 6: boundary-salt line with no boundary-salt flag"),
            (format!("{FORMAT}{HASH}{}", salt_flag("ro_compat")), "line 6: boundary-salt flag with no boundary-salt line"),
            (format!("{FORMAT}{HASH}{}", salt_flag("compat")), "line 6: boundary-salt flag with no boundary-salt line"),
            (format!("{FORMAT}{HASH}{line}{}", salt_flag("compat")), "line 7: the feature boundary-salt must be ro_compat"),
            (format!("{FORMAT}{HASH}{}{line}", salt_flag("incompat")), "line 6: the feature boundary-salt must be ro_compat"),
        ];
        for (text, want) in cases {
            let err = parse(Path::new(STORE), &text).expect_err(want).to_string();
            assert!(err.contains(want), "{text:?}: {err}");
        }
        let ro = salt_flag("ro_compat");
        for text in [format!("{FORMAT}{HASH}{line}{ro}"), format!("{FORMAT}{HASH}{ro}{line}")] {
            let h = parse(Path::new(STORE), &text).unwrap();
            assert_eq!(h.boundary_salt().map(|s| salt_hex(&s)).as_deref(), Some(SALT));
            for want in ALL {
                assert_eq!(decide(Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
            }
            assert_eq!(h.to_text(), text);
        }
        let none = parse(Path::new(STORE), &format!("{FORMAT}{HASH}")).unwrap();
        assert_eq!(none.boundary_salt(), None);
    }

    /// D-10: `marker_with_salt` writes the salt line and its flag after the
    /// chunks lines, and the default marker has neither.
    #[test]
    fn marker_with_salt_has_the_line_and_the_flag() {
        let salt = parse_salt_hex(SALT).unwrap();
        assert_eq!(salt_hex(&salt), SALT);
        assert_eq!(marker_with_salt(DEFAULT_HASHER, ChunkProfile::DEFAULT, None, NODE), marker(DEFAULT_HASHER, NODE));
        assert_eq!(
            marker_with_salt(DEFAULT_HASHER, ChunkProfile::DEFAULT, Some(salt), NODE),
            format!("{FORMAT}{HASH}boundary-salt {SALT}\n{}", salt_flag("ro_compat"))
        );
        let p = ChunkProfile::new(16384, 65536, 262144).unwrap();
        let text = marker_with_salt(DEFAULT_HASHER, p, Some(salt), NODE);
        let h = parse(Path::new(STORE), &text).unwrap();
        assert_eq!((h.chunk_profile(), h.boundary_salt()), (Some(p), Some(salt)));
        assert_eq!(h.to_text(), text);
    }

    const FIRST: &str = "slicefs-store 10 (x)\n";
    const NODE_LINE: &str = "node 000102030405060708090a0b0c0d0e0f\n";

    /// The `refs` flag line of this build, of the class `class`.
    fn refs_flag(class: &str) -> String {
        format!("{class} {REFS_FLAG} {REFS_RELEASE}\n")
    }

    /// REG-03: the node line and the incompat `refs` flag come together, and
    /// a format 10 header has both, and the incompat `engine` flag (M9 with
    /// the line number).
    #[test]
    fn the_node_line_and_the_refs_flag_come_together() {
        let cases = [
            (format!("{FIRST}{HASH}"), "line 1: a format 10 header needs a node line"),
            (format!("{FIRST}{NODE_LINE}{HASH}"), "line 2: node line with no refs flag"),
            (format!("{FIRST}{}{HASH}", refs_flag("incompat")), "line 2: refs flag with no node line"),
            (format!("{FIRST}{NODE_LINE}{}", refs_flag("ro_compat")), "line 3: the feature refs must be incompat"),
            (format!("{FIRST}{NODE_LINE}{}", refs_flag("compat")), "line 3: the feature refs must be incompat"),
            (format!("{FIRST}{NODE_LINE}{NODE_LINE}{}", refs_flag("incompat")), "line 3: two node lines"),
        ];
        for (text, want) in cases {
            let err = parse(Path::new(STORE), &text).expect_err(want).to_string();
            assert!(err.contains(want), "{text:?}: {err}");
        }
        let engine = format!("incompat {ENGINE_FLAG} {ENGINE_RELEASE}\n");
        let ok = format!("{FIRST}{NODE_LINE}{}{engine}{HASH}", refs_flag("incompat"));
        let h = parse(Path::new(STORE), &ok).unwrap();
        assert_eq!(h.node(), Some(NODE));
        assert_eq!(h.to_text(), ok);
        for want in ALL {
            assert_eq!(decide(Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
        }
    }

    /// A format 10 header has the incompat flag `engine`: without it, or with
    /// another class, the header is refused (M9 with the line number).
    #[test]
    fn the_engine_flag_is_in_every_format_10_header_and_is_incompat() {
        let refs = refs_flag("incompat");
        let none = format!("{FIRST}{NODE_LINE}{refs}{HASH}");
        let err = parse(Path::new(STORE), &none).expect_err("no engine flag").to_string();
        assert!(err.contains("line 1: a format 10 header needs the engine flag"), "{err}");
        for class in ["ro_compat", "compat"] {
            let text = format!("{FIRST}{NODE_LINE}{refs}{class} {ENGINE_FLAG} {ENGINE_RELEASE}\n{HASH}");
            let err = parse(Path::new(STORE), &text).expect_err(class).to_string();
            assert!(err.contains("line 4: the feature engine must be incompat"), "{class}: {err}");
        }
        // The flag is known: no refusal for it, and the header of this build has it.
        let h = parse(Path::new(STORE), &marker(DEFAULT_HASHER, NODE)).unwrap();
        assert!(h.flags().any(|f| f.name == ENGINE_FLAG && f.class == Class::Incompat));
        assert!(KNOWN_FLAGS.contains(&ENGINE_FLAG));
    }

    /// REG-03, T-31-17: a node line is two words, the second 32 lowercase hex
    /// digits; anything else is M9 `bad node line`.
    #[test]
    fn a_bad_node_line_is_refused() {
        let flag = refs_flag("incompat");
        let lines = [
            "node".to_string(),
            "node ".to_string(),
            format!("node {}", &NODE_HEX[..31]),
            format!("node {NODE_HEX}0"),
            format!("node {}", NODE_HEX.to_uppercase()),
            format!("node g{}", &NODE_HEX[1..]),
            format!("node {NODE_HEX} {NODE_HEX}"),
            format!("node {NODE_HEX} x"),
        ];
        for line in lines {
            let err = parse(Path::new(STORE), &format!("{FIRST}{line}\n{flag}{HASH}")).expect_err(&line).to_string();
            assert!(err.contains("line 2: bad node line"), "{line:?}: {err}");
        }
        assert_eq!(parse_node_hex(NODE_HEX), Some(NODE));
        assert_eq!(node_hex(&NODE), NODE_HEX);
    }

    /// REG-03: an older build (one that does not know `refs`) refuses the
    /// store by the incompat flag, whatever the number says.
    #[test]
    fn an_unknown_refs_flag_is_refused_by_the_decision() {
        let text = format!("{FORMAT}{HASH}{INCOMPAT}");
        let err = decide_text(&text, Want::Read).expect_err("refused").to_string();
        assert!(err.contains("test-new-feature") && err.contains("cannot open"), "{err}");
        assert!(KNOWN_FLAGS.contains(&REFS_FLAG));
    }

    /// D-10, D-11: a rewrite of the header (the flag that SHA-256 needs, added
    /// by `ensure_hash_flag`) keeps the salt line and its flag in their order.
    #[test]
    fn a_rewrite_keeps_the_boundary_salt_line() {
        let d = tempfile::tempdir().unwrap();
        let (line, ro) = (format!("boundary-salt {SALT}\n"), salt_flag("ro_compat"));
        let old = format!("{FORMAT}{HASH}{line}{ro}");
        std::fs::write(d.path().join(FORMAT_FILE), &old).unwrap();
        assert!(crate::content::ensure_hash_flag(d.path(), &chunk_store::hash::Sha256).unwrap());
        assert_eq!(read(d.path()).unwrap().unwrap(), format!("{old}{}", sha256_flag("incompat")));
    }

    /// [Compat], [Parse order]: a rewrite by `ensure_hash_flag` keeps every
    /// flag line and every unknown line in its order; only the new flag is
    /// added, at the end.
    #[test]
    fn compat_flags_and_unknown_lines_are_kept_on_rewrite() {
        let d = tempfile::tempdir().unwrap();
        let line = "chunk-profile 16 64 256\n";
        let old = format!("{FORMAT}{COMPAT}{line}{HASH}");
        std::fs::write(d.path().join(FORMAT_FILE), &old).unwrap();
        assert!(crate::content::ensure_hash_flag(d.path(), &chunk_store::hash::Sha256).unwrap());
        assert_eq!(read(d.path()).unwrap().unwrap(), format!("{old}{}", sha256_flag("incompat")));
    }

    /// T-21.1-01: the read is bounded to 64 KiB, and the header is UTF-8 text.
    #[test]
    fn a_large_header_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let max = format!("{FORMAT}{}\n", "x".repeat(MAX_HEADER - FORMAT.len() - 1));
        assert_eq!(max.len(), MAX_HEADER);
        std::fs::write(d.path().join(FORMAT_FILE), &max).unwrap();
        assert_eq!(read(d.path()).unwrap().map(|s| s.len()), Some(MAX_HEADER), "64 KiB is read");
        std::fs::write(d.path().join(FORMAT_FILE), format!("{max}x")).unwrap();
        let err = read(d.path()).expect_err("refused").to_string();
        assert!(err.contains("larger than 64 KiB"), "{err}");
        std::fs::write(d.path().join(FORMAT_FILE), b"slicefs-store 8 \xff\xfe\n").unwrap();
        let err = read(d.path()).expect_err("not UTF-8");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    }

    #[test]
    fn the_byte_core_keeps_the_header_rules() {
        let a64 = "a".repeat(64);
        for n in ["a", "a-b", "a1", a64.as_str()] {
            assert!(valid_name_bytes(n.as_bytes()), "{n}");
        }
        let a65 = "a".repeat(65);
        for n in ["", "A", "-a", "a-", "a--b", "a_b", a65.as_str()] {
            assert!(!valid_name_bytes(n.as_bytes()), "{n}");
        }
        let (g32, g33) = ("r".repeat(32), "r".repeat(33));
        assert!(valid_release_bytes(b"r") && valid_release_bytes(g32.as_bytes()));
        for r in ["", "a b", g33.as_str()] {
            assert!(!valid_release_bytes(r.as_bytes()), "{r}");
        }
        let first = |l: &str| first_line_number(l.as_bytes());
        assert_eq!(first("slicefs-store 7"), Some(7));
        assert_eq!(first("slicefs-store 07 free text"), Some(7));
        assert_eq!(first("slicefs-store 4294967295"), Some(u32::MAX));
        for l in ["slicefs-store 4294967296", "slicefs-store +7", "slicefs-store ", "slicefs-store 7x", "slicefs-storE 7"] {
            assert_eq!(first(l), None, "{l}");
        }
        assert_eq!(Class::from_word_bytes(b"compat"), Some(Class::Compat));
        assert_eq!(Class::from_word_bytes(b"ro_compat"), Some(Class::RoCompat));
        assert_eq!(Class::from_word_bytes(b"incompat"), Some(Class::Incompat));
        assert_eq!(Class::from_word_bytes(b"compatx"), None);
        assert_eq!(Class::from_word_bytes(b""), None);
    }
}

// Kani proofs of the byte-level core (TSAFE-04). Each harness writes its
// bound. Run with scripts/safety/kani.sh.
#[cfg(kani)]
mod proofs {
    use super::*;

    // Bound: names up to 8 bytes (the real limit is 64; the loops are the same).
    #[kani::proof]
    #[kani::unwind(10)]
    fn name_bytes_total() {
        let b: [u8; 8] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 8);
        let _ = valid_name_bytes(&b[..n]);
    }

    // Bound: releases up to 8 bytes (the real limit is 32; the loop is the same).
    #[kani::proof]
    #[kani::unwind(10)]
    fn release_bytes_total() {
        let b: [u8; 8] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 8);
        let _ = valid_release_bytes(&b[..n]);
    }

    // Bound: the 14 prefix bytes and 12 symbolic bytes (u32::MAX has 10
    // digits, so 12 bytes reach the overflow). Some(v) means that every
    // byte before the first space is a digit.
    #[kani::proof]
    #[kani::unwind(28)]
    fn first_line_number_total() {
        let tail: [u8; 12] = kani::any();
        let mut line = [0u8; 26];
        line[..14].copy_from_slice(b"slicefs-store ");
        line[14..].copy_from_slice(&tail);
        if first_line_number(&line).is_some() {
            let end = tail.iter().position(|&b| b == b' ').unwrap_or(tail.len());
            assert!(end > 0 && tail[..end].iter().all(u8::is_ascii_digit));
        }
    }

    // Bound: class words up to 9 bytes (the longest word, `ro_compat`, has 9).
    #[kani::proof]
    #[kani::unwind(10)]
    fn class_word_total() {
        let b: [u8; 9] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 9);
        let _ = Class::from_word_bytes(&b[..n]);
    }
}
