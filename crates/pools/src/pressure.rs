//! The memory pressure port (IO doc 9.5, 9.7; spike #685).
//!
//! - [`Pressure`]: the level, `Normal`, `Warning` or `Critical`.
//! - [`PressureSource`]: where the levels come from. The real sources (Linux
//!   PSI and cgroup `memory.events`, the macOS
//!   `DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` source) are not wired yet: this is
//!   the seam for them. [`ManualPressure`] is the fake source of the tests.
//! - [`Relieve`]: a cache that gives memory back on pressure. The governor
//!   (`slicefs::pressure::Governor`) calls each registered one.
//!
//! A holder that keeps an object only as a cache (not for a request in
//! flight) registers here and lets go on pressure.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

/// A memory pressure level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Pressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

/// What one [`Relieve::relieve`] call gave back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Relief {
    /// The bytes that the cache stopped holding. Memory goes back to the
    /// system only for objects that no other holder keeps.
    pub bytes: u64,
    /// The objects that the cache stopped holding.
    pub items: u64,
}

impl fmt::Display for Relief {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bytes={} items={}", self.bytes, self.items)
    }
}

/// A cache that gives memory back when the pressure level changes.
pub trait Relieve: Send + Sync {
    /// The name, for a log line.
    fn name(&self) -> &'static str;
    /// Sets the cap of the cache for `level` and frees what is over it.
    /// `Normal` puts the normal cap back and frees nothing. No request
    /// waits for it: it frees only what the cache alone holds.
    fn relieve(&self, level: Pressure) -> Relief;
}

/// The source of the pressure levels.
pub trait PressureSource: Send + Sync {
    /// The next level change, or `None` when none came in `timeout`.
    fn next(&self, timeout: Duration) -> Option<Pressure>;
}

/// No source: the caps are the only bound (IO doc 9.5, rule 1).
#[derive(Debug, Default)]
pub struct NoPressure;

impl PressureSource for NoPressure {
    fn next(&self, _timeout: Duration) -> Option<Pressure> {
        None
    }
}

/// The fake source of the tests: [`ManualPressure::push`] queues a level,
/// [`PressureSource::next`] takes it and never blocks.
#[derive(Debug, Default)]
pub struct ManualPressure {
    queue: Mutex<VecDeque<Pressure>>,
}

impl ManualPressure {
    pub fn push(&self, p: Pressure) {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).push_back(p);
    }
}

impl PressureSource for ManualPressure {
    fn next(&self, _timeout: Duration) -> Option<Pressure> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manual_source_gives_the_levels_in_order() {
        let s = ManualPressure::default();
        assert_eq!(s.next(Duration::ZERO), None);
        s.push(Pressure::Warning);
        s.push(Pressure::Critical);
        assert_eq!(s.next(Duration::ZERO), Some(Pressure::Warning));
        assert_eq!(s.next(Duration::ZERO), Some(Pressure::Critical));
        assert_eq!(NoPressure.next(Duration::ZERO), None);
        assert!(Pressure::Critical > Pressure::Warning && Pressure::Warning > Pressure::Normal);
    }
}
