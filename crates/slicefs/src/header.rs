//! The store header: the text object under the create-once tag `sys/format`.
//!
//! The header is an engine object of kind `K_FORMAT` (10), named by the tag
//! [`FORMAT_TAG`]. There is no `FORMAT` file. The id of the object is made
//! with the hash of the store, so its first byte (the tag byte of the id)
//! names the hash: an open reads the tag, sets the hash of the engine store
//! from that byte, and only then reads the object and any other object.
//!
//! The first line of the text names the store format (`slicefs-store 11 ...`).
//! Each later line is one item: the store setting `node <hex>` (the random ID
//! of the store, 16 bytes, with the incompat flag `refs`), the store setting
//! `hash <name>` (the hash of the store; it must be the hash of the id of the
//! header), the store setting `chunks <min> <avg> <max>` (the chunk profile,
//! with the ro_compat flag `chunk-profile`), the store setting
//! `boundary-salt <hex>` (the key of the boundary hash of the metadata
//! trees, with the ro_compat flag `boundary-salt`), or a feature flag `<class> <name> <release>`, where the class is
//! `compat`, `ro_compat` or `incompat` and the release is the lowest SliceFS
//! release that knows the flag (shown in messages, never compared).
//!
//! The open decision ([`decide`]) collects the flags first. The strongest
//! unknown flag decides: an unknown incompat flag refuses the store, an
//! unknown ro_compat flag gives read-only access (a write is refused; the
//! only thing that such a reader writes is its hold lease: lease records only,
//! never data), an unknown compat flag changes nothing. A line of an unknown kind is
//! allowed only next to an unknown flag (it belongs to that feature).
//!
//! A tag is made one time, so the header of a store never changes. A directory
//! with a `FORMAT` file (the header of an older SliceFS) is refused with the
//! number in that file.
//!
//! A rehash copy (`rehash-of` line) is not done until the create-once tag
//! [`REHASH_DONE_TAG`] exists; until then every open is refused.

use std::path::Path;

use chunk_store::{hasher_by_tag, ChunkProfile, ObjectHasher, DEFAULT_HASHER};
use metadata::kinds::{K_CHUNK, K_FORMAT};
use crate::{HostPlaces, StoreOpener};
use storage_engine::{Reader, Store, Writer};

/// The header file of an older store (format 9 and before, and the first
/// build of format 10). This build never writes it: a directory that has it is
/// refused.
pub const FORMAT_FILE: &str = "FORMAT";
/// The create-once tag of the header of a store.
pub const FORMAT_TAG: &str = "sys/format";
/// The create-once tag of a finished rehash copy (`slicefs rehash SRC DST`),
/// made last. A copy that has a `rehash-of` line and no such tag is not done
/// and does not open.
pub const REHASH_DONE_TAG: &str = "sys/rehash-done";
/// The store format number that this build reads and writes.
pub const FORMAT_NUMBER: u32 = 11;
/// The store format of a tag record in the layout of SliceFS 0.1.0: every
/// build that wrote that layout under [`FORMAT_TAG`] wrote format 10.
const FORMAT_10: u32 = 10;
/// The first line that this build writes.
pub const FORMAT: &str = "slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)\n";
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
/// files of older formats. Every header of format 10 and later has it; an
/// older build must not open the store.
pub const ENGINE_FLAG: &str = "engine";
/// The release word of the `engine` flag: the first release that writes it
/// (the milestone v2.5). Tests use this constant, never its text.
pub const ENGINE_RELEASE: &str = "v2.5";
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
    /// when the copy is done (the tag [`REHASH_DONE_TAG`] is there).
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
    format!("{store} has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header.")
}

/// The refusal of a directory that has a `FORMAT` file: the store of an older
/// SliceFS. It names the number in the file and says that no tool converts the
/// store.
pub fn msg_format_file(store: &Path, n: u32) -> String {
    let store = store.display();
    format!("{store}: store format {n} in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).")
}

/// The refusal of a second create of the header: the tag exists.
pub fn msg_store_exists(store: &Path) -> String {
    let store = store.display();
    format!("{store}: the store exists: sys/format is there. A store is made one time: use a new directory.")
}

/// The refusal of a header whose `hash` line names another hash than the id of
/// the header object.
pub fn msg_hash_id_differs(store: &Path, line: &str, id: &str) -> String {
    let store = store.display();
    format!("{store}: the header says hash {line}, but its object id is made with {id}. The store is damaged or was edited.")
}

fn msg_bad_format_object(store: &Path, what: &str) -> String {
    let store = store.display();
    format!("{store}: the tag sys/format is not a store header: {what}")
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
    let (store, known) = (store.display(), FORMAT_NUMBER);
    format!("{store} was made by a development build of SliceFS (flat metadata maps). This SliceFS reads store format {known} only, and no migration tool exists. Copy the files into a new store with the steps in docs/user/upgrade.md.")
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
    format!("{store} can only be mounted read-only (feature {name} needs SliceFS {release} or later to write), so the option --hash is refused. A store has one hash for all its life.")
}

/// A ro_compat mount of a store whose write log has `n` records to replay.
pub fn msg_log_pending(store: &Path, n: usize, flag: &Flag) -> String {
    let (store, name, release) = (store.display(), &flag.name, &flag.release);
    format!("{store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later.")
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

/// An engine error as an I/O error (the text of the engine error stays).
fn engine_io(e: storage_engine::Error) -> std::io::Error {
    std::io::Error::other(chunk_store::engine::map_err(e))
}

/// Refuse a directory that has a `FORMAT` file: the header of an older
/// SliceFS. The message names the number in the first line of the file.
fn refuse_format_file(store: &Path) -> std::io::Result<()> {
    // An S3 store is of the engine format only: a FORMAT file is a file of a
    // directory.
    if crate::store_spec::StoreSpec::is_s3(store) {
        return Ok(());
    }
    let Some(line) = crate::backend::dir::old_format_line(store)? else {
        return Ok(());
    };
    Err(refuse(match first_line_number(&line) {
        Some(n) => msg_format_file(store, n),
        None => msg_unknown_format(store, &String::from_utf8_lossy(&line)),
    }))
}

/// Read the header text of `store` (`None`: no header). A directory with a
/// `FORMAT` file is refused first ([`msg_format_file`]). A directory that is
/// no engine store (no `name/`) has no header, and nothing is made in it: a
/// read writes nothing.
///
/// Reads at most [`MAX_HEADER`] bytes: a larger text, one that is not UTF-8
/// and one whose `hash` line is not the hash of its id are errors
/// ([`read_text`]).
///
/// The engine store comes from the factory of `app` (a bare open).
pub fn read(app: &impl StoreOpener, store: &Path) -> std::io::Result<Option<String>> {
    refuse_format_file(store)?;
    // The open makes the engine directories, so it comes last.
    if !has_engine_dirs(store) {
        return Ok(None);
    }
    read_text(store, &open_bare(app, store)?)
}

/// The bare engine store of the path `store` from the factory of `app`.
fn open_bare(app: &impl StoreOpener, store: &Path) -> std::io::Result<Store> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    crate::store_spec::open_store(app, &spec, &crate::OpenMode::bare())
}

/// True when `store` can hold an engine store: a directory with the directory
/// `name/` (a read makes nothing in any other directory), or an S3 store (a
/// read of a store that is not there finds no tag).
fn has_engine_dirs(store: &Path) -> bool {
    crate::store_spec::StoreSpec::is_s3(store) || crate::backend::dir::has_names(store)
}

/// The header text of the engine store `engine` (`None`: the tag
/// [`FORMAT_TAG`] is not there). `label` names the store in messages.
///
/// The first byte of the id of the object names the hash of the store, so the
/// hash of a copy of `engine` is set from it before the object is read. The
/// `hash` line of the text must name the same hash.
pub fn read_text(label: &Path, engine: &Store) -> std::io::Result<Option<String>> {
    let commit = match engine.tag(FORMAT_TAG) {
        Ok(commit) => commit,
        Err(storage_engine::Error::NotFound) => return Ok(None),
        // The tag record of a format 10 store (SliceFS 0.1.0) has another
        // layout, so this build cannot read the header object and its number
        // (#621). Such a record gives the refusal of an older format.
        Err(e @ storage_engine::Error::Corrupt(_)) => {
            return Err(match engine.format_10_tag_kind(FORMAT_TAG) {
                Ok(Some(K_FORMAT)) => refuse(msg_older(label, FORMAT_10)),
                _ => engine_io(e),
            });
        }
        Err(e) => return Err(engine_io(e)),
    };
    if commit.kind != K_FORMAT {
        return Err(refuse(msg_bad_format_object(label, &format!("its kind is {}, not {K_FORMAT}", commit.kind))));
    }
    let hasher = hasher_by_tag(commit.root.tag())
        .ok_or_else(|| refuse(msg_bad_format_object(label, &format!("the id tag byte {:#04x} names no hash that this SliceFS knows", commit.root.tag()))))?;
    let mut engine = engine.clone();
    engine.hasher = hasher;
    let bytes = Reader::open_tag(&engine, FORMAT_TAG, false).and_then(|r| r.get(&commit.root)).map_err(engine_io)?;
    if bytes.len() > MAX_HEADER {
        return Err(refuse(msg_too_large(label)));
    }
    let text = String::from_utf8(bytes).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, msg_not_text(label)))?;
    let line = text.lines().find_map(|l| l.strip_prefix("hash ")).unwrap_or(DEFAULT_HASHER.name());
    if line != hasher.name() {
        return Err(refuse(msg_hash_id_differs(label, line, hasher.name())));
    }
    Ok(Some(text))
}

/// The parsed header of `store`, with no decision on its flags (`None`: no
/// header). For the commands that make a store, and for a rehash copy that is
/// not done.
///
/// The engine store comes from the factory of `app`.
pub fn read_parsed(app: &impl StoreOpener, store: &Path) -> std::io::Result<Option<Header>> {
    read(app, store)?.map(|text| parse(store, &text)).transpose()
}

/// True when the rehash copy `store` is done: the tag [`REHASH_DONE_TAG`]
/// exists. A directory with no engine store is not done. An engine error is an
/// error, never "not done".
///
/// The engine store comes from the factory of `app` (a bare open).
pub fn rehash_done(app: &impl StoreOpener, store: &Path) -> std::io::Result<bool> {
    if !has_engine_dirs(store) {
        return Ok(false);
    }
    rehash_done_on(&open_bare(app, store)?)
}

/// [`rehash_done`] for an engine store.
pub fn rehash_done_on(engine: &Store) -> std::io::Result<bool> {
    match engine.tag(REHASH_DONE_TAG) {
        Ok(_) => Ok(true),
        Err(storage_engine::Error::NotFound) => Ok(false),
        Err(e) => Err(engine_io(e)),
    }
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
/// incompat; the flag with no `hash sha256` line is not refused. The `node
/// <32 lowercase hex>` line (at most one) and the flag [`REFS_FLAG`] come
/// together, the flag is incompat, and a header of this format has both. It
/// also has the incompat flag [`ENGINE_FLAG`].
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
        (None, None) => return Err(refuse(msg_bad_line(store, 1, &format!("a format {FORMAT_NUMBER} header needs a node line"), first))),
        _ => {}
    }
    // The `engine` flag is in every header of this format, and it is incompat.
    match lines.iter().position(|l| matches!(l, Line::Flag(f) if f.name == ENGINE_FLAG)) {
        None => return Err(refuse(msg_bad_line(store, 1, &format!("a format {FORMAT_NUMBER} header needs the engine flag"), first))),
        Some(j) if !matches!(&lines[j], Line::Flag(f) if f.class == Class::Incompat) => {
            return Err(bad_at(j, "the feature engine must be incompat"));
        }
        Some(_) => {}
    }
    // A `hash sha256` line needs the `hash-sha256` flag, and the flag is
    // incompat. The flag with no such line is not refused.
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
///
/// The done tag of a rehash copy is read through the factory of `app`, and a
/// flag that `app` knows ([`StoreOpener::knows_flag`]) is known.
pub fn decide(app: &impl StoreOpener, store: &Path, header: &Header, want: Want) -> std::io::Result<Access> {
    // A rehash copy that is not done never opens: its head may name objects
    // that are not written yet.
    if header.rehash_of().is_some() && !rehash_done(app, store)? {
        return Err(refuse(msg_copy_not_done(store)));
    }
    decide_flags(app, store, header, want)
}

/// The part of [`decide`] that reads the flags (and not the done rule of a
/// rehash copy): `slicefs rehash` opens the copy that it writes with it.
fn decide_flags(app: &impl StoreOpener, store: &Path, header: &Header, want: Want) -> std::io::Result<Access> {
    let known = |f: &Flag| KNOWN_FLAGS.contains(&f.name.as_str()) || app.knows_flag(&f.name);
    let unknown: Vec<&Flag> = header.flags().filter(|f| !known(f)).collect();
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
/// No header: a store with data (a tag or a branch that is not the header,
/// [`has_data`]) is refused, for every `want`. A store with no data is new:
/// with `Want::Write` it gets a new header ([`create`]) and the check goes on
/// with it; with `Want::Read` or `Want::Mount` nothing is written and the
/// access is read and write (`header: None`; a mount needs a branch, and
/// `load_store` refuses a store with no committed state).
///
/// The reads and the header write of the store go through the factory of
/// `app`.
pub fn check(app: &impl StoreOpener, store: &Path, want: Want) -> std::io::Result<Opened> {
    check_with_lines(app, store, want, DEFAULT_HASHER, ChunkProfile::DEFAULT, None, &[])
}

/// [`check`], where a new store gets the header of `hasher` (`--hash`),
/// `profile` (`--chunk-profile`) and `salt` (`--boundary-salt`), and the
/// lines `lines` at the end of its header (the hidden option `--format-line`
/// of `seed`, for the tests of unknown flags). The salt is used only for the
/// header of a new store. The whole text is parsed first: a bad line makes
/// nothing. The lines are the flags that the caller chose for the store, so a
/// store that this call makes with lines is not decided: its flags do not
/// refuse the command that made it.
pub fn check_with_lines(
    app: &impl StoreOpener,
    store: &Path,
    want: Want,
    hasher: &dyn ObjectHasher,
    profile: ChunkProfile,
    salt: Option<[u8; 32]>,
    lines: &[String],
) -> std::io::Result<Opened> {
    let mut made = false;
    let text = match read(app, store)? {
        Some(text) => text,
        None if has_data(app, store)? => return Err(refuse(msg_no_header(store))),
        None if want == Want::Write => {
            match create_with(app, store, hasher, profile, salt, lines) {
                Ok(()) => made = true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            read(app, store)?.ok_or_else(|| refuse(format!("{}: the tag sys/format is missing after its write", store.display())))?
        }
        None => return Ok(Opened { header: None, access: Access::ReadWrite }),
    };
    let header = parse(store, &text)?;
    if made && !lines.is_empty() {
        return Ok(Opened { header: Some(header), access: Access::ReadWrite });
    }
    let access = decide(app, store, &header, want)?;
    Ok(Opened { header: Some(header), access })
}

/// The header of the new store of a rehash copy, for the command that writes
/// the copy. The flags are decided as for a write ([`Want::Write`]); the
/// done rule of [`decide`] is not applied, because the copy is not done yet.
/// A store with no `rehash-of` line is an error.
pub fn check_copy_target(app: &impl StoreOpener, store: &Path) -> std::io::Result<Header> {
    let text = read(app, store)?.ok_or_else(|| refuse(msg_no_header(store)))?;
    let header = parse(store, &text)?;
    if header.rehash_of().is_none() {
        return Err(refuse(format!("{} is not a copy that slicefs rehash writes (its header has no rehash-of line)", store.display())));
    }
    decide_flags(app, store, &header, Want::Write)?;
    Ok(header)
}

/// True when `store` holds data that no header names: a tag or a branch,
/// through the engine, for every backend. Packs alone are no data: a crash
/// between the upload of the pack of the header and the publish of its tag
/// leaves a pack that nothing names, and the store is still new. Lists one
/// entry of each, not the full list.
///
/// A directory with no `name/` and no `branch/` has no data, and it is not
/// opened: an open makes the engine directories, and a check must make
/// nothing in a directory that is not a store.
///
/// The engine store comes from the factory of `app`.
pub fn has_data(app: &impl StoreOpener, store: &Path) -> std::io::Result<bool> {
    if !crate::store_spec::StoreSpec::is_s3(store) && !crate::backend::dir::has_name_or_branch(store) {
        return Ok(false);
    }
    let engine = open_bare(app, store)?;
    Ok(!engine.list_tags("", None, 1).map_err(engine_io)?.is_empty() || !engine.list_branches("", None, 1).map_err(engine_io)?.is_empty())
}

/// True when everything in the directory `store` is an entry that the engine
/// makes when it opens a store (the directories `pack`, `name`, `lease`, `gc`,
/// `branch`, `moved`, `temp`, `local` for the scratch space, and the lock file
/// `lock-<space>` of each) and the store has no data ([`has_data`]). It is what a crash leaves between the first write of
/// the header and its publish: the directory is new, and the same command may
/// make the store in it. A directory with any other entry is somebody's own.
pub fn only_engine_leftovers(app: &impl StoreOpener, store: &Path) -> std::io::Result<bool> {
    // A prefix of a bucket has no folder entries: only the data counts.
    if !crate::store_spec::StoreSpec::is_s3(store) && !crate::backend::dir::only_engine_entries(store)? {
        return Ok(false);
    }
    Ok(!has_data(app, store)?)
}

// ── Store lock ────────────────────────────────────────────────────────────────

/// A shared `flock` on the store directory, held until the drop. It is the
/// mark of a reader on this machine: a read-only mount of a store that this
/// release can only read, and the source of `rehash`. It fences no writer: a
/// writer has the lease of its branch, and the engine collector respects the
/// lease. A read-only mount also has a hold lease (lease records only, never
/// data), which a collector of any machine respects; `rehash` holds nothing,
/// so this lock is its only mark. `slicefs gc` and the collector thread of a
/// mount look for this mark ([`refuse_beside_readers`]) and run no round
/// beside it.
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
/// A real holder, such as a read-only mount, keeps the lock, and the caller is
/// refused after the short retry. Each holder of this process releases its
/// lock with an unlock ([`Flock`]), so a copy of a handle in a child process
/// does not give a false "held".
fn try_store_lock(places: &impl HostPlaces, store: &Path, shared: bool) -> std::io::Result<Option<StoreLock>> {
    const LOCK_RETRY: std::time::Duration = std::time::Duration::from_millis(250);
    const LOCK_POLL: std::time::Duration = std::time::Duration::from_millis(10);
    let dir = Flock(lock_file(places, store)?);
    let start = std::time::Instant::now();
    loop {
        let r = if shared { dir.0.try_lock_shared() } else { dir.0.try_lock() };
        match r {
            Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < LOCK_RETRY => std::thread::sleep(LOCK_POLL),
            r => return lock_result(dir, r),
        }
    }
}

/// The file that holds the store lock: the store directory itself, and for an
/// S3 store (it has no directory) the file `store.lock` in the folder of the
/// store in `--local-dir` ([`HostPlaces::journal_dir`] of `places`). The lock
/// is then a lock of this machine for this store.
fn lock_file(places: &impl HostPlaces, store: &Path) -> std::io::Result<std::fs::File> {
    if !crate::store_spec::StoreSpec::is_s3(store) {
        return lock_file_in(store, Path::new(""));
    }
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    lock_file_in(store, &places.journal_dir(&spec.location(), None))
}

/// [`lock_file_in`] for the tests of `store_spec`.
#[cfg(test)]
pub(crate) fn lock_file_in_for_test(store: &Path, home: &Path) -> std::io::Result<std::fs::File> {
    lock_file_in(store, home)
}

/// [`lock_file`] with the home of this machine given (only an S3 store uses
/// it).
fn lock_file_in(store: &Path, home: &Path) -> std::io::Result<std::fs::File> {
    if !crate::store_spec::StoreSpec::is_s3(store) {
        return std::fs::File::open(store);
    }
    std::fs::create_dir_all(home)?;
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(home.join("store.lock"))
}

fn lock_result(dir: Flock, r: Result<(), std::fs::TryLockError>) -> std::io::Result<Option<StoreLock>> {
    match r {
        Ok(()) => Ok(Some(StoreLock { _dir: Some(dir) })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Unsupported => Ok(Some(StoreLock { _dir: None })),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// The shared store lock of a reader on this machine: a read-only mount of a
/// store that this release can only read (it also has a hold lease), and the
/// source of `rehash` (it holds nothing that the collector respects). Many
/// readers hold it together.
///
/// The folder of an S3 store comes from `places`.
pub fn lock_read_mount(places: &impl HostPlaces, store: &Path) -> std::io::Result<StoreLock> {
    try_store_lock(places, store, true)?.ok_or_else(|| {
        refuse(format!("{} is in use: a command that holds the store lock runs now. Run the command again when it ends.", store.display()))
    })
}

/// Refuses when a reader of this machine runs: a read-only mount of a store
/// that this release can only read, or `rehash` (it reads its source by commit
/// key and holds nothing, so a collector round could delete a pack under it).
/// A read-only mount also has a hold lease (lease records only, never data),
/// which a collector of another machine respects; this machine still waits for
/// its lock. A writer (a mount, `seed`, a command that commits) has a lease of
/// its branch, and a reader of a tag or a pin has a hold of the engine: the
/// collector respects both, so they do not stop a round. Nothing holds the
/// store lock exclusive, so any holder is such a reader.
/// `slicefs gc` and the collector thread of a mount call this; they take no
/// lock themselves.
pub fn refuse_beside_readers(places: &impl HostPlaces, store: &Path) -> std::io::Result<()> {
    if store_lock_held(places, store) {
        return Err(refuse(format!("{} is in use: a read-only mount or a rehash reads it. Wait until it ends, then run gc again.", store.display())));
    }
    Ok(())
}

/// True when a reader of this machine (a read-only mount of a store that this
/// release can only read, or `rehash`) holds the store lock of `store` now. Takes the exclusive lock and drops it at once.
pub fn store_lock_held(places: &impl HostPlaces, store: &Path) -> bool {
    matches!(try_store_lock(places, store, false), Ok(None))
}

// ── Write ─────────────────────────────────────────────────────────────────────

/// Make the header of a new store: the tag [`FORMAT_TAG`] with the text of
/// [`marker`]`(DEFAULT_HASHER, node)` and a new random node ID. Makes the store
/// directory if needed. Refuses (`AlreadyExists`) when the tag exists; the
/// store stays as it is. Safe for parallel creates: the tag is create-once, so
/// one create wins and the others get `AlreadyExists`. Tests that build a store
/// with `StoreIo::open` or `ChunkStore::open` call it first.
///
/// The engine store comes from the factory of `app`.
pub fn create(app: &impl StoreOpener, store: &Path) -> std::io::Result<()> {
    create_with(app, store, DEFAULT_HASHER, ChunkProfile::DEFAULT, None, &[])
}

/// [`create`] with the hash `hasher`, the chunk profile `profile` and the
/// boundary salt `salt` of `slicefs store create`. As [`create`], it refuses
/// with `AlreadyExists` when the tag exists, also when a parallel create wins
/// the race: the caller then reads the header of the winner.
pub fn create_settings(app: &impl StoreOpener, store: &Path, hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>) -> std::io::Result<()> {
    create_with(app, store, hasher, profile, salt, &[])
}

/// [`create`] with the header [`marker_with_salt`]`(hasher, profile, salt, node)`
/// and the lines `lines` after it (`slicefs store create` with its settings
/// and the lines of `--format-line`). The text is parsed before anything is
/// written, so a bad line makes nothing. As [`create`], it refuses with
/// `AlreadyExists` when the tag exists, also when a parallel create wins the
/// race: the caller then reads the header of the winner.
pub(crate) fn create_with(app: &impl StoreOpener, store: &Path, hasher: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>, lines: &[String]) -> std::io::Result<()> {
    let known = hasher_by_tag(hasher.tag()).ok_or_else(|| refuse(format!("the hash {} is not a hash that this SliceFS knows", hasher.name())))?;
    let node = crate::content::random_bytes::<16>()?;
    let mut text = marker_with_salt(hasher, profile, salt, node);
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    parse(store, &text)?;
    install_new(app, store, known, &text)
}

/// Make the header `text` of `store`, with the ids of the engine store made by
/// `hasher`. The first step of a new store: no tree is written before it.
fn install_new(app: &impl StoreOpener, store: &Path, hasher: &'static dyn ObjectHasher, text: &str) -> std::io::Result<()> {
    refuse_format_file(store)?;
    // The open makes the directory of a directory store and the missing
    // directories above it, and makes each new name durable.
    let mut engine = open_bare(app, store)?;
    engine.hasher = hasher;
    create_text(store, &engine, text)
}

/// Put `text` into `engine` as the header: one object of kind `K_FORMAT`,
/// named by the create-once tag [`FORMAT_TAG`]. Its id is made with the hash
/// of `engine` (`Store::hasher`). The tag is looked at first, so a second
/// create changes nothing (it does not open a writer); a create that loses a
/// race gets `NameTaken` from the engine. Both are `AlreadyExists`.
pub fn create_text(label: &Path, engine: &Store, text: &str) -> std::io::Result<()> {
    create_bytes(label, engine, text.as_bytes())
}

/// [`create_text`] for the bytes of the object (a test makes a header that is
/// not UTF-8).
fn create_bytes(label: &Path, engine: &Store, bytes: &[u8]) -> std::io::Result<()> {
    match engine.tag(FORMAT_TAG) {
        Ok(_) => return Err(already_exists(label)),
        Err(storage_engine::Error::NotFound) => {}
        Err(e) => return Err(engine_io(e)),
    }
    let writer = Writer::open(engine).map_err(engine_io)?;
    let id = writer.put(bytes).map_err(engine_io)?;
    match writer.publish(FORMAT_TAG, id, K_FORMAT, &[]) {
        Ok(_) => writer.close().map_err(engine_io),
        Err(storage_engine::Error::NameTaken) => {
            let _ = writer.close();
            Err(already_exists(label))
        }
        Err(e) => Err(engine_io(e)),
    }
}

/// Make the header of the new store of `slicefs rehash` ([`marker_copy`]),
/// before the first object of the copy. Refuses (`AlreadyExists`) when the tag
/// exists, as [`create`] does.
pub fn create_copy(app: &impl StoreOpener, store: &Path, hasher: &'static dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>, node: [u8; 16]) -> std::io::Result<()> {
    install_new(app, store, hasher, &marker_copy(hasher, profile, salt, node))
}

/// Make the tag [`REHASH_DONE_TAG`] through the front `cs` of the copy: the
/// last step of a copy. The tag is create-once; it names a small object, and
/// the publish makes the objects of the front durable first.
pub fn write_done(cs: &chunk_store::ChunkStore) -> std::io::Result<()> {
    let id = cs.put(DONE_OBJECT).map_err(std::io::Error::other)?;
    cs.publish_tag(REHASH_DONE_TAG, id, K_CHUNK).map_err(std::io::Error::other)
}

/// The bytes of the object that the tag [`REHASH_DONE_TAG`] names.
const DONE_OBJECT: &[u8] = b"done\n";

/// True when the tag [`REHASH_DONE_TAG`] of the copy `store` is there and
/// names the object of [`write_done`] with the hash `hasher` (the hash of the
/// copy). A run that is killed while it publishes the tag leaves the tag in
/// the lease of its branch. The next open of that branch ends the dead lease
/// and makes the tag, with another commit than the one of the next
/// [`write_done`]. That tag names the same object, so it is the done tag of
/// the copy (#686).
pub fn done_tag_of_rehash(app: &impl StoreOpener, store: &Path, hasher: &dyn ObjectHasher) -> std::io::Result<bool> {
    if !has_engine_dirs(store) {
        return Ok(false);
    }
    match open_bare(app, store)?.tag(REHASH_DONE_TAG) {
        Ok(c) => Ok(c.kind == K_CHUNK && c.root == hasher.id(DONE_OBJECT)),
        Err(storage_engine::Error::NotFound) => Ok(false),
        Err(e) => Err(engine_io(e)),
    }
}

fn already_exists(store: &Path) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::AlreadyExists, msg_store_exists(store))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chunk_store::engine::dir_store;

    /// The services of a test: the default `App`.
    fn test_app() -> crate::App {
        crate::App::new(crate::Config::default()).unwrap()
    }

    /// Make the header `text` in `dir` (a store that is new), with the hash
    /// that its `hash` line names.
    fn install(dir: &Path, text: &str) {
        let hasher = text.lines().find_map(|l| l.strip_prefix("hash ")).and_then(chunk_store::hasher_by_name).unwrap_or(DEFAULT_HASHER);
        install_new(&test_app(), dir, hasher, text).unwrap();
    }

    /// An engine store in RAM, and the folder of its scratch space.
    fn mem_engine() -> (std::sync::Arc<storage::mem_shared::MemShared>, Store, tempfile::TempDir) {
        let mem = std::sync::Arc::new(storage::mem_shared::MemShared::new());
        let scratch = tempfile::tempdir().unwrap();
        let store = Store::new(mem.clone(), mem.clone(), scratch.path().to_path_buf());
        (mem, store, scratch)
    }

    /// The header goes through any engine store, not only a directory: it is
    /// made once, comes back as it went in, and a second create is refused
    /// before a writer opens.
    #[test]
    fn the_header_goes_through_any_engine_store() {
        let (mem, store, _scratch) = mem_engine();
        let label = Path::new("mem");
        assert_eq!(read_text(label, &store).unwrap(), None, "no tag, no header");
        let text = format!("{FORMAT}{NODES}{HASH}");
        create_text(label, &store, &text).unwrap();
        assert_eq!(read_text(label, &store).unwrap(), Some(text.clone()));
        let packs = mem.pack_count();
        let err = create_text(label, &store, &format!("{text}{COMPAT}")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(err.to_string(), msg_store_exists(label));
        assert_eq!(mem.pack_count(), packs, "a refused create writes no pack");
        assert_eq!(read_text(label, &store).unwrap(), Some(text), "the header is the same");
    }

    /// A tag `sys/format` that is not a header is refused with what is wrong:
    /// another kind, or an id whose tag byte names no hash that this build
    /// knows.
    #[test]
    fn a_tag_that_is_not_a_header_is_refused() {
        let label = Path::new("mem");
        // Another kind.
        let (_mem, store, _scratch) = mem_engine();
        let w = Writer::open(&store).unwrap();
        let id = w.put(format!("{FORMAT}{NODES}{HASH}").as_bytes()).unwrap();
        w.publish(FORMAT_TAG, id, metadata::kinds::K_ROOT, &[]).unwrap();
        w.close().unwrap();
        let err = read_text(label, &store).unwrap_err().to_string();
        assert!(err.contains("not a store header") && err.contains("its kind is 3"), "{err}");

        // An id with a tag byte that no hash has.
        struct Odd;
        impl ObjectHasher for Odd {
            fn name(&self) -> &'static str {
                "odd"
            }
            fn tag(&self) -> u8 {
                0x77
            }
            fn digest(&self, data: &[u8]) -> [u8; 32] {
                *blake3::hash(data).as_bytes()
            }
            fn stream(&self) -> Box<dyn object_core::hash::StreamDigest> {
                Box::new(object_core::hash::Blake3Stream::new(self.tag()))
            }
        }
        let (_mem, mut store, _scratch) = mem_engine();
        store.hasher = &Odd;
        create_text(label, &store, &format!("{FORMAT}{NODES}{HASH}")).unwrap();
        let err = read_text(label, &store).unwrap_err().to_string();
        assert!(err.contains("not a store header") && err.contains("0x77"), "{err}");
    }

    /// A backend that fails is an error, never "no header": a read that fails
    /// does not make a store look new, and a create that fails leaves no tag.
    #[test]
    fn a_backend_that_fails_is_an_error_and_not_a_missing_header() {
        use storage::mem_shared::Switch;
        let (mem, store, _scratch) = mem_engine();
        let label = Path::new("mem");
        let text = format!("{FORMAT}{NODES}{HASH}");
        mem.fail_writes(true);
        assert!(create_text(label, &store, &text).is_err(), "the pack write fails");
        assert!(mem.fired(Switch::FailWrites) > 0);
        mem.fail_writes(false);
        assert_eq!(read_text(label, &store).unwrap(), None, "a failed create left no tag");

        create_text(label, &store, &text).unwrap();
        mem.fail_reads(true);
        assert!(read_text(label, &store).is_err(), "a failed read is not a missing header");
        assert!(mem.fired(Switch::FailReads) > 0);
        mem.fail_reads(false);
        assert_eq!(read_text(label, &store).unwrap(), Some(text));
    }

    /// The done tag of a rehash copy, on an engine store: not there, then made
    /// once through a front, then there.
    #[test]
    fn the_done_tag_is_made_once_through_a_front() {
        let (mem, store, _scratch) = mem_engine();
        assert!(!rehash_done_on(&store).unwrap());
        let cs = chunk_store::ChunkStore::on_mem(mem, chunk_store::Options::default()).unwrap();
        write_done(&cs).unwrap();
        assert!(rehash_done_on(&store).unwrap());
        let err = write_done(&cs).unwrap_err().to_string();
        assert!(err.contains("name is taken"), "{err}");
        cs.close().unwrap();
    }

    /// A copy of the handle of the store lock, as a child process that
    /// another thread starts holds until its exec ends, does not keep the
    /// lock after the drop: the next take works at once. One `try_lock` on a
    /// new handle of the lock file proves it with no retry loop: a lock that
    /// the copy kept gives `WouldBlock`.
    #[test]
    fn a_copy_of_the_handle_does_not_keep_the_store_lock() {
        let d = tempfile::TempDir::new().unwrap();
        let lock = try_store_lock(&test_app(), d.path(), false).unwrap().unwrap();
        let copy = lock._dir.as_ref().unwrap().0.try_clone().unwrap();
        drop(lock);
        let probe = lock_file(&test_app(), d.path()).unwrap();
        probe.try_lock().expect("one try: the lock is free after the drop, while the copy lives");
        probe.unlock().unwrap();
        drop(probe);
        try_store_lock(&test_app(), d.path(), false).unwrap().expect("the lock is free after the drop");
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
    const FORMAT: &str = "slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)\nnode 000102030405060708090a0b0c0d0e0f\nincompat refs v2.5\nincompat engine v2.5\n";
    const HASH: &str = "hash blake3-256\n";
    const RO: &str = "ro_compat test-ro-feature r-test\n";
    const COMPAT: &str = "compat test-compat-feature r-test\n";
    const INCOMPAT: &str = "incompat test-new-feature r-test\n";
    const ALL: [Want; 3] = [Want::Read, Want::Write, Want::Mount];

    fn decide_text(text: &str, want: Want) -> std::io::Result<Access> {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store = Path::new(STORE);
        decide(&app, store, &parse(store, text)?, want)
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
        let refused = (0..300).filter(|_| try_store_lock(&test_app(), d.path(), false).map_or(true, |l| l.is_none())).count();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        spawner.join().unwrap();
        assert_eq!(refused, 0, "re-locks refused while another thread spawns");
    }

    fn ro_flag() -> Flag {
        Flag { class: Class::RoCompat, name: "test-ro-feature".to_string(), release: "r-test".to_string() }
    }

    /// WR-01: two parallel creates of the same new store both succeed and
    /// agree on one full header; the tag is create-once.
    #[test]
    fn two_parallel_creates_of_a_new_store_agree() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        for _ in 0..20 {
            let d = tempfile::tempdir().unwrap();
            let store = d.path().join("store");
            let go = std::sync::Arc::new(std::sync::Barrier::new(2));
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    let (store, go) = (store.clone(), std::sync::Arc::clone(&go));
                    std::thread::spawn(move || {
                        go.wait();
                        check(&crate::App::new(crate::Config::default()).unwrap(), &store, Want::Write).map(|o| o.access).map_err(|e| e.to_string())
                    })
                })
                .collect();
            for t in threads {
                assert_eq!(t.join().unwrap(), Ok(Access::ReadWrite));
            }
            let text = read(&app, &store).unwrap().unwrap();
            assert_eq!(text, marker(DEFAULT_HASHER, parse(&store, &text).unwrap().node().unwrap()));
            assert!(!store.join(FORMAT_FILE).exists(), "no FORMAT file is in the store");
            assert!(dir_store(&store).unwrap().tag(FORMAT_TAG).is_ok(), "the tag is the one header");
        }
    }

    /// FMT-01, [Durable first]: a new store gets the format-9 header with a
    /// random node ID; `create` makes the header only, and never writes over a
    /// header.
    #[test]
    fn a_new_store_gets_a_header() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("store");
        crate::open::open(&app, &store).unwrap();
        let text = read(&app, &store).unwrap().expect("the header exists");
        let h = parse(&store, &text).unwrap();
        let node = h.node().expect("a node line");
        assert_eq!(text, marker(DEFAULT_HASHER, node));
        assert_eq!(text, format!("slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)\nnode {}\nincompat {REFS_FLAG} {REFS_RELEASE}\nincompat {ENGINE_FLAG} {ENGINE_RELEASE}\n{HASH}", node_hex(&node)));
        assert_eq!((h.format, h.flags().count(), h.hash()), (11, 2, Some("blake3-256")));

        let other = d.path().join("other");
        create(&app, &other).unwrap();
        let other_text = read(&app, &other).unwrap().unwrap();
        assert_eq!(other_text, marker(DEFAULT_HASHER, parse(&other, &other_text).unwrap().node().unwrap()));
        assert_ne!(other_text, text, "each store gets its own node ID");
        assert!(!other.join(FORMAT_FILE).exists() && !other.join("segments").exists(), "create makes no FORMAT file and no segments/");
        let err = create(&app, &other).expect_err("a second create is refused");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(err.to_string().contains("the store exists: sys/format is there"), "{err}");
        assert_eq!(read(&app, &other).unwrap(), Some(other_text), "the header is the same");
    }

    /// [Number parse]: the number of the first line is parsed; its free text
    /// is not compared.
    #[test]
    fn the_number_is_parsed_not_the_line() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let h = parse(Path::new(STORE), &format!("slicefs-store 11 other free text\n{NODES}{HASH}")).unwrap();
        assert_eq!(h.format, 11);
        assert_eq!(decide(&app, Path::new(STORE), &h, Want::Write).unwrap(), Access::ReadWrite);
        assert_eq!(parse(Path::new(STORE), &format!("slicefs-store 11\n{NODES}")).unwrap().format, 11);
        let err = parse(Path::new(STORE), &format!("slicefs-store x\n{HASH}")).expect_err("x").to_string();
        assert!(err.contains("unknown store format") && err.contains("slicefs-store x"), "{err}");
        let err = parse(Path::new(STORE), &format!("slicefs-store 12 (x)\n{HASH}")).expect_err("12").to_string();
        assert!(err.contains("newer SliceFS (store format 12)") && err.contains("reads store format 11 only"), "{err}");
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

    /// Put data with no header into the directory store `dir` through the
    /// engine: a tag (`"tag"`) or a branch with no commit (`"branch"`).
    fn put_data(dir: &Path, what: &str) {
        let engine = dir_store(dir).unwrap();
        match what {
            "tag" => {
                let w = Writer::open(&engine).unwrap();
                let id = w.put(b"x").unwrap();
                w.publish("user/x", id, K_CHUNK, &[]).unwrap();
                w.close().unwrap();
            }
            _ => Writer::open_branch_new(&engine, "b", &mut |_, _| Ok(())).unwrap().close().unwrap(),
        }
    }

    /// The names of the entries of `dir`, sorted.
    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// [New store]: data (a tag or a branch that is not the header) and no
    /// header is refused for every `Want`; with no data, only `Want::Write`
    /// writes the header. A pack alone is no data: it is what a crash leaves
    /// between the upload of the pack of the header and the publish of its
    /// tag.
    #[test]
    fn data_and_no_header_is_refused() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        for what in ["tag", "branch"] {
            let d = tempfile::tempdir().unwrap();
            put_data(d.path(), what);
            for want in ALL {
                let err = check(&app, d.path(), want).expect_err("refused").to_string();
                assert!(err.contains("sys/format is missing") && err.contains("no store header"), "{what} {want:?}: {err}");
            }
            assert!(!d.path().join(FORMAT_FILE).exists(), "{what}: no header is written");
            assert!(read(&app, d.path()).unwrap().is_none(), "{what}: still no header");
        }
        // A file in name/ or branch/ that is no engine record is no tag and no
        // branch: the engine does not list it, so it is no data, as for an
        // S3 store. A write makes the header.
        for dir in ["name", "branch"] {
            let d = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(d.path().join(dir)).unwrap();
            std::fs::write(d.path().join(dir).join("x"), b"").unwrap();
            assert!(!has_data(&app, d.path()).unwrap(), "{dir}");
            for want in [Want::Read, Want::Mount] {
                assert_eq!(check(&app, d.path(), want).unwrap(), Opened { header: None, access: Access::ReadWrite }, "{dir} {want:?}");
            }
            assert!(check(&app, d.path(), Want::Write).unwrap().header.is_some(), "{dir}");
        }
        for dir in [None, Some("pack")] {
            let d = tempfile::tempdir().unwrap();
            if let Some(dir) = dir {
                std::fs::create_dir_all(d.path().join(dir)).unwrap();
                std::fs::write(d.path().join(dir).join("orphan"), b"x").unwrap();
            }
            for want in [Want::Read, Want::Mount] {
                assert_eq!(check(&app, d.path(), want).unwrap(), Opened { header: None, access: Access::ReadWrite }, "{want:?}");
                assert!(!d.path().join("name").exists() && !d.path().join(FORMAT_FILE).exists(), "{want:?} writes nothing");
            }
            assert!(check(&app, d.path(), Want::Write).unwrap().header.is_some(), "{dir:?}");
            let text = read(&app, d.path()).unwrap().unwrap();
            assert_eq!(text, marker(DEFAULT_HASHER, parse(d.path(), &text).unwrap().node().unwrap()));
        }
    }

    /// T-43-09: [`has_data`] of a directory with no `name/` and no `branch/`
    /// is false and makes nothing in it (no open); a tag or a branch is data,
    /// through the engine. The engine directories alone are no data.
    #[test]
    fn has_data_makes_nothing_in_a_directory_that_is_not_a_store() {
        let app = test_app();
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("mine.txt"), b"mine").unwrap();
        std::fs::create_dir(d.path().join("pack")).unwrap();
        let before = entries(d.path());
        assert!(!has_data(&app, d.path()).unwrap());
        assert!(!has_data(&app, &d.path().join("missing")).unwrap());
        assert_eq!(entries(d.path()), before, "nothing is made");
        for what in ["tag", "branch"] {
            let s = tempfile::tempdir().unwrap();
            put_data(s.path(), what);
            assert!(has_data(&app, s.path()).unwrap(), "{what}");
        }
        let e = tempfile::tempdir().unwrap();
        drop(dir_store(e.path()).unwrap());
        assert!(!has_data(&app, e.path()).unwrap(), "the engine directories alone");
    }

    /// [`only_engine_leftovers`]: a directory with the engine directories
    /// only and no data is what a crash leaves; any other entry, or data, is
    /// not.
    #[test]
    fn only_engine_directories_and_no_data_are_leftovers() {
        let app = test_app();
        let d = tempfile::tempdir().unwrap();
        drop(dir_store(d.path()).unwrap());
        std::fs::create_dir(d.path().join("local")).unwrap();
        assert!(only_engine_leftovers(&app, d.path()).unwrap(), "{:?}", entries(d.path()));
        std::fs::write(d.path().join("mine.txt"), b"mine").unwrap();
        assert!(!only_engine_leftovers(&app, d.path()).unwrap(), "another entry");
        let t = tempfile::tempdir().unwrap();
        put_data(t.path(), "tag");
        assert!(!only_engine_leftovers(&app, t.path()).unwrap(), "a tag is data");
        assert!(only_engine_leftovers(&app, &t.path().join("missing")).is_err());
    }

    /// A create makes the store directory and the missing directories above
    /// it (the engine open makes them), and the store opens after it.
    #[test]
    fn a_create_makes_the_store_directory_and_its_parents() {
        let app = test_app();
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("a").join("b").join("store");
        create(&app, &store).unwrap();
        let text = read(&app, &store).unwrap().expect("the header exists");
        assert_eq!(text, marker(DEFAULT_HASHER, parse(&store, &text).unwrap().node().unwrap()));
        crate::open::open(&app, &store).unwrap().close().unwrap();
        assert_eq!(read(&app, &store).unwrap(), Some(text), "the header is the same after an open");
    }

    /// A directory with a `FORMAT` file is the store of an older SliceFS: every
    /// read refuses it with the number of the file, and nothing is written.
    #[test]
    fn a_format_file_is_refused_by_its_number() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        for (first, n) in [("slicefs-store 9 (x)", 9), ("slicefs-store 10 (engine store)", 10), ("slicefs-store 6", 6)] {
            let d = tempfile::tempdir().unwrap();
            std::fs::write(d.path().join(FORMAT_FILE), format!("{first}\nnode x\n")).unwrap();
            for want in ALL {
                let err = check(&app, d.path(), want).expect_err("refused").to_string();
                assert_eq!(err, msg_format_file(d.path(), n), "{first} {want:?}");
            }
            assert!(err_has_no_migration(&msg_format_file(d.path(), n)));
            assert!(!d.path().join("name").exists(), "nothing is made");
        }
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FORMAT_FILE), "hello\n").unwrap();
        assert!(read(&app, d.path()).unwrap_err().to_string().contains("unknown store format"));
        assert!(create(&app, d.path()).is_err(), "no header is made next to a FORMAT file");
    }

    fn err_has_no_migration(msg: &str) -> bool {
        msg.contains("no migration tool exists") && msg.contains("keeps the format in the store engine")
    }

    /// [Number]: every format below 11 gets one text: it names the number and
    /// says that no migration tool exists. Above 11 the newer-SliceFS text;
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
            ("slicefs-store 10 (engine store: header with feature flags, commits and refs)", "store format 10 is not supported"),
            ("slicefs-store 12 (x)", "newer SliceFS (store format 12)"),
            ("slicefs-store", "unknown store format"),
            ("slicefs-store +7", "unknown store format"),
            ("hello", "unknown store format"),
        ];
        for (first, want) in cases {
            let err = parse(Path::new(STORE), &format!("{first}\nany other layout\n")).expect_err(first).to_string();
            assert!(err.contains(want), "{first}: {err}");
            if want.contains("is not supported") {
                assert!(err.contains("this SliceFS reads format 11") && err.contains("no migration tool exists"), "{first}: {err}");
            }
        }
    }

    /// The file `name/sys%2fformat` of a store that SliceFS 0.1.0 (rev
    /// 46ceffe, store format 10) made: the version of the value (24 bytes),
    /// then the tag record. Its commit lists its packs by writer and number.
    const TAG_FILE_0_1_0: &str = "fac43febbfdba6b30ec533e298d690b3b59576bbdad09bab736c6673746167316649d90485594fc96905a6f02f5c844401000000000000001eb5a9c26a982e4ce7df18e6d040dbdc2e927c9f5862aa8022b5ff4c4e6306dcfd0a0000000000000000000000000000000000000000000000000000000000000000012b5bc741d61ac147cab648fc8c2102830100dc011518a79ae63537e14fc8a7891b2fef81";

    fn unhex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// A store directory whose tag `sys/format` has the record `file` (the
    /// bytes of the file in `name/`).
    fn store_with_tag_file(file: &[u8]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("name")).unwrap();
        std::fs::write(d.path().join("name").join("sys%2fformat"), file).unwrap();
        d
    }

    /// #621: the tag record of a format 10 store (SliceFS 0.1.0) does not
    /// read in this build, so its header object, with its number, cannot be
    /// read. Every open gives the message of an older format (M2, number 10),
    /// not `damaged data: a tag`, and changes no file of the store.
    #[test]
    fn a_store_of_slicefs_0_1_0_is_refused_as_format_10() {
        let app = test_app();
        let d = store_with_tag_file(&unhex(TAG_FILE_0_1_0));
        let file = d.path().join("name").join("sys%2fformat");
        for want in ALL {
            let err = check(&app, d.path(), want).expect_err("refused").to_string();
            assert_eq!(err, msg_older(d.path(), 10), "{want:?}");
        }
        assert_eq!(read(&app, d.path()).unwrap_err().to_string(), msg_older(d.path(), 10));
        assert_eq!(std::fs::read(&file).unwrap(), unhex(TAG_FILE_0_1_0), "the record does not change");
    }

    /// A damaged tag record is still damaged data: a record with a bad hash,
    /// and a record whose hash is right but that has neither layout.
    #[test]
    fn a_damaged_header_tag_is_not_an_older_format() {
        let app = test_app();
        let good = unhex(TAG_FILE_0_1_0);
        // One changed byte of the commit: the hash at the end does not match.
        let mut bad_hash = good.clone();
        bad_hash[60] ^= 1;
        // The record cut after its kind byte, with a right hash.
        let (version, record) = good.split_at(24);
        let mut cut = record[..66].to_vec();
        // The hash of a record: the first 16 bytes of the BLAKE3 hash of its body.
        let hash = blake3::hash(&cut);
        cut.extend_from_slice(&hash.as_bytes()[..16]);
        for (what, bytes) in [("bad hash", bad_hash), ("cut", [version, &cut].concat())] {
            let d = store_with_tag_file(&bytes);
            let err = read(&app, d.path()).expect_err(what).to_string();
            assert_eq!(err, "damaged data: a tag", "{what}");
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
        let app = crate::App::new(crate::Config::default()).unwrap();
        let text = format!("{FORMAT}{HASH}{}", sha256_flag("incompat"));
        let h = parse(Path::new(STORE), &text).unwrap();
        assert_eq!(h.hash(), Some("blake3-256"));
        assert_eq!(decide(&app, Path::new(STORE), &h, Want::Write).unwrap(), Access::ReadWrite);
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
    /// it until the tag `sys/rehash-done` is there. A copy is never refused
    /// because of the line itself.
    #[test]
    fn a_rehash_copy_is_refused_until_it_is_done() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::tempdir().unwrap();
        let sha = &chunk_store::hash::Sha256;
        let text = marker_copy(sha, ChunkProfile::DEFAULT, None, NODE);
        assert!(text.ends_with(&format!("rehash-of {NODE_HEX}\n")), "{text}");
        let h = parse(d.path(), &text).unwrap();
        assert_eq!((h.rehash_of(), h.node(), h.hash()), (Some(NODE), Some(NODE), Some("sha256")));
        assert_eq!(h.to_text(), text, "the line is kept in its place");
        for want in ALL {
            let e = decide(&app, d.path(), &h, want).unwrap_err().to_string();
            assert!(e.contains("is not done: run the same slicefs rehash command again"), "{want:?}: {e}");
        }
        // The command that writes the copy decides the flags only.
        install(d.path(), &text);
        assert_eq!(check_copy_target(&test_app(), d.path()).unwrap(), h);
        for want in ALL {
            let e = decide(&app, d.path(), &h, want).unwrap_err().to_string();
            assert!(e.contains("is not done"), "the header is there, the tag is not: {want:?}: {e}");
        }
        assert!(!rehash_done(&app, d.path()).unwrap());
        let cs = chunk_store::ChunkStore::open(d.path(), chunk_store::Options { hasher: sha, ..Default::default() }).unwrap();
        write_done(&cs).unwrap();
        assert!(write_done(&cs).is_err(), "the tag is create-once");
        cs.close().unwrap();
        assert!(rehash_done(&app, d.path()).unwrap());
        for want in ALL {
            assert_eq!(decide(&app, d.path(), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
        }
    }

    /// #686: a done tag that names the object of `write_done` is the done tag
    /// of the copy, also when another run made it (another commit). No store,
    /// no tag, a tag of another object, or the object of another hash is not.
    #[test]
    fn the_done_tag_of_rehash_names_the_done_object() {
        let app = test_app();
        let sha = &chunk_store::hash::Sha256;
        let opts = || chunk_store::Options { hasher: sha, ..Default::default() };
        let empty = tempfile::tempdir().unwrap();
        assert!(!done_tag_of_rehash(&app, empty.path(), sha).unwrap(), "no store");

        let d = tempfile::tempdir().unwrap();
        let cs = chunk_store::ChunkStore::open(d.path(), opts()).unwrap();
        assert!(!done_tag_of_rehash(&app, d.path(), sha).unwrap(), "no tag");
        write_done(&cs).unwrap();
        cs.close().unwrap();
        assert!(done_tag_of_rehash(&app, d.path(), sha).unwrap());
        assert!(!done_tag_of_rehash(&app, d.path(), DEFAULT_HASHER).unwrap(), "the object of another hash");

        let other = tempfile::tempdir().unwrap();
        let cs = chunk_store::ChunkStore::open(other.path(), opts()).unwrap();
        let id = cs.put(b"not done\n").unwrap();
        cs.publish_tag(REHASH_DONE_TAG, id, K_CHUNK).unwrap();
        cs.close().unwrap();
        assert!(!done_tag_of_rehash(&app, other.path(), sha).unwrap(), "a tag of another object");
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
        install(d.path(), &plain);
        let e = check_copy_target(&test_app(), d.path()).unwrap_err().to_string();
        assert!(e.contains("is not a copy that slicefs rehash writes"), "{e}");
        let d = tempfile::tempdir().unwrap();
        let unknown = format!("{FORMAT}{HASH}{INCOMPAT}rehash-of {NODE_HEX}\n");
        install(d.path(), &unknown);
        assert!(check_copy_target(&test_app(), d.path()).unwrap_err().to_string().contains("test-new-feature"));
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
        let app = crate::App::new(crate::Config::default()).unwrap();
        let (chunks, ro) = ("chunks 16384 65536 262144\n", profile_flag("ro_compat"));
        for text in [format!("{FORMAT}{HASH}{chunks}{ro}"), format!("{FORMAT}{HASH}{ro}{chunks}")] {
            let h = parse(Path::new(STORE), &text).unwrap();
            assert_eq!(h.chunk_profile(), Some(ChunkProfile::new(16384, 65536, 262144).unwrap()));
            for want in ALL {
                assert_eq!(decide(&app, Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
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
        let app = crate::App::new(crate::Config::default()).unwrap();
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
                assert_eq!(decide(&app, Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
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

    const FIRST: &str = "slicefs-store 11 (x)\n";
    const NODE_LINE: &str = "node 000102030405060708090a0b0c0d0e0f\n";

    /// The `refs` flag line of this build, of the class `class`.
    fn refs_flag(class: &str) -> String {
        format!("{class} {REFS_FLAG} {REFS_RELEASE}\n")
    }

    /// REG-03: the node line and the incompat `refs` flag come together, and
    /// a format 11 header has both, and the incompat `engine` flag (M9 with
    /// the line number).
    #[test]
    fn the_node_line_and_the_refs_flag_come_together() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let cases = [
            (format!("{FIRST}{HASH}"), "line 1: a format 11 header needs a node line"),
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
            assert_eq!(decide(&app, Path::new(STORE), &h, want).unwrap(), Access::ReadWrite, "{want:?}");
        }
    }

    /// A format 11 header has the incompat flag `engine`: without it, or with
    /// another class, the header is refused (M9 with the line number).
    #[test]
    fn the_engine_flag_is_in_every_format_11_header_and_is_incompat() {
        let refs = refs_flag("incompat");
        let none = format!("{FIRST}{NODE_LINE}{refs}{HASH}");
        let err = parse(Path::new(STORE), &none).expect_err("no engine flag").to_string();
        assert!(err.contains("line 1: a format 11 header needs the engine flag"), "{err}");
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

    /// D-10, D-11: a new SHA-256 header has the flag that SHA-256 needs from its
    /// create, after the salt line and its flag, which keep their order. (A
    /// header is never rewritten: the flag cannot be added later.)
    #[test]
    fn a_sha256_header_keeps_the_boundary_salt_line_and_has_the_flag() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::tempdir().unwrap();
        let salt: [u8; 32] = parse_salt_hex(SALT).unwrap();
        let text = marker_with_salt(&chunk_store::hash::Sha256, ChunkProfile::DEFAULT, Some(salt), NODE);
        let (line, ro) = (format!("boundary-salt {SALT}\n"), salt_flag("ro_compat"));
        assert!(text.ends_with(&format!("{line}{ro}")) || text.contains(&format!("{line}{ro}")), "{text}");
        assert!(text.contains(&sha256_flag("incompat")), "{text}");
        install(d.path(), &text);
        assert_eq!(read(&app, d.path()).unwrap().unwrap(), text, "the text comes back as it went in");
        let h = parse(d.path(), &text).unwrap();
        assert_eq!((h.boundary_salt(), h.hash()), (Some(salt), Some("sha256")));
    }

    /// [Compat], [Parse order]: the header keeps every flag line and every
    /// unknown line in its order, byte for byte, through the tag.
    #[test]
    fn compat_flags_and_unknown_lines_are_kept_through_the_tag() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let d = tempfile::tempdir().unwrap();
        let line = "chunk-profile 16 64 256\n";
        let text = format!("{FORMAT}{NODES}{COMPAT}{line}{HASH}");
        install(d.path(), &text);
        assert_eq!(read(&app, d.path()).unwrap().unwrap(), text);
    }

    /// T-21.1-01: the read is bounded to 64 KiB, and the header is UTF-8 text.
    /// A `hash` line must name the hash of the id of the header.
    #[test]
    fn a_large_header_is_refused() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let max = format!("{FORMAT}{}\n", "x".repeat(MAX_HEADER - FORMAT.len() - 1));
        assert_eq!(max.len(), MAX_HEADER);
        let d = tempfile::tempdir().unwrap();
        install(d.path(), &max);
        assert_eq!(read(&app, d.path()).unwrap().map(|s| s.len()), Some(MAX_HEADER), "64 KiB is read");
        let d = tempfile::tempdir().unwrap();
        install(d.path(), &format!("{max}x"));
        let err = read(&app, d.path()).expect_err("refused").to_string();
        assert!(err.contains("larger than 64 KiB"), "{err}");
        let d = tempfile::tempdir().unwrap();
        let engine = dir_store(d.path()).unwrap();
        create_bytes(d.path(), &engine, b"slicefs-store 8 \xff\xfe\n").unwrap();
        let err = read(&app, d.path()).expect_err("not UTF-8");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    }

    /// The `hash` line of the header must name the hash of its own id: a SHA-256
    /// line under a BLAKE3 id (and the other way round) is refused at every
    /// open, and the message names both.
    #[test]
    fn a_hash_line_that_does_not_match_the_id_is_refused() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        for (id, line) in [(DEFAULT_HASHER, "sha256"), (&chunk_store::hash::Sha256 as &'static dyn ObjectHasher, "blake3-256")] {
            let d = tempfile::tempdir().unwrap();
            let mut engine = dir_store(d.path()).unwrap();
            engine.hasher = id;
            create_text(d.path(), &engine, &format!("{FORMAT}{NODES}hash {line}\n")).unwrap();
            for want in ALL {
                let err = check(&app, d.path(), want).expect_err("refused").to_string();
                assert!(err.contains(&format!("hash {line}")) && err.contains(id.name()), "{want:?}: {err}");
            }
        }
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
    use chunk_store::engine::dir_store;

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
