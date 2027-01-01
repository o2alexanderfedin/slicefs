//! `stats` subcommand — show store statistics for a SliceFS block store.
//!
//! ## Usage
//!
//! ```text
//! slicefs stats <store>
//! slicefs stats <store> --json
//! ```
//!
//! Reports:
//! - Logical bytes (sum of all inode sizes before deduplication)
//! - Unique content bytes (each distinct file content counted once)
//! - Stored bytes (the sum of the pack list of the engine) and the pack count
//! - File dedup ratio (logical / unique content) — whole-file duplicates only
//! - Overall ratio (logical / stored) — all savings, including block-level
//!   dedup inside and across files, minus the object-format cost
//! - Content sharing (distinct file contents referenced by 1, 2, or 3+ files)

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use metadata::store::DictMetadataStore;
use crate::ctl;
use crate::{Hashers, HostPlaces, OpenMode, StoreOpener};
use slicefs_traits::metadata::{MetaError, MetadataStore};

const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;

/// How many files (inodes) share each distinct file content.
#[derive(Debug, Default, Serialize)]
pub struct RefcountDist {
    /// Distinct contents referenced by exactly one file.
    pub unique: usize,
    /// Distinct contents referenced by exactly two files.
    pub shared_2x: usize,
    /// Distinct contents referenced by three or more files.
    pub shared_3plus: usize,
}

/// Content-level view of the live tree (hard links count once).
#[derive(Debug, Default)]
pub struct ContentStats {
    /// Sum of sizes of distinct file contents.
    pub unique_content_bytes: u64,
    /// Sharing distribution of distinct contents.
    pub dist: RefcountDist,
}

/// The most directory entries that [`content_stats`] holds at a time: it
/// reads a directory in batches of this many, each batch resumed after the
/// name bytes of the last entry of the batch before.
const DIR_BATCH: usize = 1024;

/// Walk the live tree from the root and group regular files by content
/// (manifest). Each inode is visited once, so hard links are not double-counted.
/// A directory is read in batches of [`DIR_BATCH`] entries on the name
/// bytes (D-4: a name need not be UTF-8), never as a whole.
pub fn content_stats(meta: &DictMetadataStore) -> Result<ContentStats, MetaError> {
    use std::collections::{HashMap, HashSet};
    let mut seen: HashSet<u64> = HashSet::new();
    let mut by_content: HashMap<Vec<slicefs_traits::key::ObjectKey>, (u64, usize)> = HashMap::new();
    let mut stack = vec![1u64];
    seen.insert(1);
    let mut batch: Vec<(Vec<u8>, u64)> = Vec::with_capacity(DIR_BATCH);
    while let Some(dir) = stack.pop() {
        let mut after: Option<Vec<u8>> = None;
        loop {
            batch.clear();
            meta.for_each_dir_entry_after_name(dir, after.as_deref(), &mut |name, ino, _| {
                batch.push((name.to_vec(), ino));
                if batch.len() == DIR_BATCH {
                    std::ops::ControlFlow::Break(())
                } else {
                    std::ops::ControlFlow::Continue(())
                }
            })?;
            for (name, ino) in &batch {
                if name == b"." || name == b".." || !seen.insert(*ino) {
                    continue;
                }
                let inode = meta.get_inode(*ino)?;
                match inode.mode & S_IFMT {
                    S_IFDIR => stack.push(*ino),
                    S_IFREG if inode.size > 0 => {
                        let manifest = meta.get_manifest(*ino).unwrap_or_default();
                        let slot = by_content.entry(manifest).or_insert((inode.size, 0));
                        slot.1 += 1;
                    }
                    _ => {}
                }
            }
            if batch.len() < DIR_BATCH {
                break;
            }
            after = batch.pop().map(|(name, _)| name);
        }
    }
    let mut cs = ContentStats::default();
    for (size, refs) in by_content.values() {
        cs.unique_content_bytes += size;
        match refs {
            1 => cs.dist.unique += 1,
            2 => cs.dist.shared_2x += 1,
            _ => cs.dist.shared_3plus += 1,
        }
    }
    Ok(cs)
}

/// Store-wide statistics.
#[derive(Debug, Serialize)]
pub struct StoreStats {
    pub logical_bytes: u64,
    /// Sum of sizes of distinct file contents in the live tree.
    pub unique_content_bytes: u64,
    /// The bytes of the packs of the store, from the pack list of the engine.
    pub physical_bytes: u64,
    /// The number of packs in that list.
    pub packs: u64,
    /// Whole-file dedup: logical / unique content.
    pub file_dedup_ratio: f64,
    /// Everything together: logical / CAS bytes (block-level dedup and the
    /// object-format cost included; > 1.0 means the store is smaller).
    pub overall_ratio: f64,
    /// How many files share each distinct content.
    pub refcount_distribution: RefcountDist,
    /// Whether the store was mounted at scan time.
    pub mounted: bool,
    /// The branch that was read, when it has no commit in a store with a
    /// header (a new store, or a `--branch` name that the store does not
    /// have). The counts are then those of an empty tree. Not in the JSON.
    #[serde(skip)]
    pub no_commit: Option<String>,
    /// The store format number of the header; `None` (JSON `null`) for an
    /// empty store with no header yet.
    pub format: Option<u32>,
    /// The feature flags of the header, by class.
    pub flags: FlagSets,
    /// The chunk profile of the store (4/8/32 KiB when the header has no
    /// `chunks` line, also with no header), as checked by the header
    /// parse. JSON: [`ProfileOut`].
    #[serde(serialize_with = "profile_json")]
    pub chunk_profile: chunk_store::ChunkProfile,
    /// `read-write`, or `read-only` (an unknown ro_compat flag) for this SliceFS.
    pub access: &'static str,
    /// The counters of the live mount of the store (EVID-01). Only
    /// [`run_stats`] sets it; the JSON has no key `live` when no mount of
    /// the store runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveStats>,
}

/// How often each busy source gave its error since the store process
/// started (see [`storage_engine::BusyCounters`] for the rule of each key).
/// `#[serde(default)]`: a mount and a client of different releases still
/// parse each other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BusySources {
    pub slot_wait: u64,
    pub step_wait: u64,
    pub step_tries: u64,
    pub request_deadline: u64,
    pub gate_deadline: u64,
    pub parked_queue_space: u64,
    pub busy_limit: u64,
}

impl From<storage_engine::BusySnapshot> for BusySources {
    fn from(s: storage_engine::BusySnapshot) -> Self {
        BusySources {
            slot_wait: s.slot_wait,
            step_wait: s.step_wait,
            step_tries: s.step_tries,
            request_deadline: s.request_deadline,
            gate_deadline: s.gate_deadline,
            parked_queue_space: s.parked_queue_space,
            busy_limit: s.busy_limit,
        }
    }
}

/// The counters that the live mount of a store answers to `stats`.
/// `busy_sources` counts the busy errors by source. `steps_dropped` and
/// `step_fallbacks` are not busy sources and are flat keys next to it (the
/// place that this doc reserved for them is now used). A dropped step is a
/// write step, at one of the four write sites, that another request of the
/// same file changed while it ran; SliceFS tries it again. A fallback is a
/// step that ran with the file locked, after `write.step_fallback` dropped
/// steps in a row. `#[serde(default)]`: a `live` object without a key gives
/// 0, and a client that knows fewer keys parses the new object (no
/// `deny_unknown_fields`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveStats {
    pub busy_sources: BusySources,
    pub steps_dropped: u64,
    pub step_fallbacks: u64,
}

impl LiveStats {
    /// The values of `c` now.
    pub fn of(c: &storage_engine::BusyCounters) -> LiveStats {
        let snap = c.snapshot();
        LiveStats { busy_sources: snap.into(), steps_dropped: snap.steps_dropped, step_fallbacks: snap.step_fallbacks }
    }
}

/// The polls of [`live_stats`] before it gives up: 50 polls of 200 ms, about
/// 10 s.
const STATS_POLLS: u32 = 50;

/// Ask the live mount of `store` for its counters. `(None, None)`: no mount
/// runs. `(None, Some(note))`: a mount may run, but its counters are not
/// available; the note says why. Never an error: `stats` goes on with the
/// numbers of the store. The wait is bound by [`STATS_POLLS`].
pub fn live_stats(app: &impl HostPlaces, store: &Path) -> (Option<LiveStats>, Option<String>) {
    match ctl::probe(app, store) {
        ctl::Server::Absent => (None, None),
        ctl::Server::Unknown(e) => (None, Some(format!("Note: live counters are not available: {e}"))),
        ctl::Server::Live => live_of(store, ctl::send_within(app, store, ctl::Op::Stats, Some(STATS_POLLS))),
    }
}

/// The result of [`live_stats`] for the answer of the store process.
pub(crate) fn live_of(store: &Path, answer: Result<(ctl::Reply, Vec<String>), Box<dyn std::error::Error>>) -> (Option<LiveStats>, Option<String>) {
    let none = |why: String| (None, Some(format!("Note: live counters are not available: {why}")));
    match answer {
        Ok((ctl::Reply::Stats { live }, _)) => (Some(live), None),
        Ok(_) => none("the mount answered with a reply of another kind.".to_owned()),
        Err(e) => {
            if ctl::is_unknown_op(&*e) {
                none(format!("the mount of {} is an older SliceFS release.", store.display()))
            } else if e.is::<ctl::NoAnswer>() {
                none(format!("the mount of {} did not answer in 10 s.", store.display()))
            } else {
                none(e.to_string())
            }
        }
    }
}

/// The FastCDC chunk sizes of the store in bytes; 4096/8192/32768 when the
/// header has no `chunks` line.
#[derive(Debug, Serialize)]
pub struct ProfileOut {
    pub min: u32,
    pub avg: u32,
    pub max: u32,
}

/// The JSON of [`StoreStats::chunk_profile`]: a [`ProfileOut`].
fn profile_json<S: serde::Serializer>(p: &chunk_store::ChunkProfile, s: S) -> Result<S::Ok, S::Error> {
    ProfileOut { min: p.min(), avg: p.avg(), max: p.max() }.serialize(s)
}

/// The feature flags of the store header, by class.
#[derive(Debug, Default, Serialize)]
pub struct FlagSets {
    pub compat: Vec<FlagOut>,
    pub ro_compat: Vec<FlagOut>,
    pub incompat: Vec<FlagOut>,
}

/// One feature flag of the store header.
#[derive(Debug, Default, Serialize)]
pub struct FlagOut {
    pub name: String,
    /// The lowest SliceFS release that knows the flag.
    pub release: String,
    /// Whether this SliceFS knows the flag.
    pub known: bool,
}

/// The format number, the flags and the access of an open decision.
fn header_fields(opened: &crate::header::Opened) -> (Option<u32>, FlagSets, &'static str) {
    use crate::header::Class;
    let mut flags = FlagSets::default();
    let Some(h) = &opened.header else { return (None, flags, "read-write") };
    for f in h.flags() {
        let out = FlagOut {
            name: f.name.clone(),
            release: f.release.clone(),
            known: crate::header::KNOWN_FLAGS.contains(&f.name.as_str()),
        };
        match f.class {
            Class::Compat => flags.compat.push(out),
            Class::RoCompat => flags.ro_compat.push(out),
            Class::Incompat => flags.incompat.push(out),
        }
    }
    let access = if opened.access.is_read_write() { "read-write" } else { "read-only" };
    (Some(h.format), flags, access)
}

/// True when a branch of the store has a writer: its lease is held.
fn has_writer(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let refs = crate::open::ref_map(app, store_path)?;
    let branches = refs.list(&[metadata::names::RefKind::Branch, metadata::names::RefKind::Temp]).map_err(|e| format!("failed to list the refs: {e}"))?;
    for info in &branches {
        if refs.is_leased(info)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The bytes and the count of the packs of `store`, from the pack list of the
/// engine (as [`crate::gc::store_usage`]), on a bare open of the factory of `app`.
fn store_usage(app: &impl StoreOpener, store: &Path) -> std::io::Result<crate::gc::StoreSize> {
    let spec = crate::store_spec::StoreSpec::parse(store).map_err(std::io::Error::other)?;
    let engine = crate::store_spec::open_store(app, &spec, &OpenMode::bare())?;
    let mut size = crate::gc::StoreSize::default();
    engine
        .packs
        .each(&mut |l| {
            size.bytes += l.len;
            size.packs += 1;
            Ok(())
        })
        .map_err(|e| std::io::Error::other(format!("the list of the packs: {e}")))?;
    Ok(size)
}

fn ratio(num: u64, den: u64) -> f64 {
    if den == 0 { 0.0 } else { num as f64 / den as f64 }
}

/// Run the `stats` subcommand.
///
/// # Errors
///
/// Returns an error if the branch cannot be read.
pub fn run_stats(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut stats = store_stats(app, store_path)?;
    let (live, live_note) = live_stats(app, store_path);
    stats.live = live;
    if let Some(note) = live_note {
        eprintln!("{note}");
    }
    // Stats work on mounted stores too: a branch with a writer (its lease) or a
    // read-only mount shows as mounted.
    if stats.mounted && !json {
        eprintln!("Note: store appears to be mounted; stats reflect the last commit of the branch only.");
    }
    if let Some(branch) = &stats.no_commit {
        eprintln!("{}", msg_no_commit(store_path, branch));
    }
    if json {
        let output = serde_json::to_string_pretty(&stats)
            .map_err(|e| format!("JSON serialization error: {}", e))?;
        println!("{}", output);
    } else {
        print!("{}", human_stats(&stats));
    }
    Ok(())
}

/// The note of `stats` when the branch that it reads has no commit in the
/// store: the counts are then those of an empty tree.
pub fn msg_no_commit(store: &Path, branch: &str) -> String {
    format!("Note: branch {branch} has no commit in {}; the counts are those of an empty tree.", store.display())
}

/// The statistics of the store at `store_path` (read only: it writes only the
/// hold lease of its reader, which ends with the call).
/// Every open of the store comes from the factory of `app`.
///
/// # Errors
///
/// Returns an error if the branch cannot be read.
pub fn store_stats(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path) -> Result<StoreStats, Box<dyn std::error::Error>> {
    store_stats_after_head(app, store_path, &mut || {})
}

/// [`store_stats`] with `after_head` called once the head of the branch is
/// read (a test commits and runs a collector round there).
#[doc(hidden)]
pub fn store_stats_after_head(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, after_head: &mut dyn FnMut()) -> Result<StoreStats, Box<dyn std::error::Error>> {
    store_stats_with(app, store_path, crate::lease::stderr_sink(), after_head)
}

/// [`store_stats_after_head`] with the lines of the hold lease (a renew that
/// failed, a hold that is lost) sent to `sink`, not to stderr. Those lines
/// name the branch: `slicefs report` counts them and prints no text (review
/// WR-02).
#[doc(hidden)]
pub fn store_stats_with(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    store_path: &Path,
    sink: crate::lease::Sink,
    after_head: &mut dyn FnMut(),
) -> Result<StoreStats, Box<dyn std::error::Error>> {
    crate::content::require_store(app, store_path)?;

    let opened = crate::header::check(app, store_path, crate::header::Want::Read)?;
    // Mounted: a branch has a writer (its lease), or a read-only mount holds
    // the store lock. The lease is the fact that the engine uses to fence writers.
    let mounted = crate::header::store_lock_held(app, store_path) || crate::ctl::mount_live(app, store_path) || (opened.header.is_some() && has_writer(app, store_path)?);
    let (format, flags, access) = header_fields(&opened);
    let chunk_profile = crate::content::profile_of(opened.header.as_ref());

    // The head of the branch that `--branch` names (default: this host),
    // through a front that holds it while stats runs: a commit of the branch
    // and a collector round, on this or another machine, do not free what the
    // walk reads. A thread renews the hold. Every access holds, also a store
    // that this release can only read (the hold lease is the only record that
    // such a reader writes: lease records only, never data); a store with no
    // header has no branch, and a read makes nothing there.
    let branch = app.branch()?;
    let hold = true;
    let mut no_commit = None;
    let front = match opened.header {
        None => None,
        Some(_) => match crate::open::store_io_read_ref(app, store_path, &branch, true, hold) {
            Ok((io, commit)) => {
                let renew = hold.then(|| crate::lease::RenewThread::start_hold(Arc::clone(io.store()), branch.clone(), Arc::clone(&sink)));
                let head = metadata::commit::read_head(io.store(), &commit).map_err(|e| format!("failed to load the branch: {e}"))?;
                Some((renew, io, head.root))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                no_commit = Some(branch.clone());
                None
            }
            Err(e) => return Err(format!("failed to load the branch: {e}").into()),
        },
    };
    after_head();

    // Physical bytes: the packs (metadata nodes and file content), as the
    // pack list of the engine gives them. A store with no header has none, and
    // a read makes nothing there.
    let size = if opened.header.is_some() { store_usage(app, store_path)? } else { crate::gc::StoreSize::default() };
    let (physical_bytes, packs) = (size.bytes, size.packs);

    // Reconstruct the live tree for logical bytes and content sharing.
    let (logical_bytes, content) = if let Some((renew, io, root)) = front {
        let io = Arc::new(Mutex::new(io));
        let meta = DictMetadataStore::load_from_root(io, &root)
            .map_err(|e| format!("failed to reconstruct metadata: {}", e))?;
        let content = content_stats(&meta)
            .map_err(|e| format!("failed to walk metadata: {}", e))?;
        // The hold ends after the walk: the renew thread first, then the front.
        drop(renew);
        (meta.logical_bytes(), content)
    } else {
        // No committed root — store is fresh or empty.
        (0u64, ContentStats::default())
    };

    let file_dedup_ratio = ratio(logical_bytes, content.unique_content_bytes);
    let overall_ratio = ratio(logical_bytes, physical_bytes);

    let stats = StoreStats {
        logical_bytes,
        unique_content_bytes: content.unique_content_bytes,
        physical_bytes,
        packs,
        file_dedup_ratio,
        overall_ratio,
        refcount_distribution: content.dist,
        mounted,
        no_commit,
        format,
        flags,
        chunk_profile,
        access,
        live: None,
    };
    Ok(stats)
}

/// The stats in human-readable tabular format, one line each.
pub(crate) fn human_stats(stats: &StoreStats) -> String {
    use std::fmt::Write;
    let mut o = String::new();
    let _ = writeln!(o, "SliceFS Store Statistics");
    let _ = writeln!(o, "========================");
    let _ = writeln!(o, "Logical bytes    : {}", format_bytes(stats.logical_bytes));
    let _ = writeln!(o, "Unique content   : {} (each distinct file content once)", format_bytes(stats.unique_content_bytes));
    let _ = writeln!(o, "CAS bytes        : {} ({} packs)", format_bytes(stats.physical_bytes), stats.packs);
    let _ = writeln!(o, "File dedup ratio : {:.2}x (logical / unique content; whole-file duplicates)", stats.file_dedup_ratio);
    let _ = writeln!(o, "Overall ratio    : {:.2}x (logical / CAS bytes; block dedup and format cost included)", stats.overall_ratio);
    let d = &stats.refcount_distribution;
    let _ = writeln!(o, "Content sharing  : {} unique, {} shared by 2, {} shared by 3+", d.unique, d.shared_2x, d.shared_3plus);
    let _ = writeln!(o, "Mounted          : {}", if stats.mounted { "yes" } else { "no" });
    match stats.format {
        Some(n) => { let _ = writeln!(o, "Store format     : {n}"); }
        None => { let _ = writeln!(o, "Store format     : none (no store header yet)"); }
    }
    let _ = writeln!(o, "Chunk profile    : {}", stats.chunk_profile);
    let f = &stats.flags;
    let all = [("compat", &f.compat), ("ro_compat", &f.ro_compat), ("incompat", &f.incompat)];
    let mut label = "Feature flags    : ";
    for (class, list) in all {
        for flag in list.iter() {
            let here = if flag.known { "known here" } else { "unknown here" };
            let _ = writeln!(o, "{label}{class} {} (needs SliceFS {}; {here})", flag.name, flag.release);
            label = "                   ";
        }
    }
    if f.compat.is_empty() && f.ro_compat.is_empty() && f.incompat.is_empty() {
        let _ = writeln!(o, "Feature flags    : none");
    }
    let _ = writeln!(o, "Access           : {}", stats.access);
    if let Some(live) = &stats.live {
        let b = &live.busy_sources;
        let _ = writeln!(o, "Live mount counters");
        let rows = [
            ("Slot wait", b.slot_wait),
            ("Step wait", b.step_wait),
            ("Step tries", b.step_tries),
            ("Request deadline", b.request_deadline),
            ("Gate deadline", b.gate_deadline),
            ("Parked-queue space", b.parked_queue_space),
            ("Busy limit", b.busy_limit),
            ("Steps dropped", live.steps_dropped),
            ("Step fallbacks", live.step_fallbacks),
        ];
        for (label, n) in rows {
            let _ = writeln!(o, "  {label:<18} : {n}");
        }
    }
    o
}

/// Format a byte count as human-readable string with appropriate units.
fn format_bytes(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;

    if bytes == 0 {
        "0 B".to_string()
    } else if bytes >= GIB {
        format!("{:.2} GiB ({} bytes)", bytes as f64 / GIB as f64, bytes)
    } else if bytes >= MIB {
        format!("{:.2} MiB ({} bytes)", bytes as f64 / MIB as f64, bytes)
    } else if bytes >= KIB {
        format!("{:.2} KiB ({} bytes)", bytes as f64 / KIB as f64, bytes)
    } else {
        format!("{} B", bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::WalConfig;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;
    use std::sync::{Arc, Mutex};

    const S_IFREG: u32 = 0o100_000;

    /// The `App` of the default `Config`.
    fn app() -> crate::App {
        crate::App::new(crate::Config::default()).unwrap()
    }

    /// A store with no header and no commit: only the pack directory.
    fn make_empty_store() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pack")).unwrap();
        dir
    }

    /// Write a valid seeded store.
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
    fn test_content_stats_groups_files_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        // Real values: the engine checks each key of a manifest list.
        let cs = Arc::clone(io.lock().unwrap().store());
        let meta = DictMetadataStore::new(io);
        let d1 = metadata::store_io::put_value(&cs, b"content one").unwrap();
        let d2 = metadata::store_io::put_value(&cs, b"content two").unwrap();
        let mk = |parent: u64, name: &str, size: u64, manifest: &[slicefs_traits::key::ObjectKey]| {
            let mut m = InodeMeta::new_file(0, 0, 0, S_IFREG | 0o644);
            m.size = size;
            let ino = meta.create_inode(&m).unwrap();
            meta.link(parent, name, ino).unwrap();
            meta.set_manifest(ino, manifest).unwrap();
            ino
        };
        mk(1, "a", 100, &[d1]);
        mk(1, "b", 100, &[d1]);
        let c = mk(1, "c", 50, &[d2]);
        meta.link(1, "c-hardlink", c).unwrap(); // same inode: counted once
        mk(1, "empty", 0, &[]);
        let sub = meta.create_directory(1, "sub", &InodeMeta::new_directory(0, 0, 0, 0o040_755)).unwrap();
        mk(sub, "d", 100, &[d1]);

        let cs = content_stats(&meta).unwrap();
        assert_eq!(cs.unique_content_bytes, 150);
        assert_eq!((cs.dist.unique, cs.dist.shared_2x, cs.dist.shared_3plus), (1, 0, 1));
    }

    #[test]
    fn test_stats_empty_store_produces_zero_stats() {
        let store = make_empty_store();
        let result = run_stats(&app(), store.path(), false);
        // Empty store (no commit) should succeed with zero stats.
        assert!(result.is_ok(), "stats on empty store should not error: {:?}", result);
    }

    #[test]
    fn test_stats_empty_store_json_output() {
        let store = make_empty_store();
        // Should produce valid JSON without panicking.
        let result = run_stats(&app(), store.path(), true);
        assert!(result.is_ok(), "stats --json on empty store should not error: {:?}", result);
    }

    // #446: a branch with no commit gives zeros, and the result names it, so
    // `stats` prints the note of `msg_no_commit`.
    #[test]
    fn stats_of_a_branch_with_no_commit_names_the_branch() {
        let dir = tempfile::tempdir().unwrap();
        crate::header::create(&app(), dir.path()).unwrap();
        let stats = store_stats(&app(), dir.path()).unwrap();
        assert_eq!(stats.no_commit, Some(app().branch().unwrap()), "a new store has no commit");
        assert_eq!((stats.logical_bytes, stats.unique_content_bytes), (0, 0));

        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        assert_eq!(store_stats(&app(), dir.path()).unwrap().no_commit, None, "the branch of this host has a commit");
        let other = crate::Config { host: crate::HostConfig { branch: Some("no-such-branch".into()), ..Default::default() }, ..Default::default() };
        let other = crate::App::new(other).unwrap();
        let stats = store_stats(&other, dir.path()).unwrap();
        assert_eq!(stats.no_commit.as_deref(), Some("no-such-branch"));
        assert_eq!(stats.logical_bytes, 0);
        let note = msg_no_commit(dir.path(), "no-such-branch");
        assert!(note.starts_with("Note: branch no-such-branch has no commit in "), "{note}");
    }

    #[test]
    fn test_stats_seeded_store_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let result = run_stats(&app(), dir.path(), false);
        assert!(result.is_ok(), "stats on a seeded store should succeed: {:?}", result);
    }

    /// The size of the store is the sum of the pack list of the engine
    /// (`SharedPacks::each`), not of the files in a folder: a file in `pack/`
    /// that is no pack is not in it, and the pack count is there too.
    #[test]
    fn stats_sum_the_pack_list_of_the_engine() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let before = store_stats(&app, dir.path()).unwrap();
        assert!(before.physical_bytes > 0 && before.packs > 0, "{before:?}");
        std::fs::write(dir.path().join("pack").join("stray.txt"), vec![7u8; 5000]).unwrap();
        let after = store_stats(&app, dir.path()).unwrap();
        assert_eq!((after.physical_bytes, after.packs), (before.physical_bytes, before.packs), "a stray file is no pack");
        let engine = chunk_store::engine::dir_store(dir.path()).unwrap();
        let (mut bytes, mut packs) = (0, 0);
        engine.packs.each(&mut |l| {
            bytes += l.len;
            packs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!((after.physical_bytes, after.packs), (bytes, packs));
        let size = crate::gc::store_usage(&app, dir.path()).unwrap();
        assert_eq!((size.bytes, size.packs), (bytes, packs));
    }

    #[test]
    fn test_stats_missing_store_returns_error() {
        let dir = tempfile::tempdir().unwrap();
        // No engine directory: it should fail.
        let result = run_stats(&app(), dir.path(), false);
        assert!(result.is_err(), "missing store should return error");
        let msg = result.err().unwrap().to_string();
        assert!(
            msg.contains("store not found"),
            "error should mention 'store not found', got: {}",
            msg
        );
    }

    #[test]
    fn test_format_bytes_zero() {
        assert_eq!(format_bytes(0), "0 B");
    }

    #[test]
    fn test_format_bytes_small() {
        assert_eq!(format_bytes(512), "512 B");
    }

    #[test]
    fn test_format_bytes_kib() {
        let s = format_bytes(2048);
        assert!(s.contains("KiB"), "expected KiB in '{}'", s);
    }

    #[test]
    fn test_format_bytes_mib() {
        let s = format_bytes(2 * 1024 * 1024);
        assert!(s.contains("MiB"), "expected MiB in '{}'", s);
    }

    #[test]
    fn test_format_bytes_gib() {
        let s = format_bytes(3 * 1024 * 1024 * 1024);
        assert!(s.contains("GiB"), "expected GiB in '{}'", s);
    }

    #[test]
    fn test_format_bytes_exact_1_byte() {
        assert_eq!(format_bytes(1), "1 B");
    }

    #[test]
    fn test_format_bytes_1023_bytes() {
        let s = format_bytes(1023);
        assert!(s.contains(" B"), "1023 bytes should display as bytes, got '{}'", s);
        assert!(!s.contains("KiB"), "1023 bytes should not display as KiB, got '{}'", s);
    }

    // ── mounted store path ───────────────────────────────────────────────────

    #[test]
    fn test_stats_mounted_store_succeeds() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        // A read-only mount holds the shared store lock: the store is mounted.
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let _mount = crate::header::lock_read_mount(&app, dir.path()).unwrap();

        // stats should still work on a mounted store.
        let result = run_stats(&app, dir.path(), false);
        assert!(result.is_ok(), "stats on mounted store should succeed: {:?}", result);
        assert!(store_stats(&app, dir.path()).unwrap().mounted, "the store shows as mounted");
    }

    #[test]
    fn test_stats_mounted_store_json_succeeds() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let _mount = crate::header::lock_read_mount(&app, dir.path()).unwrap();

        let result = run_stats(&app, dir.path(), true);
        assert!(result.is_ok(), "stats --json on mounted store should succeed: {:?}", result);
    }

    // ── live counters (EVID-01) ──────────────────────────────────────────────

    /// A store with no run mount has no live section: `live_stats` finds no
    /// server, and the JSON has no key `live`.
    #[test]
    fn live_json_is_absent_with_no_live_mount() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        assert_eq!(live_stats(&app, dir.path()), (None, None));
        let stats = store_stats(&app, dir.path()).unwrap();
        assert!(stats.live.is_none());
        let v = serde_json::to_value(&stats).unwrap();
        assert!(v.get("live").is_none(), "no live mount, no key live: {v}");
    }

    /// An older store process answers `request <id> does not parse: ...`:
    /// one note, no live section.
    #[test]
    fn an_older_mount_gives_a_note_and_no_live_section() {
        // The real error of the server for an op that it does not know.
        let (live, note) = live_of(Path::new("/s"), Err(ctl::unknown_op_error_for_test()));
        assert_eq!(live, None);
        let note = note.expect("a note");
        assert!(note.starts_with("Note: live counters are not available"), "{note}");
        assert!(note.contains("older SliceFS release"), "{note}");
    }

    /// A mount that does not answer, or that is gone, gives a note too.
    #[test]
    fn a_mount_that_does_not_answer_gives_a_note() {
        let (live, note) = live_of(Path::new("/s"), Err(Box::new(ctl::NoAnswer::new("no answer"))));
        assert_eq!(live, None);
        assert!(note.expect("a note").contains("did not answer in 10 s"));
        let (live, note) = live_of(Path::new("/s"), Err(Box::new(ctl::Gone::new("the mount ended"))));
        assert_eq!(live, None);
        assert!(note.expect("a note").contains("the mount ended"));
    }

    /// The human output has the section only with live counters.
    #[test]
    fn the_human_output_has_a_live_section() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let mut stats = store_stats(&app, dir.path()).unwrap();
        let plain = human_stats(&stats);
        assert!(!plain.contains("Live mount counters") && !plain.contains("Gate deadline"), "{plain}");
        stats.live = Some(LiveStats {
            busy_sources: BusySources { slot_wait: 1, step_wait: 2, step_tries: 3, request_deadline: 4, gate_deadline: 5, parked_queue_space: 6, busy_limit: 7 },
            steps_dropped: 8,
            step_fallbacks: 9,
        });
        let out = human_stats(&stats);
        assert!(out.contains("Live mount counters\n"), "{out}");
        let rows = [("Slot wait", 1), ("Step wait", 2), ("Step tries", 3), ("Request deadline", 4), ("Gate deadline", 5), ("Parked-queue space", 6), ("Busy limit", 7), ("Steps dropped", 8), ("Step fallbacks", 9)];
        for (label, n) in rows {
            assert!(out.lines().any(|l| l.trim_start().starts_with(label) && l.ends_with(&format!(": {n}"))), "{label} {n} in {out}");
        }
        let section = out.split("Live mount counters\n").nth(1).unwrap();
        assert_eq!(section.lines().count(), 9, "nine rows: {section}");
    }

    /// An old `live` object (only `busy_sources`) parses with 0 step counters,
    /// and so does an empty one.
    #[test]
    fn an_old_live_object_gives_zero_step_counters() {
        let old = r#"{"busy_sources":{"slot_wait":1,"step_wait":0,"step_tries":2,"request_deadline":0,"gate_deadline":0,"parked_queue_space":0,"busy_limit":0}}"#;
        let live: LiveStats = serde_json::from_str(old).expect("an old live object parses");
        assert_eq!((live.busy_sources.slot_wait, live.busy_sources.step_tries), (1, 2));
        assert_eq!((live.steps_dropped, live.step_fallbacks), (0, 0));
        assert_eq!(serde_json::from_str::<LiveStats>("{}").unwrap(), LiveStats::default());
    }

    /// An old client knows only `busy_sources` (`#[serde(default)]`, no
    /// refusal of unknown keys): it parses the new object.
    #[test]
    fn an_old_client_parses_the_new_live_object() {
        #[derive(Debug, Default, Deserialize)]
        #[serde(default)]
        struct OldLive {
            busy_sources: BusySources,
        }
        let new = LiveStats { busy_sources: BusySources { slot_wait: 4, ..Default::default() }, steps_dropped: 3, step_fallbacks: 1 };
        let json = serde_json::to_string(&new).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!((v["steps_dropped"].as_u64(), v["step_fallbacks"].as_u64()), (Some(3), Some(1)), "flat keys: {json}");
        let old: OldLive = serde_json::from_str(&json).expect("the old client parses the new object");
        assert_eq!(old.busy_sources.slot_wait, 4);
        assert_eq!(serde_json::from_str::<LiveStats>(&json).unwrap(), new, "the new client round-trips");
    }

    // ── StoreStats JSON serialization ────────────────────────────────────────

    #[test]
    fn test_store_stats_serializes_to_json() {
        let stats = StoreStats {
            logical_bytes: 1024,
            physical_bytes: 512,
            packs: 3,
            file_dedup_ratio: 2.0,
            overall_ratio: 1.5,
            unique_content_bytes: 0,
            refcount_distribution: RefcountDist { unique: 10, shared_2x: 5, shared_3plus: 2 },
            mounted: false,
            no_commit: None,
            format: Some(8),
            flags: FlagSets::default(),
            chunk_profile: chunk_store::ChunkProfile::DEFAULT,
            access: "read-write",
            live: None,
        };
        let json = serde_json::to_string(&stats).expect("StoreStats should serialize to JSON");
        assert!(json.contains("\"format\":8"), "JSON should contain format: {json}");
        assert!(json.contains("logical_bytes"), "JSON should contain logical_bytes");
        assert!(json.contains("physical_bytes"), "JSON should contain physical_bytes");
        assert!(json.contains("file_dedup_ratio"), "JSON should contain file_dedup_ratio");
        assert!(!json.contains("snapshot"), "JSON has no snapshot field: {json}");
    }

    // ── store header ─────────────────────────────────────────────────────────

    /// A store seeded from one small file, with `lines` added to its header.
    /// The seed and the clone write, so they run on services that know the
    /// test flag `test-ro-feature` (a header is a create-once tag).
    fn seeded_with(lines: &str) -> TempDir {
        let app = crate::App::builder(crate::Config::default()).known_flag("test-ro-feature").build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let store = dir.path().join("store");
        let lines: Vec<String> = lines.lines().map(str::to_string).collect();
        crate::test_flow::create_seed_clone_full(&app, &store, &src, "base", None, None, None, &lines).unwrap();
        dir
    }

    #[test]
    fn stats_shows_the_header() {
        let dir = seeded_with("compat test-compat-feature r-test\nro_compat test-ro-feature r-test\n");
        let stats = store_stats(&app(), &dir.path().join("store")).unwrap();
        assert_eq!(stats.format, Some(11));
        assert_eq!((stats.flags.compat.len(), stats.flags.ro_compat.len(), stats.flags.incompat.len()), (1, 1, 2));
        assert_eq!(stats.access, "read-only");
        let text = human_stats(&stats);
        let refs_line = format!("                   incompat {} (needs SliceFS {}; known here)", crate::header::REFS_FLAG, crate::header::REFS_RELEASE);
        let engine_line = format!("                   incompat {} (needs SliceFS {}; known here)", crate::header::ENGINE_FLAG, crate::header::ENGINE_RELEASE);
        for line in [
            "Store format     : 11",
            "Feature flags    : compat test-compat-feature (needs SliceFS r-test; unknown here)",
            "                   ro_compat test-ro-feature (needs SliceFS r-test; unknown here)",
            refs_line.as_str(),
            engine_line.as_str(),
            "Access           : read-only",
        ] {
            assert!(text.lines().any(|l| l == line), "no line {line:?} in:\n{text}");
        }
        let v = serde_json::to_value(&stats).unwrap();
        assert_eq!(v["format"], 11);
        assert_eq!(v["flags"]["compat"][0]["name"], "test-compat-feature");
        assert_eq!(v["flags"]["ro_compat"][0]["name"], "test-ro-feature");
        assert_eq!(v["flags"]["ro_compat"][0]["release"], "r-test");
        assert_eq!(v["flags"]["ro_compat"][0]["known"], false);
        assert_eq!(v["flags"]["incompat"][0]["name"], crate::header::REFS_FLAG);
        assert_eq!(v["flags"]["incompat"][0]["known"], true);
        assert_eq!(v["flags"]["incompat"][1]["name"], crate::header::ENGINE_FLAG);
        assert_eq!(v["flags"]["incompat"][1]["known"], true);
        assert_eq!(v["access"], "read-only");
    }

    #[test]
    fn stats_shows_the_chunk_profile() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        use crate::header::{CHUNK_PROFILE_FLAG, CHUNK_PROFILE_RELEASE};
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let store = dir.path().join("store");
        let p = chunk_store::ChunkProfile::new(16384, 65536, 262144).unwrap();
        crate::test_flow::create_seed_clone_with(&app, &store, &src, "base", None, Some(p)).unwrap();
        let stats = store_stats(&app, &store).unwrap();
        assert_eq!(stats.chunk_profile, p);
        let text = human_stats(&stats);
        let flag = format!("Feature flags    : ro_compat {CHUNK_PROFILE_FLAG} (needs SliceFS {CHUNK_PROFILE_RELEASE}; known here)");
        for line in ["Chunk profile    : 16/64/256 KiB", flag.as_str()] {
            assert!(text.lines().any(|l| l == line), "no line {line:?} in:\n{text}");
        }
        let v = serde_json::to_value(&stats).unwrap();
        assert_eq!(v["chunk_profile"], serde_json::json!({"min": 16384, "avg": 65536, "max": 262144}));

        let dir = seeded_with("");
        let stats = store_stats(&app, &dir.path().join("store")).unwrap();
        let text = human_stats(&stats);
        assert!(text.lines().any(|l| l == "Chunk profile    : 4/8/32 KiB"), "{text}");
        assert_eq!(serde_json::to_value(&stats).unwrap()["chunk_profile"]["min"], 4096);
    }

    #[test]
    fn stats_of_a_normal_store_shows_only_the_refs_and_engine_flags() {
        let dir = seeded_with("");
        let stats = store_stats(&app(), &dir.path().join("store")).unwrap();
        let text = human_stats(&stats);
        let refs_line = format!("Feature flags    : incompat {} (needs SliceFS {}; known here)", crate::header::REFS_FLAG, crate::header::REFS_RELEASE);
        let engine_line = format!("                   incompat {} (needs SliceFS {}; known here)", crate::header::ENGINE_FLAG, crate::header::ENGINE_RELEASE);
        for line in ["Store format     : 11", refs_line.as_str(), engine_line.as_str(), "Access           : read-write"] {
            assert!(text.lines().any(|l| l == line), "no line {line:?} in:\n{text}");
        }
        let v = serde_json::to_value(&stats).unwrap();
        for class in ["compat", "ro_compat"] {
            assert_eq!(v["flags"][class], serde_json::json!([]), "{class}");
        }
        assert_eq!(v["access"], "read-write");
    }

    #[test]
    fn stats_of_an_empty_store_shows_format_none() {
        let store = make_empty_store();
        let stats = store_stats(&app(), store.path()).unwrap();
        assert_eq!(stats.format, None);
        let text = human_stats(&stats);
        assert!(text.lines().any(|l| l == "Store format     : none (no store header yet)"), "{text}");
        let v = serde_json::to_value(&stats).unwrap();
        assert!(v.get("format").is_some_and(|f| f.is_null()), "format is null: {v}");
        assert!(!store.path().join("FORMAT").exists() && !store.path().join("name").exists(), "a read writes no header");
    }

    // ── seeded store json output ─────────────────────────────────────────────

    #[test]
    fn test_stats_seeded_store_json_output() {
        let dir = tempfile::tempdir().unwrap();
        write_seeded_store(&dir);
        let result = run_stats(&app(), dir.path(), true);
        assert!(result.is_ok(), "stats --json on a seeded store should succeed: {:?}", result);
    }

    // ── every open goes through the App ──────────────────────────────────────

    /// The directory backend, with the store of another directory: a store
    /// that only an `App` with this backend can open at its path.
    struct Redirect {
        to: std::path::PathBuf,
        connects: std::sync::atomic::AtomicUsize,
    }

    impl crate::Backend for Redirect {
        fn scheme(&self) -> &str {
            ""
        }

        fn home_key(&self, at: &crate::Location) -> Vec<u8> {
            crate::DirBackend.home_key(at)
        }

        fn connect(&self, _at: &crate::Location, home: &Path) -> std::io::Result<crate::Parts> {
            self.connects.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::DirBackend.connect(&crate::Location::Dir(self.to.clone()), home)
        }
    }

    fn listing(dir: &Path) -> Vec<std::ffi::OsString> {
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    }

    /// `stats` opens its store only through the `App` that it gets. The path
    /// that it gets is a decoy: empty engine folders. The backend of the `App`
    /// connects to a seeded store. An open around the `App` (for example
    /// through another `App` of the default `Config`) would read the decoy: no
    /// header, no packs, and new engine folders in it.
    #[test]
    fn every_open_of_stats_goes_through_the_app() {
        let real = seeded_with("");
        let decoy = tempfile::tempdir().unwrap();
        for d in ["pack", "name"] {
            std::fs::create_dir_all(decoy.path().join(d)).unwrap();
        }
        let before = listing(decoy.path());
        let redirect = Arc::new(Redirect { to: real.path().join("store"), connects: Default::default() });
        let config = crate::Config::builder().local_dir(real.path().join("local-dir")).build().unwrap();
        let app = crate::App::builder(config).backend(redirect.clone()).build().unwrap();

        let stats = store_stats(&app, decoy.path()).unwrap();

        assert_eq!(stats.format, Some(11), "the header came from the App");
        assert_eq!(stats.logical_bytes, 5, "the branch came from the App");
        let usage = crate::gc::store_usage(&self::app(), &real.path().join("store")).unwrap();
        assert!(usage.packs > 0);
        assert_eq!((stats.physical_bytes, stats.packs), (usage.bytes, usage.packs), "the packs came from the App");
        assert!(redirect.connects.load(std::sync::atomic::Ordering::SeqCst) >= 1);
        assert_eq!(listing(decoy.path()), before, "no open went around the App");
    }
}
