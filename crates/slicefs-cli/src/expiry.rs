//! The one expiry pass (PIN-02, decision D5).
//!
//! A ref that has an end time (the property `expires`, Unix seconds) goes by
//! an explicit removal: one synced `RefDel` record for each ref. Nothing
//! hides a ref because of the clock, so a reader never expires anything: only
//! [`run_pass`] removes.
//!
//! Three rules keep the pass safe:
//!
//! - **One `now` for each pass.** The caller reads the clock once and gives
//!   the value in. This module never reads the clock, so a test gives any
//!   `now` and needs no sleep.
//! - **The high-water time.** The registry keeps the highest time it has
//!   seen (every commit and every pass raises it). When `now` is lower, the
//!   clock was set back, and the pass removes nothing and prints a note. A
//!   pass with a `now` that is too high (a clock that jumped forward before
//!   the first pass) is not caught: that is the residual risk of this rule.
//! - **Never the owner, the default branch or a held ref.** The pass takes
//!   the lock of each ref (`roots/<id>.lock`) before it removes the ref, and
//!   it skips a ref that a mount holds.

use std::error::Error;
use std::path::Path;

use metadata::registry::{RefId, Registry};
use metadata::store::DictMetadataStore;

use crate::roots::{printable, utc, RootLock};

/// True when the expiry pass has a ref to remove at `now`: a ref that has
/// ended and is neither `owner` (the owner of the head) nor the default
/// branch (the pass never removes those, so they need no open).
pub(crate) fn has_ended_ref(registry: &Registry, owner: Option<RefId>, now: u64) -> bool {
    let default = registry.default_ref();
    registry.iter().any(|e| e.expires_at().is_some_and(|t| t <= now) && owner != Some(e.id) && default != Some(e.id))
}

/// Why an ended ref stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The store is attached to this ref (the owner of the write log).
    Owner,
    /// The default branch.
    Default,
    /// A process holds the lock of the ref (a mount).
    Held,
}

/// What one pass did.
#[derive(Debug, Default)]
pub struct PassReport {
    /// The refs that the pass removed.
    pub removed: Vec<RefId>,
    /// The ended refs that stay, and why.
    pub skipped: Vec<(RefId, Skip)>,
    /// True when `now` was lower than the high-water time: the pass did
    /// nothing.
    pub clock_behind: bool,
}

/// Remove each ref of any kind whose `expires` time is `now` or earlier.
///
/// `meta` is the open store of an offline command, of offline `gc`, or of a
/// writable mount at its start (the mount's own ref is the owner and is
/// skipped); `store` is its folder (for the lock files). Each removal is its own synced `RefDel` (`del_ref`), done
/// while the lock of the ref is held, and the lock file goes with the ref.
/// The time `now` is noted in the registry, and it becomes durable with the
/// next commit.
///
/// When `now` is lower than the high-water time, nothing is removed and one
/// note goes to stderr.
pub fn run_pass(meta: &DictMetadataStore, store: &Path, now: u64) -> Result<PassReport, Box<dyn Error>> {
    let registry = meta.registry();
    let mut report = PassReport::default();
    // A stored `expires` value that is not decimal seconds (a write of one
    // is refused, so only a damaged or hand-made record has it): the ref
    // never ends, and the user is told how to repair it.
    for e in registry.iter().filter(|e| e.has_bad_expires()) {
        let name = e.props.get("name").map_or_else(|| "-".to_owned(), |n| printable(n));
        eprintln!(
            "note: ref {} ({name}) has a bad expires value; it never ends; remove the value with: root unset <store> {} expires",
            e.id, e.id
        );
    }
    if now < registry.high_water() {
        eprintln!(
            "note: expiry skipped: the clock ({}) is behind the newest time this store has seen ({}); ended refs stay until the clock passes it",
            utc(now),
            utc(registry.high_water())
        );
        report.clock_behind = true;
        return Ok(report);
    }
    meta.note_time(now);

    let owner = meta.owner();
    let default = registry.default_ref();
    // A bad `expires` value is never an end time (`expires_at` is `None`).
    let ended: Vec<_> = registry.iter().filter(|e| e.expires_at().is_some_and(|t| t <= now)).collect();
    for entry in ended {
        let id = entry.id;
        let name = entry.props.get("name").map_or_else(|| "-".to_owned(), |n| printable(n));
        let skip = if owner != RefId::NIL && id == owner {
            Some(Skip::Owner)
        } else if default == Some(id) {
            Some(Skip::Default)
        } else {
            None
        };
        if let Some(why) = skip {
            let text = if why == Skip::Owner { "the store is attached to it" } else { "it is the default branch" };
            eprintln!("note: expired ref {id} ({name}) stays: {text}");
            report.skipped.push((id, why));
            continue;
        }
        let Some(lock) = RootLock::try_acquire(store, &id, false)? else {
            eprintln!("note: expired ref {id} ({name}) stays: it is mounted");
            report.skipped.push((id, Skip::Held));
            continue;
        };
        meta.del_ref(&id)?;
        lock.remove();
        eprintln!("note: removed expired ref {id} ({name})");
        report.removed.push(id);
    }
    Ok(report)
}
