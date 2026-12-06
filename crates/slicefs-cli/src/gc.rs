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
//! which deletes each pin and each temporary branch whose `expires` time has
//! passed (by name; the engine leaves a tombstone). It deletes no object, and
//! it says so ([`OFF_LINE`]). `--full` is accepted and has no effect.
//!
//! The command:
//! 1. Checks that the store exists and that its header allows a write.
//! 2. Takes the store lock (refused while a mount or another command that
//!    writes holds it).
//! 3. Runs the expiry pass.
//! 4. Prints the result of the pass, [`OFF_LINE`] and the disk usage of the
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

    // The expiry pass (PIN-02). A failure of the pass (for example a full
    // disk) is a note on stderr, not an error of the command.
    let now = crate::roots::Now::read().secs;
    let expiry = match crate::content::ref_map_for_write(store_path).map_err(|e| e.to_string()).and_then(|refs| crate::expiry::sweep(&refs, now).map_err(|e| e.to_string())) {
        Ok(report) => {
            for note in crate::expiry::notes(&report) {
                eprintln!("{note}");
            }
            if report.removed.is_empty() { "expiry: no ended ref".to_owned() } else { format!("expiry: removed {} ended ref(s)", report.removed.len()) }
        }
        Err(e) => {
            eprintln!("note: expiry skipped: {e}");
            "expiry: skipped".to_owned()
        }
    };

    drop(store_lock);
    Ok(format!("{expiry}\n{OFF_LINE}\n{}", usage_line(before, store_usage(store_path))))
}
