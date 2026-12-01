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
//! runs while the write log has records ([`refuse_foreign_log`]).
//!
//! The switch leaves the old head behind. When no ref names that head (owner
//! NIL, after a forced delete of the owner), the next GC would free it, so
//! [`rescue_detached_head`] keeps it as a temporary branch first.

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, PROP_EXPIRES};
use metadata::segment::{write_switch_segment, RootState, StoreState};
use metadata::store_io::StoreIo;
use slicefs_traits::key::ObjectKey;

use crate::header::StoreLock;
use crate::roots::{self, Now};

/// The default end time of a temporary branch, in seconds after its start
/// (24 h). The expiry pass removes the branch when it ends.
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
    /// The line that `start` prints when the target is a ref, or `None` for
    /// a store with no refs.
    pub(crate) fn line(&self) -> Option<String> {
        let kind = self.kind?;
        Some(format!("Ref: {} ({}), {}, writable.", self.id, self.name.as_deref().unwrap_or("-"), kind.name()))
    }
}

/// The ref that `--root` names, or the default branch, or (a store with no
/// refs) the head as it is. `state` is the scan of the store; its head must
/// exist. Only a branch is accepted in this release. A temp ref is found by
/// the selector and refused with the command that keeps it as a branch (a
/// temp ref has an end time, so a mount of it is not defined). Writes nothing.
pub(crate) fn resolve_target(root: Option<&str>, state: &StoreState, store: &Path) -> Result<Target, Box<dyn Error>> {
    let head = state.head.as_ref().ok_or("no committed state found in the segments")?;
    let entry = match root {
        Some(sel) => {
            let e = state.registry.resolve(sel, |k| k == RefKind::Branch || k == RefKind::Temp).map_err(|e| format!("cannot mount {sel}: {e}"))?;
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
/// pending: the switch would remove that log. It writes nothing, and `start`
/// calls it right after [`resolve_target`], before every write.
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
/// the ref, the end time (`ends`, Unix seconds) and the command that keeps it.
pub(crate) fn rescue_note(store: &Path, id: &RefId, commit: &ObjectKey, ends: u64) -> String {
    format!(
        "note: the head commit {} was named by no ref; it is kept as temporary branch {id} until {}; keep it with: slicefs root set {} {id} kind branch",
        commit.to_hex(),
        roots::utc(ends),
        store.display()
    )
}

/// Keep a head that no ref names (WR-02, Phase 33 review): make a temporary
/// branch at the head commit, with `parent` the same commit and an end time
/// of `now` + [`TEMP_TTL_SECS`]. Returns its ID, or `None` when the head needs
/// no rescue. It prints the note on stderr.
///
/// The rule: the registry is not empty, the head owner is NIL, and no ref has
/// the head commit as its target. A store with no refs gets no rescue ref: a
/// new ref would make the next mount refuse the store for the lack of a
/// default branch (`check_default`).
///
/// Preconditions: the exclusive store lock `lock` is held, `state` is the scan
/// made under it, and the write log is empty (`refuse_foreign_log` ran). The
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
    let ends = now.secs + TEMP_TTL_SECS;
    let id = RefId::new_v7(now.ms, crate::content::random_bytes::<10>()?);
    let entry = RefEntry {
        id,
        kind: RefKind::Temp,
        target: head.commit,
        created_at: now.secs,
        parent: Some(head.commit),
        props: [(PROP_EXPIRES.to_owned(), ends.to_string())].into_iter().collect(),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The note names the commit (66 hex characters), the ID, the end time in
    /// UTC and the command that keeps the branch.
    #[test]
    fn rescue_note_text() {
        let commit = ObjectKey([0xab; 33]);
        let id = RefId::new_v7(1_700_000_000_000, [7; 10]);
        let note = rescue_note(Path::new("/s/store"), &id, &commit, 1_700_086_400);
        assert_eq!(commit.to_hex().len(), 66);
        assert_eq!(
            note,
            format!(
                "note: the head commit {} was named by no ref; it is kept as temporary branch {id} until 2023-11-15T22:13:20Z; keep it with: slicefs root set /s/store {id} kind branch",
                "ab".repeat(33)
            )
        );
    }
}
