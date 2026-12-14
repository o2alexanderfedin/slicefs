//! The check of a round: the tree of host B, written into a temp folder
//! through the library, then the unchanged `check::check` of `crash_load`
//! in crashed mode.

use std::path::Path;

use slicefs_cli::filesystem::SliceFsFilesystem;

use crate::check::{self, Mode};
use crate::journal::Journal;
use crate::model::{Digest, Model};

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;
/// The bytes of one read.
const PIECE: u64 = 1 << 20;

/// Where a round stopped host A: for the failure line.
pub struct Stop<'a> {
    pub seed: u64,
    /// The name of the stop: `after-op`, `visit`, or the class of a seeded round.
    pub kind: &'a str,
    /// The op (after-op) or the store call (inside a call) of the stop.
    pub visit: u64,
    pub label: &'a str,
}

/// Write the tree of `fs` below the inode `ino` into the folder `to`.
fn materialize(fs: &SliceFsFilesystem, ino: u64, to: &Path) -> Result<(), String> {
    let entries = fs.test_readdir(ino, 0).map_err(|e| format!("readdir of inode {ino}: errno {e}"))?;
    for (_, _, name) in entries.into_iter().filter(|(_, _, n)| n != "." && n != "..") {
        let (child, attr) = fs.test_lookup(ino, &name).map_err(|e| format!("lookup {name}: errno {e}"))?;
        let path = to.join(&name);
        match attr.mode & S_IFMT {
            S_IFDIR => {
                std::fs::create_dir(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                materialize(fs, child, &path)?;
            }
            S_IFREG => {
                let mut bytes = Vec::with_capacity(attr.size as usize);
                while (bytes.len() as u64) < attr.size {
                    let n = (attr.size - bytes.len() as u64).min(PIECE) as u32;
                    let part = fs.test_read(child, bytes.len() as u64, n).map_err(|e| format!("read {name}: errno {e}"))?;
                    if part.is_empty() {
                        return Err(format!("read {name}: no bytes at {} of {}", bytes.len(), attr.size));
                    }
                    bytes.extend(part);
                }
                std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            other => return Err(format!("{name}: a file of type {other:o} is not in the model")),
        }
    }
    Ok(())
}

/// Check the tree of host B against the journal of the load. `Err` is one
/// line with the seed, the stop and the command that runs the round again.
/// On a pass it also gives the tree of `fs` (`check::walk`).
pub fn check_tree(fs: &SliceFsFilesystem, journal: &Journal, stop: &Stop<'_>) -> Result<(check::Outcome, Digest), String> {
    let fail = |why: String| {
        format!(
            "crash round FAIL seed={:016x} stop={} visit={} label={}: {why}; run it again: SLICEFS_CRASH_SEED={:016x} cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture",
            stop.seed, stop.kind, stop.visit, stop.label, stop.seed
        )
    };
    let tmp = tempfile::TempDir::new().map_err(|e| fail(format!("temp folder: {e}")))?;
    materialize(fs, 1, tmp.path()).map_err(fail)?;
    let out = check::check(tmp.path(), journal, &Model::empty(), Mode::Crashed).map_err(fail)?;
    if out.pass {
        let tree = check::walk(tmp.path()).map_err(|e| fail(format!("walk of the tree: {e}")))?;
        Ok((out, tree))
    } else {
        let lines: Vec<String> = out.lines(journal.proc).iter().map(|l| l.trim().to_string()).collect();
        Err(fail(lines.join("; ")))
    }
}
