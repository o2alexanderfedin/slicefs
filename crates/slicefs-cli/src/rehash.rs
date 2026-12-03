//! `rehash` subcommand: convert an offline store to another hash.
//!
//! ```text
//! slicefs rehash --to <hash> [--dry-run] <store>
//! ```
//!
//! Every live value (file content, file manifests and metadata nodes) of
//! the tree of the head commit and of the tree of every ref target is
//! written again under the target hash (`metadata::rehash`). The live
//! commits are the head commit and the ref targets. Each of them gets a new
//! commit object on the new tree, with the time, node and message as they
//! are. Its parents: a live parent by its new hash (the rewrite runs parents
//! first), a parent that is not live by its old hash (the GC frees that
//! object, so it reads as pruned, CMT-03). The refs and the head name the new
//! commits, and the `parent` of a ref gets the new hash by the same rule;
//! then the new state becomes current in one step, the header records the
//! target hash, and a full GC with the roots of the new state frees the old
//! objects.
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
//! 4. The switch: one segment with the new head and the registry with the
//!    new ref targets, made current by one rename. Before the rename the
//!    store has its old roots, after it the new roots.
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

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::{hasher_by_name, ObjectHasher};
use metadata::rehash::{rehash_roots, Mode, RehashError, RehashOptions, RootSet, Stats};
use metadata::commit::{read_commit, write_commit, Commit};
use metadata::segment::{remove_switch_tmps, scan_store, segment_file_count, write_switch_segment, Head, RootState};
use metadata::registry::Registry;
use metadata::store_io::{NodeReader, NodeWriter};
use slicefs_traits::key::ObjectKey;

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
    if let Some(h) = header::check(store, Want::Read)?.header {
        header::decide(store, &h, Want::Write)?;
        tree_salt = h.boundary_salt();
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
    // Every ref target is read and decoded here, before any write: a ref
    // that names a missing or damaged commit refuses the run.
    let old = collect_old(store, &state.registry, &head)?;
    progress("rehash: checks passed");
    hook(args, Step::Checked)?;

    if args.dry_run {
        return dry_run(args, target, &old.roots, state.registry.len(), tree_salt, progress);
    }

    // Step 2: the flag of the target hash, before its first object.
    if content::ensure_hash_flag(store, target)? {
        progress("rehash: flag written");
    }
    hook(args, Step::FlagWritten)?;

    // Steps 3 to 7. An error that is not a test-hook stop (a crash leaves
    // its files) removes the temp files of the run, best effort: the error
    // of the run is the one returned.
    let r = rewrite_and_switch(args, target, &old, &head, state.registry, tree_salt, progress);
    if let Err(e) = &r
        && !e.is::<HookStop>()
    {
        let _ = content::remove_rehash_tmp(store);
        let _ = remove_switch_tmps(&segs);
    }
    r
}

/// A live commit as a run keeps it in RAM: its key, its tree and the
/// indices of its live parents (review IN-03). The time, the node, the
/// message (up to 64 KiB) and the parents that are not live are read again
/// when the commit is rewritten, one commit at a time, so the run never holds
/// all commit bodies at once (up to 1.2 GB at the registry cap).
struct LiveCommit {
    key: ObjectKey,
    tree: ObjectKey,
    /// The indices in `Old::commits` of the parents that are live commits.
    live_parents: Vec<u32>,
}

/// What a run reads before it writes: the commits to rewrite and their trees.
///
/// The RAM of this state is bounded by the registry cap: at most
/// `MAX_REFS` + 1 live commits (16,385), each a [`LiveCommit`] of about
/// 100 bytes plus 4 bytes per live parent (at most 255 parents), and one
/// index entry per commit while it is built. So at most about 20 MB, and
/// about 3 MB for commits with one parent each. The rewrite adds the
/// old-to-new map of the commits (two keys per commit, about 70 bytes) and
/// the stack of [`parents_first`] (at most one 16-byte frame per commit).
struct Old {
    /// The distinct trees, the tree of the head commit first.
    roots: RootSet,
    /// The distinct commits, the head commit first.
    commits: Vec<LiveCommit>,
}

/// The indices in `index` of the parents that are live commits, in the
/// order of `parents`. A parent that is not live does not count.
fn live_parents(parents: &[ObjectKey], index: &HashMap<ObjectKey, u32>) -> Vec<u32> {
    parents.iter().filter_map(|p| index.get(p).copied()).collect()
}

/// Read the head commit and the commit of every ref (the one root function
/// reads the same set: `Registry::gc_roots`). A commit that is missing or
/// does not decode refuses the run; nothing is written yet. The keys of the
/// live commits come from the registry with no read, so each commit is read
/// once here, and only its key, tree and live parents stay in RAM.
fn collect_old(store: &Path, registry: &Registry, head: &Head) -> Result<Old, Error> {
    let cs = content::open_read_only(store)?;
    let mut io = NodeReader(Arc::clone(&cs));
    // The index of each live commit: the head commit, then each distinct
    // ref target in registry order (the order of `commits` below).
    let mut index: HashMap<ObjectKey, u32> = HashMap::new();
    index.insert(head.commit, 0);
    for e in registry.iter() {
        let next = index.len() as u32;
        index.entry(e.target).or_insert(next);
    }
    let mut commits: Vec<LiveCommit> = Vec::with_capacity(index.len());
    let c = read_commit(&mut io, &head.commit).map_err(|e| format!("rehash refused: head commit {}: {e}", head.commit.to_hex()))?;
    if c.tree != head.root {
        return Err(format!(
            "rehash refused: head commit {} holds tree {}, not the head root {}",
            head.commit.to_hex(),
            c.tree.to_hex(),
            head.root.to_hex()
        )
        .into());
    }
    commits.push(LiveCommit { key: head.commit, tree: c.tree, live_parents: live_parents(&c.parents, &index) });
    for e in registry.iter() {
        // A target seen before has an index below the next one.
        if index[&e.target] as usize == commits.len() {
            let c = read_commit(&mut io, &e.target)
                .map_err(|err| format!("rehash refused: ref {} names commit {}: {err}", e.id, e.target.to_hex()))?;
            commits.push(LiveCommit { key: e.target, tree: c.tree, live_parents: live_parents(&c.parents, &index) });
        }
    }
    let mut trees = std::collections::HashSet::new();
    let roots = commits.iter().map(|c| c.tree).filter(|t| trees.insert(*t)).collect();
    Ok(Old { roots: RootSet { roots }, commits })
}

/// The indices of `commits` in dependency order, parents first: each commit
/// comes after every live parent of it. A depth-first walk with an explicit
/// stack, no recursion. Each stack frame is a commit on the path and the
/// position of its next parent, so the stack holds at most one frame per
/// live commit (16 bytes each), whatever the count of parents. A cycle
/// cannot occur (a commit names its parents by their hash), and a commit
/// already on the path or done is not entered again, so the walk always
/// ends.
fn parents_first(commits: &[LiveCommit]) -> Vec<usize> {
    const NEW: u8 = 0;
    const OPEN: u8 = 1;
    const DONE: u8 = 2;
    let mut state = vec![NEW; commits.len()];
    let mut order = Vec::with_capacity(commits.len());
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for start in 0..commits.len() {
        if state[start] != NEW {
            continue;
        }
        state[start] = OPEN;
        stack.push((start, 0));
        while let Some((i, at)) = stack.last_mut() {
            let i = *i;
            match commits[i].live_parents.get(*at) {
                Some(&j) => {
                    *at += 1;
                    let j = j as usize;
                    if state[j] == NEW {
                        state[j] = OPEN;
                        stack.push((j, 0));
                    }
                }
                None => {
                    // Every live parent is done: the commit is next.
                    stack.pop();
                    state[i] = DONE;
                    order.push(i);
                }
            }
        }
    }
    order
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
    old: &Old,
    head: &Head,
    mut registry: Registry,
    tree_salt: Option<[u8; 32]>,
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
    let (new, stats) = rehash_roots(&cs, &old.roots, opts).map_err(|e| -> Error {
        match e {
            RehashError::Stopped(_) => Box::new(HookStop(before_switch(&e))),
            e => before_switch(e).into(),
        }
    })?;
    // One new commit object per live commit whose tree or own key does not
    // have the target hash, or whose parent got a new hash: the new tree, the
    // time, node and message of the old commit, and its parents mapped. The
    // rewrite runs parents first, so a live parent has its new hash before
    // its child is written. A parent that is not live keeps its old hash: the
    // GC below frees it and it reads as pruned (parents are weak, CMT-03).
    // Written with the target hash and made durable by the sync below,
    // before the switch names them. Each old commit is read again here, one
    // at a time (review IN-03): only the old-to-new map stays in RAM.
    let trees: HashMap<ObjectKey, ObjectKey> = old.roots.roots.iter().copied().zip(new.roots.iter().copied()).collect();
    let mut commit_map: HashMap<ObjectKey, ObjectKey> = HashMap::new();
    let mut w = NodeWriter::new(Arc::clone(&cs));
    let mut io = NodeReader(Arc::clone(&cs));
    for i in parents_first(&old.commits) {
        let key = &old.commits[i].key;
        let c = read_commit(&mut io, key).map_err(|e| before_switch(format!("commit {} does not read again: {e}", key.to_hex())))?;
        let tree = trees[&c.tree];
        let parents: Vec<ObjectKey> = c.parents.iter().map(|p| commit_map.get(p).copied().unwrap_or(*p)).collect();
        if tree != c.tree || key.tag() != target.tag() || parents != c.parents {
            let moved = Commit { tree, parents, time: c.time, node: c.node, message: c.message };
            commit_map.insert(*key, write_commit(&mut w, &moved));
        }
    }
    w.result().map_err(|e| before_switch(format!("commit object write failed: {e}")))?;
    // The refs and the head name the new commits; the `parent` of a ref
    // too, when it is a live commit.
    registry.remap_targets(|k| commit_map.get(k).copied());
    let state = RootState {
        owner: head.owner,
        commit: commit_map.get(&head.commit).copied().unwrap_or(head.commit),
        root: trees[&head.root],
        registry: registry.encode_checkpoint(),
    };
    hook(args, Step::Rewritten)?;
    cs.sync().map_err(before_switch)?;
    progress("rehash: synced");
    hook(args, Step::Synced)?;

    // Step 4: the switch, when a root changed, or when more than one
    // segment is left (a crash after the rename of an earlier switch, before
    // the older segments went): the switch with the same roots removes them.
    // The write log is empty (step 1), so the head and the registry are all
    // that the segments hold.
    let changed = !commit_map.is_empty();
    if changed || segment_file_count(segs)? > 1 {
        write_switch_segment(segs, &state)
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
        format!("Rehash to {name}: {} roots ({} refs).", stats.roots_total, registry.len()),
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
    refs: usize,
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
            "Rehash to {} (dry run, nothing written): {} roots ({} refs).",
            target.name(),
            stats.roots_total,
            refs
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The live commits `(key number, parent numbers)` as `collect_old`
    /// keeps them: the index of each key, then its live parents.
    fn live(list: &[(u32, Vec<u32>)]) -> Vec<LiveCommit> {
        let index: HashMap<ObjectKey, u32> = list.iter().enumerate().map(|(i, (k, _))| (ObjectKey::example(*k), i as u32)).collect();
        list.iter()
            .map(|(k, ps)| {
                let parents: Vec<ObjectKey> = ps.iter().map(|&n| ObjectKey::example(n)).collect();
                LiveCommit { key: ObjectKey::example(*k), tree: ObjectKey::example(0), live_parents: live_parents(&parents, &index) }
            })
            .collect()
    }

    /// The position of each key in the order.
    fn positions(list: &[(u32, Vec<u32>)]) -> HashMap<u32, usize> {
        let commits = live(list);
        let order = parents_first(&commits);
        assert_eq!(order.len(), commits.len(), "each commit once: {order:?}");
        order.iter().enumerate().map(|(at, &i)| (list[i].0, at)).collect()
    }

    /// A chain listed child first, and a diamond: each live parent comes
    /// before its child, once; a parent that is not live does not count.
    #[test]
    fn parents_first_puts_each_live_parent_before_its_child() {
        let at = positions(&[(3, vec![2]), (2, vec![1, 99]), (1, vec![])]);
        assert!(at[&1] < at[&2] && at[&2] < at[&3], "{at:?}");

        let at = positions(&[(4, vec![2, 3]), (3, vec![1]), (2, vec![1]), (1, vec![])]);
        assert!(at[&1] < at[&2] && at[&1] < at[&3] && at[&2] < at[&4] && at[&3] < at[&4], "{at:?}");
    }

    /// A cycle cannot be made with hashes, but the walk ends on one.
    #[test]
    fn parents_first_ends_on_a_cycle() {
        let at = positions(&[(1, vec![2]), (2, vec![1]), (3, vec![3])]);
        assert_eq!(at.len(), 3);
    }

    /// A long chain listed child first (no recursion), and commits with many
    /// live parents: the order holds, each commit once.
    #[test]
    fn parents_first_on_a_long_chain_and_wide_commits() {
        let n = 20_000u32;
        let chain: Vec<(u32, Vec<u32>)> = (1..=n).rev().map(|k| (k, if k > 1 { vec![k - 1] } else { vec![] })).collect();
        let at = positions(&chain);
        assert!((2..=n).all(|k| at[&(k - 1)] < at[&k]));

        // 255 parents each, all live, shared by three children.
        let parents: Vec<u32> = (1..=255).collect();
        let mut wide: Vec<(u32, Vec<u32>)> = (1000..1003).map(|k| (k, parents.clone())).collect();
        wide.extend(parents.iter().map(|&k| (k, vec![])));
        let at = positions(&wide);
        for c in 1000..1003 {
            assert!(parents.iter().all(|p| at[p] < at[&c]), "{c}");
        }
    }

    /// Review IN-03: a live commit keeps only the indices of its live
    /// parents (no message, no time, no parent that is not live), in the
    /// order of the parents; a parent named twice is there twice.
    #[test]
    fn a_live_commit_keeps_only_its_live_parents() {
        let c = live(&[(5, vec![9, 7, 8, 7]), (7, vec![]), (8, vec![5])]);
        assert_eq!(c[0].live_parents, vec![1, 2, 1], "9 is not live");
        assert!(c[1].live_parents.is_empty());
        assert_eq!(c[2].live_parents, vec![0]);
        assert_eq!(c[0].key, ObjectKey::example(5));
    }
}
