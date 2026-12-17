//! The expiry pass (PIN-02, decision D5) on engine names.
//!
//! A pin (`pin/<uuid>`, an engine tag) or a temporary branch (`tmp/<uuid>`, an
//! engine branch) has an end time (`expires` in its note, Unix seconds).
//! SliceFS deletes it by name when the time is over; the engine leaves a
//! tombstone. Nothing hides a ref because of the clock, so a reader never
//! expires anything: only [`sweep`] deletes. A branch and a tag of a user have
//! no end time and are never swept.
//!
//! Two rules keep the pass safe:
//!
//! - **One `now` for each pass.** The caller reads the clock once and gives
//!   the value in. This module never reads the clock, so a test gives any
//!   `now` and needs no sleep.
//! - **A clock that went back.** The store keeps no clock of its own now (the
//!   checkpoint with its high-water time is gone). The newest `created_at` of
//!   the refs that the pass lists takes its place: when `now` is lower, the
//!   clock was set back, and the pass deletes nothing and gives a note. A pass
//!   with a `now` that is too high (a clock that jumped forward) is not
//!   caught: that is the residual risk of this rule.
//!
//! A temporary branch that a mount holds (a writer has its lease) is skipped
//! with a note: the engine refuses to delete it. A lease that its proof shows
//! dead (a mount of this machine that was killed) is ended first, so the branch
//! is deleted (see `RefMap::end_dead`).
//!
//! The pass prints nothing. It returns its notes in [`PassReport::notes`] and
//! the caller prints them: a command and the mount start on stderr.

use metadata::names::{RefError, RefId, RefKind, RefMap};

use crate::roots::{printable, utc};

/// Why an ended ref stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// A writer holds the branch (a mount).
    Held,
    /// The engine refused the delete.
    Failed,
}

/// What one pass did.
#[derive(Debug, Default)]
pub struct PassReport {
    /// The refs that the pass deleted.
    pub removed: Vec<RefId>,
    /// The ended refs that stay, and why.
    pub skipped: Vec<(RefId, Skip)>,
    /// True when `now` was lower than the newest time of a ref: the pass did
    /// nothing.
    pub clock_behind: bool,
    /// The notes of the pass, in order, one line each. The caller prints them.
    pub notes: Vec<String>,
}

/// The notes of a pass, for the caller to print.
pub fn notes(report: &PassReport) -> &[String] {
    &report.notes
}

/// Delete each pin and each temporary branch whose `expires` time is `now` or
/// earlier. Each delete is one swap of the engine, durable when it returns. A
/// pin or a temporary branch that cannot be deleted stays, with a note; only a
/// failed listing is an error.
pub fn sweep(refs: &RefMap, now: u64) -> Result<PassReport, RefError> {
    let mut report = PassReport::default();
    let listed = refs.list(&[RefKind::Pin, RefKind::Temp])?;
    for e in listed.iter().filter(|e| e.damaged.is_some()) {
        report.notes.push(format!(
            "note: ref {} has a note that does not read ({}); it never ends",
            printable(&e.engine_name),
            e.damaged.as_deref().unwrap_or("")
        ));
    }
    // A damaged note has no times: it never ends, and it is no clock.
    let newest = listed.iter().filter(|e| e.damaged.is_none()).map(|e| e.props.created_at).max().unwrap_or(0);
    if now < newest {
        report.notes.push(format!(
            "note: expiry skipped: the clock ({}) is behind the newest ref of this store ({}); ended refs stay until the clock passes it",
            utc(now),
            utc(newest)
        ));
        report.clock_behind = true;
        return Ok(report);
    }
    let ended: Vec<&metadata::names::RefInfo> = listed.iter().filter(|e| e.damaged.is_none() && e.props.expires.is_some_and(|t| t <= now)).collect();
    // One rule and one watch for all of them: a lease that its proof shows dead
    // (a killed mount of this machine) is ended, any other lease counts as live.
    let free = match refs.end_dead(&ended) {
        Ok(free) => free,
        Err(e) => {
            report.notes.push(format!("note: the leases of the ended refs could not be checked: {e}"));
            vec![false; ended.len()]
        }
    };
    for (e, free) in ended.into_iter().zip(free) {
        let name = e.props.name.as_deref().map_or_else(|| "-".to_owned(), printable);
        if !free {
            report.notes.push(format!("note: expired ref {} ({name}) stays: it is mounted", e.id));
            report.skipped.push((e.id, Skip::Held));
            continue;
        }
        match refs.delete(e) {
            Ok(()) => {
                report.notes.push(format!("note: removed expired ref {} ({name})", e.id));
                report.removed.push(e.id);
            }
            Err(RefError::Busy(_)) => {
                report.notes.push(format!("note: expired ref {} ({name}) stays: it is mounted", e.id));
                report.skipped.push((e.id, Skip::Held));
            }
            // Another process made the same delete first: the ref is gone.
            Err(RefError::Failed(m)) if m.contains("not found") => {}
            Err(other) => {
                report.notes.push(format!("note: expired ref {} ({name}) stays: {other}", e.id));
                report.skipped.push((e.id, Skip::Failed));
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::names::Fresh;

    /// A seeded store with its engine refs.
    fn seeded() -> (tempfile::TempDir, std::path::PathBuf) {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let store = dir.path().join("store");
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        (dir, store)
    }

    fn fresh(ms: u64, n: u8) -> Fresh {
        Fresh { ms, rand: [n; 10] }
    }

    #[test]
    fn an_ended_pin_is_deleted_and_a_pin_with_no_end_stays() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let (_dir, store) = seeded();
        let refs = crate::open::ref_map_for_write(&app, &store).unwrap();
        let from = refs.resolve(&crate::host::default_branch().unwrap(), |_| true).unwrap();
        let ended = refs.pin(from.commit_key(), &from, Some("ended"), Some(2_000), fresh(1_000_000, 1)).unwrap();
        let open = refs.pin(from.commit_key(), &from, Some("open"), None, fresh(1_000_000, 2)).unwrap();
        let later = refs.pin(from.commit_key(), &from, Some("later"), Some(5_000), fresh(1_000_000, 3)).unwrap();
        let report = sweep(&refs, 3_000).unwrap();
        assert_eq!(report.removed, vec![ended.id]);
        assert!(!report.clock_behind);
        let left: Vec<RefId> = refs.list(&[RefKind::Pin]).unwrap().into_iter().map(|p| p.id).collect();
        assert!(left.contains(&open.id) && left.contains(&later.id) && !left.contains(&ended.id));
        // The deleted name is a tombstone: the pin is gone from the listing and
        // the same sweep again does nothing.
        assert!(sweep(&refs, 3_000).unwrap().removed.is_empty());
    }

    #[test]
    fn a_clock_that_is_behind_the_newest_ref_deletes_nothing() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let (_dir, store) = seeded();
        let refs = crate::open::ref_map_for_write(&app, &store).unwrap();
        let from = refs.resolve(&crate::host::default_branch().unwrap(), |_| true).unwrap();
        let pin = refs.pin(from.commit_key(), &from, None, Some(1), fresh(9_000_000, 4)).unwrap();
        let report = sweep(&refs, 5_000).unwrap();
        assert!(report.clock_behind);
        assert!(report.removed.is_empty());
        assert!(report.notes.iter().any(|n| n.contains("behind")), "{:?}", report.notes);
        assert!(refs.list(&[RefKind::Pin]).unwrap().iter().any(|p| p.id == pin.id));
    }

    #[test]
    fn an_ended_temporary_branch_is_deleted_and_one_that_a_writer_holds_stays() {
        let app = crate::App::new(crate::Config::default()).unwrap();
        let (_dir, store) = seeded();
        let refs = crate::open::ref_map_for_write(&app, &store).unwrap();
        let free = refs.create_temp(Some(10), fresh(1_000, 5)).unwrap();
        let held = refs.create_temp(Some(10), fresh(1_000, 6)).unwrap();
        assert_eq!((free.kind, held.kind), (RefKind::Temp, RefKind::Temp));
        assert_eq!(free.engine_name, format!("tmp/{}", free.id));
        // A writer holds one of them, as a mount does.
        let (_io, _log) = metadata::store_io::StoreIo::open_on(&store, &held.engine_name).unwrap();
        let report = sweep(&refs, 100).unwrap();
        assert_eq!(report.removed, vec![free.id]);
        assert_eq!(report.skipped, vec![(held.id, Skip::Held)]);
        assert!(report.notes.iter().any(|n| n.contains("stays: it is mounted")), "{:?}", report.notes);
        let left = refs.list(&[RefKind::Temp]).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, held.id);
    }
}
