//! `rehash` subcommand: write a copy of a store with another hash and/or
//! another chunk profile.
//!
//! ```text
//! slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] [--dry-run] <src> [<dst>]
//! ```
//!
//! A store has one hash and one chunk profile for all its objects, so a
//! rehash does not change the hash of a store: it writes a new store `<dst>`.
//! First it completes the pending recovery of the source `<src>`: a branch
//! whose write log on this machine has requests that no commit has (a mount
//! or a temporary mount that did not end cleanly) is replayed and committed
//! by the path of a mount start, the same commit that a mount would make.
//! Apart from that recovery, `<src>` is only read (with the shared store
//! lock). Every live value (file content, file manifests and metadata
//! nodes) of the tree of the head commit and of the tree of every ref target
//! is written into the new store under the target hash, with the bytes cut
//! again with the target profile (`metadata::rehash`). Each live commit
//! (the head commit and the ref targets) gets a new commit object on the new
//! tree, with the time, node and message as they are. Its parents: a live
//! parent by its new hash (the copy runs parents first), a parent that is not
//! live by its old hash (it is not in the copy, so it reads as pruned,
//! CMT-03). The branch of the head and every other kept ref (a branch, a tag,
//! a pin or a temporary branch) name the new commits, with the engine
//! name and the note of the old ref as they are: a note holds a ref ID and no
//! object key, so the properties and the `parent` ref of a ref do not change.
//! A source with no branch of this host (a store with only tags, as `store
//! create` and `seed --name` leave it) has no head: the run copies its refs,
//! and the copy has no branch of this host either.
//! The new store keeps the node ID and the boundary salt of the source: the
//! commit objects carry the node ID, and the salt is the key of the trees.
//!
//! The refs are the refs of the start of the run (one listing, before any
//! write). A ref command takes no store lock, so a ref can change in `<src>`
//! while the copy runs; the refs are listed again before the done tag, and a
//! difference (a new ref, a ref that moved or is gone) stops the run: `<dst>`
//! is not done.
//!
//! The command holds the shared store lock of `<src>` from the start to the
//! end (so `slicefs gc` and the collector of a mount run no round beside it).
//! It takes no lock of `<dst>`: the copy holds the lease of the branch of
//! `<dst>`, so a second run into the same `<dst>` stops with the busy text of
//! the lease and changes no file. The run gives the lease back just before the
//! done tag (step 5). A second run that starts in that short time copies
//! again, and that does no harm: the temp files are gone already, each object
//! is a hit, and its done tag is the same tag. A branch of `<src>` that a live
//! writer holds (a mount on this or another machine) refuses the run
//! ([`msg_in_use`]); the lease of a dead writer is ended, and its write log is
//! replayed.
//!
//! The steps of a real run, and what a crash after each step leaves. `<dst>`
//! is never opened by anything else until the last step: its header (the
//! object under the tag `sys/format`) has the line `rehash-of <node of src>`
//! from the first write, and every open of it (a mount, scrub, a command) is
//! refused with "the copy of rehash into ... is not done: run the same
//! slicefs rehash command again" until the create-once tag `sys/rehash-done`
//! exists.
//!
//! 1. Checks (lock, header, the state of `<dst>`, branch writers), and the
//!    recovery of `<src>`. The checks of `<dst>` come before the recovery,
//!    so a run that `<dst>` refuses (or a done copy) writes nothing in
//!    `<src>` either. Nothing written in `<dst>`. `<dst>` is a new path,
//!    an empty directory, or the unfinished copy of this `<src>` with the same
//!    hash and profile. A crash in the recovery leaves the write log, as a
//!    crash in a mount start does; the next run replays it.
//! 2. The new header of `<dst>`: the hash and chunks lines of the target and
//!    the line `rehash-of`, in one durable write. A crash leaves a header and
//!    nothing more.
//! 3. The copy of the values, with the temp files in `<dst>/rehash-tmp/`;
//!    then the commit objects; then a sync of the new chunk store. A crash
//!    leaves objects in `<dst>`, which is not done and is refused at open.
//! 4. The switch: one commit of the branch of `<dst>` (the branch that
//!    `--branch` names, default this host), whose head is the new head
//!    commit, with the note of the old branch. Its engine commit holds every
//!    copied object. A source with no head has its switch on the temporary
//!    branch [`holder_branch`] instead, whose head is the new commit of the
//!    first ref. A crash leaves the commit; the copy is still not done.
//!    An unfinished copy has a header, objects, and no commit of the branch.
//!
//!    The other refs follow the switch: each is made under its engine name,
//!    from a held reader of the commit of the switch (a branch or a temporary branch by a fork at
//!    the new commit, a tag or a pin by a publish), so it takes the packs of
//!    the copy. A branch, a temporary branch or a pin writes no object; a tag writes one new
//!    snapshot object under the hash of the copy (D-06). A name that is there with the new
//!    commit and the same note counts as done; a name with another commit or
//!    note stops the run (the directory is not a copy of this source). A
//!    crash leaves some of the refs; the copy is not done.
//! 5. `rehash-tmp` is removed, and the branch of the copy is closed: its
//!    lease ends. Then the tag `sys/rehash-done` is made last, through a
//!    writer with no branch (it is durable when it exists). From here
//!    `<dst>` opens like any store. Thus a done copy never has a lease of the
//!    run on its branch, also after a crash (#686). A lease with no proof
//!    that its writer is dead (a copy of the directory, or a store that
//!    moved to another machine) makes an open wait `expire`. A crash before
//!    the tag leaves a copy that is not done, maybe with the lease of the
//!    run; the next open of the branch (the same command again) ends that
//!    lease, by the proof of the same kernel and lock file.
//! 6. [`holder_branch`] (if there is one) is deleted, and the report is
//!    made. A crash before the delete leaves [`holder_branch`]. When it has
//!    the switch commit, it is expired, so the next expiry pass of the copy
//!    removes it. The copy of a source with no ref has no switch commit, so
//!    its holder has a record and no commit: no expiry pass sees it, and only
//!    the same command again (on the done copy) removes it.
//!
//! The same command again after a crash at any step finishes the job: the
//! walk starts again from the first value, an object that is in `<dst>`
//! already is a hit (the chunk store drops a duplicate), the switch is
//! written again, the refs that are there are kept and the others are made,
//! and the marker is written. An error that is not a crash (a damaged
//! object or a failed read in `<src>`, a failed write) removes `rehash-tmp`;
//! it leaves `<dst>` not done, and its message says to run the command again.
//! A rerun on a copy that is done does not copy again (its head may have
//! moved since). It only removes what a crash after the done tag leaves, also
//! a crash of a run of an older build ([`tidy_done`]).
//!
//! `--dry-run` takes the shared lock, makes the checks of `<src>`, then
//! reads and verifies the live tree and writes nothing (no `<dst>` is made,
//! and no recovery runs). Its report names each branch that a real run
//! replays first, and each branch with a lease.
//! Its old-to-new map is the on-disk map of a real run, in a new directory of
//! the system temp dir (`TMPDIR`) that is removed at the end, so each shared
//! value is read and counted once, as in a real run. The map file takes disk
//! space there: about 134 bytes per distinct key.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::{ChunkProfile, ObjectHasher};
use metadata::commit::{read_commit, write_commit, Commit, View};
use metadata::names::{Copied, RefInfo, RefKind, RefMap};
use metadata::rehash::{copy_view, rehash_roots, Mode, RehashError, RehashOptions, RootSet, Stats};
use metadata::commit::Head;
use metadata::store_io::{NodeReader, NodeWriter};
use crate::{Hashers, HostPlaces, StoreOpener};
use slicefs_traits::key::ObjectKey;

use crate::content;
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
    /// Every other ref of the source is made in the copy.
    Refs,
    /// The tag `sys/rehash-done` is made.
    Done,
}

/// Least time between two progress lines of the copy.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);

/// The arguments of a run.
pub struct RehashArgs<'a> {
    /// The store that is copied. Only its recovery writes it (see the module
    /// documentation).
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
    /// For crash tests: stop the copy of the refs after this many refs of the
    /// source are done (made, or found made by an earlier run).
    #[doc(hidden)]
    pub stop_after_refs: Option<u64>,
    /// For tests: called at the start of each step of a real run, before a stop
    /// hook is looked at (a test changes the source here).
    #[doc(hidden)]
    pub on_step: Option<&'a dyn Fn(Step)>,
    /// For tests: called with the chunk store of the copy right after it
    /// opened, before the first put of the copy (a test makes it busy here).
    #[doc(hidden)]
    pub on_front: Option<&'a dyn Fn(&Arc<chunk_store::ChunkStore>)>,
}

impl<'a> RehashArgs<'a> {
    /// A run with progress lines every [`PROGRESS_EVERY`], no hooks, and the
    /// profile of `src`.
    pub fn new(src: &'a Path, dst: Option<&'a Path>, to: Option<&'a str>, dry_run: bool) -> Self {
        RehashArgs { src, dst, to, profile: None, dry_run, progress_every: PROGRESS_EVERY, stop_after: None, stop_after_values: None, stop_after_refs: None, on_step: None, on_front: None }
    }
}

/// The refusal for a source whose shared store lock cannot be taken: `why`
/// is the error of the lock (a command of this machine that holds the store
/// lock runs now, or the lock file failed). Uncommitted changes and a
/// writable mount do not stop the lock: the recovery and [`msg_in_use`]
/// cover them.
pub fn msg_src_busy(src: &Path, why: &str) -> String {
    format!("rehash cannot take the shared store lock of {}: {why}", src.display())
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

/// The branch of `<dst>` has another writer: another run of rehash copies into
/// the same store. This run leaves every file as it is, because they are the
/// files of that run.
#[derive(Debug)]
struct DstBusy(String);

impl std::fmt::Display for DstBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DstBusy {}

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
    if let Some(f) = args.on_step {
        f(step);
    }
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
fn classify_dst(app: &impl StoreOpener, dst: &Path, src: &Path, node: [u8; 16], target: &dyn ObjectHasher, profile: ChunkProfile, salt: Option<[u8; 32]>) -> Result<Dst, Error> {
    // An S3 store has no folder to list: its header and its data tell.
    if !crate::store_spec::StoreSpec::is_s3(dst) && crate::backend::dir::missing_or_empty(dst)? {
        return Ok(Dst::New);
    }
    let parsed = header::read(app, dst).ok().flatten().and_then(|text| header::parse(dst, &text).ok());
    // A directory with engine directories only, and no tag and no branch, is
    // what a crash leaves between the first write of the header and its
    // publish: it is new.
    if parsed.is_none() && header::only_engine_leftovers(app, dst)? {
        return Ok(Dst::New);
    }
    let Some(h) = parsed.filter(|h| h.rehash_of() == Some(node)) else {
        return Err(msg_not_a_copy(dst, src).into());
    };
    if header::rehash_done(app, dst)? {
        return Ok(Dst::Done);
    }
    if h.hash() != Some(target.name()) || content::profile_of(Some(&h)) != profile || h.boundary_salt() != salt {
        return Err(msg_copy_options_differ(dst).into());
    }
    Ok(Dst::Unfinished)
}

/// Run a rehash and return its report. Progress lines go to `progress`. Both
/// stores (the source and the copy) open through `app`, and the branch of this
/// host comes from it.
pub fn rehash_report_with(app: &(impl StoreOpener + HostPlaces + Hashers), args: &RehashArgs<'_>, progress: &mut dyn FnMut(&str)) -> Result<String, Error> {
    let src = args.src;
    // Step 1: the checks. Nothing in this part writes either store, up to
    // the recovery of the source below, which comes after the checks of
    // `<dst>`.
    content::require_store(app, src)?;
    let named = match args.to {
        Some(n) => Some(app.hasher_by_name(n).ok_or_else(|| content::parse_hash(n).unwrap_err())?),
        None => None,
    };
    let dst = match (args.dry_run, args.dst) {
        (false, None) => return Err("rehash writes a new store: give the path of the new store after the path of the source".into()),
        (_, d) => d,
    };
    // A URL is compared by its text; two directories also by their real path.
    if let Some(d) = dst
        && (d == src || (!crate::store_spec::StoreSpec::is_s3(d) && !crate::store_spec::StoreSpec::is_s3(src) && crate::backend::dir::same_place(d, src)))
    {
        return Err(format!("{} is the source store: rehash writes a copy, so give another path", d.display()).into());
    }
    let _src_lock = header::lock_read_mount(app, src).map_err(|e| msg_src_busy(src, &e.to_string()))?;
    // The header is read for read only: nothing here may write the source.
    let src_header = header::check(app, src, Want::Read)?.header;
    // A store that this build may not write is refused too, as before: its
    // unknown flag (and the lines of its feature) would be lost in a copy.
    if let Some(h) = &src_header {
        header::decide(app, src, h, Want::Write)?;
    }
    let tree_salt = src_header.as_ref().and_then(header::Header::boundary_salt);
    let src_hasher = crate::open::hasher_of(app, src, src_header.as_ref())?;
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
    // `<dst>` is looked at before the recovery below writes the source: a
    // `<dst>` that is no copy of this source, or a copy with other options,
    // refuses the run with the source unchanged, and a done copy changes
    // nothing. A dry-run makes no `<dst>`.
    let dst_kind = match (args.dry_run, dst) {
        (false, Some(d)) => {
            let node = src_header.as_ref().and_then(header::Header::node).ok_or("the store header has no node line")?;
            let kind = classify_dst(app, d, src, node, target, target_profile, tree_salt)?;
            if let Dst::Done = kind {
                // A crash after the done tag can leave the lease of the run,
                // `rehash-tmp` and the holder: remove them now.
                tidy_done(app, d, node)?;
                return Ok(format!(
                    "The copy in {} is done already (the tag {} is there); it is not changed. Remove it first to copy again.",
                    d.display(),
                    header::REHASH_DONE_TAG
                ));
            }
            Some((node, kind))
        }
        _ => None,
    };
    // The recovery that a mount start makes, before the refs are listed: a
    // branch whose write log on this machine has requests that no commit has
    // is replayed onto its head and committed (a temporary mount that did not
    // end cleanly leaves one), so the copy has every acknowledged write. A
    // live writer refuses the run. A dry-run only tells what a real run does.
    let todo = needs_recovery(app, src)?;
    let (recovery, replayed) = match args.dry_run {
        true => (dry_recovery_lines(&todo), 0),
        false => (Vec::new(), recover_src(app, src, src_header.as_ref(), &todo, progress)?),
    };
    // A mount that started after the recovery writes the source now.
    if !args.dry_run
        && let Some(name) = branch_with_writer(app, src)?
    {
        return Err(msg_in_use(src, &name).into());
    }
    // The holder of a run of rehash into this store, when this store is a
    // copy: it is no ref of the store (see `holder_branch`).
    let holder = src_header.as_ref().and_then(header::Header::node).map(holder_branch);
    // Every live commit is held from here to the end of the run, and a thread
    // renews each hold. The host-local store lock above does not stop a
    // collector on another machine (an S3 store), and a ref that is moved or
    // deleted there would free what the run still reads (WR-02 (b) of the
    // Phase 41 review). The refs are listed before the head is read, so the
    // head is one of the held commits.
    let refs_src = crate::open::ref_map(app, src)?;
    let infos = list_kept(&refs_src, holder.as_deref())?;
    let held = hold_live(app, src, &infos)?;
    let host = app.branch()?;
    let state = crate::branch_read::read_branch(app, src, &host).map_err(|e| format!("failed to load the branch: {e}"))?;
    // The recovery emptied the log; new requests came from a writer that
    // started and stopped since (a dry-run reports the log, and goes on).
    if state.pending > 0 && !args.dry_run {
        return Err(format!("rehash stopped: the write log of the branch of this host got new requests while the run started; run the command again ({})", src.display()).into());
    }
    // A store with no branch of this host (a seed makes a tag only) has no
    // head: the run copies its refs, and the copy has no branch either.
    let head = state.head;
    if let Some(head) = &head
        && !held.iter().any(|f| f.commit_key() == head.commit)
    {
        return Err(format!("rehash stopped: the head of the branch of {} moved while the run started; run the command again", src.display()).into());
    }
    // Every ref target is read and decoded here, before any write: a ref
    // that names a missing or damaged commit refuses the run.
    let cs_src = crate::open::open_read_only(app, src)?;
    let old = collect_old(&cs_src, &infos, head.as_ref())?;
    progress("rehash: checks passed");

    if args.dry_run {
        hook(args, Step::Checked)?;
        return dry_run(args, target, target_profile, &cs_src, &old.roots, infos.len(), tree_salt, &recovery, progress);
    }
    let dst = dst.expect("a real run has a dst");
    let (node, kind) = dst_kind.expect("a real run looked at its dst");
    let holder = holder_branch(node);
    hook(args, Step::Checked)?;

    // Step 2: the header of the new store, before its first object. The engine
    // open of the create makes the directory of a directory store and the
    // directories above it, and syncs each new name; the publish of the tag
    // makes the header durable.
    if let Dst::New = kind {
        header::create_copy(app, dst, target, target_profile, tree_salt, node)?;
        progress("rehash: header of the new store written");
    }
    hook(args, Step::Created)?;

    // Steps 3 to 6. An error that is not a test-hook stop (a crash leaves
    // its files) removes the temp files of the run, best effort: the error
    // of the run is the one returned.
    let r = copy_and_switch(app, args, dst, target, target_profile, &cs_src, &old, head.as_ref(), &state.note, &holder, &refs_src, &infos, tree_salt, replayed, progress);
    if let Err(e) = &r
        && !e.is::<HookStop>()
        && !e.is::<DstBusy>()
    {
        let _ = remove_tmp(app, dst);
    }
    r
}

/// The folder of the temp files of a rehash into `dst`, in the journal folder
/// of `app` for that store ([`content::rehash_tmp_dir_in`]).
fn tmp_dir(app: &impl HostPlaces, dst: &Path) -> std::io::Result<std::path::PathBuf> {
    let at = crate::store_spec::StoreSpec::parse(dst).map_err(std::io::Error::other)?.location();
    Ok(content::rehash_tmp_dir_in(dst, &app.journal_dir(&at, None)))
}

/// Removes [`tmp_dir`] with all its files; no such folder is no error.
fn remove_tmp(app: &impl HostPlaces, dst: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(tmp_dir(app, dst)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A held front of the commit of each kept ref of `src` (the branches, the
/// tags, the pins and the temporary branches): the collector keeps each
/// commit while its front lives, on this and on every other machine (the hold
/// is a lease record of the store), and a thread renews the hold. A ref that
/// moved since the listing refuses the run.
fn hold_live(app: &(impl StoreOpener + Hashers), src: &Path, infos: &[RefInfo]) -> Result<Vec<crate::scrub::Front>, Error> {
    infos
        .iter()
        .map(|e| {
            let open = match e.kind {
                RefKind::Branch | RefKind::Temp => crate::scrub::Open::Branch(e.engine_name.clone()),
                RefKind::Tag | RefKind::Pin => crate::scrub::Open::Tag(e.engine_name.clone()),
            };
            let front = crate::scrub::open_front(app, src, &open, true).map_err(|err| format!("rehash refused: ref {} cannot be held: {err}", e.id))?;
            if front.commit_key() != e.commit_key() {
                return Err(format!("rehash stopped: the ref {} of {} moved while the run started; run the command again", e.id, src.display()).into());
            }
            Ok(front)
        })
        .collect()
}

/// A live commit as a run keeps it in RAM: its key, its tree and the
/// indices of its live parents (review IN-03). The time, the node, the
/// message (up to 64 KiB) and the parents that are not live are read again
/// when the commit is rewritten, one commit at a time, so the run never holds
/// all commit bodies at once.
struct LiveCommit {
    key: ObjectKey,
    tree: ObjectKey,
    /// The indices in `Old::commits` of the parents that are live commits.
    live_parents: Vec<u32>,
}

/// What a run reads before it writes: the commits to rewrite and their trees.
///
/// The RAM of this state grows with the count of refs, not with the size of
/// the store: one live commit for the head and each distinct ref target, each
/// a [`LiveCommit`] of about 100 bytes plus 4 bytes per live parent (at most
/// 255 parents), and one index entry per commit while it is built. The
/// listing of the refs (`infos`) holds, for each ref, its name, its note (at
/// most 8 KiB, about 100 bytes in practice) and its commit record, with no
/// pack list. The rewrite adds the old-to-new map of the commits (two keys per
/// commit, about 70 bytes) and the stack of [`parents_first`] (at most one
/// 16-byte frame per commit).
struct Old {
    /// The distinct trees, the tree of the head commit first (when there is a head).
    roots: RootSet,
    /// The distinct commits, the head commit first (when there is a head).
    commits: Vec<LiveCommit>,
}

/// The indices in `index` of the parents that are live commits, in the
/// order of `parents`. A parent that is not live does not count.
fn live_parents(parents: &[ObjectKey], index: &HashMap<ObjectKey, u32>) -> Vec<u32> {
    parents.iter().filter_map(|p| index.get(p).copied()).collect()
}

/// Read the head commit (when the store has one) and the commit of every
/// kept ref from the source store `cs`. A commit that is missing or does not
/// decode refuses the run; nothing is written yet. The keys of the live
/// commits come from the listing of the refs with no read, so each commit is
/// read once here, and only its key, tree and live parents stay in RAM.
fn collect_old(cs: &content::Content, refs: &[RefInfo], head: Option<&Head>) -> Result<Old, Error> {
    let mut io = NodeReader(Arc::clone(cs));
    // The index of each live commit: the head commit, then each distinct
    // ref target in the order of the listing (the order of `commits` below).
    let mut index: HashMap<ObjectKey, u32> = HashMap::new();
    if let Some(head) = head {
        index.insert(head.commit, 0);
    }
    for e in refs {
        let next = index.len() as u32;
        index.entry(e.commit_key()).or_insert(next);
    }
    let mut commits: Vec<LiveCommit> = Vec::with_capacity(index.len());
    if let Some(head) = head {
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
    }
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

/// The kinds of ref that a copy keeps: every kind. A temporary branch can hold
/// writes that no other ref has (a temporary mount that `root keep` did not
/// keep yet), so it is copied too, also when it is expired: the expiry pass of
/// the copy removes it as the one of the source does.
const KEPT: [RefKind; 4] = [RefKind::Branch, RefKind::Tag, RefKind::Pin, RefKind::Temp];

/// True for a ref in the branch space of the engine (a branch or a
/// temporary branch); false for a tag or a pin.
fn branch_space(kind: RefKind) -> bool {
    matches!(kind, RefKind::Branch | RefKind::Temp)
}

/// The name of a branch of `src` that has a writer (a lease), or `None`. A
/// temporary branch counts: a mount that runs holds one. So does a branch
/// with no commit (a writable mount before its first commit): it has a
/// lease and no ref, so the names of the branch space are read, not the
/// listing of the refs.
fn branch_with_writer(app: &(impl StoreOpener + HostPlaces + Hashers), src: &Path) -> Result<Option<String>, Error> {
    let refs = crate::open::ref_map(app, src)?;
    for name in refs.branch_names()? {
        if refs.branch_leased(&name)? {
            return Ok(Some(crate::roots::printable(&name)));
        }
    }
    Ok(None)
}

/// The name of a branch for a message: its name, else its engine name.
fn shown(info: &RefInfo) -> String {
    crate::roots::printable(info.props.name.as_deref().unwrap_or(&info.engine_name))
}

/// The refusal for a source with a branch that a live writer holds (a mount on
/// this or another machine), as the open of a second mount of that branch says
/// ([`crate::lease::busy_text`]).
pub fn msg_in_use(src: &Path, branch: &str) -> String {
    format!("{} is in use: branch {branch} is held by a live writer (a mount on this or another machine); stop that mount, then run the command again", src.display())
}

/// A branch of the source that needs the recovery of a mount start.
struct Recover {
    /// The engine name of the branch.
    branch: String,
    /// Its name for a message.
    shown: String,
    /// The requests of its write log on this machine that no commit has.
    requests: usize,
    /// True when a writer holds its lease, or held it and did not end cleanly.
    leased: bool,
}

/// The branches of `src` (each name of the branch space, also a branch with
/// no commit, and the branch of this host) whose write log on this machine
/// has requests that no commit has, or that have a lease. Writes nothing.
/// The write log of a live mount of this machine cannot be read (it counts
/// no request), so the lease shows that writer. A writable mount before its
/// first commit has a lease and no ref: the names of the branch space have
/// it, the listing of the refs does not.
fn needs_recovery(app: &(impl StoreOpener + HostPlaces + Hashers), src: &Path) -> Result<Vec<Recover>, Error> {
    let refs = crate::open::ref_map(app, src)?;
    let host = app.branch()?;
    let mut listed: std::collections::BTreeMap<String, RefInfo> = refs.list(&[RefKind::Branch, RefKind::Temp])?.into_iter().map(|i| (i.engine_name.clone(), i)).collect();
    let mut all: Vec<(String, Option<RefInfo>)> = refs.branch_names()?.into_iter().map(|name| (name.clone(), listed.remove(&name))).collect();
    if !all.iter().any(|(name, _)| *name == host) {
        all.push((host, None));
    }
    let mut out = Vec::new();
    for (branch, info) in all {
        let shown = info.as_ref().map_or_else(|| crate::roots::printable(&branch), shown);
        let requests = crate::branch_read::read_branch(app, src, &branch).map_err(|e| format!("failed to load the branch {shown}: {e}"))?.pending;
        // A lease that does not read refuses the run: read as "no lease", it
        // would skip the live-writer refusal below.
        let leased = refs.branch_leased(&branch).map_err(|e| format!("rehash refused: {e}"))?;
        if requests > 0 || leased {
            out.push(Recover { branch, shown, requests, leased });
        }
    }
    Ok(out)
}

/// The recovery of a mount start on each branch of `todo`, before the copy.
/// First the leases, by the engine name of each branch (also a branch with
/// no commit, which has no ref): the lease of a dead writer is ended (the
/// rule of the open of a branch, `RefMap::end_dead_branches`), and a live
/// writer refuses the run with [`msg_in_use`]. Then each write log with
/// requests is replayed onto the head of its branch and committed by
/// `mount_target::recover_pending_log`,
/// the path of a mount start, `root commit` and `root keep`: the same commit
/// that a mount would make. Each `Replayed` line goes to `progress`. Gives
/// the count of branches that got a recovery commit.
fn recover_src(app: &(impl StoreOpener + HostPlaces + Hashers), src: &Path, header: Option<&header::Header>, todo: &[Recover], progress: &mut dyn FnMut(&str)) -> Result<usize, Error> {
    let leased: Vec<&Recover> = todo.iter().filter(|r| r.leased).collect();
    if !leased.is_empty() {
        let refs = crate::open::ref_map(app, src)?;
        let names: Vec<&str> = leased.iter().map(|r| r.branch.as_str()).collect();
        let free = refs.end_dead_branches(&names)?;
        if let Some((r, _)) = leased.iter().zip(&free).find(|(_, free)| !**free) {
            return Err(msg_in_use(src, &r.shown).into());
        }
    }
    let dirty = crate::filesystem::DirtyConfig::default();
    let opts = crate::mount_target::RecoverOpts::of_app(app, &dirty, header, None);
    let mut replayed = 0;
    for r in todo.iter().filter(|r| r.requests > 0) {
        match crate::mount_target::recover_pending_log(app, src, &r.branch, &opts) {
            Ok(Some(recovered)) => {
                progress(&recovered.line);
                replayed += 1;
            }
            Ok(None) => {}
            Err(e) if e.to_string() == crate::lease::busy_text(&r.branch) => return Err(msg_in_use(src, &r.shown).into()),
            Err(e) => return Err(format!("rehash refused: the write log of the branch {} of {} did not replay, so nothing was copied: {e}", r.shown, src.display()).into()),
        }
    }
    Ok(replayed)
}

/// The lines of a dry-run report about the recovery that a real run makes
/// first ([`recover_src`]). Nothing is replayed, so the counts of the
/// dry-run do not have these requests.
fn dry_recovery_lines(todo: &[Recover]) -> Vec<String> {
    let mut lines = Vec::new();
    for r in todo {
        if r.leased {
            lines.push(format!("The branch {} has a lease: a real run refuses if its writer (a mount) is live, and ends the lease of a dead writer first.", r.shown));
        }
        if r.requests > 0 {
            lines.push(format!(
                "The write log of the branch {} has {} request(s) that no commit has: a real run replays them and commits first, as a mount start does. The counts above do not include them.",
                r.shown, r.requests
            ));
        }
    }
    lines
}

/// The kept refs of `refs`, in the order of their IDs: every ref except
/// `holder` (the [`holder_branch`] of a run of rehash, in a copy that is not
/// done, or one that a crash left). A listing has no pack list of an engine
/// commit (`RefInfo::head`): a run needs the name, the note and the commit
/// object of a ref.
fn list_kept(refs: &RefMap, holder: Option<&str>) -> Result<Vec<RefInfo>, Error> {
    Ok(refs.list(&KEPT)?.into_iter().filter(|i| Some(i.engine_name.as_str()) != holder).collect())
}

/// The engine names (branch or tag space, then the name) of the refs of `after`
/// that are not in `before` with the same commit and the same note, and of
/// those of `before` that are gone: sorted, each once.
fn changed_refs(before: &[RefInfo], after: &[RefInfo]) -> Vec<String> {
    type Key = (bool, String);
    let index = |refs: &[RefInfo]| -> HashMap<Key, (ObjectKey, Vec<u8>)> {
        refs.iter().map(|r| ((branch_space(r.kind), r.engine_name.clone()), (r.commit_key(), r.head.note.clone()))).collect()
    };
    let (was, is) = (index(before), index(after));
    let mut out: Vec<String> = was.iter().filter(|(k, v)| is.get(*k) != Some(*v)).map(|(k, _)| k.1.clone()).collect();
    out.extend(is.keys().filter(|k| !was.contains_key(*k)).map(|k| k.1.clone()));
    out.sort();
    out.dedup();
    out
}

/// Step 4b: make every kept ref of the source except the branch of the switch
/// in the copy. The refs take the packs of the branch `holder` of the copy
/// (the branch of the switch); `tmp_holder` (the [`holder_branch`] of the
/// copy) is no ref of the source. Gives the count of refs done (made, or made by
/// an earlier run). A name that is in the copy with another commit or other
/// properties refuses the run, and so does a kept ref in the copy that the
/// source does not have: the directory is not a copy of this source.
#[allow(clippy::too_many_arguments, reason = "the steps of one run share this state; a struct would only rename it")]
fn copy_refs(
    app: &(impl StoreOpener + Hashers),
    args: &RehashArgs<'_>,
    dst: &Path,
    holder: &Holder,
    tmp_holder: &str,
    infos: &[RefInfo],
    commit_map: &HashMap<ObjectKey, ObjectKey>,
) -> Result<u64, Error> {
    let refs_dst = crate::open::copy_ref_map(app, dst)?;
    // The holder of the host branch is the copy of that branch; a
    // temporary holder is no ref of the source.
    let todo: Vec<&RefInfo> = infos.iter().filter(|i| holder.temp || !(i.kind == RefKind::Branch && i.engine_name == holder.branch)).collect();
    // A source with no ref has no switch: there is no commit to hold.
    let copier = match todo.is_empty() {
        true => None,
        false => Some(refs_dst.copier(&holder.branch)?),
    };
    let mut done = 0u64;
    let r = (|| -> Result<(), Error> {
        for info in todo.iter().copied() {
            // No copier only when there is no ref to copy.
            let Some(copier) = copier.as_ref() else { break };
            let new = commit_map.get(&info.commit_key()).ok_or_else(|| format!("rehash: the commit of the ref {} was not copied", info.engine_name))?;
            let made = copier.copy(info, *new).map_err(|e| format!("rehash stopped in the copy of the refs: {e}. The copy in {} is not done; run the same command again to finish it.", dst.display()))?;
            if made == Copied::Differs {
                return Err(format!(
                    "rehash refused: the {} {} is in {} with another commit or other properties than the copy of the ref of the source. It is not a copy of this source: remove it and run the command again.",
                    info.kind.name(),
                    info.engine_name,
                    dst.display()
                )
                .into());
            }
            done += 1;
            if args.stop_after_refs == Some(done) {
                return Err(Box::new(HookStop(format!("rehash stopped after {done} refs (test hook)"))));
            }
        }
        // A ref of the copy that the source does not have (an earlier run made
        // it, then it was deleted in the source): the copy would keep it.
        let wanted: std::collections::HashSet<(bool, &str)> = infos.iter().map(|i| (branch_space(i.kind), i.engine_name.as_str())).collect();
        let extra: Vec<String> = list_kept(&refs_dst, Some(tmp_holder))?
            .into_iter()
            .filter(|i| !wanted.contains(&(branch_space(i.kind), i.engine_name.as_str())))
            .map(|i| format!("{} {}", i.kind.name(), i.engine_name))
            .collect();
        if !extra.is_empty() {
            return Err(format!(
                "rehash refused: {} has refs that {} does not have ({}). It is not a copy of this source: remove it and run the command again.",
                dst.display(),
                args.src.display(),
                extra.join(", ")
            )
            .into());
        }
        Ok(())
    })();
    let closed = copier.map_or(Ok(()), metadata::names::RefCopy::close);
    r?;
    closed?;
    Ok(done)
}

/// The engine name of the branch of the switch in a copy of a source with no
/// head (no branch of this host): the temporary branch `tmp/<uuid>` whose
/// UUID is the node ID of the store (a copy has the node ID of its source).
/// It is no kept ref ([`list_kept`]), so the copy has the refs of the source
/// only. The name is fixed for a store: its lease is the fence of a second
/// run into the same copy, as the branch of this host is for a source with a
/// head. A done run deletes it. The name has the form of each temporary
/// branch (`tmp/<uuid>`), and its note has the same ID.
pub fn holder_branch(node: [u8; 16]) -> String {
    format!("tmp/{}", metadata::names::RefId(node))
}

/// The branch of `<dst>` that the switch commits. Its last commit holds every
/// copied object, and the other refs take its packs.
struct Holder {
    /// The engine name of the branch.
    branch: String,
    /// The note of its commit.
    note: Vec<u8>,
    /// True for the [`holder_branch`]: it is deleted when the copy is done.
    temp: bool,
}

impl Holder {
    /// The branch of the switch: the branch of this host with the note of the
    /// branch of the source when the source has a head, else
    /// [`holder_branch`] with the note of a temporary branch that has
    /// expired (an expiry pass removes one with a commit that a crash left;
    /// one with no commit is removed only by a rerun, see [`delete_holder`]).
    fn of(app: &impl HostPlaces, head: Option<&Head>, note: &[u8], holder: &str) -> Result<Holder, Error> {
        if head.is_some() {
            return Ok(Holder { branch: app.branch()?, note: note.to_vec(), temp: false });
        }
        let id = holder.strip_prefix("tmp/").and_then(metadata::names::RefId::parse).ok_or("the holder name is not tmp/<uuid>")?;
        let now = crate::roots::Now::read();
        let mut props = metadata::names::Props::new(id, RefKind::Temp, now.secs);
        props.expires = Some(now.secs);
        Ok(Holder { branch: holder.to_owned(), note: props.encode()?, temp: true })
    }
}

/// The error text of a stop before the switch.
fn before_switch(dst: &Path, e: impl std::fmt::Display) -> String {
    format!("rehash stopped before the switch: {e}. The copy in {} is not done and is refused at open; run the same slicefs rehash command again to finish it.", dst.display())
}

/// A step of a rehash that stopped the run: the text of the stop (it says
/// what to do), with the error of the step as its source. A busy store
/// stays visible in the chain, so the CLI exits 75 (owner answer Q2 of
/// Phase 71).
#[derive(Debug)]
pub(crate) struct StepFailed {
    text: String,
    source: Box<dyn std::error::Error + Send + Sync>,
}

impl StepFailed {
    /// The error with the text `text` and the source `e`. It is `Send`, so
    /// a worker thread can give it to another thread (a seed, plan 71-15).
    pub(crate) fn new(text: String, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> StepFailed {
        StepFailed { text, source: e.into() }
    }
}

impl std::fmt::Display for StepFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for StepFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

/// The error of a step with the stop text `text` and the error `e` of the
/// step ([`StepFailed`]).
fn step_failed(text: String, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Error {
    Box::new(StepFailed { text, source: e.into() })
}

/// A stop before the switch at the error `e` of a step ([`before_switch`]
/// and [`step_failed`]): the sync of the copy, the copy of the values, the
/// tar views and the commit objects.
fn before_switch_failed<E: std::fmt::Display + Into<Box<dyn std::error::Error + Send + Sync>>>(dst: &Path, e: E) -> Error {
    step_failed(before_switch(dst, &e), e)
}

/// Steps 3 to 6 of a real run.
#[allow(clippy::too_many_arguments, reason = "the steps of one run share this state; a struct would only rename it")]
fn copy_and_switch(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    args: &RehashArgs<'_>,
    dst: &Path,
    target: &'static dyn ObjectHasher,
    profile: ChunkProfile,
    cs_src: &content::Content,
    old: &Old,
    head: Option<&Head>,
    note: &[u8],
    tmp_holder: &str,
    refs_src: &RefMap,
    infos: &[RefInfo],
    tree_salt: Option<[u8; 32]>,
    replayed: usize,
    progress: &mut dyn FnMut(&str),
) -> Result<String, Error> {
    let fail = |e: &dyn std::fmt::Display| before_switch(dst, e);
    // Step 3: the copy (the open removes a stale `rehash-tmp`). With
    // `--local-dir` the copy has a folder of its own there, as each store has
    // (`HostPlaces::journal_dir`), so its journal never meets the journal of
    // the source, which has the same branch name.
    let holder = Holder::of(app, head, note, tmp_holder)?;
    let branch = &holder.branch;
    let (cs_dst, log) = match crate::open::open_copy_target(app, dst, branch, None) {
        Ok(opened) => opened,
        Err(e) if e.to_string() == crate::lease::busy_text(branch) => return Err(Box::new(DstBusy(e.to_string()))),
        Err(e) => return Err(e.into()),
    };
    if let Some(on_front) = args.on_front {
        on_front(&cs_dst);
    }
    let before = gc::store_usage(app, args.src)?;
    let map_dir = tmp_dir(app, dst)?;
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
            e => before_switch_failed(dst, e),
        }
    })?;
    // One new commit object per live commit: the new tree, the time, node
    // and message of the old commit, its parents mapped, and its view (a tar
    // view, D-2 of Phase 49) copied with the same bytes (`copy_view`). The copy runs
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
        let view = match c.view {
            Some(v) => {
                let root = copy_view(cs_src, &cs_dst, &v.root).map_err(|e| step_failed(fail(&format!("the tar view of commit {}: {e}", key.to_hex())), e))?;
                Some(View { kind: v.kind, root })
            }
            None => None,
        };
        let moved = Commit { tree: trees[&c.tree], parents, time: c.time, node: c.node, message: c.message, view };
        commit_map.insert(*key, write_commit(&mut w, &moved));
    }
    w.result().map_err(|e| step_failed(fail(&format!("commit object write failed: {e}")), e))?;
    // The head names the new head commit. The note of the branch is copied as
    // it is: it holds no object key. The other refs are made after the switch.
    // With no head, the temporary holder names the commit of the first ref.
    // A source with no head and no ref (a new store) has no commit: the copy
    // has no switch commit and no ref, only the done tag.
    let new_head = head.map(|h| h.commit).or_else(|| infos.first().map(RefInfo::commit_key)).map(|k| commit_map[&k]);
    hook(args, Step::Copied)?;
    cs_dst.sync().map_err(|e| before_switch_failed(dst, e))?;
    progress("rehash: synced");
    hook(args, Step::Synced)?;

    // Step 4: the switch. Every object that the head and the other refs reach
    // is durable (the sync above). The journal is empty (a new store), so the
    // commit of the head is all that the branch holds.
    let switch_failed = |e: &dyn std::fmt::Display| format!("rehash stopped in the switch: {e}. The copy in {} is not done; run the same command again to finish it.", dst.display());
    if let Some(new_head) = new_head {
        cs_dst.commit_branch(&log, chunk_store::ObjectId(new_head.0), metadata::kinds::K_COMMIT, &holder.note, None).map_err(|e| step_failed(switch_failed(&e), e))?;
    }
    progress("rehash: switch");
    hook(args, Step::Switched)?;

    // The other refs: each is made in the copy with its engine name and its
    // note as they are, at the new commit of its old commit. They take the
    // packs of the commit of the switch, which holds every copied object.
    let refs_done = copy_refs(app, args, dst, &holder, tmp_holder, infos, &commit_map)?;
    progress(&format!("rehash: refs: {refs_done} more refs copied"));
    hook(args, Step::Refs)?;
    // The source can change while the copy runs: a ref command takes no store
    // lock. The copy has the refs of the start of the run, so it is refused as
    // done when they are not the refs of the end.
    // The source and the copy have the same node ID, so the same holder name.
    let moved = changed_refs(infos, &list_kept(refs_src, Some(tmp_holder))?);
    if !moved.is_empty() {
        return Err(format!(
            "rehash stopped: the refs of {} changed while the copy ran ({}). The copy in {} is not done and is refused at open; remove it and run the command again.",
            args.src.display(),
            moved.join(", "),
            dst.display()
        )
        .into());
    }

    // The temp files go while the run holds the lease of the branch of the
    // copy (a second run stops at that lease, see `DstBusy`). Then the branch
    // is closed: its lease ends before the done marker, so a done copy never
    // keeps a lease of this run, also after a crash (#686).
    remove_tmp(app, dst)?;
    drop(log);
    cs_dst.close()?;
    drop(cs_dst);

    // Step 5: the done marker, last, through a writer with no branch. A run
    // of an older build published it through the branch of the copy: a crash
    // there left the marker in the lease of the branch, and the open of the
    // branch above ended that dead lease and so made the marker, with another
    // commit. It names the same object, so it counts as made (#686).
    let done = crate::open::open_copy_front(app, dst)?;
    let made = header::write_done(&done);
    let closed = done.close();
    if let Err(e) = made
        && !header::done_tag_of_rehash(app, dst, target)?
    {
        return Err(e.into());
    }
    closed?;
    progress("rehash: copy done");
    hook(args, Step::Done)?;

    // Step 6: delete the holder and report.
    if holder.temp {
        delete_holder(app, dst, &holder.branch);
    }
    let after = gc::store_usage(app, dst)?;
    let name = target.name();
    let lines = [
        format!("Rehash to {name}, chunk profile {profile}: {} roots ({} refs), copied into {}.", stats.roots_total, infos.len(), dst.display()),
        format!("Read: {} values, {} bytes; each object read was verified.", stats.values_read, stats.bytes_read),
        format!("Written: {} values; objects put: {} ({} bytes before compression).", stats.values_written, stats.objects_written, stats.stored_bytes_written),
        match replayed {
            0 => "The source store was not changed.".to_string(),
            n => format!("The source store got the recovery commit of {n} branch(es) first, as a mount start makes it; the copy has those writes."),
        },
        format!(
            "store disk usage: source {} bytes ({} packs), copy {} bytes ({} packs)",
            before.bytes, before.packs, after.bytes, after.packs
        ),
    ];
    Ok(lines.join("\n"))
}

/// Deletes the temporary holder `holder` ([`holder_branch`]) of the done copy
/// `dst`, best effort: each copied ref holds its own packs. The engine delete
/// also takes a holder with no commit (the copy of a store with no ref), and
/// a name that is not there is no error. The holder has expired from its
/// start, so the next expiry pass of the copy removes one with a commit that
/// is left here (a failed delete); a holder with no commit has no ref that an
/// expiry pass lists, so only a rerun on the done copy removes it.
fn delete_holder(app: &(impl StoreOpener + Hashers), dst: &Path, holder: &str) {
    if let Ok(refs) = crate::open::copy_ref_map(app, dst) {
        let _ = refs.store().delete_branch(holder);
    }
}

/// The cleanup of the done copy `dst` after a run that was killed after the
/// done tag (#686). Such a run leaves [`holder_branch`]. A run of an older
/// build made the done tag before it removed `rehash-tmp` and closed the
/// branch of the copy, so it can also leave `rehash-tmp` and its lease on the
/// branch of the switch. The end of that lease is best effort: the lease of a
/// dead writer is ended by the rule of the open of a branch
/// (`RefMap::end_dead_branches`, as [`recover_src`] does for the source), by
/// the name of each branch that a switch can use (the branch of this host and
/// [`holder_branch`]). A lease with no proof that its writer is dead stays,
/// because a live mount of the done copy on another machine looks the same.
/// Then the holder is deleted (a lease, also the lease of a dead writer,
/// refuses the delete) and `rehash-tmp` is removed. Nothing else in the copy
/// changes.
fn tidy_done(app: &(impl StoreOpener + HostPlaces + Hashers), dst: &Path, node: [u8; 16]) -> Result<(), Error> {
    let holder = holder_branch(node);
    let branch = app.branch()?;
    crate::open::ref_map(app, dst)?.end_dead_branches(&[branch.as_str(), holder.as_str()])?;
    delete_holder(app, dst, &holder);
    remove_tmp(app, dst)?;
    Ok(())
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
    recovery: &[String],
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
    let mut lines = vec![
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
    ];
    lines.extend(recovery.iter().cloned());
    Ok(lines.join("\n"))
}

/// `slicefs rehash`: progress lines on stderr, the report on stdout. The
/// services come from `app`.
///
/// # Errors
///
/// The checks refuse the run, or a step of the copy fails.
pub fn run_rehash(
    app: &(impl StoreOpener + HostPlaces + Hashers),
    src: &Path,
    dst: Option<&Path>,
    to: Option<&str>,
    profile: Option<ChunkProfile>,
    dry_run: bool,
) -> Result<(), Error> {
    let args = RehashArgs { profile, ..RehashArgs::new(src, dst, to, dry_run) };
    let report = rehash_report_with(app, &args, &mut |l| eprintln!("{l}"))?;
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Owner answer Q2 (Plan 71-12): a busy sync of the copy (the error of
    /// `cs_dst.sync()`, a busy wait of the chunk store) stops the rehash with
    /// the text of a stop before the switch, and keeps the busy error in its
    /// chain, so the CLI exits 75. A sync error that is not busy keeps the
    /// text and is not busy.
    #[test]
    fn a_busy_rehash_sync_keeps_the_busy_type() {
        let dst = Path::new("/stores/copy");
        let e = before_switch_failed(dst, chunk_store::test_busy_error(Duration::from_secs(60), true));
        assert!(crate::is_busy_error(&*e), "a busy sync must keep its busy type: {e}");
        let text = e.to_string();
        assert!(text.starts_with("rehash stopped before the switch: "), "{text}");
        assert!(text.contains("The copy in /stores/copy is not done") && text.contains("run the same slicefs rehash command again"), "{text}");
        let plain = before_switch_failed(dst, chunk_store::Error::Io(std::io::Error::other("the disk is full")));
        assert!(!crate::is_busy_error(&*plain), "{plain}");
        assert!(plain.to_string().contains("the disk is full"), "{plain}");
    }

    /// Owner answer Q2 (Plan 71-12): a copy step of the rehash that ends on
    /// a busy store keeps the busy type: a put of a new object
    /// (`RehashError::Write`, whose chunk-store error is its source) and a
    /// page walk (`RehashError::Io` with `MetaError::Busy`, Plan 71-04).
    #[test]
    fn a_busy_rehash_copy_keeps_the_busy_type() {
        let dst = Path::new("/stores/copy");
        let write = before_switch_failed(dst, RehashError::Write(chunk_store::test_busy_error(Duration::from_secs(60), true)));
        assert!(crate::is_busy_error(&*write), "a busy put of the copy must keep its busy type: {write}");
        let walk = before_switch_failed(dst, RehashError::Io(std::io::Error::other(slicefs_traits::metadata::MetaError::busy(Some(Duration::from_secs(60)), None))));
        assert!(crate::is_busy_error(&*walk), "a busy page walk must keep its busy type: {walk}");
        let corrupt = before_switch_failed(dst, RehashError::Corrupt("a bad page".to_owned()));
        assert!(!crate::is_busy_error(&*corrupt), "{corrupt}");
    }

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
