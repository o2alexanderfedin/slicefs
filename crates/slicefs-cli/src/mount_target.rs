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

use std::error::Error;
use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::registry::{RefId, RefKind};
use metadata::segment::{write_switch_segment, RootState, StoreState};
use metadata::store_io::StoreIo;
use slicefs_traits::key::ObjectKey;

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
/// exist. Only a branch is accepted in this release. Writes nothing.
pub(crate) fn resolve_target(root: Option<&str>, state: &StoreState) -> Result<Target, Box<dyn Error>> {
    let head = state.head.as_ref().ok_or("no committed state found in the segments")?;
    let entry = match root {
        Some(sel) => state.registry.resolve(sel, |k| k == RefKind::Branch).map_err(|e| format!("cannot mount {sel}: {e}"))?,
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
