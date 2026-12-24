//! The journal of a branch on one machine.
//!
//! - A record is durable on the local disk after `sync` (D1). When that disk is
//!   lost, the branch is at its last commit (D2).
//! - The journal has the ids of the writers that used it. A new writer is noted
//!   and synced before it takes the branch.
//! - The journal lock is a flock of a file of the home. A process that holds it
//!   knows that no live process of this kernel uses that file. With the boot id,
//!   the device and the inode of that file, the lease says whether its writer is
//!   dead (see [`crate::liveness`]).
//! - When the last writer of the branch is not in the journal, another machine
//!   had the branch in between. Then the records must not go onto the branch:
//!   the journal is set aside, and [`BranchLog::set_aside`] says where.
//! - Where the journal is, is a [`LogHome`]: [`DirHome`] is a directory of this
//!   machine. A test can use another one.

use crate::error::{Error, Result, bad};
use crate::liveness::{Alive, HostIds, Verdict};
use crate::writer::{Item, end_dead};
use crate::store::{Clock, SliceScope, Store, key_of};
use crate::{Commit, ObjectId, Take, Writer};
use std::any::Any;
use std::fs::{self, File, TryLockError};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use storage::{FileJournal, FileSync, Gather, Journal, JournalClock, JournalWait, Lsn, WriterId};

/// A note of the journal: its id and the writers.
const NOTE: u8 = 0;
/// A record of the caller.
const RECORD: u8 = 1;

/// A user record with the branch tag already attached. The tag is private
/// so a caller cannot enqueue a control record through this API.
pub struct BranchRecord(Vec<u8>);

impl BranchRecord {
    /// Assemble both slices before taking the journal writer lock.
    pub fn new(prefix: &[u8], payload: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(1 + prefix.len() + payload.len());
        bytes.push(RECORD);
        bytes.extend_from_slice(prefix);
        bytes.extend_from_slice(payload);
        Self(bytes)
    }

    /// The bytes that replay passes to the caller.
    pub fn payload(&self) -> &[u8] {
        &self.0[1..]
    }
}
/// The writers that a note keeps. One is taken, and one is being taken.
const WRITERS: usize = 16;

/// A held journal lock, and the device and inode of its lock file.
pub type Locked = (Box<dyn Any + Send + Sync>, Option<(u64, u64)>);

/// Where the journals of the branches of one machine are.
pub trait LogHome {
    /// Locks the journal of `key` for this process, until the token is
    /// dropped. BranchBusy when a lock is held. Also gives the device and the
    /// inode of the lock file, read from the handle that holds the lock; a home
    /// that cannot say it gives `None`, and then no lease gets a proof.
    fn lock(&self, key: &str) -> Result<Locked>;
    /// The journal of `key`. A journal that is not there is made. A journal
    /// of files waits before a disk sync as `gather` says, on `clock`.
    fn journal(&self, key: &str, gather: Gather, clock: Arc<dyn JournalClock>) -> Result<Arc<dyn Journal>>;
    /// Gives the journal of `key` another name, so that the next call of
    /// [`LogHome::journal`] makes a new one. Says where the old one is. The
    /// caller has dropped its handle.
    fn set_aside(&self, key: &str) -> Result<String>;
    /// The ids of this host (the machine and the running kernel). Nothing
    /// that the home gives leaves the process.
    fn ids(&self) -> HostIds;
}

/// The journals in a directory of this machine.
pub struct DirHome {
    dir: PathBuf,
    ids: HostIds,
    sync: FileSync,
}

impl DirHome {
    /// The journals in `dir`, with the ids that the system gives.
    pub fn new(dir: &Path) -> DirHome {
        Self::with_ids(dir, HostIds::system())
    }

    /// The journals in `dir`, with the given ids (a test, or a caller that has
    /// its own source of the machine id).
    pub fn with_ids(dir: &Path, ids: HostIds) -> DirHome {
        DirHome {
            dir: dir.to_path_buf(),
            ids,
            sync: FileSync::Full,
        }
    }

    /// The same journals, with the sync `sync` of their files (default
    /// `FileSync::Full`; `FileSync::Skip` only for a test in a temporary
    /// folder).
    pub fn with_sync(mut self, sync: FileSync) -> DirHome {
        self.sync = sync;
        self
    }

    /// The directory of the journal of `branch`. It is not made by this call.
    pub fn journal_path(&self, branch: &str) -> Result<PathBuf> {
        Ok(self.dir.join(format!("{}.journal", key_of(branch)?)))
    }
}

impl LogHome for DirHome {
    fn lock(&self, key: &str) -> Result<Locked> {
        fs::create_dir_all(&self.dir)?;
        let lock = File::create(self.dir.join(format!("{key}.lock")))?;
        match storage::try_lock_brief(&lock) {
            Ok(()) => {
                // From the handle that holds the flock, not from the path.
                let file = lock.metadata()?;
                Ok((Box::new(lock), Some((file.dev(), file.ino()))))
            }
            Err(TryLockError::WouldBlock) => Err(Error::BranchBusy),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }

    fn journal(&self, key: &str, gather: Gather, clock: Arc<dyn JournalClock>) -> Result<Arc<dyn Journal>> {
        let dir = self.dir.join(format!("{key}.journal"));
        Ok(Arc::new(FileJournal::open_tuned(&dir, self.sync, gather, clock)?))
    }

    fn set_aside(&self, key: &str) -> Result<String> {
        let dir = self.dir.join(format!("{key}.journal"));
        let to = put_aside(&self.dir, key, &dir, self.sync)?;
        Ok(to.to_string_lossy().into_owned())
    }

    fn ids(&self) -> HostIds {
        self.ids.clone()
    }
}

/// What an open that waits says: it is held by another writer.
#[derive(Clone, Debug)]
pub struct WaitInfo {
    pub branch: String,
    /// The writer that has the branch.
    pub holder: WriterId,
    /// The time that the open has waited.
    pub waited: Duration,
    /// The most time that it waits.
    pub most: Duration,
}

/// Gets the progress of an open that waits.
pub type OnWait = Arc<dyn Fn(WaitInfo) + Send + Sync>;

/// Gets the branch and the writer that a forced open took the branch from.
pub type OnForce = Arc<dyn Fn(&str, WriterId) + Send + Sync>;

/// Gets the branch, the writer that the open took the branch from, and why
/// that writer counts as dead (not called for a branch with no lease, and not
/// with `force_takeover`).
pub type OnDead = Arc<dyn Fn(&str, WriterId, Verdict) + Send + Sync>;

/// What one call of [`BranchLog::open_with`] does, more than [`BranchLog::open`].
#[derive(Clone, Default)]
pub struct OpenOptions {
    /// Takes the branch with no wait. The old writer gets `LeaseLost`, and
    /// loses the data that no commit has. No value of the store changes.
    pub force_takeover: bool,
    /// Gets the progress of a wait, after each look at the branch.
    pub on_wait: Option<OnWait>,
    /// Gets the old holder, when `force_takeover` takes a branch that had a
    /// lease (not when the branch had none).
    pub on_force: Option<OnForce>,
    /// Gets the old holder when the lease proves that it is dead (the open
    /// then takes the branch with no wait for `expire`).
    pub on_dead: Option<OnDead>,
    /// The id of the store. With none, no lease has a proof, and a lease that
    /// is there is waited for as an unknown one.
    pub store_id: Option<[u8; 16]>,
}

/// The journal of a branch.
pub struct BranchLog {
    /// Held while the journal is open.
    _lock: Arc<dyn Any + Send + Sync>,
    journal: Arc<dyn Journal>,
    id: u128,
    writers: Vec<u128>,
    aside: Option<PathBuf>,
    /// The records below are in a commit. Changed only by `commit`; an atomic,
    /// so that a commit and the appends of other threads need no common lock.
    covered: AtomicU64,
    /// The clock of the store that opened the branch.
    clock: Arc<dyn Clock>,
}

struct Found {
    journal: Arc<dyn Journal>,
    id: Option<u128>,
    writers: Vec<u128>,
    /// There is a record of the caller.
    records: bool,
}

fn read(journal: Arc<dyn Journal>) -> Result<Found> {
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

/// The clock of a store as the clock of the wait of a journal.
struct JournalTime(Arc<dyn Clock>);

impl JournalClock for JournalTime {
    fn now(&self) -> Duration {
        self.0.now()
    }

    fn wait(&self) -> Box<dyn JournalWait + '_> {
        Box::new(ScopedWait(SliceScope::new(&*self.0)))
    }
}

/// One wait of a journal in slices of the clock of the store.
struct ScopedWait<'a>(SliceScope<'a>);

impl JournalWait for ScopedWait<'_> {
    fn slice(&self, left: Duration) -> Duration {
        self.0.slice(left)
    }
}

impl BranchLog {
    /// Opens a branch for writing, with the journal of this machine in the
    /// directory `local`. The caller then replays.
    pub fn open(store: &Store, branch: &str, local: &Path) -> Result<(Writer, BranchLog)> {
        Self::open_with(store, branch, &DirHome::new(local), &OpenOptions::default())
    }

    /// Opens a branch for writing, with the journal in `home`.
    pub fn open_with(
        store: &Store,
        branch: &str,
        home: &dyn LogHome,
        opts: &OpenOptions,
    ) -> Result<(Writer, BranchLog)> {
        let key = key_of(branch)?;
        let (lock, file) = home.lock(&key)?;
        let lock: Arc<dyn Any + Send + Sync> = lock.into();
        // The lock is held. A lease that has the same kernel and the same lock
        // file as this open is the lease of a dead writer (`Writer::open_branch_with`).
        let alive = alive_of(home, file, opts.store_id, branch);
        let clock: Arc<dyn JournalClock> = Arc::new(JournalTime(store.clock.clone()));
        let journal = || home.journal(&key, store.t.journal_gather, clock.clone());
        let first = read(journal()?)?;
        let on_wait = |holder, waited, most| {
            if let Some(f) = &opts.on_wait {
                f(WaitInfo {
                    branch: branch.to_string(),
                    holder,
                    waited,
                    most,
                });
            }
        };
        let on_force = |holder| {
            if let Some(f) = &opts.on_force {
                f(branch, holder);
            }
        };
        let on_dead = |holder, verdict| {
            if let Some(f) = &opts.on_dead {
                f(branch, holder, verdict);
            }
        };
        let take = Take {
            alive: alive.as_ref(),
            force: opts.force_takeover,
            on_wait: &on_wait,
            on_force: &on_force,
            on_dead: &on_dead,
        };
        let mut open: Option<Found> = Some(first);
        let mut aside = None;
        let mut id = 0;
        let mut writer = Writer::open_branch_with(
            store,
            branch,
            &mut |last, new| {
                let mut f = match open.take() {
                    Some(f) => f,
                    None => read(journal()?)?,
                };
                // Nobody wrote the branch before, or this journal was there.
                let fits = match last.0 {
                    0 => !f.records,
                    last => f.writers.contains(&last),
                };
                if !fits {
                    if f.records {
                        drop(f);
                        aside = Some(PathBuf::from(home.set_aside(&key)?));
                        f = read(journal()?)?;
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
        // The writer keeps the lock too: a live lease must keep its flock.
        writer.keep_lock(lock.clone());
        let f = open.ok_or_else(|| bad("the branch was opened with no journal"))?;
        let covered = match writer.head().and_then(|h| h.cover) {
            Some((of, lsn)) if of == id => Lsn(lsn),
            _ => Lsn(0),
        };
        // The head can have reached durable storage just before a power
        // loss discarded dirty pages from the covered journal. Its cover
        // belongs to this journal ID only. Repair before handing out LSNs,
        // also when the next mount does not request checkpoints.
        if covered.0 != 0 {
            f.journal.retire_covered(covered, &note(id, &f.writers), true)?;
        }
        let log = BranchLog {
            _lock: lock,
            journal: f.journal,
            id,
            writers: f.writers,
            aside,
            covered: AtomicU64::new(covered.0),
            clock: Arc::clone(&store.clock),
        };
        Ok((writer, log))
    }

    /// Ends the leases of `branches` whose writers are dead, with the rule of
    /// the open (`Take`): a lease of the same kernel and lock file, and a lease
    /// of a restarted machine after one watch of one renew and one poll for all
    /// of them. Any other lease counts as live and stays: it gives false, with
    /// no wait for `expire` (the collector ends it after that time).
    ///
    /// True for each branch that has no lease after the call: it had none (no
    /// lock is taken and no lock file is made), it is not there, or its lease
    /// ended. For a branch with a lease, the call takes the journal lock as an
    /// open does (a live process of this kernel that holds it gives false), and
    /// keeps all locks until the leases are ended. The caller has no writer of
    /// these branches.
    pub fn end_dead_leases(
        store: &Store,
        branches: &[&str],
        home: &dyn LogHome,
        store_id: Option<[u8; 16]>,
        on_wait: Option<OnWait>,
    ) -> Result<Vec<bool>> {
        Self::end_leases(store, branches, home, store_id, on_wait, true)
    }

    /// [`BranchLog::end_dead_leases`] with row 1 only, the rule of the
    /// collector: a lease of a restarted machine (row 2) stays, with no watch,
    /// and the collector ends it after `expire`. A live writer of a clone that
    /// does not renew in the watch (the target of `rehash`, `seed`) keeps its
    /// lease. `slicefs gc` uses it.
    pub fn end_dead_leases_now(store: &Store, branches: &[&str], home: &dyn LogHome, store_id: Option<[u8; 16]>) -> Result<Vec<bool>> {
        Self::end_leases(store, branches, home, store_id, None, false)
    }

    fn end_leases(
        store: &Store,
        branches: &[&str],
        home: &dyn LogHome,
        store_id: Option<[u8; 16]>,
        on_wait: Option<OnWait>,
        watch: bool,
    ) -> Result<Vec<bool>> {
        struct Pending {
            at: usize,
            branch: String,
            key: String,
            version: storage::Version,
            lease: crate::record::Lease,
            alive: Option<Alive>,
        }
        let mut out = vec![false; branches.len()];
        let mut locks = Vec::new();
        let mut pending = Vec::new();
        for (at, branch) in branches.iter().enumerate() {
            let key = key_of(branch)?;
            let (lease, version) = match store.get_branch(&key)? {
                Some((Some(b), version)) => match b.lease {
                    Some(lease) => (lease, version),
                    None => {
                        out[at] = true;
                        continue;
                    }
                },
                // Not there, or deleted: nothing to end.
                _ => {
                    out[at] = true;
                    continue;
                }
            };
            match home.lock(&key) {
                Ok((token, file)) => {
                    locks.push(token);
                    let alive = alive_of(home, file, store_id, branch);
                    pending.push(Pending { at, branch: (*branch).to_string(), key, version, lease, alive });
                }
                // A live process of this kernel holds it.
                Err(Error::BranchBusy) => {}
                Err(e) => return Err(e),
            }
        }
        let items: Vec<Item> = pending
            .iter()
            .map(|p| Item { key: &p.key, version: &p.version, lease: &p.lease, alive: p.alive.as_ref() })
            .collect();
        let progress = |n: usize, waited: Duration, most: Duration| {
            if let Some(f) = &on_wait {
                f(WaitInfo { branch: pending[n].branch.clone(), holder: pending[n].lease.id, waited, most });
            }
        };
        let ended = end_dead(store, &items, &progress, watch)?;
        for (p, done) in pending.iter().zip(ended) {
            out[p.at] = done;
        }
        drop(locks);
        Ok(out)
    }

    /// The clock of the store that opened the branch (for a store that was
    /// opened through an `App`, the clock of the `App`). The write log times
    /// its locks on it (`lock-stats`).
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.clock)
    }

    /// Where the records are that must not go onto the branch, when another
    /// machine had it in between.
    pub fn set_aside(&self) -> Option<&Path> {
        self.aside.as_deref()
    }

    /// Gives the records that no commit has, in order.
    pub fn replay(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        let mut failed = None;
        self.journal.read(Lsn(self.covered.load(Ordering::SeqCst)), &mut |l, rec| {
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

    /// Allow an exact cut to retire the current local file after publication.
    pub fn enable_checkpoints(&self) {
        self.journal.enable_checkpoints();
    }

    pub fn checkpoint_due(&self) -> bool {
        self.journal.checkpoint_due()
    }

    /// A cut with even one post-cut record must sync before publication.
    pub fn checkpoint_covers(&self, last: Option<Lsn>) -> bool {
        last.and_then(|l| l.0.checked_add(1)).is_some_and(|end| self.journal.checkpoint_covers(Lsn(end)))
    }

    /// Adds a record.
    pub fn append(&self, rec: &[u8]) -> Result<Lsn> {
        self.append_record(&BranchRecord::new(&[], rec))
    }

    /// Append a preframed user record without allocating another payload.
    pub fn append_record(&self, record: &BranchRecord) -> Result<Lsn> {
        Ok(self.journal.append(&record.0)?)
    }

    /// After Ok all records before it are durable on the local disk.
    pub fn sync(&self) -> Result<()> {
        Ok(self.journal.sync()?)
    }

    /// Commits to the branch. The commit has all that the records up to `last`
    /// say, and they are not replayed any more. A branch with a journal is
    /// committed only with this.
    pub fn commit(
        &self,
        w: &Writer,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        last: Option<Lsn>,
    ) -> Result<Commit> {
        self.commit_with(w, root, kind, note, last, None)
    }

    /// [`BranchLog::commit`] with a snapshot metadata object (the end of a
    /// seed, D-16): see [`Writer::commit_with_snapshot`].
    pub fn commit_with_snapshot(
        &self,
        w: &Writer,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        last: Option<Lsn>,
        refs: &dyn crate::Refs,
    ) -> Result<Commit> {
        self.commit_with(w, root, kind, note, last, Some(refs))
    }

    fn commit_with(
        &self,
        w: &Writer,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        last: Option<Lsn>,
        refs: Option<&dyn crate::Refs>,
    ) -> Result<Commit> {
        let before = self.covered.load(Ordering::SeqCst);
        let upto = last.map_or(Lsn(before), |l| Lsn(l.0 + 1));
        let c = w.commit_with(root, kind, note, Some((self.id, upto.0)), refs)?;
        self.covered.store(upto.0, Ordering::SeqCst);
        // The commit is there, so an error here loses nothing: the records
        // stay a little longer.
        // Recheck the end under the journal lock. A suffix that arrived
        // during publication must remain available for replay.
        if !self.journal.retire_covered(upto, &self::note(self.id, &self.writers), false)?
            && self.keep_note().is_ok()
        {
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

/// The proof of a writer that holds the lock of `home` on the file with the id
/// `file`. The one place where it is made, for the open and for the end of a
/// dead lease.
fn alive_of(home: &dyn LogHome, file: Option<(u64, u64)>, store_id: Option<[u8; 16]>, branch: &str) -> Option<Alive> {
    Alive::of(&home.ids(), file, store_id, branch)
}

/// Gives the journal another name.
fn put_aside(local: &Path, key: &str, dir: &Path, sync: FileSync) -> Result<PathBuf> {
    for n in 1u32.. {
        let to = local.join(format!("{key}.aside-{n}"));
        if !to.exists() {
            fs::rename(dir, &to)?;
            sync.all(&File::open(local)?)?;
            return Ok(to);
        }
    }
    Err(bad("too many journals were set aside"))
}

/// Reads the records of a journal that was set aside.
pub fn read_aside(dir: &Path, f: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    read_records(dir, 0, f)
}

/// Reads the records of the caller in the journal directory `dir` from the
/// position `from` on, with the journal not open (a journal that was set aside,
/// or the journal of a branch that this process does not write, to see what a
/// mount would replay). Io when a process has the journal.
pub fn read_records(dir: &Path, from: u64, f: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut failed = None;
    FileJournal::open(dir)?.read(Lsn(from), &mut |_, rec| {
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

#[cfg(test)]
mod branch_record_tests {
    use super::*;

    #[test]
    fn queued_records_match_original_branch_bytes() {
        for payload in [vec![], vec![0, 255], vec![42; 128 << 10]] {
            let record = BranchRecord::new(&[0x10], &payload);
            assert_eq!(record.0, [&[RECORD, 0x10][..], &payload[..]].concat());
            assert_eq!(record.payload(), [&[0x10][..], &payload[..]].concat());
            let raw = BranchRecord::new(&[], &payload);
            assert_eq!(raw.0, [&[RECORD][..], &payload[..]].concat());
        }
    }
}
