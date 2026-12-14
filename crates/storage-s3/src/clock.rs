//! A [`Clock`] on a tokio runtime.
//!
//! An embedder that has a tokio runtime gives a [`TokioClock`] to the engine
//! (`AppBuilder::clock`). Then the waits of the engine are waits on the tokio
//! clock, and a test with `start_paused(true)` moves them with
//! `tokio::time::advance`.
//!
//! Two rules:
//! - `sleep` blocks the calling thread. Call it from a thread that is not a
//!   tokio worker. On a worker it panics, because it can stop the runtime.
//! - The runtime must run. A multi-thread runtime has its own workers. A
//!   `current_thread` runtime runs only inside `Runtime::block_on`: a sleeper
//!   wakes only while some thread is in `block_on` on that runtime.
//!
//! The runtime needs its time driver (`enable_time` or `enable_all`).

use std::sync::mpsc;
use std::time::Duration;
use storage_engine::Clock;
use tokio::runtime::Handle;
use tokio::time::Instant;

/// The tokio clock of one runtime, as the clock of the engine. `now` is the
/// tokio time since `new`.
pub struct TokioClock {
    handle: Handle,
    base: Instant,
}

impl TokioClock {
    /// A clock on the runtime of this handle. Its `now` starts at zero.
    pub fn new(handle: Handle) -> TokioClock {
        let base = {
            let _entered = handle.enter();
            Instant::now()
        };
        TokioClock { handle, base }
    }
}

impl Clock for TokioClock {
    fn now(&self) -> Duration {
        let _entered = self.handle.enter();
        Instant::now() - self.base
    }

    fn sleep(&self, d: Duration) {
        if Handle::try_current().is_ok() {
            panic!(
                "TokioClock::sleep was called on a tokio worker; \
                 call it from a thread that is not a tokio worker"
            );
        }
        // The deadline is fixed here, before the task exists: a late first
        // poll of the task does not move the time that it wakes.
        let deadline = {
            let _entered = self.handle.enter();
            Instant::now() + d
        };
        let (tx, rx) = mpsc::channel();
        self.handle.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            let _ = tx.send(());
        });
        // An error: the runtime is gone, and the task with it. No wait is left.
        let _ = rx.recv();
    }
}
