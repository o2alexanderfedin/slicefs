//! Per-mount group commit for checkpointing file fsyncs.
//! Admission follows file flush. Never hold the batch mutex while taking
//! the head or gate, doing IO or waiting for a published result.
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Batches {
    writers: AtomicU64,
    state: Mutex<State>,
    arrived: Condvar,
}

#[derive(Default)]
struct State {
    open: Option<Arc<Outcome>>,
    ready: u64,
    mean: Option<Duration>,
}

#[derive(Default)]
pub(crate) struct Outcome {
    result: Mutex<Option<bool>>,
    done: Condvar,
}

impl Outcome {
    pub(crate) fn wait(&self) -> bool {
        let result = self.result.lock().unwrap();
        self.done.wait_while(result, |r| r.is_none()).unwrap().unwrap()
    }
}

pub(crate) struct Leader<'a> {
    batches: &'a Batches,
    outcome: Arc<Outcome>,
    sealed: bool,
    success: bool,
}

fn bit(ino: u64) -> u64 {
    1 << (ino % 64)
}

fn budget(mean: Option<Duration>) -> Duration {
    // Same cost fraction as journal gather. Checkpoints include several
    // fences. Bound the extra delay even after a very slow publication.
    (mean.unwrap_or(Duration::from_millis(16)) / 8).min(Duration::from_millis(16))
}

impl Batches {
    /// Approximate distinct files only as a scheduling hint. A collision
    /// can shorten the wait but cannot change membership or coverage.
    pub(crate) fn writing(&self, ino: u64) {
        self.writers.fetch_or(bit(ino), Ordering::Relaxed);
    }

    pub(crate) fn join(&self, ino: u64) -> Result<Leader<'_>, Arc<Outcome>> {
        let mut s = self.state.lock().unwrap();
        s.ready |= bit(ino);
        if let Some(open) = &s.open {
            self.arrived.notify_one();
            return Err(open.clone());
        }
        let outcome = Arc::new(Outcome::default());
        s.open = Some(outcome.clone());
        Ok(Leader { batches: self, outcome, sealed: false, success: false })
    }
}

impl Leader<'_> {
    pub(crate) fn gather(&self, clock: &dyn storage_engine::Clock) {
        let b = self.batches;
        let writers = b.writers.load(Ordering::Relaxed);
        if writers.count_ones() < 2 {
            return;
        }
        let scope = storage_engine::SliceScope::new(clock);
        let mut s = b.state.lock().unwrap();
        let end = clock.now().saturating_add(budget(s.mean));
        while writers & !s.ready != 0 {
            let left = end.saturating_sub(clock.now());
            if left.is_zero() {
                break;
            }
            s = b.arrived.wait_timeout(s, scope.slice(left)).unwrap().0;
        }
    }

    /// Under the exclusive gate, before the cut. A later flush must
    /// obtain its own fence, even while this publication is in flight.
    pub(crate) fn seal(&mut self) {
        let mut s = self.batches.state.lock().unwrap();
        self.batches.writers.store(0, Ordering::Relaxed);
        s.open = None;
        s.ready = 0;
        self.sealed = true;
    }

    pub(crate) fn complete(mut self, cost: Duration) {
        assert!(self.sealed);
        let mut s = self.batches.state.lock().unwrap();
        s.mean = Some(s.mean.map_or(cost, |old| old - old / 4 + cost / 4));
        self.success = true;
    }
}

impl Drop for Leader<'_> {
    fn drop(&mut self) {
        // Early return or unwind fails every waiter in this batch.
        if !self.sealed {
            self.seal();
        }
        *self.outcome.result.lock().unwrap() = Some(self.success);
        self.outcome.done.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_join_cannot_inherit_an_earlier_success() {
        let b = Batches::default();
        let mut first = b.join(1).ok().unwrap();
        let shared = b.join(2).err().unwrap();
        first.seal();
        let late = b.join(1).ok().unwrap();
        let other = b.join(65).err().unwrap();
        first.complete(Duration::from_millis(80));
        assert!(shared.wait());
        drop(late);
        assert!(!other.wait());
        assert!(b.join(3).is_ok());
    }

    #[test]
    fn sealed_failure_wakes_all_and_does_not_clear_next_batch() {
        let b = Batches::default();
        let mut leader = b.join(1).ok().unwrap();
        let a = b.join(2).err().unwrap();
        let c = b.join(3).err().unwrap();
        leader.seal();
        let mut next = b.join(4).ok().unwrap();
        drop(leader);
        assert!(!a.wait() && !c.wait());
        let follower = b.join(5).err().unwrap();
        next.seal();
        next.complete(Duration::from_secs(1));
        assert!(follower.wait());
        assert_eq!(budget(b.state.lock().unwrap().mean), Duration::from_millis(16));
        assert_eq!(budget(Some(Duration::from_millis(8))), Duration::from_millis(1));
    }
}
