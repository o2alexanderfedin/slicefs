//! `scrub` subcommand: verify every stored object of a SliceFS store, and
//! name the files that a bad object damages.
//!
//! ## Usage
//!
//! ```text
//! slicefs scrub <store>
//! slicefs --json scrub <store>
//! ```
//!
//! ## How the check works
//!
//! Every read goes through a reader that holds the commit that it reads, also
//! when the store is read-only for this release (the hold lease is then the
//! only record that it writes): a commit of a mount and a collector round, on
//! this or another machine, do not free it while scrub runs. On a store that
//! this release can write, scrub also writes a record of each bad copy that it
//! found (`badcopy/`, #719). It never writes data. The head of
//! the branch is the one that its front holds from the start to step 4.
//!
//! 1. Root nodes: the root node of the head tree (`live`) and of the tree of
//!    every ref is read with `get_node`, each distinct tree one time. A ref
//!    whose tree is the head tree or the tree of an earlier ref (in ID
//!    order) adds no root. A failure names its cause: missing, damaged,
//!    unknown hash, or I/O. A ref target that does not read as a commit
//!    adds no root: step 2 reports it.
//! 2. Verify pass (`metadata::scrub_walk::scrub_commit`): each distinct
//!    commit of the head of the branch and of the refs (a branch, a tag, a pin,
//!    a temp branch) is read through its own reader. A reader has a hold, so a
//!    collector does not free the commit during the scrub, and the walk renews
//!    it. The walk follows the links of
//!    `SliceRefs` from the commit object: the root record, the nodes of the
//!    four maps, the manifest pages and the file nodes. The chunk IDs go to an
//!    external sorter, and each unique chunk is read once in sorted batches. A
//!    read checks the record CRC and the hash of the object. A commit that two
//!    refs name is walked once and the report names both refs. An object that
//!    is shared by two commits is read once for each commit. Each object that
//!    cannot be read is a bad object, with the refs that reach it (`via`): it
//!    is `missing` (no pack has it), `damaged` (its bytes do not match its ID)
//!    or `I/O` (the backend failed the read).
//! 3. Path pass, only when step 2 found damage: a depth-first walk of the
//!    directories of each root of step 1, in the same order (the head tree
//!    first), so each distinct tree is walked one time. A use names its
//!    root: `live`, or the ref (its full ID in the JSON, `ref <short ID>
//!    (<name>)` in the text). When the report holds [`PATH_CAP`] uses, the
//!    trees that are left are not walked, and the list is cut. For each
//!    entry that is not a directory, the objects
//!    of its manifest and of its contents are tested against the bad set,
//!    and each bad object that the entry uses gets its path. The spilled
//!    xattr values of each inode that the walk reaches are tested too (the
//!    path and the xattr name). Each name of a hard-linked file is its own
//!    path. A metadata node that cannot be read is an `unreadable metadata`
//!    entry at the path where the walk stops.
//! 4. The head tree is loaded again: a tree that does not load is an
//!    error.
//!
//! ## Memory
//!
//! It does not grow with the object or file count: the list of roots (one
//! entry for each distinct tree, so at most one more than the ref count; the
//! registry is in RAM already), the walk of a commit (a set of at most
//! `scrub_walk::MAX_VISITED` node IDs, one stack of nodes, and one sorter of
//! chunk IDs that spills to temp files below `<store>/local/scratch/scrub` and
//! removes them at the end), one node path of each path walk, one batch of at
//! most [`DIR_BATCH`] names per directory level of the path that is walked (at
//! most [`MAX_DEPTH`] levels), a node cache of [`NODE_CACHE`] bytes, and the
//! report: at most [`BAD_CAP`] bad objects, [`PATH_CAP`] file entries,
//! [`ERROR_CAP`] metadata entries and [`ERROR_CAP`] error lines. Above a
//! cap, scrub counts but does not record, and the report says that the
//! list is cut.
//!
//! ## Exit status (main.rs)
//!
//! 0: clean. 1: damage found ([`DamageFound`]). 2: scrub could not run.
//!
//! ## Online stores (mounted)
//!
//! Scrub takes no store lock. For each branch that has a writer (its lease),
//! it prints a warning and continues: `branch <B> has a live writer; its
//! newest changes may not be committed yet`. Scrub reads commits only, so
//! the changes that the writer has not committed are not covered by this scan.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chunk_store::{ChunkStore, ObjectId};
use metadata::commit::read_commit;
use metadata::scrub_walk::{scrub_commit, Finding, Problem};
use metadata::names::{RefInfo, RefKind};
use metadata::store::DictMetadataStore;
use crate::{Hashers, HostPlaces, StoreOpener};
use metadata::store_io::{to_id, NodeRead, StoreIo};
use serde::Serialize;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, MetadataStore};

/// Bad objects that the report records; above it, scrub only counts them.
pub const BAD_CAP: usize = 10_000;
/// File entries that the report records in total (all bad objects); above
/// it, scrub only counts them (`files_total`).
pub const PATH_CAP: usize = 10_000;
/// The `unreadable metadata` entries that the report records, and also the
/// lines of `errors`; above it, scrub only counts them.
pub const ERROR_CAP: usize = 1_000;
/// The refs that the report names for one bad object (`Damaged::via`).
pub const VIA_CAP: usize = 8;
/// Entries of one directory read at a time by the path pass.
pub const DIR_BATCH: usize = 1024;
/// The deepest directory level that the path pass walks (a guard against a
/// loop in damaged metadata): a directory below it is an `unreadable
/// metadata` entry, and the walk does not go into it.
pub const MAX_DEPTH: usize = 4096;
/// Bytes of the node cache of the path pass and of step 4.
pub const NODE_CACHE: usize = 4 << 20;
/// The type byte of a directory entry that is a directory (`DT_DIR`).
const DT_DIR: u8 = 4;
/// The `error` of a metadata entry of the report.
const UNREADABLE: &str = "unreadable metadata";

/// The caps of one scrub run. [`scrub`] uses the consts; the unit tests
/// use small caps.
#[derive(Clone, Copy, Debug)]
struct Caps {
    /// [`BAD_CAP`].
    bad: usize,
    /// [`PATH_CAP`].
    paths: usize,
    /// [`ERROR_CAP`].
    errors: usize,
    /// [`MAX_DEPTH`].
    depth: usize,
    /// [`DIR_BATCH`].
    dir_batch: usize,
}

const CAPS: Caps = Caps { bad: BAD_CAP, paths: PATH_CAP, errors: ERROR_CAP, depth: MAX_DEPTH, dir_batch: DIR_BATCH };

/// Scrub report for the entire store (the JSON of `--json` is this struct).
#[derive(Debug, Serialize)]
pub struct ScrubReport {
    /// The root nodes read with no error: the head tree and each distinct
    /// tree of the refs.
    pub roots_verified: usize,
    /// The roots (the head tree and each distinct tree of the refs) with at
    /// least one find: a root node that cannot be read, a walk of that root
    /// that stopped, or a damaged path under it. A lower bound when the path
    /// pass stopped early (`damaged_truncated`): the trees that it did not
    /// walk add nothing (review IN-01).
    pub corrupted_roots: usize,
    /// `clean` or `damaged`.
    pub status: String,
    pub mounted: bool,
    /// At most [`ERROR_CAP`] lines, then one line with the count of the
    /// lines not listed.
    pub errors: Vec<String>,
    /// The unique objects read with no error.
    pub objects_verified: u64,
    /// The bad objects found (also those above [`BAD_CAP`]).
    pub bad_objects: u64,
    /// The recorded bad objects, sorted by object ID, then the recorded
    /// `unreadable metadata` entries (`object: null`).
    pub damaged: Vec<Damaged>,
    /// True if a cap cut `damaged` or a `files` list, or stopped the path
    /// pass before the last tree.
    pub damaged_truncated: bool,
}

impl ScrubReport {
    /// No bad object, no error, no damaged entry.
    pub fn is_clean(&self) -> bool {
        self.bad_objects == 0 && self.errors.is_empty() && self.damaged.is_empty()
    }
}

/// One bad object of the report and the files that use it, or one
/// metadata node that cannot be read (`object: None`).
#[derive(Debug, Clone, Serialize)]
pub struct Damaged {
    /// The full hex ID of the object; `None` for `unreadable metadata`.
    pub object: Option<String>,
    /// `missing`, `damaged`, `unknown hash`, `I/O` or `unreadable metadata`.
    pub error: &'static str,
    /// The error text (for metadata: the step and the error).
    pub detail: String,
    /// The refs whose commit reaches the object: `live` (the head of the
    /// branch) or `ref <short ID> (<name>)`, at most [`VIA_CAP`]. Not in the
    /// JSON for `unreadable metadata`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub via: Vec<String>,
    /// The recorded uses (at most [`PATH_CAP`] in the whole report); one
    /// path for a metadata entry.
    pub files: Vec<FileUse>,
    /// All uses found, also those not recorded. A lower bound when the
    /// path pass stopped early (`ScrubReport::damaged_truncated`): the trees
    /// that it did not walk add nothing (review IN-01).
    pub files_total: u64,
}

/// One path that uses a bad object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileUse {
    /// `live` (the head tree) or `ref` (the tree of a ref that is not the
    /// head tree).
    pub root: &'static str,
    /// Always `null` (no root has a version); kept so that no field of the
    /// JSON goes away.
    pub version: Option<u64>,
    /// The full ID of the ref, for `root: "ref"`; not in the JSON for `live`.
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub ref_id: Option<String>,
    /// The path from the root directory, starting with `/`; for the view
    /// of a commit, `(tar view of commit <first 16 hex digits>)`.
    pub path: String,
    /// The xattr whose spilled value uses the object (not in the JSON for
    /// a file content).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xattr: Option<String>,
    /// True if the listing below `path` is not complete (a directory that
    /// cannot be read, or one that the walk does not go into). Not in the
    /// JSON when false.
    #[serde(skip_serializing_if = "is_false")]
    pub incomplete: bool,
    /// The root in the text report: `live`, or `ref <short ID>` and
    /// ` (<name>)` when the ref has a name. Not in the JSON.
    #[serde(skip)]
    pub label: String,
}

/// For `skip_serializing_if`.
fn is_false(b: &bool) -> bool {
    !*b
}

/// The error of [`run_scrub`] when the report is not clean: `main.rs`
/// maps it to exit status 1 (every other error is exit status 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageFound {
    pub bad_objects: u64,
    pub errors: usize,
}

impl fmt::Display for DamageFound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "scrub found damage: {} bad object(s), {} error(s)", self.bad_objects, self.errors)
    }
}

impl std::error::Error for DamageFound {}

/// A root of the store, as the report names it.
#[derive(Debug, PartialEq, Eq)]
enum RootLabel {
    /// The head tree.
    Live,
    /// The tree of a ref: its full ID, and the text of the report.
    Ref { id: String, text: String },
}

impl RootLabel {
    /// The label of the ref `entry`; `short` is the length of the shortest
    /// unique prefix of its ID (`metadata::names::short_prefix_lens`).
    fn of_ref(entry: &RefInfo, short: usize) -> Self {
        let hex = entry.id.hex();
        let mut text = format!("ref {}", &hex[..short.min(hex.len())]);
        if let Some(name) = &entry.props.name {
            text.push_str(&format!(" ({name})"));
        }
        RootLabel::Ref { id: entry.id.to_string(), text }
    }

    /// `live` or `ref` (the `root` of the JSON).
    fn root(&self) -> &'static str {
        match self {
            RootLabel::Live => "live",
            RootLabel::Ref { .. } => "ref",
        }
    }

    /// The text of the report.
    fn text(&self) -> &str {
        match self {
            RootLabel::Live => "live",
            RootLabel::Ref { text, .. } => text,
        }
    }
}

/// The kind of a problem, for the report.
fn kind_of(p: Problem) -> &'static str {
    match p {
        Problem::Missing => "missing",
        Problem::Damaged => "damaged",
        Problem::Io => "I/O",
    }
}

/// A recorded bad object.
struct BadEntry {
    kind: &'static str,
    detail: String,
    via: Vec<String>,
    files: Vec<FileUse>,
    files_total: u64,
    /// The last use of the path pass that used it (0: none), so that a use
    /// counts once per object.
    last_use: u64,
}

/// The bad set, the metadata entries, the error lines and the counts of
/// the report. The only state that grows, and each part has a cap.
struct Findings {
    caps: Caps,
    bad: BTreeMap<ObjectId, BadEntry>,
    bad_objects: u64,
    recorded: usize,
    truncated: bool,
    meta: Vec<Damaged>,
    errors: Vec<String>,
    errors_total: u64,
}

impl Findings {
    fn new(caps: Caps) -> Self {
        Findings {
            caps,
            bad: BTreeMap::new(),
            bad_objects: 0,
            recorded: 0,
            truncated: false,
            meta: Vec::new(),
            errors: Vec::new(),
            errors_total: 0,
        }
    }

    /// A bad object that a walk of the refs `via` found. An object that a
    /// walk of another commit found before counts once and gets the refs.
    fn add_bad(&mut self, id: ObjectId, kind: &'static str, detail: String, via: &[String]) {
        if let Some(b) = self.bad.get_mut(&id) {
            for v in via {
                if b.via.len() < VIA_CAP && !b.via.contains(v) {
                    b.via.push(v.clone());
                }
            }
            return;
        }
        self.bad_objects += 1;
        if self.bad.len() < self.caps.bad {
            let via = via.iter().take(VIA_CAP).cloned().collect();
            self.bad.insert(id, BadEntry { kind, detail, via, files: Vec::new(), files_total: 0, last_use: 0 });
        } else {
            self.truncated = true;
        }
    }

    /// A line of `errors` (above the cap, only counted).
    fn error(&mut self, line: String) {
        self.errors_total += 1;
        if self.errors.len() < self.caps.errors {
            self.errors.push(line);
        }
    }

    /// An `unreadable metadata` entry at `at` (above the cap, the list is
    /// cut).
    fn unreadable(&mut self, at: Use<'_>, detail: String, incomplete: bool) {
        if self.meta.len() < self.caps.errors {
            self.meta.push(Damaged {
                object: None,
                error: UNREADABLE,
                detail,
                via: Vec::new(),
                files: vec![at.file_use(incomplete)],
                files_total: 1,
            });
        } else {
            self.truncated = true;
        }
    }

    /// True if `id` is in the bad set. The use `at` is recorded as a use
    /// of it once.
    fn note(&mut self, id: &ObjectId, at: Use<'_>) -> bool {
        let Some(b) = self.bad.get_mut(id) else {
            return false;
        };
        if b.last_use != at.seq {
            b.last_use = at.seq;
            b.files_total += 1;
            if self.recorded < self.caps.paths {
                b.files.push(at.file_use(false));
                self.recorded += 1;
            } else {
                self.truncated = true;
            }
        }
        true
    }

    /// The `damaged` list, `damaged_truncated` and the `errors` lines.
    fn finish(self) -> (Vec<Damaged>, bool, Vec<String>) {
        let mut list: Vec<Damaged> = self
            .bad
            .into_iter()
            .map(|(id, b)| Damaged {
                object: Some(id.to_hex()),
                error: b.kind,
                detail: b.detail,
                via: b.via,
                files: b.files,
                files_total: b.files_total,
            })
            .collect();
        list.extend(self.meta);
        let mut errors = self.errors;
        let more = self.errors_total - errors.len() as u64;
        if more > 0 {
            errors.push(format!("({more} more error(s) not listed)"));
        }
        (list, self.truncated, errors)
    }
}

/// The warning of a branch that has a writer.
fn writer_note(info: &RefInfo) -> String {
    let name = crate::roots::printable(info.props.name.as_deref().unwrap_or(&info.engine_name));
    format!("branch {name} has a live writer; its newest changes may not be committed yet")
}

/// A warning of scrub: stderr, as text or as one JSON line.
fn warn(msg: &str, json: bool) {
    if json {
        eprintln!("{}", serde_json::json!({ "warning": msg }));
    } else {
        eprintln!("Warning: {msg}");
    }
}

/// Every check of scrub, with no output on stdout (the warning of a
/// mounted store goes to stderr; `json` picks its form). `Err` only when
/// scrub cannot run: damage is in the report. The opens of the store and the
/// branch of this host come from `app`.
pub fn scrub(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, json: bool) -> Result<ScrubReport, Box<dyn std::error::Error>> {
    scrub_with(app, store_path, json, CAPS, &mut || {})
}

/// [`scrub`] with `after_head` called once the head of the branch is read (a
/// test commits and runs a collector round there).
#[doc(hidden)]
pub fn scrub_after_head(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    json: bool,
    after_head: &mut dyn FnMut(),
) -> Result<ScrubReport, Box<dyn std::error::Error>> {
    scrub_with(app, store_path, json, CAPS, after_head)
}

/// [`scrub`] with the caps `caps`.
fn scrub_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    json: bool,
    caps: Caps,
    after_head: &mut dyn FnMut(),
) -> Result<ScrubReport, Box<dyn std::error::Error>> {
    crate::content::require_store(app, store_path)?;

    let opened = crate::header::check(app, store_path, crate::header::Want::Read)?;
    // Every access holds, also a store that this release can only read: the
    // hold lease is the only record that such a reader writes (lease records
    // only, never data), and a collector of another machine respects it.
    let hold = true;
    let branch = app.branch()?;

    // The head of the branch, through a front that holds it while scrub runs:
    // a commit of the branch and a collector round, on this or another
    // machine, do not free what it reads. A head that did not load whole means
    // scrub cannot run.
    let mut live = match open_front(app, store_path, &Open::Branch(branch.clone()), hold) {
        Ok(f) => Some(f),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("failed to load the branch: {e}").into()),
    };
    let head = match &live {
        Some(f) => Some(metadata::commit::read_head(&f.cs(), &f.commit).map_err(|e| format!("failed to load the branch: {e}"))?),
        None => None,
    };
    let root_opt = head.as_ref().map(|h| h.root);
    after_head();

    let mut roots_verified = 0usize;
    let mut findings = Findings::new(caps);

    // The refs, and the commits that the verify pass walks: the head of the
    // branch first (`live`), then each ref. A commit that several refs name is
    // walked once, and the report names all of those refs.
    let refs = crate::open::ref_map(app, store_path)?;
    let infos = refs.list_all().map_err(|e| format!("failed to list the refs: {e}"))?;
    // The writers (the leases of the branches), and a read-only mount (it holds
    // the shared store lock): the store is mounted. Each writer is a warning.
    let mut mounted = crate::header::store_lock_held(app, store_path);
    for info in &infos {
        if refs.writer(info).is_some() {
            mounted = true;
            warn(&writer_note(info), json);
        }
    }
    let shorts = metadata::names::short_prefix_lens(&infos);
    let mut commits: Vec<CommitWalk> = Vec::new();
    if let Some(head) = &head {
        commits.push(CommitWalk {
            commit: head.commit,
            open: Open::Branch(branch.clone()),
            labels: vec![RootLabel::Live.text().to_string()],
            first: RootLabel::Live,
        });
    }
    for (entry, short) in infos.iter().zip(&shorts) {
        let first = RootLabel::of_ref(entry, *short);
        let label = first.text().to_string();
        let target = entry.commit_key();
        match commits.iter_mut().find(|c| c.commit == target) {
            Some(c) => c.labels.push(label),
            None => {
                let open = match entry.kind {
                    RefKind::Branch | RefKind::Temp => Open::Branch(entry.engine_name.clone()),
                    RefKind::Tag | RefKind::Pin => Open::Tag(entry.engine_name.clone()),
                };
                commits.push(CommitWalk { commit: target, open, labels: vec![label], first });
            }
        }
    }

    // The tree of each ref target, and step 1 for it: its root node is read,
    // both through a front that holds the commit that the ref names now. A
    // ref target that does not read as a commit adds no root: the verify pass
    // reports it.
    let mut tree_of: std::collections::HashMap<ObjectKey, (ObjectKey, Option<String>)> = std::collections::HashMap::new();
    for c in commits.iter().skip(usize::from(head.is_some())) {
        let Ok(mut f) = open_front(app, store_path, &c.open, hold) else { continue };
        if let Ok(tree) = f.tree() {
            let read = f.io.get_object(&tree).map(drop).map_err(|e| e.to_string());
            tree_of.insert(c.commit, (tree, read.err()));
        }
    }

    // The roots of the path pass and of the report: the head tree, then the
    // tree of each ref (in ID order) that is not in the list yet, so each
    // distinct tree is walked one time.
    let mut roots: Vec<(RootLabel, ObjectKey, Open)> = Vec::new();
    let mut root_reads: Vec<Option<String>> = Vec::new();
    let mut trees: HashSet<ObjectKey> = HashSet::new();
    if let (Some(root), Some(f)) = (root_opt, live.as_mut()) {
        trees.insert(root);
        root_reads.push(f.io.get_object(&root).map(drop).map_err(|e| e.to_string()).err());
        roots.push((RootLabel::Live, root, Open::Branch(branch.clone())));
    }
    for (entry, short) in infos.iter().zip(shorts) {
        let Some((tree, read)) = tree_of.get(&entry.commit_key()) else { continue };
        if trees.insert(*tree) {
            let walk = commits.iter().find(|c| c.commit == entry.commit_key()).map(|c| c.open.clone());
            let Some(open) = walk else { continue };
            root_reads.push(read.clone());
            roots.push((RootLabel::of_ref(entry, short), *tree, open));
        }
    }
    drop(trees);
    drop(tree_of);
    // The roots with a find (`corrupted_roots`).
    let mut bad_root = vec![false; roots.len()];

    // Step 1: each root node could be read; say why not (#65).
    for (i, ((_, root, _), read)) in roots.iter().zip(&root_reads).enumerate() {
        match read {
            None => roots_verified += 1,
            Some(e) => {
                let hex = root.to_hex();
                findings.error(format!("root {}: {e}", &hex[..16]));
                bad_root[i] = true;
            }
        }
    }

    // Step 2: the verify pass, every object of every commit once, each commit
    // through a reader with a hold.
    let scratch = refs.store().scratch.join("scrub");
    let mut objects = 0u64;
    for c in &commits {
        objects += verify_commit(&refs, c, hold, &scratch, &mut findings)?;
    }
    // #719: a durable record of each bad copy that the reads found (a copy is
    // an object in one pack), so that a put of a mount does not count it as
    // a hit, also before any read there. Only on a store that this release
    // can write.
    if opened.access == crate::header::Access::ReadWrite
        && let Err(e) = refs.store().record_bad_copies()
    {
        findings.error(format!("the records of bad copies: {e}"));
    }

    // #730: the store-wide index is advisory, separate from the reachable
    // file objects above. Check its named bytes, and request a rebuild
    // without changing refs or any pack. A concurrent collector defers this
    // part rather than reporting its removed index objects as damaged.
    match storage_engine::store_index::scrub_index(
        refs.store(), opened.access == crate::header::Access::ReadWrite, caps.errors,
    ) {
        Ok(index) if index.deferred => warn("store index scrub deferred (concurrent maintenance or unknown version)", json),
        Ok(index) => {
            let reported = index.messages.len() as u64;
            for message in index.messages {
                findings.error(message);
            }
            findings.errors_total += index.damaged.saturating_sub(reported);
            if index.damaged > 0 {
                findings.error(if index.repair_requested {
                    "store index damage: requested a rebuild on the next full gc".to_owned()
                } else {
                    "store index damage: run scrub with a writer-compatible release, then full gc to rebuild it".to_owned()
                });
            }
        }
        Err(e) => findings.error(format!("store index scrub: {e}")),
    }

    // Step 3: the path pass of each root, only after damage, each through a
    // front that holds the commit that its ref names now (the head tree through
    // the front of the start). When the report holds all the uses that it
    // keeps, the trees that are left are not walked (a store with many refs
    // gives one walk for each distinct tree).
    if findings.bad_objects > 0 {
        let mut seq = 0u64;
        for (i, (label, root, open)) in roots.iter().enumerate() {
            if findings.recorded >= findings.caps.paths {
                findings.truncated = true;
                break;
            }
            let (cs, tree, _front) = match (label, live.as_ref()) {
                (RootLabel::Live, Some(f)) => (f.cs(), *root, None),
                _ => {
                    let Ok(mut f) = open_front(app, store_path, open, hold) else { continue };
                    // A branch can have moved on: its tree now is walked.
                    let Ok(tree) = f.tree() else { continue };
                    (f.cs(), tree, Some(f))
                }
            };
            if path_pass(store_path, &cs, label, &tree, &mut findings, &mut seq) {
                bad_root[i] = true;
            }
        }
        // The view of each commit (a tar view, D-2 of Phase 49) is one use,
        // named "tar view of commit <ID>", under the first ref that names the
        // commit. A commit is walked once, also when its tree is the tree of
        // another commit.
        for c in &commits {
            if findings.recorded >= findings.caps.paths {
                findings.truncated = true;
                break;
            }
            let Ok(mut f) = open_front(app, store_path, &c.open, hold) else { continue };
            // A branch that moved on has a new head: its view is not this one.
            if f.commit_key() != c.commit {
                continue;
            }
            let Ok(Some(view)) = f.view() else { continue };
            seq += 1;
            let path = view_path(&c.commit);
            let at = Use { label: &c.first, path: &path, xattr: None, seq };
            check_value(&f.cs(), &view.root, at, &mut findings, "tar view");
        }
    }

    // Step 4: the head tree is loaded again from its root through the front of
    // the start.
    if let (Some(root), Some(f)) = (root_opt, live.as_ref()) {
        let mut sio = StoreIo::new(store_path, f.cs());
        sio.set_node_cache_bytes(NODE_CACHE);
        if let Err(e) = DictMetadataStore::load_from_root(Arc::new(Mutex::new(sio)), &root) {
            findings.error(format!("metadata tree corrupt: {}", e));
            bad_root[0] = true;
        }
    }
    drop(live);

    let bad_objects = findings.bad_objects;
    let (damaged, damaged_truncated, errors) = findings.finish();
    let mut report = ScrubReport {
        roots_verified,
        corrupted_roots: bad_root.iter().filter(|b| **b).count(),
        status: String::new(),
        mounted,
        errors,
        objects_verified: objects,
        bad_objects,
        damaged,
        damaged_truncated,
    };
    report.status = if report.is_clean() { "clean" } else { "damaged" }.to_string();
    Ok(report)
}

/// A commit that the verify pass walks, and how to open a reader of it.
struct CommitWalk {
    commit: ObjectKey,
    open: Open,
    /// The refs that name the commit, as the report shows them.
    labels: Vec<String>,
    /// The first of them: the root of a use of the view of the commit.
    first: RootLabel,
}

/// The path of a use of the view of the commit `commit` in the report.
fn view_path(commit: &ObjectKey) -> String {
    format!("(tar view of commit {})", &commit.to_hex()[..16])
}

/// The name that a reader of a commit opens: a branch has a head that moves, a
/// tag or a pin has one commit.
#[derive(Clone)]
pub(crate) enum Open {
    Branch(String),
    Tag(String),
}

/// A front of the commit that a ref names now. With a hold, the collector keeps the commit while the front lives, on this
/// and on every other machine, and a thread renews the hold. Steps 1, 3 and 4
/// read through such fronts, so a commit of a mount and a collector round
/// during the scrub do not free what they read (WR-02 of the Phase 41 review).
pub(crate) struct Front {
    /// Ends first: the thread has a clone of the front.
    _renew: Option<crate::lease::RenewThread>,
    io: StoreIo,
    commit: storage_engine::Commit,
}

impl Front {
    /// The key of the commit that the front holds.
    pub(crate) fn commit_key(&self) -> ObjectKey {
        ObjectKey(self.commit.root.0)
    }

    fn cs(&self) -> Arc<ChunkStore> {
        Arc::clone(self.io.store())
    }

    /// The tree of the commit that the front holds.
    fn tree(&mut self) -> Result<ObjectKey, metadata::commit::CommitError> {
        let key = ObjectKey(self.commit.root.0);
        read_commit(&mut self.io, &key).map(|c| c.tree)
    }

    /// The view of the commit that the front holds, if it has one.
    fn view(&mut self) -> Result<Option<metadata::commit::View>, metadata::commit::CommitError> {
        let key = ObjectKey(self.commit.root.0);
        read_commit(&mut self.io, &key).map(|c| c.view)
    }
}

/// [`Front`] of `open`, opened through the factory of `app`. A ref that is not
/// there is `NotFound`.
pub(crate) fn open_front(app: &(impl StoreOpener + Hashers), store: &Path, open: &Open, hold: bool) -> std::io::Result<Front> {
    let (name, branch) = match open {
        Open::Branch(n) => (n.as_str(), true),
        Open::Tag(n) => (n.as_str(), false),
    };
    let lease = crate::lease::LeaseSetup::default();
    let (io, commit) = crate::open::store_io_read_ref(app, store, name, branch, hold)?;
    let renew = hold.then(|| crate::lease::RenewThread::start_hold(Arc::clone(io.store()), name.to_owned(), Arc::clone(&lease.sink)));
    Ok(Front { _renew: renew, io, commit })
}

/// The verify pass of one commit: a reader of it (with a hold), then [`scrub_commit`]. A commit that cannot be opened is a
/// bad object (its commit object); a ref that is gone is an error line. Returns
/// the objects read with no error. `Err` only when the pass cannot run.
fn verify_commit(refs: &metadata::names::RefMap, c: &CommitWalk, hold: bool, scratch: &Path, findings: &mut Findings) -> Result<u64, Box<dyn std::error::Error>> {
    let store = refs.store();
    let reader = match &c.open {
        Open::Branch(name) => storage_engine::Reader::open_branch(store, name, hold),
        Open::Tag(name) => storage_engine::Reader::open_tag(store, name, hold),
    };
    let reader = match reader {
        Ok(r) => r,
        Err(storage_engine::Error::NotFound) => {
            findings.error(format!("{}: the ref is gone", c.labels.join(", ")));
            return Ok(0);
        }
        Err(e) => {
            let (problem, id) = (problem_of(&e), ObjectId(c.commit.0));
            findings.add_bad(id, kind_of(problem), e.to_string(), &c.labels);
            return Ok(0);
        }
    };
    let counts = scrub_commit(&reader, &metadata::refs::SliceRefs, scratch, &mut |f: Finding| {
        findings.add_bad(f.id, kind_of(f.problem), f.detail, &c.labels);
    });
    let _ = reader.close();
    Ok(counts.map_err(|e| format!("scrub could not run: {e}"))?.objects())
}

/// The problem of an error that opened no reader.
fn problem_of(e: &storage_engine::Error) -> Problem {
    match e {
        storage_engine::Error::Corrupt(_) => Problem::Damaged,
        storage_engine::Error::Missing(_) => Problem::Missing,
        _ => Problem::Io,
    }
}

/// Run the `scrub` subcommand: [`scrub`], then the report on stdout (text,
/// or JSON with `json`).
///
/// Returns `Ok(())` if the report is clean, an `Err` of type
/// [`DamageFound`] if it is not (exit status 1 in main.rs), and any other
/// `Err` if scrub could not run (exit status 2). The services come from
/// `app`.
///
/// # Errors
///
/// The store cannot be read, or the report has damage.
pub fn run_scrub(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let report = scrub(app, store_path, json)?;
    if json {
        let output = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("JSON serialization error: {}", e))?;
        println!("{}", output);
    } else {
        print_human_report(&report);
    }
    if report.is_clean() {
        Ok(())
    } else {
        Err(Box::new(DamageFound { bad_objects: report.bad_objects, errors: report.errors.len() }))
    }
}

/// One use in the path pass: its root, its path, the xattr (`None`: the
/// file content), and its number in the pass (a use counts once per bad
/// object).
#[derive(Clone, Copy)]
struct Use<'a> {
    label: &'a RootLabel,
    path: &'a str,
    xattr: Option<&'a str>,
    seq: u64,
}

impl Use<'_> {
    fn file_use(&self, incomplete: bool) -> FileUse {
        let ref_id = match self.label {
            RootLabel::Live => None,
            RootLabel::Ref { id, .. } => Some(id.clone()),
        };
        FileUse {
            root: self.label.root(),
            version: None,
            ref_id,
            path: self.path.to_string(),
            xattr: self.xattr.map(str::to_string),
            incomplete,
            label: self.label.text().to_string(),
        }
    }
}

/// One directory on the path of the walk of the path pass, with the rest
/// of its current batch of entries.
struct Frame {
    ino: InodeId,
    path: String,
    /// The name bytes of the last entry read (the next read starts after
    /// it; D-4: a name need not be UTF-8).
    after: Option<Vec<u8>>,
    batch: std::vec::IntoIter<(Vec<u8>, InodeId, u8)>,
    /// The last read gave fewer than a full batch of entries.
    done: bool,
}

impl Frame {
    fn new(ino: InodeId, path: String) -> Self {
        Frame { ino, path, after: None, batch: Vec::new().into_iter(), done: false }
    }
}

/// The path of the entry `name` of the directory at `dir`, with the name
/// as [`shown_name`] shows it.
fn child_path(dir: &str, name: &[u8]) -> String {
    let name = shown_name(name);
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// A name (bytes, D-4) as report text: a UTF-8 name as it is; in a name
/// that is not UTF-8, each byte that is not part of a UTF-8 character is
/// shown as `\xNN` (two lower-case hex digits).
fn shown_name(name: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(name) {
        return s.into();
    }
    let mut out = String::with_capacity(name.len() * 2);
    for chunk in name.utf8_chunks() {
        out.push_str(chunk.valid());
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out.into()
}

/// The path pass of one root: a depth-first walk of its directories (one
/// batch of entries per level of the path), and for each entry that is not
/// a directory the test of its objects against the bad set; the spilled
/// xattr values of each inode that the walk reaches are tested too. A read
/// error is an `unreadable metadata` entry, never an `Err`: the walk goes on
/// with the next entry (a directory that cannot be read is left, and its
/// entry says that the listing is incomplete). A directory deeper than the
/// depth cap, or one that is also a parent of itself on the path (a loop),
/// is such an entry too, and the walk does not go into it. True if the
/// root has a find.
fn path_pass(
    store: &Path,
    cs: &Arc<ChunkStore>,
    label: &RootLabel,
    root: &ObjectKey,
    findings: &mut Findings,
    seq: &mut u64,
) -> bool {
    let mut io = StoreIo::new(store, Arc::clone(cs));
    io.set_node_cache_bytes(NODE_CACHE);
    let meta = match DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), root) {
        Ok(m) => m,
        Err(e) => {
            let at = Use { label, path: "/", xattr: None, seq: 0 };
            findings.unreadable(at, format!("metadata tree: {e}"), true);
            return true;
        }
    };
    let root_ino = meta.root_ino();
    let mut found = check_xattrs(&meta, cs, root_ino, label, "/", findings, seq);
    let mut stack = vec![Frame::new(root_ino, "/".to_string())];
    while let Some(top) = stack.last_mut() {
        if let Some((name, ino, kind)) = top.batch.next() {
            let path = child_path(&top.path, &name);
            found |= check_xattrs(&meta, cs, ino, label, &path, findings, seq);
            if kind != DT_DIR {
                *seq += 1;
                let at = Use { label, path: &path, xattr: None, seq: *seq };
                found |= check_entry(&meta, cs, ino, at, findings);
            } else if stack.len() > findings.caps.depth {
                let at = Use { label, path: &path, xattr: None, seq: 0 };
                findings.unreadable(at, format!("directory deeper than {} levels: not walked", findings.caps.depth), true);
                found = true;
            } else if stack.iter().any(|f| f.ino == ino) {
                let at = Use { label, path: &path, xattr: None, seq: 0 };
                findings.unreadable(at, format!("directory loop: inode {ino} is also a parent directory: not walked"), true);
                found = true;
            } else {
                stack.push(Frame::new(ino, path));
            }
            continue;
        }
        if top.done {
            stack.pop();
            continue;
        }
        let batch = findings.caps.dir_batch;
        let mut got: Vec<(Vec<u8>, InodeId, u8)> = Vec::new();
        let read = meta.for_each_dir_entry_after_name(top.ino, top.after.as_deref(), &mut |name, ino, kind| {
            got.push((name.to_vec(), ino, kind));
            if got.len() >= batch {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        match read {
            Ok(()) => {
                top.done = got.len() < batch;
                top.after = got.last().map(|e| e.0.clone());
                got.retain(|e| e.0 != b"." && e.0 != b"..");
                top.batch = got.into_iter();
            }
            Err(e) => {
                let at = Use { label, path: &top.path, xattr: None, seq: 0 };
                findings.unreadable(at, format!("directory (inode {}): {e}", top.ino), true);
                found = true;
                stack.pop();
            }
        }
    }
    found
}

/// The walk of the value `v` (`for_each_file_object`): each object is
/// tested against the bad set. Returns whether one was bad, and the walk
/// result.
fn walk_value(cs: &ChunkStore, v: &ObjectKey, at: Use<'_>, findings: &mut Findings) -> (bool, chunk_store::Result<()>) {
    let mut hit = false;
    let walked = chunk_store::file::for_each_file_object(cs, to_id(v), |id| {
        hit |= findings.note(&id, at);
    });
    (hit, walked)
}

/// [`walk_value`] of the value `v` (`what`: a file content or an xattr
/// value). A walk error after a bad object of the same walk is that
/// object's damage; with no bad object it is an `unreadable metadata`
/// entry. True if the walk has a find.
fn check_value(cs: &ChunkStore, v: &ObjectKey, at: Use<'_>, findings: &mut Findings, what: &str) -> bool {
    let (hit, walked) = walk_value(cs, v, at, findings);
    if let Err(e) = walked
        && !hit
    {
        findings.unreadable(at, format!("{what} {}: {e}", &v.to_hex()[..16]), false);
        return true;
    }
    hit
}

/// Test the spilled xattr values of the inode `ino` at `path` against the
/// bad set: each value is its own use, with the xattr name. True if one
/// has a find, or if the scan of the xattrs fails (an `unreadable
/// metadata` entry).
fn check_xattrs(
    meta: &DictMetadataStore,
    cs: &ChunkStore,
    ino: InodeId,
    label: &RootLabel,
    path: &str,
    findings: &mut Findings,
    seq: &mut u64,
) -> bool {
    let mut found = false;
    let scanned = meta.for_each_spilled_xattr(ino, &mut |name, key| {
        *seq += 1;
        let at = Use { label, path, xattr: Some(name), seq: *seq };
        found |= check_value(cs, &key, at, findings, "xattr value");
        ControlFlow::Continue(())
    });
    if let Err(e) = scanned {
        let at = Use { label, path, xattr: None, seq: 0 };
        findings.unreadable(at, format!("xattr scan (inode {ino}): {e}"), false);
        found = true;
    }
    found
}

/// Test the objects of the entry `ino` (its manifest, then each content
/// of it) against the bad set. A read error with no bad object is an
/// `unreadable metadata` entry. True if the entry has a find.
fn check_entry(
    meta: &DictMetadataStore,
    cs: &ChunkStore,
    ino: InodeId,
    at: Use<'_>,
    findings: &mut Findings,
) -> bool {
    let digest = match meta.manifest_of(ino) {
        Ok(Some(d)) => d,
        Ok(None) => return false,
        Err(e) => {
            findings.unreadable(at, format!("manifest of inode {ino}: {e}"), false);
            return true;
        }
    };
    // The pages of the list (each one object), tested against the bad set.
    let mut digest_hit = false;
    let walked = metadata::manifest_pages::walk_pages(
        cs,
        &digest,
        &mut |page| {
            digest_hit |= findings.note(&to_id(page), at);
            Ok(())
        },
        &mut |_| Ok(()),
    );
    if let Err(e) = walked
        && !digest_hit
    {
        // The listing reads the same nodes: it would fail too.
        findings.unreadable(at, format!("manifest {}: {e}", &digest.to_hex()[..16]), false);
        return true;
    }
    let mut found = digest_hit;
    let listed = meta.for_each_manifest_entry(&digest, &mut |k| {
        found |= check_value(cs, &k, at, findings, "file content");
        Ok(())
    });
    if let Err(e) = listed
        && !digest_hit
    {
        findings.unreadable(at, format!("manifest {}: {e}", &digest.to_hex()[..16]), false);
        found = true;
    }
    found
}

/// Print scrub report in human-readable format.
fn print_human_report(report: &ScrubReport) {
    println!("SliceFS Scrub Report");
    println!("====================");
    println!("Roots verified   : {}", report.roots_verified);
    println!("Corrupted roots  : {}", report.corrupted_roots);
    println!("Status           : {}", report.status);
    println!("Mounted          : {}", if report.mounted { "yes" } else { "no" });
    println!("Objects verified : {}", report.objects_verified);
    println!("Bad objects      : {}", report.bad_objects);

    if !report.damaged.is_empty() {
        println!();
        println!("Damaged objects");
        println!("---------------");
        for d in &report.damaged {
            let id = d.object.as_deref().map_or("metadata", |h| &h[..h.len().min(18)]);
            println!("{id}  {}: {}", d.error, d.detail);
            for v in &d.via {
                println!("  via {v}");
            }
            for u in &d.files {
                let mut line = format!("  {}: {}", u.label, u.path);
                if let Some(x) = &u.xattr {
                    line.push_str(&format!(" (xattr {x})"));
                }
                if u.incomplete {
                    line.push_str(" (listing incomplete below here)");
                }
                println!("{line}");
            }
            let more = d.files_total.saturating_sub(d.files.len() as u64);
            if more > 0 {
                println!("  ({more} more files not listed)");
            }
        }
        if report.damaged_truncated {
            println!(
                "The list is cut: {} bad object(s) in total; not all objects and files are listed.",
                report.bad_objects
            );
        }
    }

    if !report.errors.is_empty() {
        println!();
        println!("Errors");
        println!("------");
        for err in &report.errors {
            println!("  {}", err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::WalConfig;
    use slicefs_traits::metadata::InodeMeta;
    use tempfile::TempDir;
    use std::sync::{Arc, Mutex};

    const S_IFREG: u32 = 0o100_000;

    /// D-4: a UTF-8 name is shown as it is; in a raw name only the bytes
    /// that are not part of a UTF-8 character are escaped.
    #[test]
    fn a_raw_name_is_shown_with_hex_escapes() {
        assert_eq!(shown_name("café".as_bytes()), "café");
        assert_eq!(shown_name(b"caf\xe9"), "caf\\xe9");
        assert_eq!(shown_name(b"\xff\xfe"), "\\xff\\xfe");
        assert_eq!(shown_name("é".as_bytes().iter().chain(b"\x80").copied().collect::<Vec<u8>>().as_slice()), "é\\x80");
        assert_eq!(child_path("/", b"a\xff"), "/a\\xff");
        assert_eq!(child_path("/d", b"b"), "/d/b");
    }

    /// A store with a header and no commit on any branch.
    fn make_empty_store() -> TempDir {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        crate::header::create(&app, dir.path()).unwrap();
        dir
    }

    /// Write a valid seeded store: one commit on the branch of this host.
    fn write_seeded_store(dir: &TempDir) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        crate::header::create(&app, dir.path()).unwrap();
        use metadata::wal::create_wal;
        let branch = crate::host::default_branch().unwrap();
        let (io, log) = crate::open::store_io_on_branch(&app, dir.path(), &branch, None, None).unwrap();
        let io = Arc::new(Mutex::new(io));
        let wal = create_wal(WalConfig::PerOp, log).unwrap();
        let mut meta = DictMetadataStore::new(io);
        meta.set_wal(wal);

        let file_meta = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
        let ino = meta.create_inode(&file_meta).unwrap();
        meta.link(1, "hello.txt", ino).unwrap();
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
    }

    #[test]
    fn test_scrub_empty_store_is_clean() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store = make_empty_store();
        let result = run_scrub(&app, store.path(), false);
        assert!(result.is_ok(), "empty store should scrub clean: {:?}", result);
    }

    #[test]
    fn test_scrub_empty_store_json_is_clean() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let store = make_empty_store();
        let result = run_scrub(&app, store.path(), true);
        assert!(result.is_ok(), "empty store --json scrub should be clean: {:?}", result);
    }

    #[test]
    fn test_scrub_seeded_store_is_clean() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let result = run_scrub(&app, dir.path(), false);
        assert!(result.is_ok(), "a seeded store should scrub clean: {:?}", result);
    }

    #[test]
    fn test_scrub_missing_store_returns_error() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        // No name/: it should fail.
        let result = run_scrub(&app, dir.path(), false);
        assert!(result.is_err(), "missing store should return error");
        let msg = result.err().unwrap().to_string();
        assert!(
            msg.contains("store not found"),
            "error should mention 'store not found', got: {}",
            msg
        );
    }

    // ── mounted store warning path ────────────────────────────────────────────

    #[test]
    fn test_scrub_mounted_store_emits_warning_but_continues() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        // A read-only mount holds the shared store lock: the store is mounted.
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let _mount = crate::header::lock_read_mount(&app, dir.path()).unwrap();

        // scrub should still succeed (just warns) for a clean store.
        let result = run_scrub(&app, dir.path(), false);
        assert!(result.is_ok(), "scrub on mounted store should still return Ok for clean data: {:?}", result);
    }

    #[test]
    fn test_scrub_mounted_store_json_mode_warning() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        // Same as above but in JSON mode — warning goes to stderr.
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let _mount = crate::header::lock_read_mount(&app, dir.path()).unwrap();

        let result = run_scrub(&app, dir.path(), true);
        assert!(result.is_ok(), "scrub --json on mounted store should succeed for clean data: {:?}", result);
    }

    // ── ScrubReport JSON serialization ────────────────────────────────────────

    #[test]
    fn test_scrub_report_serializes_to_json() {
        let report = ScrubReport {
            roots_verified: 2,
            corrupted_roots: 1,
            status: "corrupted (1 error(s))".to_string(),
            mounted: true,
            errors: vec!["missing or corrupt root abcdef01234567".to_string()],
            objects_verified: 7,
            bad_objects: 0,
            damaged: vec![],
            damaged_truncated: false,
        };
        let json = serde_json::to_string(&report).expect("ScrubReport should serialize to JSON");
        assert!(json.contains("roots_verified"), "JSON should contain roots_verified");
        assert!(json.contains("corrupted_roots"), "JSON should contain corrupted_roots");
    }

    // ── scrub seeded store json output ───────────────────────────────────────

    #[test]
    fn test_scrub_seeded_store_json_output() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let result = run_scrub(&app, dir.path(), true);
        assert!(result.is_ok(), "a seeded store --json scrub should succeed: {:?}", result);
    }

    // ── a store with a header and no commit ──────────────────────────────────

    #[test]
    fn test_scrub_a_store_with_no_commit_is_clean() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        // A header and no branch commit is valid: there are just no roots.
        let dir = make_empty_store();
        let result = run_scrub(&app, dir.path(), false);
        assert!(result.is_ok(), "a store with no commit should scrub clean: {:?}", result);
    }

    /// One commit on the store's recorded write hash: `f` changes the tree
    /// of the last root (or of a new store). Returns what `f` returns. The
    /// stores are closed at the end (the active pack is sealed).
    fn commit_with<T>(store: &Path, segment: u64, f: impl FnOnce(&DictMetadataStore, &ChunkStore) -> T) -> T {
        let app = crate::App::new(crate::Config::default()).unwrap();
        use metadata::wal::create_wal;
        let branch = crate::host::default_branch().unwrap();
        let (node_io, log) = crate::open::store_io_on_branch(&app, store, &branch, None, None).unwrap();
        let io = Arc::new(Mutex::new(node_io));
        let cs = Arc::clone(io.lock().unwrap().store());
        let mut meta = match cs.branch_head() {
            Some(commit) => {
                let h = metadata::commit::read_head(&cs, &commit).unwrap();
                let meta = DictMetadataStore::load_from_root(io, &h.root).unwrap();
                let init = metadata::store::RefsInit { node_id: [0; 16], head: Some((h.commit, h.root)), note: commit.note.clone() };
                meta.attach_refs(init);
                meta
            }
            None => DictMetadataStore::new(io),
        };
        let _ = segment;
        meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
        let out = f(&meta, &cs);
        meta.commit().unwrap();
        meta.shutdown_wal().unwrap();
        cs.close().unwrap();
        out
    }

    /// A file `name` in the directory `parent` with `bytes`. Returns its
    /// inode and its content key.
    fn add_file(meta: &DictMetadataStore, cs: &ChunkStore, parent: InodeId, name: &str, bytes: &[u8]) -> (InodeId, ObjectKey) {
        let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644)).unwrap();
        meta.link(parent, name, ino).unwrap();
        let key = crate::content::put_all(cs, bytes).unwrap();
        meta.set_manifest(ino, &[key]).unwrap();
        (ino, key)
    }

    /// One commit of a file `name` with `bytes`, on the store's recorded
    /// write hash. Returns the content key of the file.
    fn commit_file(store: &Path, segment: u64, name: &str, bytes: &[u8]) -> ObjectKey {
        commit_with(store, segment, |meta, cs| add_file(meta, cs, 1, name, bytes).1)
    }

    /// A new store (a header, no commit) in a temp folder.
    fn new_store() -> TempDir {
        make_empty_store()
    }

    /// `n` bytes from `seed` (no two chunks of one file are the same).
    fn data(seed: u64, n: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
    }

    /// The live root and a read-only metadata store on it.
    fn live_meta(store: &Path) -> (Arc<ChunkStore>, ObjectKey, DictMetadataStore) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let cs = crate::open::open_read_only(&app, store).unwrap();
        let root = crate::branch_read::read(&app, store).unwrap().head.map(|h| h.root);
        let root = root.unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(store, Arc::clone(&cs))));
        let meta = DictMetadataStore::load_from_root(io, &root).unwrap();
        (cs, root, meta)
    }

    /// The last object of the walk of the value `key` (a chunk, or the
    /// value itself if it is one object).
    fn last_object(store: &Path, key: &ObjectKey) -> ObjectId {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let cs = crate::open::open_read_only(&app, store).unwrap();
        let mut last = None;
        chunk_store::file::for_each_file_object(&cs, to_id(key), |id| last = Some(id)).unwrap();
        last.unwrap()
    }

    /// Damage the object `id` on disk (the stores are closed). Each copy of
    /// its ID bytes in the pack files below `pack/` is tried: the copy that is a table
    /// entry (ID (33), offset (4), stored length (4), raw length (4), kind
    /// (1)) says where the stored bytes are. Flip the first of them, and keep
    /// the flip only if a read of `id` now gives `Corrupt`. A copy of the ID
    /// in the payload of another object (a parent node, the root record) is
    /// put back as it was.
    fn damage(store: &Path, id: &ObjectId) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        // A pack is `pack/<h2>/<hex>`.
        let mut packs: Vec<std::path::PathBuf> = Vec::new();
        for writer in std::fs::read_dir(store.join("pack")).unwrap() {
            let writer = writer.unwrap().path();
            if writer.is_dir() {
                packs.extend(std::fs::read_dir(&writer).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()));
            }
        }
        packs.sort();
        for pack in packs {
            let mut bytes = std::fs::read(&pack).unwrap();
            let mut from = 0;
            while let Some(p) = bytes[from..].windows(id.0.len()).position(|w| w == id.0) {
                let entry = from + p;
                from = entry + 1;
                let field = |k: usize| bytes.get(entry + id.0.len() + k..entry + id.0.len() + k + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
                let (Some(off), Some(stored)) = (field(0), field(4)) else { continue };
                // The stored bytes are in the data part, before the table.
                if stored == 0 || off + stored > entry {
                    continue;
                }
                bytes[off] ^= 0x5a;
                std::fs::write(&pack, &bytes).unwrap();
                let cs = crate::open::open_read_only(&app, store).unwrap();
                if matches!(cs.read(id), Err(chunk_store::Error::Corrupt(_))) {
                    return;
                }
                drop(cs);
                bytes[off] ^= 0x5a;
                std::fs::write(&pack, &bytes).unwrap();
            }
        }
        panic!("no record of {id:?} could be damaged");
    }

    /// The bytes of the file `name` in the root directory, read through the
    /// writer of a session. `None`: a read failed.
    fn read_back(meta: &DictMetadataStore, cs: &ChunkStore, name: &str) -> Option<Vec<u8>> {
        let ino = meta.lookup_name(1, name.as_bytes()).ok()?;
        let manifest = meta.manifest_of(ino).ok()??;
        let mut out = Vec::new();
        for key in meta.manifest_entries(&manifest).ok()? {
            out.extend(crate::content::get_all(cs, &key)?);
        }
        Some(out)
    }

    /// #719, the restore test of the issue, at crate level on a directory
    /// store. Each `commit_with` is one mount. The damage is in the last chunk
    /// of the file, or in its manifest (a metadata node). With `read`, the
    /// read in the mount fails first; else a separate scrub finds the damage
    /// first and writes its records, and the mount does not read the file
    /// before `rm`. Then `rm` and `cp` of the same bytes, and the read works.
    /// After two more mounts the read still works, from the writer and from a
    /// read-only store. Then scrub is clean, gc ends with Ok, and a rehash
    /// (dry run and real) of the store works.
    fn restore(meta_node: bool, read: bool) {
        let dir = new_store();
        let store = dir.path();
        let bytes = data(21, 300_000);
        let key = commit_file(store, 1, "f", &bytes);
        let bad = if meta_node {
            let (cs, _, meta) = live_meta(store);
            let ino = meta.lookup_name(1, b"f").unwrap();
            let manifest = to_id(&meta.manifest_of(ino).unwrap().unwrap());
            drop((cs, meta));
            manifest
        } else {
            last_object(store, &key)
        };
        damage(store, &bad);
        let app = crate::App::new(crate::Config::default()).unwrap();
        if !read {
            let report = scrub_with(&app, store, true, CAPS, &mut || {}).unwrap();
            assert_eq!(report.bad_objects, 1, "{report:?}");
            assert!(store.join("badcopy").is_dir(), "scrub wrote a record");
        }
        commit_with(store, 2, |meta, cs| {
            if read {
                assert!(read_back(meta, cs, "f").is_none(), "the read fails");
            }
            meta.unlink_name(1, b"f").unwrap();
            add_file(meta, cs, 1, "f", &bytes);
            assert_eq!(read_back(meta, cs, "f").as_deref(), Some(&bytes[..]), "after rm and cp");
        });
        for mount in 0..2 {
            commit_with(store, 3, |meta, cs| {
                assert_eq!(read_back(meta, cs, "f").as_deref(), Some(&bytes[..]), "mount {mount}");
            });
            let (cs, _, meta) = live_meta(store);
            assert_eq!(read_back(&meta, &cs, "f").as_deref(), Some(&bytes[..]), "read-only, mount {mount}");
        }
        let report = scrub_with(&app, store, true, CAPS, &mut || {}).unwrap();
        assert!(report.is_clean(), "{report:?}");
        crate::gc::gc_report(&app, store, &crate::gc::GcOptions::default()).unwrap();
        let (cs, _, meta) = live_meta(store);
        assert_eq!(read_back(&meta, &cs, "f").as_deref(), Some(&bytes[..]), "after gc");
        drop((cs, meta));
        // Rehash works on this state of the store (a bad copy, a good copy,
        // and with `read` false a record of the bad copy).
        let to = dir.path().with_extension("rehashed");
        crate::rehash::rehash_report_with(&app, &crate::rehash::RehashArgs::new(store, None, Some("sha256"), true), &mut |_| {}).unwrap();
        crate::rehash::rehash_report_with(&app, &crate::rehash::RehashArgs::new(store, Some(&to), Some("sha256"), false), &mut |_| {}).unwrap();
        let report = scrub_with(&app, &to, true, CAPS, &mut || {}).unwrap();
        assert!(report.is_clean(), "{report:?}");
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn a_file_with_a_damaged_chunk_is_restored_by_rm_and_cp() {
        restore(false, true);
    }

    #[test]
    fn a_file_with_a_damaged_manifest_is_restored_by_rm_and_cp() {
        restore(true, true);
    }

    /// Option B: scrub found the damage; no read in the mount before `rm`.
    #[test]
    fn a_damaged_chunk_that_scrub_found_is_restored_with_no_read() {
        restore(false, false);
    }

    #[test]
    fn a_damaged_manifest_that_scrub_found_is_restored_with_no_read() {
        restore(true, false);
    }

    /// A use of the live root.
    fn live(path: &str) -> FileUse {
        FileUse { root: "live", version: None, ref_id: None, path: path.to_string(), xattr: None, incomplete: false, label: "live".to_string() }
    }

    /// The recorded entry of the object `id`.
    fn entry_of<'a>(report: &'a ScrubReport, id: &ObjectId) -> &'a Damaged {
        let hex = id.to_hex();
        report.damaged.iter().find(|d| d.object.as_deref() == Some(hex.as_str())).unwrap_or_else(|| panic!("no entry of {hex}: {report:?}"))
    }

    /// The `unreadable metadata` entries.
    fn meta_entries(report: &ScrubReport) -> Vec<&Damaged> {
        report.damaged.iter().filter(|d| d.object.is_none()).collect()
    }

    /// Scan, [Hard links]: each name of a hard-linked file is its own path.
    #[test]
    fn scrub_lists_each_name_of_a_hard_link() {
        let dir = new_store();
        let store = dir.path();
        let key = commit_with(store, 1, |meta, cs| {
            let (ino, key) = add_file(meta, cs, 1, "x", &data(1, 20_000));
            meta.link(1, "y", ino).unwrap();
            key
        });
        let id = last_object(store, &key);
        damage(store, &id);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(report.bad_objects, 1, "{report:?}");
        let d = entry_of(&report, &id);
        assert_eq!(d.files, vec![live("/x"), live("/y")], "{report:?}");
        assert_eq!(d.files_total, 2);
        assert_eq!(report.corrupted_roots, 1);
    }

    /// Scan, [Path pass]: a damaged chunk of a spilled xattr value is
    /// reported with the path and the xattr name.
    #[test]
    fn scrub_names_the_xattr_of_a_damaged_spilled_value() {
        let dir = new_store();
        let store = dir.path();
        let value = data(2, 64 << 10);
        assert!(!metadata::xattr::fits_inline("user.big".len(), value.len()), "the value must spill");
        let ino = commit_with(store, 1, |meta, cs| {
            let (ino, _) = add_file(meta, cs, 1, "f", b"small file");
            meta.set_xattr(ino, "user.big", &value).unwrap();
            meta.set_xattr(ino, "user.small", b"inline").unwrap();
            ino
        });
        let (cs, _, meta) = live_meta(store);
        let mut spilled = Vec::new();
        meta.for_each_spilled_xattr(ino, &mut |name, key| {
            spilled.push((name.to_string(), key));
            ControlFlow::Continue(())
        })
        .unwrap();
        drop((cs, meta));
        assert_eq!(spilled.len(), 1, "only the big value is spilled: {spilled:?}");
        let id = last_object(store, &spilled[0].1);
        assert_ne!(id, to_id(&spilled[0].1), "a chunk of the value");
        damage(store, &id);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(report.bad_objects, 1, "{report:?}");
        let d = entry_of(&report, &id);
        let want = FileUse { xattr: Some("user.big".to_string()), ..live("/f") };
        assert_eq!(d.files, vec![want], "{report:?}");
        let json = serde_json::to_value(&d.files).unwrap();
        assert_eq!(json, serde_json::json!([{ "root": "live", "version": null, "path": "/f", "xattr": "user.big" }]));
    }

    /// Scan, [Verify pass]: a damaged manifest of `/a` does not stop the
    /// walk; a damaged chunk of the later file `/b` is found too.
    #[test]
    fn scrub_goes_on_after_a_damaged_manifest() {
        let dir = new_store();
        let store = dir.path();
        let (ino_a, key_b) = commit_with(store, 1, |meta, cs| {
            let (a, _) = add_file(meta, cs, 1, "a", &data(3, 20_000));
            let (_, b) = add_file(meta, cs, 1, "b", &data(4, 20_000));
            (a, b)
        });
        let (cs, _, meta) = live_meta(store);
        let manifest = to_id(&meta.manifest_of(ino_a).unwrap().unwrap());
        drop((cs, meta));
        let chunk = last_object(store, &key_b);
        damage(store, &manifest);
        damage(store, &chunk);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(report.bad_objects, 2, "{report:?}");
        assert_eq!(entry_of(&report, &manifest).files, vec![live("/a")], "{report:?}");
        assert_eq!(entry_of(&report, &chunk).files, vec![live("/b")], "{report:?}");
        assert!(meta_entries(&report).is_empty(), "{report:?}");
    }

    /// Scan, [Path pass]: the damaged root node of the directory tree is an
    /// `unreadable metadata` entry at `/`, with the listing incomplete.
    /// Output, [JSON]: `errors` has a cap and a last line with the count.
    #[test]
    fn scrub_reports_a_damaged_directory_tree_as_unreadable_metadata() {
        let dir = new_store();
        let store = dir.path();
        commit_file(store, 1, "f", &data(5, 5_000));
        let (cs, root, meta) = live_meta(store);
        drop(meta);
        let mut sio = StoreIo::new(store, Arc::clone(&cs));
        let nodes = metadata::store::tree_nodes(&mut sio, &root).unwrap();
        drop((sio, cs));
        // The order of `tree_nodes`: the dir_data tree is the last one, and
        // in a small store it is one node.
        let dir_root = to_id(nodes.last().unwrap());
        damage(store, &dir_root);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert!(!report.is_clean(), "{report:?}");
        assert_eq!(report.status, "damaged");
        assert!(!report.errors.is_empty(), "{report:?}");
        let metas = meta_entries(&report);
        assert_eq!(metas.len(), 1, "{report:?}");
        assert_eq!(metas[0].error, UNREADABLE);
        assert_eq!(metas[0].files, vec![FileUse { incomplete: true, ..live("/") }], "{report:?}");
        assert_eq!(metas[0].files_total, 1);
        let json = serde_json::to_value(metas[0]).unwrap();
        assert_eq!(json["object"], serde_json::Value::Null);
        assert_eq!(json["files"], serde_json::json!([{ "root": "live", "version": null, "path": "/", "incomplete": true }]));

        // The damaged node is a bad object that names its refs (plan 41-22); the
        // reload of the head tree is the one error line.
        assert_eq!(report.bad_objects, 1, "{report:?}");
        assert_eq!(report.errors.len(), 1, "{report:?}");
        let bad = report.damaged.iter().find(|d| d.object.is_some()).expect("the damaged node");
        assert_eq!(bad.object.as_deref(), Some(dir_root.to_hex().as_str()));
        assert_eq!(bad.via.first().map(String::as_str), Some("live"), "{report:?}");
    }

    /// Output, [JSON]: `errors` has a cap and a last line with the count. A
    /// damaged root record gives two lines: the root cannot be read, and the
    /// head tree cannot be loaded.
    #[test]
    fn the_error_lines_have_a_cap_and_a_last_line_with_the_count() {
        let dir = new_store();
        let store = dir.path();
        commit_file(store, 1, "f", &data(5, 5_000));
        let (cs, root, meta) = live_meta(store);
        drop((meta, cs));
        damage(store, &to_id(&root));
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        let n = report.errors.len();
        assert!(n >= 2, "{report:?}");
        let cut = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { errors: 1, ..CAPS }, &mut || {}).unwrap();
        assert_eq!(cut.errors.len(), 2, "{cut:?}");
        assert_eq!(cut.errors[0], report.errors[0]);
        assert_eq!(cut.errors[1], format!("({} more error(s) not listed)", n - 1));
    }

    /// Scan, [Bad set]: above a cap, scrub counts and does not record.
    #[test]
    fn scrub_counts_above_the_caps() {
        let dir = new_store();
        let store = dir.path();
        let keys = commit_with(store, 1, |meta, cs| {
            let mut keys: Vec<ObjectKey> = (0..3).map(|i| add_file(meta, cs, 1, &format!("f{i}"), &data(10 + i, 5_000)).1).collect();
            keys.push(add_file(meta, cs, 1, "s1", &data(20, 5_000)).1);
            add_file(meta, cs, 1, "s2", &data(20, 5_000));
            keys
        });
        for k in &keys[..3] {
            damage(store, &last_object(store, k));
        }
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { bad: 2, ..CAPS }, &mut || {}).unwrap();
        assert_eq!(report.bad_objects, 3, "{report:?}");
        assert_eq!(report.damaged.len(), 2, "{report:?}");
        assert!(report.damaged_truncated);

        let shared = last_object(store, &keys[3]);
        damage(store, &shared);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { paths: 1, ..CAPS }, &mut || {}).unwrap();
        assert_eq!(report.bad_objects, 4, "{report:?}");
        let recorded: usize = report.damaged.iter().map(|d| d.files.len()).sum();
        assert_eq!(recorded, 1, "{report:?}");
        let d = entry_of(&report, &shared);
        assert_eq!(d.files_total, 2, "{report:?}");
        assert!(report.damaged_truncated);
        let full = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(entry_of(&full, &shared).files, vec![live("/s1"), live("/s2")]);
        assert!(!full.damaged_truncated);
    }

    /// The path pass reads a directory in batches: with a batch of 3, a
    /// directory of 10 files and a subdirectory in the middle gives every
    /// path once, in name order.
    #[test]
    fn scrub_reads_a_directory_in_batches() {
        let dir = new_store();
        let store = dir.path();
        let bytes = data(30, 5_000);
        let key = commit_with(store, 1, |meta, cs| {
            let d = meta.create_directory(1, "d", &InodeMeta::new_directory(0, 0, 0, 0o40755)).unwrap();
            let mut key = None;
            for i in 0..10 {
                key = Some(add_file(meta, cs, d, &format!("f{i:02}"), &bytes).1);
            }
            let sub = meta.create_directory(d, "f04x", &InodeMeta::new_directory(0, 0, 0, 0o40755)).unwrap();
            add_file(meta, cs, sub, "inner", &bytes);
            key.unwrap()
        });
        let id = last_object(store, &key);
        damage(store, &id);
        let want: Vec<FileUse> = ["f00", "f01", "f02", "f03", "f04", "f04x/inner", "f05", "f06", "f07", "f08", "f09"]
            .iter()
            .map(|n| live(&format!("/d/{n}")))
            .collect();
        for batch in [3, DIR_BATCH] {
            let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { dir_batch: batch, ..CAPS }, &mut || {}).unwrap();
            let d = entry_of(&report, &id);
            assert_eq!(d.files, want, "batch {batch}: {report:?}");
            assert_eq!(d.files_total, 11);
        }
    }

    /// A directory below the depth cap, and a directory that is its own
    /// parent (a loop in damaged metadata), are `unreadable metadata`
    /// entries with the listing incomplete; the walk does not go into them.
    #[test]
    fn scrub_stops_at_the_depth_cap_and_at_a_loop() {
        let dir = new_store();
        let store = dir.path();
        let bytes = data(40, 5_000);
        let key = commit_with(store, 1, |meta, cs| {
            let new_dir = || InodeMeta::new_directory(0, 0, 0, 0o40755);
            let d1 = meta.create_directory(1, "d1", &new_dir()).unwrap();
            let d2 = meta.create_directory(d1, "d2", &new_dir()).unwrap();
            let d3 = meta.create_directory(d2, "d3", &new_dir()).unwrap();
            add_file(meta, cs, d3, "deep", &bytes);
            // A name in d1 for the root directory: a loop.
            meta.link(d1, "up", 1).unwrap();
            add_file(meta, cs, 1, "top", &bytes).1
        });
        let id = last_object(store, &key);
        damage(store, &id);
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { depth: 2, ..CAPS }, &mut || {}).unwrap();
        assert_eq!(entry_of(&report, &id).files, vec![live("/top")], "{report:?}");
        let metas = meta_entries(&report);
        let paths: Vec<&FileUse> = metas.iter().flat_map(|d| &d.files).collect();
        let incomplete = |p: &str| FileUse { incomplete: true, ..live(p) };
        assert_eq!(paths, vec![&incomplete("/d1/d2/d3"), &incomplete("/d1/up")], "{report:?}");
        // With the real cap only the loop stops the walk.
        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(entry_of(&report, &id).files, vec![live("/d1/d2/d3/deep"), live("/top")], "{report:?}");
        let metas = meta_entries(&report);
        assert_eq!(metas.len(), 1, "{report:?}");
        assert_eq!(metas[0].files, vec![incomplete("/d1/up")]);
        assert!(metas[0].detail.contains("loop"), "{}", metas[0].detail);
    }

    /// A commit of the branch of this host with the tree of the head and a
    /// tar view of the content `file`: literal bytes, then the chunks of the
    /// file. Returns the commit and the first literal chunk of the view.
    fn commit_view(store: &Path, file: &ObjectKey) -> (ObjectKey, ObjectId) {
        use metadata::commit::{Commit, View, VIEW_TAR_V1};
        let app = crate::App::new(crate::Config::default()).unwrap();
        let branch = crate::host::default_branch().unwrap();
        let (node_io, log) = crate::open::store_io_on_branch(&app, store, &branch, None, None).unwrap();
        let cs = Arc::clone(node_io.store());
        let engine = cs.branch_head().unwrap();
        let head = metadata::commit::read_head(&cs, &engine).unwrap();
        let mut w = chunk_store::file::FileWriter::new();
        w.write(&cs, &data(71, 3000)).unwrap();
        let mut entries = Vec::new();
        chunk_store::file::for_each_entry(&cs, to_id(file), |id, len| entries.push((id, len))).unwrap();
        for (id, len) in entries {
            w.push_chunk(&cs, id, len).unwrap();
        }
        let root = w.finish(&cs).unwrap();
        let mut literal = None;
        chunk_store::file::for_each_entry(&cs, root, |id, _| {
            literal.get_or_insert(id);
        })
        .unwrap();
        let view = Some(View { kind: VIEW_TAR_V1, root: ObjectKey(root.0) });
        let c = Commit { tree: head.root, parents: vec![head.commit], time: 1, node: [0; 16], message: None, view };
        let key = metadata::store_io::put_object(&cs, metadata::kinds::K_COMMIT, &c.encode()).unwrap();
        cs.commit_branch(&log, to_id(&key), metadata::kinds::K_COMMIT, &engine.note, None).unwrap();
        drop((node_io, log));
        cs.close().unwrap();
        (key, literal.unwrap())
    }

    /// D-2 of Phase 49: scrub reads every object of the view of a commit (the
    /// verify pass follows the view link), and a damaged chunk of the view
    /// is reported with the view named as its use.
    #[test]
    fn scrub_checks_the_tar_view_of_a_commit() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = new_store();
        let store = dir.path();
        let file = commit_file(store, 1, "f", &data(70, 100_000));
        let (commit, literal) = commit_view(store, &file);
        let clean = scrub(&app, store, false).unwrap();
        assert!(clean.is_clean(), "{clean:?}");

        damage(store, &literal);
        let report = scrub(&app, store, false).unwrap();
        assert_eq!(report.bad_objects, 1, "{report:?}");
        let e = entry_of(&report, &literal);
        assert_eq!(e.error, "damaged");
        assert_eq!(e.via.first().map(String::as_str), Some("live"), "{:?}", e.via);
        assert_eq!(e.files, [FileUse { path: view_path(&commit), ..live("") }], "the use is the view of the commit");
        assert!(view_path(&commit).starts_with("(tar view of commit "));
    }

    /// A tag on the head commit of the branch of this host, with the name
    /// `name`, made through the refs of `store` (the branch is committed
    /// already). Returns its ID.
    fn tag_head(store: &Path, seed: u8, name: Option<&str>) -> metadata::names::RefId {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let refs = crate::open::ref_map_for_write(&app, store).unwrap();
        let host = refs.resolve(&crate::host::default_branch().unwrap(), |_| true).unwrap();
        let fresh = metadata::names::Fresh { ms: 1_700_000_000_000, rand: [seed; 10] };
        refs.clone_ref(&host, metadata::names::RefKind::Tag, name, fresh).unwrap().id
    }

    /// A pin on the head commit of the branch of this host: a plain ref,
    /// whose commit object is in a pack only (a tag has a copy of it in its
    /// snapshot object, #525). Returns its ID.
    fn pin_head(store: &Path, seed: u8) -> metadata::names::RefId {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let refs = crate::open::ref_map_for_write(&app, store).unwrap();
        let host = refs.resolve(&crate::host::default_branch().unwrap(), |_| true).unwrap();
        let fresh = metadata::names::Fresh { ms: 1_700_000_000_000, rand: [seed; 10] };
        refs.pin(host.commit_key(), &host, None, None, fresh).unwrap().id
    }

    /// The store of the per-ref tests: the tree of a tag (no name) holds
    /// `/b`, the head tree holds `/a`; both files have the same bytes, so
    /// they share every chunk. Returns the tag and the content key.
    fn head_and_tag_on_one_chunk(store: &Path) -> (metadata::names::RefId, ObjectKey) {
        head_and_ref_on_one_chunk(store, false)
    }

    /// [`head_and_tag_on_one_chunk`], with a pin in place of the tag when
    /// `pin`.
    fn head_and_ref_on_one_chunk(store: &Path, pin: bool) -> (metadata::names::RefId, ObjectKey) {
        let bytes = data(60, 20_000);
        let key = commit_file(store, 1, "b", &bytes);
        let tag = commit_with(store, 2, |meta, cs| {
            let tag = match pin {
                true => pin_head(store, 9),
                false => tag_head(store, 9, None),
            };
            meta.unlink(1, "b").unwrap();
            add_file(meta, cs, 1, "a", &bytes);
            tag
        });
        (tag, key)
    }

    /// OPS-01, [Cost]: with a use cap of 1, the head tree fills the cap, so
    /// the tree of the tag is not walked: one use, `files_total` 1, and the
    /// list is cut. With the real cap both trees are walked, and the use in
    /// the tag tree names the tag (it has no name: no ` (<name>)` part).
    #[test]
    fn the_path_pass_stops_at_the_use_cap() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = new_store();
        let store = dir.path();
        let (tag, key) = head_and_tag_on_one_chunk(store);
        let id = last_object(store, &key);
        damage(store, &id);

        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, Caps { paths: 1, ..CAPS }, &mut || {}).unwrap();
        let d = entry_of(&report, &id);
        assert_eq!(d.files, vec![live("/a")], "{report:?}");
        assert_eq!(d.files_total, 1, "the tag tree is not walked: {report:?}");
        assert!(report.damaged_truncated, "{report:?}");
        assert_eq!(report.roots_verified, 2, "{report:?}");

        let full = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        let infos = crate::open::ref_map(&app, store).unwrap().list_all().unwrap();
        let (_, short) = infos.iter().zip(metadata::names::short_prefix_lens(&infos)).find(|(e, _)| e.id == tag).unwrap();
        let in_tag = FileUse { root: "ref", ref_id: Some(tag.to_string()), label: format!("ref {}", &tag.hex()[..short]), ..live("/b") };
        assert_eq!(entry_of(&full, &id).files, vec![live("/a"), in_tag], "{full:?}");
        assert!(!full.damaged_truncated, "{full:?}");
        assert_eq!(full.corrupted_roots, 2, "{full:?}");
        let json = serde_json::to_value(&entry_of(&full, &id).files[1]).unwrap();
        assert_eq!(json, serde_json::json!({ "root": "ref", "version": null, "ref": tag.to_string(), "path": "/b" }));
    }

    /// A ref whose commit does not read adds no root: the commit is a bad
    /// object, and only the head tree is read and walked. The ref is a pin:
    /// a tag reads its commit from its snapshot object (#525).
    #[test]
    fn a_ref_whose_commit_does_not_read_adds_no_root() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = new_store();
        let store = dir.path();
        let (tag, _) = head_and_ref_on_one_chunk(store, true);
        let commit = crate::open::ref_map(&app, store).unwrap().resolve(&tag.to_string(), |_| true).unwrap().commit_key();
        damage(store, &to_id(&commit));

        let report = scrub_with(&crate::App::new(crate::Config::default()).unwrap(), store, true, CAPS, &mut || {}).unwrap();
        assert_eq!(report.roots_verified, 1, "{report:?}");
        assert!(report.bad_objects >= 1, "{report:?}");
        assert!(entry_of(&report, &to_id(&commit)).files.is_empty(), "{report:?}");
        let uses: Vec<&FileUse> = report.damaged.iter().flat_map(|d| &d.files).collect();
        assert!(uses.iter().all(|u| u.root == "live"), "{report:?}");
    }

    #[test]
    fn a_ref_label_has_the_name_only_when_the_ref_has_one() {
        use metadata::names::{Props, RefId, RefKind};
        let id = RefId([0xab; 16]);
        let head = storage_engine::Commit { mark: 0, number: 1, root: chunk_store::ObjectId(ObjectKey::example(1).0), kind: 2, note: Vec::new(), cover: None, snap: None, list: None };
        let mut entry = RefInfo { kind: RefKind::Pin, engine_name: format!("pin/{id}"), id, props: Props::new(id, RefKind::Pin, 0), head, damaged: None };
        let label = RootLabel::of_ref(&entry, 6);
        assert_eq!((label.root(), label.text()), ("ref", "ref ababab"));
        entry.props.name = Some("keep".to_owned());
        let label = RootLabel::of_ref(&entry, 8);
        assert_eq!(label.text(), "ref abababab (keep)");
        assert_eq!(label, RootLabel::Ref { id: entry.id.to_string(), text: "ref abababab (keep)".to_owned() });
        assert_eq!((RootLabel::Live.root(), RootLabel::Live.text()), ("live", "live"));
    }

    /// Scrub verifies the objects of a store of another hash (the hash of a
    /// store is fixed when it is made); a recorded hash it does not know is an
    /// error.
    #[test]
    fn test_scrub_verifies_a_store_of_another_hash() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        std::fs::create_dir_all(store.join("segments")).unwrap();
        // A new store gets the hash of `--hash` in its first header.
        crate::content::select_hash(&app, store, Some("test-keyed-blake3")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let key = commit_file(store, 1, "new.bin", &big);
        assert_eq!(key.tag(), 0xf0);
        let result = run_scrub(&app, store, true);
        assert!(result.is_ok(), "the objects verify with their hash: {result:?}");

        // A header that names a hash that this SliceFS does not know (a header
        // is never rewritten, so this is a second store): it is refused, and
        // the message names the hash.
        let marker = crate::header::read(&app, store).unwrap().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("segments")).unwrap();
        let mut engine = chunk_store::engine::dir_store(other.path()).unwrap();
        engine.hasher = chunk_store::hasher_by_name("test-keyed-blake3").unwrap();
        crate::header::create_text(other.path(), &engine, &marker.replace("test-keyed-blake3", "no-such-hash")).unwrap();
        let err = run_scrub(&app, other.path(), true).unwrap_err().to_string();
        assert!(err.contains("no-such-hash"), "{err}");
    }
}
