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
//!   clock was set back, and the pass removes nothing and gives a note. A
//!   pass with a `now` that is too high (a clock that jumped forward before
//!   the first pass) is not caught: that is the residual risk of this rule.
//! - **Never the owner, the default branch or a held ref.** The pass takes
//!   the lock of each ref (`roots/<id>.lock`) before it removes the ref, and
//!   it skips a ref that a mount holds.
//!
//! The pass prints nothing. It returns its notes in [`PassReport::notes`],
//! also when it fails, and the caller prints them: an offline command and
//! the mount start on stderr; the request server of a mount returns them to
//! the client.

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
    /// The notes of the pass, in order, one line each. The caller prints
    /// them: an offline command and the mount start on stderr; the request
    /// server of a mount returns them to the client.
    pub notes: Vec<String>,
}

/// Remove each ref of any kind whose `expires` time is `now` or earlier.
///
/// `meta` is the open store of an offline command, of offline `gc`, of a
/// writable mount at its start, or of a writable mount whose request server
/// runs a change (`ctl::change`); the mount's own ref is the owner and is
/// skipped. `store` is its folder (for the lock files). Each removal is its own synced `RefDel` (`del_ref`), done
/// while the lock of the ref is held, and the lock file goes with the ref.
/// The time `now` is noted in the registry, and it becomes durable with the
/// next commit.
///
/// When `now` is lower than the high-water time, nothing is removed and the
/// report has one note.
///
/// A pass that fails gives its report too ([`PassFailed`]): a removal
/// before the error is durable, and its note must reach the user.
pub fn run_pass(meta: &DictMetadataStore, store: &Path, now: u64) -> Result<PassReport, PassFailed> {
    let mut report = PassReport::default();
    match pass(meta, store, now, &mut report) {
        Ok(()) => Ok(report),
        Err(error) => Err(PassFailed { report, error }),
    }
}

/// A pass that failed: the error, and the report up to the error. Its text
/// is the text of the error.
#[derive(Debug)]
pub struct PassFailed {
    /// What the pass did before the error, with its notes.
    pub report: PassReport,
    /// The error that stopped the pass.
    pub error: Box<dyn Error>,
}

impl std::fmt::Display for PassFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl Error for PassFailed {}

/// The notes of a pass that ended or failed, for the caller to print.
pub fn notes(pass: &Result<PassReport, PassFailed>) -> &[String] {
    match pass {
        Ok(report) => &report.notes,
        Err(failed) => &failed.report.notes,
    }
}

/// The body of [`run_pass`]: it fills `report`.
fn pass(meta: &DictMetadataStore, store: &Path, now: u64, report: &mut PassReport) -> Result<(), Box<dyn Error>> {
    let registry = meta.registry();
    // A stored `expires` value that is not decimal seconds (a write of one
    // is refused, so only a damaged or hand-made record has it): the ref
    // never ends, and the user is told how to repair it.
    for e in registry.iter().filter(|e| e.has_bad_expires()) {
        let name = e.props.get("name").map_or_else(|| "-".to_owned(), |n| printable(n));
        report.notes.push(format!(
            "note: ref {} ({name}) has a bad expires value; it never ends; remove the value with: root unset <store> {} expires",
            e.id, e.id
        ));
    }
    if now < registry.high_water() {
        report.notes.push(format!(
            "note: expiry skipped: the clock ({}) is behind the newest time this store has seen ({}); ended refs stay until the clock passes it",
            utc(now),
            utc(registry.high_water())
        ));
        report.clock_behind = true;
        return Ok(());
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
            report.notes.push(format!("note: expired ref {id} ({name}) stays: {text}"));
            report.skipped.push((id, why));
            continue;
        }
        let Some(lock) = RootLock::try_acquire(store, &id, false)? else {
            report.notes.push(format!("note: expired ref {id} ({name}) stays: it is mounted"));
            report.skipped.push((id, Skip::Held));
            continue;
        };
        meta.del_ref(&id)?;
        lock.remove();
        report.notes.push(format!("note: removed expired ref {id} ({name})"));
        report.removed.push(id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::roots::{open_offline, run_locked, Offline};
    use metadata::registry::{RefEntry, RefKind};

    /// A seeded store (one branch, the owner and the default).
    fn seeded() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::TempDir::new().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let store = dir.path().join("store");
        crate::seed::run_seed(&store, &src, None).unwrap();
        (dir, store)
    }

    /// The store open for a change, as an offline command opens it.
    fn open(store: &Path) -> (crate::header::StoreLock, Offline) {
        let lock = crate::header::lock_offline(store).unwrap();
        let off = open_offline(store, &lock).unwrap();
        (lock, off)
    }

    /// A pin named `name` at the head, with `props`.
    fn pin(store: &Path, tag: u8, name: &str, props: &[(&str, &str)]) -> RefEntry {
        let head = crate::branch_read::read(store).unwrap().head.unwrap().commit;
        let mut all: std::collections::BTreeMap<String, String> = [("name".to_owned(), name.to_owned())].into_iter().collect();
        all.extend(props.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
        RefEntry { id: RefId::new_v7(1_000, [tag; 10]), kind: RefKind::Pin, target: head, created_at: 1, parent: None, props: all }
    }

    /// F10: the pass returns its notes in order, with the texts of today,
    /// and prints nothing (the caller prints them).
    #[test]
    fn notes_are_returned_not_printed() {
        let (_dir, store) = seeded();
        // An ended pin, through the driver (its pass runs before `act`).
        let ended = pin(&store, 1, "old", &[("expires", "1")]);
        let ended_id = ended.id;
        run_locked(&store, &crate::header::lock_offline(&store).unwrap(), |_| Ok(()), move |off, ()| Ok(off.meta.put_ref(ended)?)).unwrap();
        // A pin with a bad `expires` value: a write of one is refused, so the
        // record is written by hand, as a damaged record.
        let bad = pin(&store, 2, "bad", &[("expires", "1000000000")]);
        let bad_id = bad.id;
        let mut bytes = bad.encode();
        let at = bytes.windows(10).position(|w| w == b"1000000000").unwrap();
        bytes[at + 8] = b'x';
        // The damaged record goes into the journal of the branch: the type
        // byte of a `RefPut` record (0x05), then the bytes.
        let branch = crate::host::default_branch().unwrap();
        let (io, log) = crate::mount::open_branch_io(&store, &branch, None, None, metadata::store_io::NODE_CACHE_BYTES, None).unwrap();
        log.append(&[&[0x05_u8][..], &bytes].concat()).unwrap();
        log.sync().unwrap();
        let cs = std::sync::Arc::clone(io.lock().unwrap().store());
        drop(log);
        drop(io);
        cs.close().unwrap();

        let (_lock, off) = open(&store);
        let report = run_pass(&off.meta, &store, 2_000_000_000).unwrap();
        assert_eq!(report.removed, vec![ended_id]);
        assert!(!report.clock_behind);
        assert_eq!(
            report.notes,
            vec![
                format!("note: ref {bad_id} (bad) has a bad expires value; it never ends; remove the value with: root unset <store> {bad_id} expires"),
                format!("note: removed expired ref {ended_id} (old)"),
            ]
        );
        off.finish().unwrap();
    }

    /// When the clock is behind the high-water time, the pass removes
    /// nothing and returns one note.
    #[test]
    fn a_clock_behind_gives_one_note() {
        let (_dir, store) = seeded();
        let ended = pin(&store, 1, "old", &[("expires", "1")]);
        let ended_id = ended.id;
        run_locked(&store, &crate::header::lock_offline(&store).unwrap(), |_| Ok(()), move |off, ()| Ok(off.meta.put_ref(ended)?)).unwrap();

        let (_lock, off) = open(&store);
        off.meta.note_time(2_000_000_000);
        let report = run_pass(&off.meta, &store, 1_000_000_000).unwrap();
        assert!(report.clock_behind);
        assert!(report.removed.is_empty());
        assert_eq!(report.notes.len(), 1, "{:?}", report.notes);
        assert!(report.notes[0].starts_with("note: expiry skipped: the clock (2001-09-09T01:46:40Z) is behind the newest time this store has seen ("), "{:?}", report.notes);
        assert!(off.meta.registry().get(&ended_id).is_some(), "the ended pin stays");
        off.abort().unwrap();
    }
}
