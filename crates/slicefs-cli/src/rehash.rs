//! `rehash` subcommand: convert an offline store to another hash.
//!
//! ```text
//! slicefs rehash --to <hash> [--dry-run] <store>
//! ```
//!
//! Every live value (file content, file manifests and metadata nodes) of
//! the current root and of each snapshot root is written again under the
//! target hash (`metadata::rehash`). Then the new roots become current in
//! one step, the header records the target hash, and a full GC frees the
//! old objects.
//!
//! Offline only: the command holds the exclusive store lock
//! (`header::lock_offline`) from the start to the end, GC included. It
//! refuses while a mount or another command holds the lock, while a
//! `mount.lock` file is present, and while the write log has records that
//! are not in a root.
//!
//! The steps of a real run, and what a crash after each step leaves:
//!
//! 1. Checks (lock, header, `mount.lock`, write log). Nothing written.
//! 2. The header flag of the target hash, if it needs one (SHA-256). The
//!    store still uses its old root; the flag alone is valid.
//! 3. Rewrite into new objects, with the temp files in
//!    `<store>/rehash-tmp/`; then a sync of the chunk store. The old root
//!    is current; the new objects are garbage for the next GC.
//! 4. The switch: one segment with the new root and the new root of every
//!    snapshot, made current by one rename. Before the rename the store
//!    has its old roots, after it the new roots.
//! 5. The header hash line is set to the target. Before that a mount
//!    writes with the old hash: a mixed store, which is valid.
//! 6. A full GC on the open store with the new roots frees the old objects.
//! 7. `rehash-tmp` is removed and the report is made.
//!
//! A run again after a crash at any step completes the job: values that
//! already have the target hash are kept, and the GC always runs. An error
//! that is not a crash (a damaged object, a failed write) removes
//! `rehash-tmp` and a `segment-*.seg.tmp`; when it comes before the switch,
//! its message says that the new objects of the run stay until the next GC.
//!
//! `--dry-run` takes the same lock and makes the same checks, then reads
//! and verifies the live tree through a read-only open and writes nothing
//! in the store. Its old-to-new map is the on-disk map of a real run, in a
//! new directory of the system temp dir (`TMPDIR`) that is removed at the
//! end, so each shared value is read and counted once, as in a real run.
//! The map file takes disk space there: about 134 bytes per distinct key.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::{hasher_by_name, ObjectHasher};
use metadata::rehash::{rehash_roots, Mode, RehashError, RehashOptions, RootSet, Stats};
use metadata::commit::{write_commit, Commit};
use metadata::segment::{remove_switch_tmps, scan_store, segment_file_count, write_switch_segment, Head, RootState};
use metadata::registry::Registry;
use metadata::store_io::NodeWriter;

use crate::content::{self, REHASH_TMP_DIR};
use crate::gc;
use crate::header::{self, Want};

type Error = Box<dyn std::error::Error>;

/// The step boundaries of a real run, for the hidden stop hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Checked,
    FlagWritten,
    Rewritten,
    Synced,
    Switched,
    HeaderWritten,
    GcDone,
}

/// Least time between two progress lines of the rewrite.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);

/// The arguments of a run.
pub struct RehashArgs<'a> {
    pub store: &'a Path,
    /// The name of the target hash.
    pub to: &'a str,
    pub dry_run: bool,
    /// Least time between two progress lines of the rewrite.
    pub progress_every: Duration,
    /// For crash tests: stop with an error right after this step, with no
    /// cleanup.
    #[doc(hidden)]
    pub stop_after: Option<Step>,
    /// For crash tests: stop the rewrite after this many rewritten values.
    #[doc(hidden)]
    pub stop_after_values: Option<u64>,
}

impl<'a> RehashArgs<'a> {
    /// A run with progress lines every [`PROGRESS_EVERY`] and no hooks.
    pub fn new(store: &'a Path, to: &'a str, dry_run: bool) -> Self {
        RehashArgs { store, to, dry_run, progress_every: PROGRESS_EVERY, stop_after: None, stop_after_values: None }
    }
}

/// The refusal for write-log records after the last root.
pub fn msg_log_pending(store: &Path) -> String {
    format!("{} has write-log records that are not in a root. Mount and unmount the store once, then run rehash again.", store.display())
}

/// The refusal for a `mount.lock` file that no mount holds.
pub fn msg_stale_mount_lock(store: &Path) -> String {
    format!("{} has a mount.lock file, but no mount holds the store: a mount did not end cleanly. Mount and unmount the store once, then run rehash again.", store.display())
}

/// A stop of a test hook: a crash, which leaves every file as it is.
#[derive(Debug)]
struct HookStop(String);

impl std::fmt::Display for HookStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HookStop {}

/// Stop here if the hook asks for it.
fn hook(args: &RehashArgs<'_>, step: Step) -> Result<(), Error> {
    if args.stop_after == Some(step) {
        return Err(Box::new(HookStop(format!("rehash stopped after step {step:?} (test hook)"))));
    }
    Ok(())
}

/// The progress line of the rewrite.
fn rewrite_line(s: &Stats) -> String {
    format!(
        "rehash: rewrite: root {} of {}: {} values read ({} bytes), {} rewritten",
        s.roots_done, s.roots_total, s.values_read, s.bytes_read, s.values_rewritten
    )
}

/// Run a rehash and return its report. Progress lines go to `progress`.
pub fn rehash_report_with(args: &RehashArgs<'_>, progress: &mut dyn FnMut(&str)) -> Result<String, Error> {
    let store = args.store;
    // Step 1: the checks. Nothing in this part writes the store.
    content::require_store(store)?;
    let target = hasher_by_name(args.to).ok_or_else(|| content::parse_hash(args.to).unwrap_err())?;
    let _store_lock = header::lock_offline(store)?;
    // Read the header, then refuse what a command that writes refuses (a
    // check with `Want::Write` could write a new header). The boundary salt
    // of the header goes to the trees that the rewrite builds, so they are
    // the trees a writer of this store makes.
    let mut tree_salt = None;
    let mut node = [0u8; 16];
    if let Some(h) = header::check(store, Want::Read)?.header {
        header::decide(store, &h, Want::Write)?;
        tree_salt = h.boundary_salt();
        node = h.node().unwrap_or([0; 16]);
    }
    // A recorded write hash that this build does not know: refused here,
    // before any write (a later step reads it too).
    content::write_hasher(store)?;
    if store.join("mount.lock").exists() {
        return Err(msg_stale_mount_lock(store).into());
    }
    let segs = store.join("segments");
    let state = scan_store(&segs).map_err(|e| format!("failed to load segments: {e}"))?;
    if !state.log.is_empty() {
        return Err(msg_log_pending(store).into());
    }
    let head = state.head.ok_or_else(|| format!("no committed state found in segments at {}", segs.display()))?;
    let old = RootSet { current: head.root, snapshots: state.snapshots };
    progress("rehash: checks passed");
    hook(args, Step::Checked)?;

    if args.dry_run {
        return dry_run(args, target, &old, tree_salt, progress);
    }

    // Step 2: the flag of the target hash, before its first object.
    if content::ensure_hash_flag(store, target)? {
        progress("rehash: flag written");
    }
    hook(args, Step::FlagWritten)?;

    // Steps 3 to 7. An error that is not a test-hook stop (a crash leaves
    // its files) removes the temp files of the run, best effort: the error
    // of the run is the one returned.
    let r = rewrite_and_switch(args, target, &old, &head, state.registry, tree_salt, node, progress);
    if let Err(e) = &r
        && !e.is::<HookStop>()
    {
        let _ = content::remove_rehash_tmp(store);
        let _ = remove_switch_tmps(&segs);
    }
    r
}

/// The error text of a stop before the switch.
fn before_switch(e: impl std::fmt::Display) -> String {
    format!(
        "rehash stopped before the switch: {e}. Nothing was switched; the store still uses its old root. \
         The new objects of this run stay until the next `slicefs gc` or rehash run."
    )
}

/// Steps 3 to 7 of a real run.
fn rewrite_and_switch(
    args: &RehashArgs<'_>,
    target: &'static dyn ObjectHasher,
    old: &RootSet,
    head: &Head,
    mut registry: Registry,
    tree_salt: Option<[u8; 32]>,
    node: [u8; 16],
    progress: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    let store = args.store;
    let segs = store.join("segments");
    let segs = segs.as_path();
    // Step 3: the rewrite (the open removes a stale `rehash-tmp`).
    remove_switch_tmps(segs)?;
    let cs = content::open_with_hasher(store, target)?;
    let before = gc::store_usage(store);
    let map_dir = store.join(REHASH_TMP_DIR);
    let mut on_stats = |s: &Stats| progress(&rewrite_line(s));
    let opts = RehashOptions {
        target,
        mode: Mode::Rewrite { map_dir },
        progress_every: args.progress_every,
        progress: Some(&mut on_stats),
        stop_after_values: args.stop_after_values,
        tree_salt,
    };
    let (new, stats) = rehash_roots(&cs, old, opts).map_err(|e| -> Error {
        match e {
            RehashError::Stopped(_) => Box::new(HookStop(before_switch(&e))),
            e => before_switch(e).into(),
        }
    })?;
    // The new head: when the tree root changed, a new commit on the new tree
    // (its parent is the old head commit), written with the target hash and
    // made durable by the sync below, before the switch names it. With no
    // change of the tree root the head stays as it is.
    let state = if new.current != old.current {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let commit = Commit { tree: new.current, parents: vec![head.commit], time, node, message: None };
        let mut w = NodeWriter::new(Arc::clone(&cs));
        let key = write_commit(&mut w, &commit);
        w.result().map_err(|e| before_switch(format!("commit object write failed: {e}")))?;
        // The refs that named the old head commit name the new one.
        registry.remap_targets(|k| (*k == head.commit).then_some(key));
        RootState { owner: head.owner, commit: key, root: new.current, registry: registry.encode_checkpoint() }
    } else {
        RootState { owner: head.owner, commit: head.commit, root: head.root, registry: registry.encode_checkpoint() }
    };
    hook(args, Step::Rewritten)?;
    cs.sync().map_err(before_switch)?;
    progress("rehash: synced");
    hook(args, Step::Synced)?;

    // Step 4: the switch, when a root changed, or when more than one
    // segment is left (a crash after the rename of an earlier switch, before
    // the older segments went): the switch with the same roots removes them.
    // The write log is empty (step 1), so the roots and the snapshot list
    // are all that the segments hold.
    let changed = new != *old;
    if changed || segment_file_count(segs)? > 1 {
        write_switch_segment(segs, &state, &new.snapshots)
            .map_err(|e| format!("rehash stopped in the switch: {e}. Run rehash again to finish the job."))?;
        progress("rehash: switch");
    } else {
        progress("rehash: no switch needed");
    }
    hook(args, Step::Switched)?;

    // Step 5: the header hash line (the flag is already there).
    content::check_write(store, Some(target.name()))?;
    progress("rehash: header");
    hook(args, Step::HeaderWritten)?;

    // Step 6: always a full GC, so a run after a crash between the switch
    // and the GC frees the old objects. The temp files of the rewrite (the
    // old-to-new map, the refcount sort) are not needed after the switch:
    // removed first, so the GC has their space for its own temp files.
    content::remove_rehash_tmp(store)?;
    progress("rehash: gc");
    // The roots come from the rewritten state: the registry (its head
    // commit remapped above) and the new head. Every ref's commit is read
    // through the store, and a missing one stops the GC.
    let roots = {
        let mut io = metadata::store_io::NodeReader(Arc::clone(&cs));
        registry
            .gc_roots(Some((&state.commit, &state.root)), &mut io)
            .map_err(|e| format!("rehash: GC refused: {e}"))?
    };
    let freed = gc::gc_on_open_store(&cs, &roots, true)?;
    hook(args, Step::GcDone)?;

    // Step 7: clean up and report.
    cs.close()?;
    drop(cs);
    let after = gc::store_usage(store);
    let name = target.name();
    let mut lines = vec![
        format!("Rehash to {name}: {} roots ({} snapshots).", stats.roots_total, new.snapshots.len()),
        format!("Read: {} values, {} bytes; each object read was verified.", stats.values_read, stats.bytes_read),
        format!(
            "Rewritten: {} values; new objects: {} ({} bytes stored).",
            stats.values_rewritten, stats.objects_written, stats.stored_bytes_written
        ),
        format!("Kept as is: {} values. Stale refcount rows dropped: {}.", stats.values_kept, stats.stale_refcounts),
    ];
    if !changed {
        lines.push(format!("Every live object already has hash {name}; no root changed."));
    }
    lines.push(format!("GC (full): {}", gc::stats_line(&freed)));
    lines.push(format!("Bytes freed: {}.", freed.removed_bytes));
    lines.push(gc::usage_line(before, after));
    Ok(lines.join("\n"))
}

/// The dry-run: read and verify the live tree, count what a real run
/// rewrites. It writes nothing in the store (the map goes to the system
/// temp dir).
fn dry_run(
    args: &RehashArgs<'_>,
    target: &'static dyn ObjectHasher,
    old: &RootSet,
    tree_salt: Option<[u8; 32]>,
    progress: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    let cs = content::open_read_only(args.store)?;
    // The map in the system temp dir, removed when `map_tmp` drops (also on
    // an error): the dry-run writes nothing in the store.
    let map_tmp = tempfile::Builder::new().prefix("slicefs-rehash-dry-").tempdir()?;
    let mut on_stats = |s: &Stats| progress(&rewrite_line(s));
    let opts = RehashOptions {
        target,
        mode: Mode::DryRun { map_dir: map_tmp.path().to_path_buf() },
        progress_every: args.progress_every,
        progress: Some(&mut on_stats),
        stop_after_values: None,
        tree_salt,
    };
    let (_, stats) = rehash_roots(&cs, old, opts)?;
    Ok([
        format!(
            "Rehash to {} (dry run, nothing written): {} roots ({} snapshots).",
            target.name(),
            stats.roots_total,
            old.snapshots.len()
        ),
        format!("Read and verified: {} values, {} bytes.", stats.values_read, stats.bytes_read),
        format!(
            "Objects of another hash: {}, about {} bytes. This is an estimate of what a real run rewrites and of what its GC frees.",
            stats.other_tag_objects, stats.other_tag_bytes
        ),
    ]
    .join("\n"))
}

/// `slicefs rehash`: progress lines on stderr, the report on stdout.
pub fn run_rehash(store: &Path, to: &str, dry_run: bool) -> Result<(), Error> {
    let report = rehash_report_with(&RehashArgs::new(store, to, dry_run), &mut |l| eprintln!("{l}"))?;
    println!("{report}");
    Ok(())
}
