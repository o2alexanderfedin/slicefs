//! `rehash` subcommand: write a copy of a store with another hash and/or
//! another chunk profile.
//!
//! ```text
//! slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] [--dry-run] <src> [<dst>]
//! ```
//!
//! A store has one hash and one chunk profile for all its objects, so a
//! rehash does not change a store: it writes a new store `<dst>`, and the
//! source `<src>` is never written (it is opened read-only, with the shared
//! store lock). Every live value (file content, file manifests and metadata
//! nodes) of the tree of the head commit and of the tree of every ref target
//! is written into the new store under the target hash, with the bytes cut
//! again with the target profile (`metadata::rehash`). Each live commit
//! (the head commit and the ref targets) gets a new commit object on the new
//! tree, with the time, node and message as they are. Its parents: a live
//! parent by its new hash (the copy runs parents first), a parent that is not
//! live by its old hash (it is not in the copy, so it reads as pruned,
//! CMT-03). The head and the refs name the new commits, and the `parent` of a
//! ref gets the new hash by the same rule. The new store keeps the node ID
//! and the boundary salt of the source: the commit objects carry the node ID,
//! and the salt is the key of the trees.
//!
//! The command holds the exclusive store lock of `<dst>` and the shared lock
//! of `<src>` from the start to the end. It refuses while a mount writes
//! `<src>` (the lock), while a `mount.lock` file is present, and while the
//! write log of `<src>` has records that are not in a root.
//!
//! The steps of a real run, and what a crash after each step leaves. `<dst>`
//! is never opened by anything else until the last step: its header (the
//! object under the tag `sys/format`) has the line `rehash-of <node of src>`
//! from the first write, and every open of it (a mount, scrub, a command) is
//! refused with "the copy of rehash into ... is not done: run the same
//! slicefs rehash command again" until the create-once tag `sys/rehash-done`
//! exists.
//!
//! 1. Checks (locks, header, `mount.lock`, write log, the state of
//!    `<dst>`). Nothing written. `<dst>` is a new path, an empty directory,
//!    or the unfinished copy of this `<src>` with the same hash and profile.
//! 2. The new header of `<dst>`: the hash and chunks lines of the target and
//!    the line `rehash-of`, in one durable write. A crash leaves a header and
//!    nothing more.
//! 3. The copy of the values, with the temp files in `<dst>/rehash-tmp/`;
//!    then the commit objects; then a sync of the new chunk store. A crash
//!    leaves objects in `<dst>`, which is not done and is refused at open.
//! 4. The switch: one commit of the branch of `<dst>` (the branch that
//!    `--branch` names, default this host), whose head record has the new
//!    head and registry. It is the last write before the marker. A crash
//!    leaves the commit; the copy is still not done. An unfinished copy has
//!    a header, objects, and no commit of the branch.
//! 5. The tag `sys/rehash-done`, made last (it is durable when it exists).
//!    From here `<dst>` opens like any store.
//! 6. `rehash-tmp` is removed and the report is made.
//!
//! The same command again after a crash at any step finishes the job: the
//! walk starts again from the first value, an object that is in `<dst>`
//! already is a hit (the chunk store drops a duplicate), and the switch and
//! the marker are written again. An error that is not a crash (a damaged
//! object or a failed read in `<src>`, a failed write) removes `rehash-tmp`;
//! it leaves `<dst>` not done, and its message says to run the command again.
//! A rerun on a copy that is done does nothing: its head may have moved since.
//!
//! `--dry-run` takes the shared lock, makes the same checks of `<src>`, then
//! reads and verifies the live tree and writes nothing (no `<dst>` is made).
//! Its old-to-new map is the on-disk map of a real run, in a new directory of
//! the system temp dir (`TMPDIR`) that is removed at the end, so each shared
//! value is read and counted once, as in a real run. The map file takes disk
//! space there: about 134 bytes per distinct key.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::{hasher_by_name, ChunkProfile, ObjectHasher};
use metadata::commit::{read_commit, write_commit, Commit};
use metadata::names::RefInfo;
use metadata::rehash::{rehash_roots, Mode, RehashError, RehashOptions, RootSet, Stats};
use metadata::commit::Head;
use metadata::store_io::{NodeReader, NodeWriter};
use slicefs_traits::key::ObjectKey;

use crate::content::{self, REHASH_TMP_DIR};
use crate::gc;
use crate::header::{self, Want};

type Error = Box<dyn std::error::Error>;

/// The step boundaries of a real run, for the hidden stop hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The checks are done; nothing is written yet.
    Checked,
    /// The header of `<dst>` is written.
    Created,
    /// The values and the commit objects are written.
    Copied,
    /// The new chunk store is synced.
    Synced,
    /// The commit of the branch of the copy is written.
    Switched,
    /// The tag `sys/rehash-done` is made.
    Done,
}

/// Least time between two progress lines of the copy.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);

/// The arguments of a run.
pub struct RehashArgs<'a> {
    /// The store that is copied (it is never written).
    pub src: &'a Path,
    /// The new store. Needed unless `dry_run`; a dry run does not use it.
    pub dst: Option<&'a Path>,
    /// The name of the target hash (`None`: the hash of `src`).
    pub to: Option<&'a str>,
    /// The target chunk profile (`None`: the profile of `src`).
    pub profile: Option<ChunkProfile>,
    pub dry_run: bool,
    /// Least time between two progress lines of the copy.
    pub progress_every: Duration,
    /// For crash tests: stop with an error right after this step, with no
    /// cleanup.
    #[doc(hidden)]
    pub stop_after: Option<Step>,
    /// For crash tests: stop the copy after this many written values.
    #[doc(hidden)]
    pub stop_after_values: Option<u64>,
}

impl<'a> RehashArgs<'a> {
    /// A run with progress lines every [`PROGRESS_EVERY`], no hooks, and the
    /// profile of `src`.
    pub fn new(src: &'a Path, dst: Option<&'a Path>, to: Option<&'a str>, dry_run: bool) -> Self {
        RehashArgs { src, dst, to, profile: None, dry_run, progress_every: PROGRESS_EVERY, stop_after: None, stop_after_values: None }
    }
}

/// The refusal for a source that a mount writes, or that has changes that no
/// root holds (`why` says which).
pub fn msg_src_busy(src: &Path, why: &str) -> String {
    format!("{} has changes that are not committed or a mount writes it: commit and unmount first ({why}).", src.display())
}

/// The refusal for a `dst` that holds something else than a copy of `src`.
pub fn msg_not_a_copy(dst: &Path, src: &Path) -> String {
    format!("{} exists and is not a copy of {}. Give a new path, or an empty directory.", dst.display(), src.display())
}

/// The refusal for a `dst` that is an unfinished copy with another hash or profile.
pub fn msg_copy_options_differ(dst: &Path) -> String {
    format!(
        "{} is an unfinished copy with another hash or chunk profile than the ones that you ask for. Give the same --to and --chunk-profile as the first run, or remove the directory.",
        dst.display()
    )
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

/// The progress line of the copy.
fn copy_line(s: &Stats) -> String {
    format!(
        "rehash: copy: root {} of {}: {} values read ({} bytes), {} written",
        s.roots_done, s.roots_total, s.values_read, s.bytes_read, s.values_written
    )
}

/// What `<dst>` is before the run.
enum Dst {
    /// A path with no store: a header is written first.
    New,
    /// The unfinished copy of this source with the same options.
    Unfinished,
    /// The finished copy of this source.
    Done,
}

/// Look at `dst`: a new path (or an empty directory), the copy of `src`
/// (unfinished or done), or something else (refused). Writes nothing.
fn classify_dst(dst: &Path, src: &Path, node: [u8; 16], target: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>) -> Result<Dst, Error> {
    let mut entries = match std::fs::read_dir(dst) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Dst::New),
        Err(e) => return Err(e.into()),
    };
    if entries.next().is_none() {
        return Ok(Dst::New);
    }
    let parsed = header::read(dst).ok().flatten().and_then(|text| header::parse(dst, &text).ok());
    // A directory with engine directories only, and no tag, no branch and no
    // segment, is what a crash leaves between the first write of the header
    // and its publish: it is new.
    if parsed.is_none() && header::only_engine_leftovers(dst)? {
        return Ok(Dst::New);
    }
    let Some(h) = parsed.filter(|h| h.rehash_of() == Some(node)) else {
        return Err(msg_not_a_copy(dst, src).into());
    };
    if header::rehash_done(dst)? {
        return Ok(Dst::Done);
    }
    if h.hash() != Some(target.name()) || content::profile_of(Some(&h)) != profile || h.boundary_salt() != salt {
        return Err(msg_copy_options_differ(dst).into());
    }
    Ok(Dst::Unfinished)
}

/// Run a rehash and return its report. Progress lines go to `progress`.
pub fn rehash_report_with(args: &RehashArgs<'_>, progress: &mut dyn FnMut(&str)) -> Result<String, Error> {
    let src = args.src;
    // Step 1: the checks. Nothing in this part writes either store.
    content::require_store(src)?;
    let named = match args.to {
        Some(n) => Some(hasher_by_name(n).ok_or_else(|| content::parse_hash(n).unwrap_err())?),
        None => None,
    };
    let dst = match (args.dry_run, args.dst) {
        (false, None) => return Err("rehash writes a new store: give the path of the new store after the path of the source".into()),
        (_, d) => d,
    };
    if let Some(d) = dst
        && std::fs::canonicalize(d).is_ok_and(|d| std::fs::canonicalize(src).is_ok_and(|s| s == d))
    {
        return Err(format!("{} is the source store: rehash writes a copy, so give another path", d.display()).into());
    }
    let _src_lock = header::lock_read_mount(src).map_err(|e| msg_src_busy(src, &e.to_string()))?;
    // The header is read for read only: nothing here may write the source.
    let src_header = header::check(src, Want::Read)?.header;
    // A store that this build may not write is refused too, as before: its
    // unknown flag (and the lines of its feature) would be lost in a copy.
    if let Some(h) = &src_header {
        header::decide(src, h, Want::Write)?;
    }
    let tree_salt = src_header.as_ref().and_then(header::Header::boundary_salt);
    let src_hasher = content::write_hasher(src)?;
    let src_profile = content::profile_of(src_header.as_ref());
    let target = named.unwrap_or(src_hasher);
    let target_profile = args.profile.unwrap_or(src_profile);
    if target.name() == src_hasher.name() && target_profile == src_profile {
        return Err(format!(
            "{} already has the hash {} and the chunk profile {src_profile}: give --to or --chunk-profile with another value",
            src.display(),
            target.name()
        )
        .into());
    }
    if src.join("mount.lock").exists() {
        return Err(msg_src_busy(src, "a mount.lock file is there, but no mount holds the store: a mount did not end cleanly; mount and unmount the store once").into());
    }
    let state = crate::branch_read::read(src).map_err(|e| format!("failed to load the branch: {e}"))?;
    if state.pending > 0 {
        return Err(msg_src_busy(src, "the write log has requests that no commit has; mount and unmount the store once").into());
    }
    let head = state.head.ok_or_else(|| format!("no committed state found on the branch of {}", src.display()))?;
    // Every ref target is read and decoded here, before any write: a ref
    // that names a missing or damaged commit refuses the run.
    let cs_src = content::open_read_only(src)?;
    // The refs that a copy keeps: the branches, the tags and the pins (a
    // temporary branch is not a kept ref).
    let refs_src = content::ref_map(src)?;
    let infos = refs_src.list(&[metadata::names::RefKind::Branch, metadata::names::RefKind::Tag, metadata::names::RefKind::Pin])?;
    let old = collect_old(&cs_src, &infos, &head)?;
    progress("rehash: checks passed");

    if args.dry_run {
        hook(args, Step::Checked)?;
        return dry_run(args, target, target_profile, &cs_src, &old.roots, infos.len(), tree_salt, progress);
    }
    let dst = dst.expect("a real run has a dst");
    let node = src_header.as_ref().and_then(header::Header::node).ok_or("the store header has no node line")?;
    // The state of `dst`, under its lock when it is there.
    let _dst_lock = if dst.exists() { Some(header::lock_offline(dst)?) } else { None };
    let kind = classify_dst(dst, src, node, target, target_profile, tree_salt)?;
    hook(args, Step::Checked)?;
    if let Dst::Done = kind {
        return Ok(format!(
            "The copy in {} is done already (the tag {} is there); it is not changed. Remove it first to copy again.",
            dst.display(),
            header::REHASH_DONE_TAG
        ));
    }

    // Step 2: the header of the new store, before its first object.
    let _dst_lock = match _dst_lock {
        Some(l) => l,
        None => {
            std::fs::create_dir_all(dst)?;
            header::lock_offline(dst)?
        }
    };
    if let Dst::New = kind {
        header::create_copy(dst, target, target_profile, tree_salt, node)?;
        progress("rehash: header of the new store written");
    }
    std::fs::File::open(dst)?.sync_all()?;
    hook(args, Step::Created)?;

    // Steps 3 to 6. An error that is not a test-hook stop (a crash leaves
    // its files) removes the temp files of the run, best effort: the error
    // of the run is the one returned.
    let r = copy_and_switch(args, dst, target, target_profile, &cs_src, &old, &head, &state.note, infos.len(), tree_salt, progress);
    if let Err(e) = &r
        && !e.is::<HookStop>()
    {
        let _ = content::remove_rehash_tmp(dst);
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
/// reads the same set: `Registry::gc_roots`) from the source store `cs`. A
/// commit that is missing or does not decode refuses the run; nothing is
/// written yet. The keys of the
/// live commits come from the registry with no read, so each commit is read
/// once here, and only its key, tree and live parents stay in RAM.
fn collect_old(cs: &content::Content, refs: &[RefInfo], head: &Head) -> Result<Old, Error> {
    let mut io = NodeReader(Arc::clone(cs));
    // The index of each live commit: the head commit, then each distinct
    // ref target in registry order (the order of `commits` below).
    let mut index: HashMap<ObjectKey, u32> = HashMap::new();
    index.insert(head.commit, 0);
    for e in refs {
        let next = index.len() as u32;
        index.entry(e.commit_key()).or_insert(next);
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
    for e in refs {
        let target = e.commit_key();
        // A target seen before has an index below the next one.
        if index[&target] as usize == commits.len() {
            let c = read_commit(&mut io, &target)
                .map_err(|err| format!("rehash refused: ref {} names commit {}: {err}", e.id, target.to_hex()))?;
            commits.push(LiveCommit { key: target, tree: c.tree, live_parents: live_parents(&c.parents, &index) });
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
fn before_switch(dst: &Path, e: impl std::fmt::Display) -> String {
    format!("rehash stopped before the switch: {e}. The copy in {} is not done and is refused at open; run the same slicefs rehash command again to finish it.", dst.display())
}

/// Steps 3 to 6 of a real run.
#[allow(clippy::too_many_arguments, reason = "the steps of one run share this state; a struct would only rename it")]
fn copy_and_switch(
    args: &RehashArgs<'_>,
    dst: &Path,
    target: &'static dyn ObjectHasher,
    profile: ChunkProfile,
    cs_src: &content::Content,
    old: &Old,
    head: &Head,
    note: &[u8],
    ref_count: usize,
    tree_salt: Option<[u8; 32]>,
    progress: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    let fail = |e: &dyn std::fmt::Display| before_switch(dst, e);
    // Step 3: the copy (the open removes a stale `rehash-tmp`).
    // With `--local-dir` the journal of the copy is in a folder of its own: the
    // journal of the source (the same branch name) is in `--local-dir` itself.
    let copy_local = crate::host::selected_local().map(|d| d.join("rehash-copy"));
    let (cs_dst, log) = content::open_copy_target(dst, &crate::host::selected_branch()?, copy_local.as_deref())?;
    let before = gc::store_usage(args.src);
    let map_dir = dst.join(REHASH_TMP_DIR);
    let mut on_stats = |s: &Stats| progress(&copy_line(s));
    let opts = RehashOptions {
        target,
        mode: Mode::Rewrite { map_dir },
        progress_every: args.progress_every,
        progress: Some(&mut on_stats),
        stop_after_values: args.stop_after_values,
        tree_salt,
    };
    let (new, stats) = rehash_roots(cs_src, &cs_dst, &old.roots, opts).map_err(|e| -> Error {
        match e {
            RehashError::Stopped(_) => Box::new(HookStop(fail(&e))),
            e => fail(&e).into(),
        }
    })?;
    // One new commit object per live commit: the new tree, the time, node
    // and message of the old commit, and its parents mapped. The copy runs
    // parents first, so a live parent has its new hash before its child is
    // written. A parent that is not live keeps its old hash: it is not in the
    // copy and reads as pruned (parents are weak, CMT-03). Each old commit is
    // read again here, one at a time (review IN-03): only the old-to-new map
    // stays in RAM.
    let trees: HashMap<ObjectKey, ObjectKey> = old.roots.roots.iter().copied().zip(new.roots.iter().copied()).collect();
    let mut commit_map: HashMap<ObjectKey, ObjectKey> = HashMap::new();
    let mut w = NodeWriter::new(Arc::clone(&cs_dst));
    let mut io = NodeReader(Arc::clone(cs_src));
    for i in parents_first(&old.commits) {
        let key = &old.commits[i].key;
        let c = read_commit(&mut io, key).map_err(|e| fail(&format!("commit {} does not read again: {e}", key.to_hex())))?;
        let parents: Vec<ObjectKey> = c.parents.iter().map(|p| commit_map.get(p).copied().unwrap_or(*p)).collect();
        let moved = Commit { tree: trees[&c.tree], parents, time: c.time, node: c.node, message: c.message };
        commit_map.insert(*key, write_commit(&mut w, &moved));
    }
    w.result().map_err(|e| fail(&format!("commit object write failed: {e}")))?;
    // The head names the new head commit. The note of the branch is copied as
    // it is: it holds no object key. (The other refs of the store are made in
    // the copy by plan 41-34.)
    let new_head = commit_map[&head.commit];
    hook(args, Step::Copied)?;
    cs_dst.sync().map_err(|e| fail(&e))?;
    progress("rehash: synced");
    hook(args, Step::Synced)?;

    // Step 4: the switch. Every object that the head and the registry reach
    // is durable (the sync above). The journal is empty (a new store), so the
    // commit of the head record is all that the branch holds.
    let switch_failed = |e: &dyn std::fmt::Display| format!("rehash stopped in the switch: {e}. The copy in {} is not done; run the same command again to finish it.", dst.display());
    cs_dst.commit_branch(&log, chunk_store::ObjectId(new_head.0), metadata::kinds::K_COMMIT, note, None).map_err(|e| switch_failed(&e))?;
    progress("rehash: switch");
    hook(args, Step::Switched)?;

    // Step 5: the done marker, last.
    header::write_done(&cs_dst)?;
    progress("rehash: copy done");
    content::remove_rehash_tmp(dst)?;
    hook(args, Step::Done)?;

    // Step 6: close and report.
    drop(log);
    cs_dst.close()?;
    drop(cs_dst);
    let after = gc::store_usage(dst);
    let name = target.name();
    let lines = [
        format!("Rehash to {name}, chunk profile {profile}: {} roots ({} refs), copied into {}.", stats.roots_total, ref_count, dst.display()),
        format!("Read: {} values, {} bytes; each object read was verified.", stats.values_read, stats.bytes_read),
        format!("Written: {} values; objects put: {} ({} bytes before compression).", stats.values_written, stats.objects_written, stats.stored_bytes_written),
        format!("Stale refcount rows dropped: {}. The source store was not changed.", stats.stale_refcounts),
        format!(
            "store disk usage: source {} bytes ({} allocated), copy {} bytes ({} allocated)",
            before.0, before.1, after.0, after.1
        ),
    ];
    Ok(lines.join("\n"))
}

/// The dry-run: read and verify the live tree, count what a real run
/// copies. It writes nothing (the map goes to the system temp dir).
#[allow(clippy::too_many_arguments, reason = "the steps of one run share this state; a struct would only rename it")]
fn dry_run(
    args: &RehashArgs<'_>,
    target: &'static dyn ObjectHasher,
    profile: ChunkProfile,
    cs: &content::Content,
    old: &RootSet,
    refs: usize,
    tree_salt: Option<[u8; 32]>,
    progress: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    // The map in the system temp dir, removed when `map_tmp` drops (also on
    // an error): the dry-run writes nothing.
    let map_tmp = tempfile::Builder::new().prefix("slicefs-rehash-dry-").tempdir()?;
    let mut on_stats = |s: &Stats| progress(&copy_line(s));
    let opts = RehashOptions {
        target,
        mode: Mode::DryRun { map_dir: map_tmp.path().to_path_buf() },
        progress_every: args.progress_every,
        progress: Some(&mut on_stats),
        stop_after_values: None,
        tree_salt,
    };
    let (_, stats) = rehash_roots(cs, cs, old, opts)?;
    Ok([
        format!(
            "Rehash to {}, chunk profile {profile} (dry run, nothing written): {} roots ({} refs).",
            target.name(),
            stats.roots_total,
            refs
        ),
        format!("Read and verified: {} values, {} bytes.", stats.values_read, stats.bytes_read),
        format!(
            "Objects of another hash: {}, about {} bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.",
            stats.other_tag_objects, stats.other_tag_bytes
        ),
    ]
    .join("\n"))
}

/// `slicefs rehash`: progress lines on stderr, the report on stdout.
pub fn run_rehash(src: &Path, dst: Option<&Path>, to: Option<&str>, profile: Option<ChunkProfile>, dry_run: bool) -> Result<(), Error> {
    let args = RehashArgs { profile, ..RehashArgs::new(src, dst, to, dry_run) };
    let report = rehash_report_with(&args, &mut |l| eprintln!("{l}"))?;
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
