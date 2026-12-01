//! `gc` subcommand — offline garbage collection for a SliceFS block store.
//!
//! ## Usage
//!
//! ```text
//! slicefs gc [--full] <store>
//! ```
//!
//! Both modes have an exact mark in sorted temp files (`<store>/gc-tmp`),
//! so the RAM of the mark does not grow with the file, object or ref
//! count (#207). The normal GC (`ChunkStore::gc_finish_exact`) punches
//! mostly live packs and compacts mostly dead ones; `--full` compacts every
//! pack with a dead record and punches nothing, so every dead object goes
//! (`ChunkStore::gc_finish_full`). The mark walk sorts its keys in a 4 MiB
//! buffer and, when they do not fit, in temp files. Disk: about 33 bytes
//! per key per root, up to twice that at the last merge, and the exact mark
//! (about 33 bytes per object, up to twice that). Without that much free
//! space, the GC marks in RAM instead, with no temp file
//! (`metadata::gc::run_partitioned`): a perfect hash vector of about 4.6
//! bits per object, at most a quarter of the RAM of the machine (64 MiB to
//! 4 GiB); a larger store runs in up to 64 passes. It frees mostly by
//! punching holes, which needs no free space. Both modes print the disk usage of the
//! store before and after.
//!
//! The command:
//! 1. If the store is mounted (`mount.lock` present), asks the mount to run
//!    the GC (see `online_gc`) and waits for the outcome.
//! 2. Loads the segment files to reconstruct the dictionary and last committed root.
//! 3. Marks every object in the chunk store (`packs/`) that the registry
//!    roots reach (`StoreState::gc_roots`: the commit and the tree of every
//!    ref, and of the head): metadata nodes and file content. Refuses, and
//!    deletes nothing, when the registry did not load or a ref's commit is
//!    missing. Deletes, compacts or punches the packs (#25).
//! 4. Prints statistics.
//!
//! On a mounted store, the mount's GC thread does the work.

use std::path::Path;
use std::sync::Arc;

use chunk_store::{ChunkStore, NoPacer};

use metadata::gc::{live_objects_exact, GcRoots};
use metadata::segment::scan_store;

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

/// The counts of a chunk-store GC, in one line (also the online result).
pub fn stats_line(s: &chunk_store::GcStats) -> String {
    let mut line = format!(
        "kept {} objects, removed {} ({} bytes); packs: deleted {}, compacted {}, punched {} ({} bytes freed in holes)",
        s.kept_objects, s.removed_objects, s.removed_bytes, s.packs_deleted, s.packs_compacted, s.packs_punched, s.punched_bytes
    );
    if let Some(d) = s.dead_left {
        line += &format!("; dead left: {d}");
    }
    line
}

/// Run offline garbage collection on the store at `store_path` and print
/// the report.
///
/// # Errors
///
/// Returns an error if:
/// - The store is mounted and no mount takes the request, or its GC fails.
/// - Segment files cannot be read.
/// - No committed root is found in segments.
pub fn run_gc(store_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    run_gc_mode(store_path, false)
}

/// [`run_gc`], or a full GC if `full`.
pub fn run_gc_mode(store_path: &Path, full: bool) -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", gc_report(store_path, full)?);
    Ok(())
}

/// The GC of the chunk store (mark and sweep, a full GC if `full`) on a
/// store that the caller has open and holds the store lock for (`gc_report`,
/// rehash). It takes no lock, opens nothing and does not touch the segments.
/// `roots` must be every live root (`StoreState::gc_roots`: the one root
/// function): an object that no root reaches is deleted. A failed mark stops
/// before anything is deleted.
pub fn gc_on_open_store(
    cs: &Arc<ChunkStore>,
    roots: &GcRoots,
    full: bool,
) -> Result<chunk_store::GcStats, Box<dyn std::error::Error>> {
    let no_stop = std::sync::atomic::AtomicBool::new(false);
    // Both kinds use the exact mark in temp files (bounded RAM, #207); a
    // full GC also compacts every pack with a dead record. With no room for
    // the temp files, a partitioned GC runs instead (no temp file).
    match gc_exact(cs, roots, full, &no_stop) {
        Err((true, e)) => {
            tracing::warn!("GC: {e}; no room for the temp files of the exact mark, so a partitioned GC runs");
            gc_partitioned(cs, roots)
        }
        r => r.map_err(|(_, e)| e.into()),
    }
}

/// The partitioned GC (no temp files): the mark in RAM, in parts of the ID
/// space. It takes both root lists of `roots`, so the commit objects stay.
pub fn gc_partitioned(cs: &Arc<ChunkStore>, roots: &GcRoots) -> Result<chunk_store::GcStats, Box<dyn std::error::Error>> {
    let no_stop = std::sync::atomic::AtomicBool::new(false);
    let mut start = || {
        let b = cs.gc_begin().map_err(|e| format!("GC start: chunk store error: {e}"))?;
        Ok((roots.meta_roots.clone(), roots.file_roots.clone(), b))
    };
    let st = metadata::gc::run_partitioned(cs, &mut start, &no_stop, &NoPacer, &NoPacer)
        .map_err(|e| format!("GC of file content failed: {e}"))?;
    Ok(st.ok_or("GC mark stopped, nothing deleted")?)
}

/// The exact GC of [`gc_on_open_store`]. The error says (`true`) when it
/// failed for a full disk.
fn gc_exact(
    cs: &Arc<ChunkStore>,
    roots: &GcRoots,
    full: bool,
    no_stop: &std::sync::atomic::AtomicBool,
) -> Result<chunk_store::GcStats, (bool, String)> {
    let full_disk = |e: &chunk_store::Error| matches!(e, chunk_store::Error::Io(e) if e.kind() == std::io::ErrorKind::StorageFull);
    let boundary = cs.gc_begin_full().map_err(|e| (full_disk(&e), format!("GC start: chunk store error: {e}")))?;
    let ids = match live_objects_exact(cs, &roots.meta_roots, &roots.file_roots, no_stop) {
        Ok(Some(ids)) => ids,
        Ok(None) => {
            cs.gc_abort();
            return Err((false, "GC mark stopped, nothing deleted".into()));
        }
        Err(e) => {
            cs.gc_abort();
            return Err((metadata::gc::is_storage_full(&e), format!("GC mark failed, nothing deleted: {e}")));
        }
    };
    let content = if full { cs.gc_finish_full(ids, boundary) } else { cs.gc_finish_exact(ids, boundary) };
    content.map_err(|e| (full_disk(&e), format!("GC of file content failed: {e}")))
}

/// True when the expiry pass has a ref to remove at `now`: a ref that has
/// ended and is neither the owner nor the default branch (the pass never
/// removes those, so they need no open).
fn ended_ref_exists(state: &metadata::segment::StoreState, now: u64) -> bool {
    let owner = state.head.as_ref().map(|h| h.owner);
    let default = state.registry.default_ref();
    state.registry.iter().any(|e| e.expires_at().is_some_and(|t| t <= now) && owner != Some(e.id) && default != Some(e.id))
}

/// Run the GC and return its report (the lines that `slicefs gc` prints).
pub fn gc_report(store_path: &Path, full: bool) -> Result<String, Box<dyn std::error::Error>> {
    // An existing store only, then the store header, before anything writes
    // (also a GC request).
    crate::content::require_store(store_path)?;
    crate::header::check(store_path, crate::header::Want::Write)?;
    // Step 1: A mounted store runs the GC itself: ask the mount and wait.
    if store_path.join("mount.lock").exists() {
        let outcome = crate::online_gc::request_gc_mode(store_path, full)?;
        let report = format!("GC (mounted store): {outcome}");
        return if outcome.starts_with("ok") { Ok(report) } else { Err(report.into()) };
    }

    // An offline GC: refused while a read-only mount runs (it holds the
    // store lock shared and makes no mount.lock). Held to the end.
    let store_lock = crate::header::lock_offline(store_path)?;

    let before = store_usage(store_path);
    let segs_dir = store_path.join("segments");

    // Step 2: replay the segments: the head and the registry. An error (the
    // registry did not load whole) refuses the GC before anything is read
    // for deletion.
    let mut state = scan_store(&segs_dir).map_err(|e| format!("GC refused: the registry did not load: {e}"))?;
    if state.head.is_none() {
        return Err(format!("no committed state found in segments at {}", segs_dir.display()).into());
    }

    // Step 2b: the expiry pass (PIN-02), before the roots are taken, so the
    // data that only an ended ref held is freed in this run. Only when a
    // ref can be removed: nothing is opened or written otherwise. Not while
    // a write log that no mount replayed is in the store: an offline command
    // does not commit then, and the mount that replays the log runs the pass.
    //
    // The pass only adds work, and it must write (a segment, a lock file, a
    // removal record, a commit). So a failure of the pass (for example a
    // full disk, the case where a GC is needed most) does not stop the GC:
    // a note goes to stderr and the GC runs with the refs of a new scan. A
    // removal that was written is in that scan, and a ref that was not
    // removed is a root, so the roots can only be more, never fewer (WR-03).
    let now = crate::roots::Now::read().secs;
    if ended_ref_exists(&state, now) {
        if state.log.is_empty() {
            let pass = (|| -> Result<(), Box<dyn std::error::Error>> {
                let off = crate::roots::open_offline(store_path, &store_lock, &state)?;
                match crate::expiry::run_pass(&off.meta, store_path, now) {
                    Ok(_) => off.finish(),
                    Err(e) => {
                        let _ = off.abort();
                        Err(e)
                    }
                }
            })();
            if let Err(e) = pass {
                eprintln!("note: expiry skipped: {e}; the GC runs with the refs that the store has");
            }
            // The roots come from a new scan: the removals are in it.
            state = scan_store(&segs_dir).map_err(|e| format!("GC refused: the registry did not load: {e}"))?;
        } else {
            eprintln!("note: expiry skipped: the store has a write log that no mount has replayed; mount the store once, then run the GC again");
        }
    }

    // Step 3: the roots (the one root function), then mark and sweep the
    // stored objects. A failed root read or a failed mark (missing object,
    // bad record) stops here, before anything is deleted.
    let mut io = crate::content::store_io(store_path)?;
    let roots = state.gc_roots(&mut io).map_err(|e| format!("GC refused: {e}"))?;
    let cs = std::sync::Arc::clone(io.store());
    let content = gc_on_open_store(&cs, &roots, full)?;
    cs.close()?;

    drop(io);
    drop(cs);

    // Step 4: Report statistics.
    Ok(format!(
        "GC{}: {}\n{}",
        if full { " (full)" } else { "" },
        stats_line(&content),
        usage_line(before, store_usage(store_path)),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use chunk_store::{ChunkStore, Options};
    use metadata::store::DictMetadataStore;
    use metadata::store_io::{put_value, StoreIo};
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};

    use super::gc_on_open_store;

    /// IN-06: the temp files of the mark cannot be written (`gc-tmp` is a
    /// file, so the first spill fails with an I/O error in the middle of
    /// the walk). The GC fails with an I/O error and deletes nothing; with
    /// `gc-tmp` gone, the same GC frees the garbage.
    #[test]
    fn a_sorter_io_error_in_the_mark_fails_the_gc_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        // Spills every 3 keys.
        let opts = Options { gc_sort_chunk_ids: 3, gc_merge_fan_in: 2, ..Options::default() };
        let cs = Arc::new(ChunkStore::open(dir.path(), opts).unwrap());
        let m = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs)))));
        let r = m.root_ino();
        for i in 0..20 {
            let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
            m.link(r, &format!("f{i}"), ino).unwrap();
            let key = put_value(&cs, format!("bytes of f{i}").as_bytes()).unwrap();
            m.set_manifest(ino, &[key]).unwrap();
        }
        m.commit().unwrap();
        for i in 0..10 {
            m.unlink(r, &format!("f{i}")).unwrap();
        }
        let root = m.commit().unwrap();
        let roots = m.gc_roots().unwrap();
        assert_eq!(roots.meta_roots, [root]);
        cs.sync().unwrap();
        let objects = cs.stats().objects;
        let tmp = dir.path().join("gc-tmp");
        std::fs::write(&tmp, b"not a directory").unwrap();
        for full in [false, true] {
            let e = gc_on_open_store(&cs, &roots, full).unwrap_err().to_string();
            assert!(e.contains("GC mark failed, nothing deleted") && !e.contains("orrupt"), "full {full}: {e}");
            assert_eq!(cs.stats().objects, objects, "full {full}: something was deleted");
        }
        std::fs::remove_file(&tmp).unwrap();
        let st = gc_on_open_store(&cs, &roots, false).unwrap();
        assert!(st.removed_objects > 0, "no garbage to free: {st:?}");
    }
}
