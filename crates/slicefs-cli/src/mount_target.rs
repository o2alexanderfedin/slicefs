//! The start steps that choose and switch the head of a mount (phase 34,
//! research Q2): which ref the mount opens, the guard against a write log
//! of another ref, and the switch record that makes the mounted ref the
//! owner of the write log.
//!
//! The owner of a write log is the owner of the last `RootUpdate` before its
//! records. A mount of another ref than the head owner writes one
//! `RootUpdate{owner=target}` first ([`switch_head`]), so that a crash after
//! its first request replays the requests onto the tree of that ref.
//! `write_switch_segment` removes every older segment, so the switch never
//! runs while the write log has records. [`recover_pending_log`] comes
//! first: it replays a pending log onto its own owner and commits it, so the
//! log is empty when the switch runs ([`refuse_foreign_log`] and the check in
//! [`switch_head`] stay as guards).
//!
//! The switch leaves the old head behind. When no ref names that head (owner
//! NIL, after a forced delete of the owner), the next GC would free it, so
//! [`rescue_detached_head`] keeps it as a temporary branch first.
//!
//! A temp mount (`--commit <hash> --temp`) gets its temp ref from
//! [`make_temp_ref`]. At its stop, [`finish_temp`] writes one more switch
//! record, to the default branch, that leaves the temp ref out.
//!
//! A temp ref has no end time while it is mounted. When a mount does not end
//! cleanly, the ref stays with no end time, so it would be a GC root forever
//! (research Pitfall 4). The next writable mount start gives it the end time
//! ([`sweep_temp_refs`]), after the replay of its write log. The end time is
//! not set when the ref is made: a mount that runs longer than 24 h and then
//! crashes would find that time over, and the next expiry pass would remove
//! the ref with its committed writes.

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, PROP_EXPIRES};
use metadata::segment::{write_switch_segment, RootState, StoreState};
use metadata::store::{CommitOutcome, DictMetadataStore};
use metadata::store_io::StoreIo;
use metadata::wal::WalConfig;
use slicefs_traits::key::ObjectKey;

use crate::filesystem::{DirtyConfig, SliceFsFilesystem};
use crate::mount::TempEnd;
use crate::header::{Header, StoreLock};
use crate::oplog::ReplayStats;
use crate::roots::{self, Now, RootLock};

/// The end time of a temporary branch, in seconds after the mount start that
/// gives it (24 h): the rescue of a detached head, or the sweep of a temp ref
/// that no mount owns. The expiry pass removes the branch when it ends.
pub(crate) const TEMP_TTL_SECS: u64 = 86_400;

/// The ref that a mount opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    /// The ref (`RefId::NIL` for a store with no refs).
    pub(crate) id: RefId,
    /// The commit that the mount opens.
    pub(crate) commit: ObjectKey,
    /// The kind of the ref (`None`: a store with no refs, the head as it is).
    pub(crate) kind: Option<RefKind>,
    /// The `name` property of the ref.
    pub(crate) name: Option<String>,
}

impl Target {
    /// True when a mount of this target may write: a branch, a temp ref, or
    /// the head of a store with no refs. A tag or a pin names a commit that
    /// must not change, so it mounts read-only.
    pub(crate) fn is_writable(&self) -> bool {
        !matches!(self.kind, Some(RefKind::Tag | RefKind::Pin))
    }

    /// The line that `start` prints when the target is a ref, or `None` for
    /// a store with no refs. `writable` is the mode of the mount: a branch on
    /// a store that this release can only read mounts read-only too.
    pub(crate) fn line(&self, writable: bool) -> Option<String> {
        let kind = self.kind?;
        let mode = if writable { "writable" } else { "read-only" };
        Some(format!("Ref: {} ({}), {}, {mode}.", self.id, self.name.as_deref().unwrap_or("-"), kind.name()))
    }
}

/// The ref that `--root` names, or the default branch, or (a store with no
/// refs) the head as it is. `state` is the scan of the store; its head must
/// exist. A branch mounts writable, a tag or a pin read-only. A temp ref is found by
/// the selector and refused with the command that keeps it as a branch (a
/// temp ref has an end time, so a mount of it is not defined). Writes nothing.
pub(crate) fn resolve_target(root: Option<&str>, state: &StoreState, store: &Path) -> Result<Target, Box<dyn Error>> {
    let head = state.head.as_ref().ok_or("no committed state found in the segments")?;
    let entry = match root {
        Some(sel) => {
            let e = state.registry.resolve(sel, |_| true).map_err(|e| format!("cannot mount {sel}: {e}"))?;
            if e.kind == RefKind::Temp {
                return Err(format!(
                    "ref {} is a temporary branch and is not mounted with --root; keep it as a branch first: slicefs root set {} {} kind branch",
                    e.id,
                    store.display(),
                    e.id
                )
                .into());
            }
            e
        }
        None if state.registry.is_empty() => {
            return Ok(Target { id: head.owner, commit: head.commit, kind: None, name: None });
        }
        None => {
            let id = state.registry.default_ref().ok_or("the store has refs and no default branch")?;
            state.registry.get(&id).ok_or("the default branch is not in the registry")?
        }
    };
    Ok(Target { id: entry.id, commit: entry.target, kind: Some(entry.kind), name: entry.props.get("name").cloned() })
}

/// Refuse a mount of `target` while the write log of another ref is
/// pending: the switch would remove that log. It writes nothing. `start`
/// replays and commits a pending log first ([`recover_pending_log`]), so the
/// log is empty when it calls this guard; it stays as a second line of
/// defense behind the recovery.
pub(crate) fn refuse_foreign_log(store: &Path, state: &StoreState, target: &Target) -> Result<(), Box<dyn Error>> {
    let Some(head) = state.head.as_ref() else { return Ok(()) };
    if state.log.is_empty() || target.id == head.owner {
        return Ok(());
    }
    if head.owner == RefId::NIL {
        return Err(format!(
            "the store has a write log of a head that no ref names, and no mount has replayed it. The mount is refused so that the log is kept ({} record(s)).",
            state.log.len()
        )
        .into());
    }
    Err(format!(
        "the store has a write log of ref {0} that no mount has replayed; mount that ref once with: slicefs mount <mountpoint> --store {1} --root {0}",
        head.owner,
        store.display()
    )
    .into())
}

/// The settings of the mount that the recovery of a write log uses. The
/// replay writes chunks and metadata, so it must write them as the mount
/// does (T-34-10): the same write hash, compression level, dirty-data limits
/// and write-log mode.
pub(crate) struct RecoverOpts<'a> {
    /// `--hash`: the write hash to record before the store opens (`None`:
    /// keep the recorded one). `start` skips its own record when it ran here.
    pub(crate) hash: Option<&'a str>,
    /// The write-log mode of the mount.
    pub(crate) wal_config: WalConfig,
    /// The byte cap of the metadata node cache.
    pub(crate) meta_cache_size: usize,
    /// The zstd level for new data.
    pub(crate) zstd_level: i32,
    /// The dirty-data limits.
    pub(crate) dirty: &'a DirtyConfig,
    /// The header of the store (its node ID goes into every commit).
    pub(crate) header: Option<&'a Header>,
    /// The message of the recovery commit (`root commit -m`, only when the
    /// log belongs to the selected ref). `mount::start` gives `None`.
    pub(crate) message: Option<&'a str>,
}

/// What a recovery did ([`recover_pending_log`]).
pub(crate) struct Recovered {
    /// The `Replayed` line ([`recovery_line`]). The caller prints it: the
    /// mount on stdout, `root commit` on stderr (its stdout can be JSON).
    pub(crate) line: String,
    /// The commit of the replayed state.
    pub(crate) outcome: CommitOutcome,
}

/// Close `fs` with no commit: the write log and the chunk store. What is on
/// disk afterwards is what a crash would leave.
fn close_without_commit(fs: &SliceFsFilesystem) {
    let _ = fs.meta().shutdown_wal();
    let _ = fs.content().close();
}

/// The words that name the owner of a log in the `Replayed` line.
pub(crate) fn owner_words(owner: &RefId) -> String {
    if *owner == RefId::NIL {
        "the detached head".to_owned()
    } else {
        format!("ref {owner}")
    }
}

/// The line that reports a recovery. It starts with `Replayed`
/// (`verify-phases.sh` greps that word).
pub(crate) fn recovery_line(stats: &ReplayStats, owner: &RefId) -> String {
    format!("Replayed {} request(s) from the write log of {} ({} skipped).", stats.applied, owner_words(owner), stats.skipped)
}

/// Replay the pending write log of `state` onto its own owner and commit it
/// (MNT-03). The owner of a log is the owner of the last `RootUpdate`
/// (`state.head`), so the requests apply to the tree they were made on, never
/// to the tree of the ref that the mount will open. Nothing here writes a
/// switch record, and nothing removes a log segment before its records are
/// replayed and committed: the commit is the first write that cuts the log.
///
/// It streams the log (`oplog::replay_log`, bounded memory) and always
/// commits when it runs, also when the replay applied nothing: the commit
/// installs a root after the log, so the log is closed. The commit carries
/// `opts.message`. It returns the `Replayed` line and the outcome of the
/// commit, and prints nothing. A `state` with an empty log does nothing and
/// returns `None`.
///
/// On a replay or commit error the file system is closed with no commit and
/// the error is returned; the log stays for the next start.
///
/// `root commit` on a store that no mount holds calls it too. The held store
/// lock `_lock` is the proof that no other process writes the store; the
/// caller scans again afterwards.
pub(crate) fn recover_pending_log(
    store: &Path,
    _lock: &StoreLock,
    state: &StoreState,
    opts: &RecoverOpts,
) -> Result<Option<Recovered>, Box<dyn Error>> {
    if state.log.is_empty() {
        return Ok(None);
    }
    let head = state.head.ok_or("no committed state found in the segments")?;
    let io = crate::mount::open_node_store(store, opts.hash, opts.meta_cache_size, Some(opts.zstd_level))?;
    let meta = crate::mount::open_at_head(store, &io, head, state.registry.clone(), opts.header, opts.wal_config.clone())?;
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    fs.content().set_zstd_level(opts.zstd_level);
    fs.set_dirty_config(opts.dirty);

    let stats = match crate::oplog::replay_log(&fs, &store.join("segments")) {
        Ok(stats) => stats,
        Err(e) => {
            close_without_commit(&fs);
            return Err(format!("write log replay failed: {e}").into());
        }
    };
    let meta = fs.meta();
    let outcome = match meta.begin_commit_with(opts.message.map(str::to_owned)).and_then(|p| meta.finish_commit_outcome(p)) {
        Ok(outcome) => outcome,
        Err(e) => {
            close_without_commit(&fs);
            return Err(format!("commit after replay failed: {e}").into());
        }
    };
    let synced = meta.flush_wal();
    close_without_commit(&fs);
    synced.map_err(|e| format!("sync after replay failed: {e}"))?;
    Ok(Some(Recovered { line: recovery_line(&stats, &head.owner), outcome }))
}

/// Write the switch record: one `RootUpdate` whose owner is `target`, with
/// the tree of the target commit and the registry of `state`. Returns `false`
/// when the target already owns the head (nothing is written).
///
/// Preconditions: the exclusive store lock is held; `state` is the scan made
/// after the last write of the start; the call comes before `create_wal`, so
/// the write log of the mount starts after this record. The check of the
/// write log is the last line of defense: the switch removes every older
/// segment, so a log with records is refused here and nothing is written.
pub(crate) fn switch_head(
    store: &Path,
    io: &Arc<Mutex<StoreIo>>,
    state: &StoreState,
    target: &Target,
) -> Result<bool, Box<dyn Error>> {
    let head = state.head.as_ref().ok_or("no committed state found in the segments")?;
    if target.id == head.owner {
        return Ok(false);
    }
    if !state.log.is_empty() {
        return Err(format!("the switch to ref {} is refused: the store has a write log that it would remove", target.id).into());
    }
    let cs = Arc::clone(io.lock().unwrap().store());
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(cs), &target.commit)
        .map_err(|e| format!("the commit {} of ref {} cannot be read: {e}", target.commit.to_hex(), target.id))?;
    write_switch_segment(
        &store.join("segments"),
        &RootState { owner: target.id, commit: target.commit, root: commit.tree, registry: state.registry.encode_checkpoint() },
    )
    .map_err(|e| format!("cannot write the switch record: {e}"))?;
    Ok(true)
}

/// The note on stderr that tells where the rescue kept a head: the commit,
/// the ref, the end time (`ends`, Unix seconds; `None` when the clock is
/// behind, see [`rescue_detached_head`]) and the command that keeps it.
pub(crate) fn rescue_note(store: &Path, id: &RefId, commit: &ObjectKey, ends: Option<u64>) -> String {
    let until = match ends {
        Some(ends) => format!("until {}", roots::utc(ends)),
        None => "with no end time, because the clock is behind; the next writable mount with a clock that is not behind gives it an end time 24 h after its start".to_owned(),
    };
    format!(
        "note: the head commit {} was named by no ref; it is kept as temporary branch {id} {until}; keep it with: slicefs root set {} {id} kind branch",
        commit.to_hex(),
        store.display()
    )
}

/// Keep a head that no ref names (WR-02, Phase 33 review): make a temporary
/// branch at the head commit, with `parent` the same commit and an end time
/// of `now` + [`TEMP_TTL_SECS`]. Returns its ID, or `None` when the head needs
/// no rescue. It prints the note on stderr.
///
/// When `now` is lower than the high-water time of the registry (the clock is
/// behind, the same test as the expiry pass), the ref gets no end time
/// (CR-01): an end time from that clock can already be over when the clock is
/// correct again. The ref is not the owner after the switch and no process
/// holds its lock, so the sweep of a later start with a clock that is not
/// behind ([`sweep_temp_refs`]) gives it one.
///
/// The rule: the registry is not empty, the head owner is NIL, and no ref has
/// the head commit as its target. A store with no refs gets no rescue ref: a
/// new ref would make the next mount refuse the store for the lack of a
/// default branch (`check_default`).
///
/// Preconditions: the exclusive store lock `lock` is held, `state` is the scan
/// made under it, and the write log is empty (`recover_pending_log` ran and
/// the start scanned again). The
/// call comes before the switch and before the mount opens its own chunk
/// store: `open_offline` opens another one. The ref is one synced `RefPut`;
/// its target is the head commit, so no closure is walked. The store is
/// closed with no commit, so the segments get no new root. The caller scans
/// again before the switch, so the switch record carries the new ref.
pub(crate) fn rescue_detached_head(store: &Path, lock: &StoreLock, state: &StoreState, now: Now) -> Result<Option<RefId>, Box<dyn Error>> {
    let Some(head) = state.head.as_ref() else { return Ok(None) };
    if state.registry.is_empty() || head.owner != RefId::NIL || state.registry.iter().any(|e| e.target == head.commit) {
        return Ok(None);
    }
    let ends = (now.secs >= state.registry.high_water()).then(|| now.secs + TEMP_TTL_SECS);
    let id = RefId::new_v7(now.ms, crate::content::random_bytes::<10>()?);
    let entry = RefEntry {
        id,
        kind: RefKind::Temp,
        target: head.commit,
        created_at: now.secs,
        parent: Some(head.commit),
        props: ends.map(|ends| (PROP_EXPIRES.to_owned(), ends.to_string())).into_iter().collect(),
    };
    let off = roots::open_offline(store, lock, state)?;
    match off.meta.put_ref(entry) {
        Ok(()) => off.abort()?,
        Err(e) => {
            let _ = off.abort();
            return Err(format!("cannot keep the head commit {} as a temporary branch: {e}", head.commit.to_hex()).into());
        }
    }
    eprintln!("{}", rescue_note(store, &id, &head.commit, ends));
    Ok(Some(id))
}

/// Make the temporary branch of `mount --commit <hash> --temp` (TMP-01): a
/// ref of kind `temp` at `commit`, with `parent` the same commit and no end
/// time (the root lock of the mount protects it). Returns its ID. The caller
/// scans again and then switches to it, so it owns the mount before the first
/// request.
///
/// `put_ref` checks the target (protocol C): it must be a commit, and a
/// commit that no ref names and that is not the head is verified whole. On a
/// refusal no record is written, and the error of `put_ref` is returned as it
/// is (its text says "not a commit" or "not whole" and names the hash).
///
/// Preconditions: the exclusive store lock `lock` is held and `state` is the
/// scan made under it; the write log is empty; the call comes before the
/// mount opens its own chunk store (`open_offline` opens another one) and
/// before the online GC thread starts, so no GC runs during the check
/// (research Pitfall 9). The safety of a commit that is not the head, for the
/// whole mount: protocol C checks its closure before the ref is published,
/// the temp ref then names it (later its own commits) in every registry
/// capture of the online GC, and the old head stays held by its own ref or by
/// the rescue ref ([`rescue_detached_head`]).
///
/// A crash after the put and before the switch leaves a temp ref with no
/// owner and no end time; the sweep at the next mount handles it (research
/// Pitfall 4).
pub(crate) fn make_temp_ref(store: &Path, lock: &StoreLock, state: &StoreState, commit: ObjectKey, now: Now) -> Result<RefId, Box<dyn Error>> {
    let id = RefId::new_v7(now.ms, crate::content::random_bytes::<10>()?);
    let entry = RefEntry { id, kind: RefKind::Temp, target: commit, created_at: now.secs, parent: Some(commit), props: Default::default() };
    let off = roots::open_offline(store, lock, state)?;
    match off.meta.put_ref(entry) {
        Ok(()) => off.abort()?,
        Err(e) => {
            let _ = off.abort();
            return Err(e.into());
        }
    }
    Ok(id)
}

/// The note on stderr when a stop keeps the temp ref of a temp mount: the
/// ref, the cause `why`, the end time that the next writable mount gives it
/// ([`sweep_temp_refs`]), and the command that keeps it.
pub(crate) fn kept_note(store: &Path, id: &RefId, why: &str) -> String {
    format!(
        "note: temporary branch {id} was kept: {why}; the next mount replays a write log that it left; the next writable mount gives the branch an end time 24 h after its start; keep the branch with: slicefs root set {} {id} kind branch",
        store.display()
    )
}

/// The note on stderr when the sweep gives a temp ref its end time `ends`
/// (Unix seconds).
pub(crate) fn sweep_note(store: &Path, id: &RefId, ends: u64) -> String {
    format!(
        "note: temporary branch {id} was left by a mount that did not end; it ends {}; keep it with: slicefs root set {} {id} kind branch",
        roots::utc(ends),
        store.display()
    )
}

/// Give an end time of `now` + [`TEMP_TTL_SECS`] to each temp ref that no
/// mount owns and that has none (TMP-02). Returns the IDs of these refs, and
/// prints the note of [`sweep_note`] on stderr for each one.
///
/// A ref gets the end time when it is of kind `temp`, it is not the owner of
/// `meta`, it has no `expires` value (also no bad one), and no process holds
/// its lock (`roots/<id>.lock`). This covers a crash of a temp mount (its
/// write log was replayed onto it and committed before this call), a crash
/// between the `RefPut` of a temp mount and its switch, and a crash between
/// the final commit and the removal of the ref. A ref with an end time, a
/// promoted ref (a branch) and a mounted ref do not change.
///
/// `meta` is the store of a writable mount at its start, after the expiry pass
/// and with the same `now`. Each change is one synced `RefPut` of the entry
/// with the new end time; its target is in the registry, so no closure is
/// walked. The next commit folds the records.
pub(crate) fn sweep_temp_refs(meta: &DictMetadataStore, store: &Path, now: u64) -> Result<Vec<RefId>, Box<dyn Error>> {
    let owner = meta.owner();
    let ends = now + TEMP_TTL_SECS;
    let mut swept = Vec::new();
    for entry in meta.registry().iter() {
        if entry.kind != RefKind::Temp || entry.id == owner || entry.expires_at().is_some() || entry.has_bad_expires() {
            continue;
        }
        if RootLock::is_held(store, &entry.id) {
            continue;
        }
        let mut timed = entry.clone();
        timed.props.insert(PROP_EXPIRES.to_owned(), ends.to_string());
        meta.put_ref(timed).map_err(|e| format!("cannot give temporary branch {} an end time: {e}", entry.id))?;
        eprintln!("{}", sweep_note(store, &entry.id, ends));
        swept.push(entry.id);
    }
    Ok(swept)
}

/// End the temp ref `temp` of a temp mount at its stop (TMP-01). At a clean
/// unmount: one switch record whose owner is the default branch, with the tree
/// of its commit and the registry without `temp` (CONTEXT [Research OQ3]).
/// Returns [`TempEnd::Removed`] with the final commit of the temp ref. The
/// default branch and every other ref do not change, and the final commit
/// stays in the store until a GC frees it.
///
/// First the kind (research F13, phase 35): when the scan shows that
/// `root set <temp> kind branch` made the ref a branch while it was mounted,
/// the ref stays, with no switch record and no note: [`TempEnd::Promoted`]
/// with the target of the ref. This check comes before the shutdown check,
/// so a crash keeps a promoted ref as a branch too (the next mount replays
/// its write log onto it), and the crash rule of temp refs does not apply.
///
/// It is not `del_ref`: that refuses the owner ref, and the write log is shut
/// down by then. A detach (owner NIL) would leave a head that no ref names,
/// and the next mount would keep it as a new temp ref (research Pitfall 6).
///
/// The ref stays ([`TempEnd::Kept`], and the note of [`kept_note`] on stderr)
/// when the file system was not shut down (`shut_down` false: a crash, with or
/// without writes), when the final commit of the shutdown failed (`committed`
/// false, WR-01: with `no-wal` or a log buffer that was not written out, the
/// scan shows no log, and the head is not the last state of the mount), when
/// the scan fails or shows a write log, when the head is
/// not `temp` at `final_commit`, and when a step of the switch fails. It never
/// panics: the stop must release the locks.
///
/// Preconditions: the caller holds the exclusive store lock and the root lock
/// of `temp`; the file system was dropped, so its write log is shut down and
/// its chunk store is closed. At a clean unmount the final commit is durable:
/// `test_destroy` committed and closed the chunk store. The tree of the
/// default branch is read through a new read-only chunk store.
pub(crate) fn finish_temp(store: &Path, temp: RefId, shut_down: bool, committed: bool, final_commit: Option<ObjectKey>) -> TempEnd {
    match remove_temp(store, &temp, shut_down, committed, final_commit) {
        Ok(end) => end,
        Err(why) => {
            eprintln!("{}", kept_note(store, &temp, &why));
            TempEnd::Kept { id: temp }
        }
    }
}

/// The checks and the switch of [`finish_temp`]. Returns the end of the
/// ref (`Removed` or `Promoted`), or the cause to keep it.
fn remove_temp(store: &Path, temp: &RefId, shut_down: bool, committed: bool, final_commit: Option<ObjectKey>) -> Result<TempEnd, String> {
    let segments = store.join("segments");
    let scanned = metadata::segment::scan_store(&segments);
    if let Some(e) = scanned.as_ref().ok().and_then(|state| state.registry.get(temp)).filter(|e| e.kind != RefKind::Temp) {
        return Ok(TempEnd::Promoted { id: *temp, commit: e.target });
    }
    if !shut_down {
        return Err("the mount did not end cleanly".to_owned());
    }
    if !committed {
        return Err("the final commit failed".to_owned());
    }
    let state = scanned.map_err(|e| format!("the scan of the store failed: {e}"))?;
    if !state.log.is_empty() {
        return Err(format!("the store has a write log of {} record(s)", state.log.len()));
    }
    let head = state.head.ok_or("the store has no committed state")?;
    if head.owner != *temp || Some(head.commit) != final_commit {
        return Err("the head is not the last commit of the temporary branch".to_owned());
    }
    let mut registry = state.registry.clone();
    registry.apply_del(temp);
    let default = registry.default_ref().and_then(|id| registry.get(&id)).ok_or("the store has no default branch")?;
    let cs = crate::content::open_read_only(store).map_err(|e| format!("the chunk store cannot be opened: {e}"))?;
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(cs), &default.target)
        .map_err(|e| format!("the commit {} of the default branch cannot be read: {e}", default.target.to_hex()))?;
    write_switch_segment(
        &segments,
        &RootState { owner: default.id, commit: default.target, root: commit.tree, registry: registry.encode_checkpoint() },
    )
    .map_err(|e| format!("cannot write the switch record: {e}"))?;
    Ok(TempEnd::Removed { id: *temp, commit: head.commit })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The note names the commit (66 hex characters), the ID, the end time in
    /// UTC and the command that keeps the branch. With no end time (the clock
    /// is behind), it tells which mount gives one.
    #[test]
    fn rescue_note_text() {
        let commit = ObjectKey([0xab; 33]);
        let id = RefId::new_v7(1_700_000_000_000, [7; 10]);
        let note = rescue_note(Path::new("/s/store"), &id, &commit, Some(1_700_086_400));
        assert_eq!(commit.to_hex().len(), 66);
        assert_eq!(
            note,
            format!(
                "note: the head commit {} was named by no ref; it is kept as temporary branch {id} until 2023-11-15T22:13:20Z; keep it with: slicefs root set /s/store {id} kind branch",
                "ab".repeat(33)
            )
        );
        assert_eq!(
            rescue_note(Path::new("/s/store"), &id, &commit, None),
            format!(
                "note: the head commit {} was named by no ref; it is kept as temporary branch {id} with no end time, because the clock is behind; the next writable mount with a clock that is not behind gives it an end time 24 h after its start; keep it with: slicefs root set /s/store {id} kind branch",
                "ab".repeat(33)
            )
        );
    }

    /// The sweep note names the ID, the end time in UTC and the command that
    /// keeps the branch; the kept note names the end time that the next
    /// writable mount gives.
    #[test]
    fn sweep_and_kept_note_texts() {
        let id = RefId::new_v7(1_700_000_000_000, [7; 10]);
        assert_eq!(
            sweep_note(Path::new("/s/store"), &id, 1_700_086_400),
            format!("note: temporary branch {id} was left by a mount that did not end; it ends 2023-11-15T22:13:20Z; keep it with: slicefs root set /s/store {id} kind branch")
        );
        assert_eq!(
            kept_note(Path::new("/s/store"), &id, "the mount did not end cleanly"),
            format!("note: temporary branch {id} was kept: the mount did not end cleanly; the next mount replays a write log that it left; the next writable mount gives the branch an end time 24 h after its start; keep the branch with: slicefs root set /s/store {id} kind branch")
        );
    }

    /// The switch guard stays after the recovery comes in front of it: a
    /// switch with a pending write log is refused, and no segment file
    /// changes (T-34-09).
    #[test]
    fn switch_refuses_a_pending_log() {
        let dir = tempfile::TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"hello").unwrap();
        let store = dir.path().join("store");
        crate::seed::run_seed(&store, &src, None).unwrap();

        let started = crate::mount::start(&store, &crate::mount::StartArgs::default(), None).unwrap();
        let fs = &started.fs;
        let (_ino, fh) = match crate::handlers::handle_create(fs, 1, "p.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
            crate::handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
            _ => panic!("create p.txt"),
        };
        assert!(matches!(crate::handlers::handle_write(fs, fh, 0, b"pending"), crate::handlers::WriteResult::Ok(_)));
        fs.meta().flush_wal().unwrap();
        started.stop();

        let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
        assert!(!state.log.is_empty(), "the stop with no shutdown left a write log");
        let head = state.head.as_ref().unwrap();
        let listing = |p: &Path| -> Vec<(String, u64)> {
            let mut v: Vec<(String, u64)> = std::fs::read_dir(p.join("segments"))
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().len())
                })
                .collect();
            v.sort();
            v
        };
        let before = listing(&store);

        let other = Target { id: RefId::new_v7(1_700_000_000_000, [9; 10]), commit: head.commit, kind: Some(RefKind::Branch), name: None };
        let io = Arc::new(Mutex::new(crate::content::store_io(&store).unwrap()));
        let err = switch_head(&store, &io, &state, &other).expect_err("a switch with a pending log must be refused");
        assert!(err.to_string().contains("write log"), "{err}");
        assert_eq!(listing(&store), before, "the refused switch wrote nothing");
    }
}
