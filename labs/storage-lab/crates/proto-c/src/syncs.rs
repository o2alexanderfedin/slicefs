//! The syncs of all sessions of a host.
//!
//! A failed sync of one session loses the unsaved bytes of every session, and
//! only its caller sees the error. So each Writer has a mark that the others
//! read, with one word for each space:
//!
//! 1. Before a sync the word says "a sync runs".
//! 2. The sync runs.
//! 3. The word says "no sync runs", and it counts a failed sync.
//!
//! After a sync with Ok a session reads the marks of the others. A failed sync
//! can harm what this sync saved only when it ran before this sync ended. Then
//! its word is there by now:
//!
//! | The word of another session | This call |
//! |---|---|
//! | counts more failed syncs than at the start of this session | Io, open again |
//! | "a sync runs", and its owner is dead | Io, open again: it can have failed |
//! | "a sync runs" | waits until that sync ends |
//! | else | Ok |
//!
//! Nobody holds a lock while a sync runs. When a sync of another session
//! hangs, a call of this one gives Transient after [`WAIT`], and the session
//! can go on. An open does not wait. It goes on with `Sure::No`, and then
//! nothing that it made durable may be trusted in place of something older.
//!
//! The marks need no sync. A power loss ends all sessions, and an open trusts
//! only what is proven.

use crate::lower::unchanged;
use lab_facade::{ErrorKind, Mark, MarkState, Result, StoreError, World};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The word of a space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Blob = 0,
    Ref = 1,
    Log = 2,
}

/// What an Ok of a sync is worth.
#[must_use]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sure {
    /// All that was written before is durable.
    Yes,
    /// Only in an open: a sync of another session runs and can have lost it.
    No,
}

/// The longest wait for a sync of another session.
const WAIT: Duration = Duration::from_secs(10);

/// The `op` of the error after a failed sync of another session.
pub const OTHER_SYNC: &str = "sync of another session";

/// A word: the number of the last sync in the upper half, then the count of
/// the failed ones, then one bit: a sync runs.
#[derive(Clone, Copy, Default)]
struct Word(u64);

impl Word {
    fn start(self) -> Word {
        Word(self.0.wrapping_add(1 << 32) | 1)
    }

    fn end(self, failed: bool) -> Word {
        Word((self.0 & !1) + (u64::from(failed) << 1))
    }

    fn runs(self) -> bool {
        self.0 & 1 == 1
    }

    fn number(self) -> u64 {
        self.0 >> 32
    }

    fn failed(self) -> u64 {
        (self.0 & 0xffff_ffff) >> 1
    }
}

pub struct Syncs {
    world: Arc<dyn World>,
    mark: Box<dyn Mark>,
    /// The words of this session. A session has one sync of a space at a time.
    own: [Mutex<Word>; 3],
    /// The marks that were there before this session wrote anything.
    before: HashMap<String, MarkState>,
    opened: AtomicBool,
    wait: Duration,
}

impl Syncs {
    pub fn new(world: &Arc<dyn World>) -> Result<Self> {
        let mark = world.marks().make()?;
        let all = world.marks().all()?;
        Ok(Syncs {
            world: world.clone(),
            mark,
            own: Default::default(),
            before: all.into_iter().map(|m| (m.id.clone(), m)).collect(),
            opened: AtomicBool::new(false),
            wait: WAIT,
        })
    }

    /// From now on a sync is sure or gives an error.
    pub fn opened(&self) {
        self.opened.store(true, Ordering::SeqCst);
    }

    /// Runs a sync. Transient and TimedOut say that it changed nothing.
    pub fn run(&self, slot: Slot, sync: impl FnOnce() -> Result<()>) -> Result<Sure> {
        {
            let mut own = self.own[slot as usize].lock().unwrap();
            *own = own.start();
            self.mark.set(slot as usize, own.0)?;
            let r = sync();
            let failed = matches!(&r, Err(e) if !unchanged(e.kind));
            *own = own.end(failed);
            // When this fails, the others see a sync that runs, and later one
            // with a dead owner. That is safe.
            let _ = self.mark.set(slot as usize, own.0);
            r?;
        }
        self.look(slot)
    }

    /// Looks at the syncs of the others, after a sync with Ok.
    fn look(&self, slot: Slot) -> Result<Sure> {
        let start = Instant::now();
        // The syncs that ran at the first look. A later one harms nothing.
        let mut runs: Option<HashSet<(String, u64)>> = None;
        loop {
            let mut now = HashSet::new();
            for m in self.world.marks().all()? {
                let before = self.before.get(&m.id);
                // An owner that was dead at the start made no sync since then.
                if m.id == self.mark.id() || before.is_some_and(|b| !b.alive) {
                    continue;
                }
                let word = |m: &MarkState| Word(m.words[slot as usize]);
                let w = word(&m);
                if w.failed() > before.map_or(0, |b| word(b).failed()) || (w.runs() && !m.alive) {
                    return Err(StoreError::with(
                        ErrorKind::Io,
                        OTHER_SYNC,
                        "it failed; open again",
                    ));
                }
                if w.runs() {
                    now.insert((m.id, w.number()));
                }
            }
            if let Some(first) = &runs {
                now.retain(|r| first.contains(r));
            }
            if now.is_empty() {
                return Ok(Sure::Yes);
            }
            if !self.opened.load(Ordering::SeqCst) {
                return Ok(Sure::No);
            }
            if start.elapsed() > self.wait {
                return Err(StoreError::with(
                    ErrorKind::Transient,
                    OTHER_SYNC,
                    "it does not end",
                ));
            }
            runs = Some(now);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Syncs {
    fn drop(&mut self) {
        // A mark that says something stays, as the one of a killed process.
        let clean = |w: &Mutex<Word>| w.lock().is_ok_and(|w| !w.runs() && w.failed() == 0);
        if self.own.iter().all(clean) {
            let _ = self.mark.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::{CrashModel, WorldSpec};

    fn world() -> Arc<dyn World> {
        let spec = WorldSpec {
            model: CrashModel::DirtyWindow,
            payload_on_disk: false,
            seed: 1,
        };
        lab_world::FaultWorld::new(spec, None, None)
    }

    fn open(w: &Arc<dyn World>) -> Syncs {
        let s = Syncs::new(w).unwrap();
        s.opened();
        s
    }

    fn bad() -> Result<()> {
        Err(StoreError::new(ErrorKind::Io, "sync"))
    }

    /// A sync that hangs stops nobody for ever, and nobody gets an Ok.
    #[test]
    fn a_sync_that_hangs() {
        let w = world();
        let old = open(&w);
        let mut new = open(&w);
        new.wait = Duration::from_millis(20);
        let in_open = Syncs::new(&w).unwrap();
        let r = old.run(Slot::Log, || {
            let start = Instant::now();
            let e = new.run(Slot::Log, || Ok(())).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Transient);
            assert!(start.elapsed() < Duration::from_secs(1));
            // Another space is free, and an open does not wait.
            assert_eq!(new.run(Slot::Blob, || Ok(())).unwrap(), Sure::Yes);
            assert_eq!(in_open.run(Slot::Log, || Ok(())).unwrap(), Sure::No);
            Ok(())
        });
        assert_eq!(r.unwrap(), Sure::Yes);
        assert_eq!(new.run(Slot::Log, || Ok(())).unwrap(), Sure::Yes);
        assert_eq!(in_open.run(Slot::Log, || Ok(())).unwrap(), Sure::Yes);
    }

    /// A failed sync of before the start harms nothing. A later one does, also
    /// when its session is gone, and only in its space.
    #[test]
    fn only_later_failures_count() {
        let w = world();
        let old = open(&w);
        old.run(Slot::Blob, bad).unwrap_err();
        let new = open(&w);
        assert_eq!(new.run(Slot::Blob, || Ok(())).unwrap(), Sure::Yes);
        let unchanged = || Err(StoreError::new(ErrorKind::Transient, "sync"));
        old.run(Slot::Blob, unchanged).unwrap_err();
        assert_eq!(new.run(Slot::Blob, || Ok(())).unwrap(), Sure::Yes);
        old.run(Slot::Blob, bad).unwrap_err();
        drop(old);
        let e = new.run(Slot::Blob, || Ok(())).unwrap_err();
        assert_eq!((e.kind, e.op), (ErrorKind::Io, OTHER_SYNC));
        assert_eq!(new.run(Slot::Ref, || Ok(())).unwrap(), Sure::Yes);
    }

    /// A sync that the other starts after this one ended can still run.
    #[test]
    fn a_new_sync_of_the_other_does_not_hold_this_one() {
        let w = world();
        let old = open(&w);
        let mut new = open(&w);
        new.wait = Duration::from_millis(500);
        let (runs, done) = (AtomicBool::new(false), AtomicBool::new(false));
        let until = |f: &AtomicBool| {
            let start = Instant::now();
            while !f.load(Ordering::SeqCst) && start.elapsed() < 4 * WAIT {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        std::thread::scope(|sc| {
            sc.spawn(|| {
                let first = || {
                    runs.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    Ok(())
                };
                assert_eq!(old.run(Slot::Log, first).unwrap(), Sure::Yes);
                let second = || {
                    until(&done);
                    Ok(())
                };
                assert_eq!(old.run(Slot::Log, second).unwrap(), Sure::Yes);
            });
            until(&runs);
            let got = new.run(Slot::Log, || Ok(()));
            done.store(true, Ordering::SeqCst);
            assert_eq!(got.unwrap(), Sure::Yes);
        });
    }
}
