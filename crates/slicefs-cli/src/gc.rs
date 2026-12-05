//! `gc` subcommand: the ref expiry pass of a SliceFS block store.
//!
//! ## Usage
//!
//! ```text
//! slicefs gc [--full] <store>
//! ```
//!
//! Object collection is off until the store engine collector is on (phase
//! 41). The command does the one job that stays: the expiry pass (PIN-02),
//! which removes each ref whose `expires` time has passed. It deletes no
//! object, and it says so ([`OFF_LINE`]). `--full` is accepted and has no
//! effect.
//!
//! The command:
//! 1. Checks that the store exists and that its header allows a write.
//! 2. Takes the store lock (refused while a mount or another command that
//!    writes holds it).
//! 3. Loads the segment files (the registry and the head).
//! 4. Runs the expiry pass when a ref has ended.
//! 5. Prints the result of the pass, [`OFF_LINE`] and the disk usage of the
//!    store before and after.

use std::path::Path;


/// The line that says that no object was collected.
pub const OFF_LINE: &str = "gc: object collection is off until the store engine collector is on; no object was deleted";

/// Bytes of all files under `path`: (apparent size, allocated on disk).
pub fn store_usage(path: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let mut sum = (0, 0);
    let mut todo = vec![path.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if m.is_dir() {
                todo.push(e.path());
            } else if m.is_file() {
                sum.0 += m.len();
                sum.1 += m.blocks() * 512;
            }
        }
    }
    sum
}

/// "store disk usage: before A bytes (B allocated), after C bytes (D allocated)".
pub fn usage_line(before: (u64, u64), after: (u64, u64)) -> String {
    format!(
        "store disk usage: before {} bytes ({} allocated), after {} bytes ({} allocated)",
        before.0, before.1, after.0, after.1
    )
}

/// Run `slicefs gc` on the store at `store_path` and print the report.
///
/// # Errors
///
/// Returns an error if:
/// - The store is missing, or its header refuses a write.
/// - The store is in use (mounted, or another command that writes runs).
/// - The branch cannot be read.
/// - The branch has no commit.
pub fn run_gc(store_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", gc_report(store_path)?);
    Ok(())
}

/// Run the expiry pass and return the report (the lines that `slicefs gc`
/// prints). It deletes no object.
pub fn gc_report(store_path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    // An existing store only, then the store header, before anything writes.
    crate::content::require_store(store_path)?;
    crate::header::check(store_path, crate::header::Want::Write)?;

    // Refused while a mount (also a read-only one) or another command that
    // writes holds the store. Held to the end.
    let store_lock = crate::header::lock_offline(store_path)?;

    let before = store_usage(store_path);

    // The head and the registry of the branch, with the ref records of its
    // journal. An error (the registry did not load whole) refuses the command.
    let state = crate::branch_read::read(store_path).map_err(|e| format!("GC refused: the registry did not load: {e}"))?;
    if state.head.is_none() {
        return Err(format!("no committed state found on the branch of {}", store_path.display()).into());
    }

    // The expiry pass (PIN-02). Only when a ref can be removed: nothing is
    // opened or written otherwise. Not while a write log that no mount
    // replayed is in the store: an offline command does not commit then, and
    // the mount that replays the log runs the pass. A failure of the pass
    // (for example a full disk) is a note on stderr, not an error of the
    // command.
    let now = crate::roots::Now::read().secs;
    let expiry = if !crate::expiry::has_ended_ref(&state.registry, state.head.as_ref().map(|h| h.owner), now) {
        "expiry: no ended ref".to_owned()
    } else if state.pending == 0 {
        let pass = (|| -> Result<usize, Box<dyn std::error::Error>> {
            let off = crate::roots::open_offline(store_path, &store_lock)?;
            let pass = crate::expiry::run_pass(&off.meta, store_path, now);
            for note in crate::expiry::notes(&pass) {
                eprintln!("{note}");
            }
            match pass {
                Ok(report) => {
                    off.finish()?;
                    Ok(report.removed.len())
                }
                Err(failed) => {
                    let _ = off.abort();
                    Err(failed.error)
                }
            }
        })();
        match pass {
            Ok(n) => format!("expiry: removed {n} ended ref(s)"),
            Err(e) => {
                eprintln!("note: expiry skipped: {e}");
                "expiry: skipped".to_owned()
            }
        }
    } else {
        eprintln!("note: expiry skipped: the store has a write log that no mount has replayed; mount the store once, then run the command again");
        "expiry: skipped".to_owned()
    };

    drop(store_lock);
    Ok(format!("{expiry}\n{OFF_LINE}\n{}", usage_line(before, store_usage(store_path))))
}
