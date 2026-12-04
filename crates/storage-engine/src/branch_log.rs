//! The journal of a branch on one machine.
//!
//! - A record is durable on the local disk after `sync` (D1). When that disk is
//!   lost, the branch is at its last commit (D2).
//! - The journal has the ids of the writers that used it. A new writer is noted
//!   and synced before it takes the branch.
//! - When the last writer of the branch is not in the journal, another machine
//!   had the branch in between. Then the records must not go onto the branch:
//!   the journal is set aside, and [`BranchLog::set_aside`] says where.

use crate::error::{Error, Result, bad};
use crate::store::{Store, key_of};
use crate::{Commit, ObjectId, Take, Writer};
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use storage::{FileJournal, Journal, Lsn};

/// A note of the journal: its id and the writers.
const NOTE: u8 = 0;
/// A record of the caller.
const RECORD: u8 = 1;
/// The writers that a note keeps. One is taken, and one is being taken.
const WRITERS: usize = 16;

/// The journal of a branch.
pub struct BranchLog {
    /// Held while the journal is open.
    _lock: File,
    journal: FileJournal,
    id: u128,
    writers: Vec<u128>,
    aside: Option<PathBuf>,
    /// The records below are in a commit.
    covered: Lsn,
}

struct Found {
    journal: FileJournal,
    id: Option<u128>,
    writers: Vec<u128>,
    /// There is a record of the caller.
    records: bool,
}

fn read(dir: &Path) -> Result<Found> {
    let journal = FileJournal::open(dir)?;
    let (mut id, mut writers, mut records) = (None, Vec::new(), false);
    journal.read(Lsn(0), &mut |_, rec| {
        match rec.split_first() {
            Some((&NOTE, note)) => {
                let (all, _) = note.as_chunks::<16>();
                let mut all = all.iter().map(|b| u128::from_le_bytes(*b));
                id = all.next();
                writers = all.collect();
            }
            _ => records = true,
        }
        Ok(true)
    })?;
    Ok(Found {
        journal,
        id,
        writers,
        records,
    })
}

impl BranchLog {
    /// Opens a branch for writing, with the journal of this machine in the
    /// directory `local`. The caller then replays.
    pub fn open(store: &Store, branch: &str, local: &Path) -> Result<(Writer, BranchLog)> {
        let key = key_of(branch)?;
        fs::create_dir_all(local)?;
        let lock = File::create(local.join(format!("{key}.lock")))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::BranchBusy),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let dir = local.join(format!("{key}.journal"));
        let first = read(&dir)?;
        // The lock is held, so a writer of this journal is a dead process of
        // this host.
        let ours = first.writers.clone();
        let take = Take {
            own: &|w| ours.contains(&w.0),
            force: false,
            on_wait: &|_, _, _| {},
        };
        let mut open: Option<Found> = Some(first);
        let mut aside = None;
        let mut id = 0;
        let writer = Writer::open_branch_with(
            store,
            branch,
            &mut |last, new| {
                let mut f = match open.take() {
                    Some(f) => f,
                    None => read(&dir)?,
                };
                // Nobody wrote the branch before, or this journal was there.
                let fits = match last.0 {
                    0 => !f.records,
                    last => f.writers.contains(&last),
                };
                if !fits {
                    if f.records {
                        drop(f);
                        aside = Some(put_aside(local, &key, &dir)?);
                        f = read(&dir)?;
                    }
                    f.id = None;
                    f.writers.clear();
                }
                id = match f.id {
                    Some(id) => id,
                    None => store.random()?,
                };
                f.writers.push(new.0);
                let drop = f.writers.len().saturating_sub(WRITERS);
                f.writers.drain(..drop);
                f.journal.append(&note(id, &f.writers))?;
                f.journal.sync()?;
                open = Some(f);
                Ok(())
            },
            &take,
        )?;
        let f = open.ok_or_else(|| bad("the branch was opened with no journal"))?;
        let covered = match writer.head().and_then(|h| h.cover) {
            Some((of, lsn)) if of == id => Lsn(lsn),
            _ => Lsn(0),
        };
        let log = BranchLog {
            _lock: lock,
            journal: f.journal,
            id,
            writers: f.writers,
            aside,
            covered,
        };
        Ok((writer, log))
    }

    /// Where the records are that must not go onto the branch, when another
    /// machine had it in between.
    pub fn set_aside(&self) -> Option<&Path> {
        self.aside.as_deref()
    }

    /// Gives the records that no commit has, in order.
    pub fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        let mut failed = None;
        self.journal.read(self.covered, &mut |l, rec| {
            if let Some((&RECORD, rec)) = rec.split_first()
                && let Err(e) = f(l, rec)
            {
                failed = Some(e);
                return Ok(false);
            }
            Ok(true)
        })?;
        failed.map_or(Ok(()), Err)
    }

    /// Adds a record.
    pub fn append(&self, rec: &[u8]) -> Result<Lsn> {
        Ok(self.journal.append(&[&[RECORD], rec].concat())?)
    }

    /// After Ok all records before it are durable on the local disk.
    pub fn sync(&self) -> Result<()> {
        Ok(self.journal.sync()?)
    }

    /// Commits to the branch. The commit has all that the records up to `last`
    /// say, and they are not replayed any more. A branch with a journal is
    /// committed only with this.
    pub fn commit(
        &mut self,
        w: &Writer,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        last: Option<Lsn>,
    ) -> Result<Commit> {
        let upto = last.map_or(self.covered, |l| Lsn(l.0 + 1));
        let c = w.commit_at(root, kind, note, Some((self.id, upto.0)))?;
        self.covered = upto;
        // The commit is there, so an error here loses nothing: the records
        // stay a little longer.
        if self.keep_note().is_ok() {
            let _ = self.journal.drop_before(upto);
        }
        Ok(c)
    }

    /// Writes the note again, so that it is not dropped.
    fn keep_note(&self) -> Result<()> {
        self.journal.append(&note(self.id, &self.writers))?;
        Ok(self.journal.sync()?)
    }
}

fn note(id: u128, writers: &[u128]) -> Vec<u8> {
    let mut rec = vec![NOTE];
    rec.extend_from_slice(&id.to_le_bytes());
    for w in writers {
        rec.extend_from_slice(&w.to_le_bytes());
    }
    rec
}

/// Gives the journal another name.
fn put_aside(local: &Path, key: &str, dir: &Path) -> Result<PathBuf> {
    for n in 1u32.. {
        let to = local.join(format!("{key}.aside-{n}"));
        if !to.exists() {
            fs::rename(dir, &to)?;
            File::open(local)?.sync_all()?;
            return Ok(to);
        }
    }
    Err(bad("too many journals were set aside"))
}

/// Reads the records of a journal that was set aside.
pub fn read_aside(dir: &Path, f: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut failed = None;
    FileJournal::open(dir)?.read(Lsn(0), &mut |_, rec| {
        if let Some((&RECORD, rec)) = rec.split_first()
            && let Err(e) = f(rec)
        {
            failed = Some(e);
            return Ok(false);
        }
        Ok(true)
    })?;
    failed.map_or(Ok(()), Err)
}
