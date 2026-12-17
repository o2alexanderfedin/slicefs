//! The memory pressure policy of an `App` (IO doc 9.5, 9.5a; spike #685).
//!
//! [`Governor`] keeps the pressure level and calls [`Relieve::relieve`] on
//! each registered cache when the level changes:
//!
//! - `Critical` acts at once (9.5a rule 4: no debounce for real pressure).
//! - `Warning` acts when it has lasted [`WARNING_DEBOUNCE`] (1 s) on the
//!   injected `Clock`, so one noisy sample does not shrink the caches. A
//!   later [`Governor::signal`] or [`Governor::tick`] applies it.
//! - `Normal` puts the normal caps back at once. (9.5a rule 3 asks for a
//!   slow growth in steps; the spike does not do that.)
//!
//! The real sources (Linux PSI and cgroup `memory.events`, the macOS memory
//! pressure dispatch source) are not wired: [`pools::PressureSource`] is the
//! seam, and [`Governor::pump`] takes one level from a source. No thread of
//! the mount calls it yet.
//!
//! The caches that `App` registers: the decoded-chunk cache of spike #685
//! (when it is on) and the per-reader decoded-chunk slots. Other holders that
//! keep objects only as a cache and do not register yet: the node cache of
//! each `FileReader` (16 nodes) and its cursor path, the `readers` map of the
//! file system with the seed reader of each inode (at most 64 inodes), the
//! prolly `NodeCache` of the metadata trees, and the idle buffers and zstd
//! contexts of the pools (they have `Shrink`, which nothing calls yet).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pools::{Pressure, PressureSource, Relief, Relieve};
use storage_engine::Clock;

/// How long a `Warning` must last before the caches shrink.
pub const WARNING_DEBOUNCE: Duration = Duration::from_secs(1);

/// What one cache gave back for one level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub name: &'static str,
    pub level: Pressure,
    pub relief: Relief,
    /// The real time of the call.
    pub took: Duration,
}

struct State {
    /// The level that the caches have now.
    applied: Pressure,
    /// A `Warning` that waits for its debounce: the clock time of its start.
    warning_since: Option<Duration>,
}

/// The pressure policy: the level and the registered caches.
pub struct Governor {
    clock: Arc<dyn Clock>,
    targets: Mutex<Vec<Arc<dyn Relieve>>>,
    state: Mutex<State>,
    events: Mutex<Vec<Event>>,
}

impl Governor {
    pub fn new(clock: Arc<dyn Clock>) -> Governor {
        Governor {
            clock,
            targets: Mutex::new(Vec::new()),
            state: Mutex::new(State { applied: Pressure::Normal, warning_since: None }),
            events: Mutex::new(Vec::new()),
        }
    }

    /// Adds a cache that gives memory back on pressure.
    pub fn register(&self, t: Arc<dyn Relieve>) {
        self.targets.lock().unwrap_or_else(|e| e.into_inner()).push(t);
    }

    /// The level that the caches have now.
    pub fn level(&self) -> Pressure {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).applied
    }

    /// A new level from a source. Returns what the caches gave back.
    pub fn signal(&self, p: Pressure) -> Vec<Event> {
        let now = self.clock.now();
        let apply = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match p {
                Pressure::Warning if s.applied < Pressure::Warning => {
                    let since = *s.warning_since.get_or_insert(now);
                    if now.saturating_sub(since) >= WARNING_DEBOUNCE {
                        s.warning_since = None;
                        s.applied = p;
                        Some(p)
                    } else {
                        None
                    }
                }
                Pressure::Warning => None,
                _ => {
                    s.warning_since = None;
                    if s.applied == p {
                        None
                    } else {
                        s.applied = p;
                        Some(p)
                    }
                }
            }
        };
        match apply {
            Some(p) => self.apply(p),
            None => Vec::new(),
        }
    }

    /// Applies a `Warning` whose debounce has passed.
    pub fn tick(&self) -> Vec<Event> {
        let pending = self.state.lock().unwrap_or_else(|e| e.into_inner()).warning_since.is_some();
        if pending { self.signal(Pressure::Warning) } else { Vec::new() }
    }

    /// One step of a source: its next level, else a tick.
    pub fn pump(&self, src: &dyn PressureSource, timeout: Duration) -> Vec<Event> {
        match src.next(timeout) {
            Some(p) => self.signal(p),
            None => self.tick(),
        }
    }

    fn apply(&self, level: Pressure) -> Vec<Event> {
        let targets = self.targets.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let out: Vec<Event> = targets
            .iter()
            .map(|t| {
                let at = Instant::now();
                let relief = t.relieve(level);
                Event { name: t.name(), level, relief, took: at.elapsed() }
            })
            .collect();
        self.events.lock().unwrap_or_else(|e| e.into_inner()).extend(out.iter().cloned());
        out
    }

    /// All events so far.
    pub fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pools::ManualPressure;
    use std::sync::atomic::{AtomicU64, Ordering};
    use storage_engine::ManualClock;

    #[derive(Default)]
    struct Count(AtomicU64, Mutex<Vec<Pressure>>);
    impl Relieve for Count {
        fn name(&self) -> &'static str {
            "count"
        }
        fn relieve(&self, level: Pressure) -> Relief {
            self.0.fetch_add(1, Ordering::Relaxed);
            self.1.lock().unwrap().push(level);
            Relief { bytes: 10, items: 1 }
        }
    }

    #[test]
    fn critical_acts_at_once_and_warning_after_its_debounce() {
        let clock = ManualClock::new();
        let g = Governor::new(clock.clone());
        let c = Arc::new(Count::default());
        g.register(c.clone());
        let src = ManualPressure::default();

        src.push(Pressure::Warning);
        assert!(g.pump(&src, Duration::ZERO).is_empty(), "a new warning waits");
        clock.advance(Duration::from_millis(500));
        assert!(g.pump(&src, Duration::ZERO).is_empty());
        clock.advance(Duration::from_millis(500));
        let ev = g.pump(&src, Duration::ZERO);
        assert_eq!(ev.len(), 1);
        assert_eq!((ev[0].name, ev[0].level, ev[0].relief), ("count", Pressure::Warning, Relief { bytes: 10, items: 1 }));
        assert_eq!(g.level(), Pressure::Warning);

        src.push(Pressure::Critical);
        assert_eq!(g.pump(&src, Duration::ZERO).len(), 1, "critical with no wait");
        src.push(Pressure::Critical);
        assert!(g.pump(&src, Duration::ZERO).is_empty(), "the same level again does nothing");
        src.push(Pressure::Normal);
        assert_eq!(g.pump(&src, Duration::ZERO).len(), 1);
        assert_eq!(*c.1.lock().unwrap(), vec![Pressure::Warning, Pressure::Critical, Pressure::Normal]);
        assert_eq!(g.events().len(), 3);

        // A warning that ends before its debounce does nothing.
        g.signal(Pressure::Warning);
        g.signal(Pressure::Normal);
        clock.advance(Duration::from_secs(5));
        assert!(g.tick().is_empty());
        assert_eq!(c.0.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn the_app_registers_its_caches_and_the_switch_picks_the_weak_cache() {
        use crate::app::{App, ChunkCacheKind};
        use crate::config::Config;
        let slot = App::builder(Config::default()).build().unwrap();
        assert!(slot.buffers().chunks().is_none(), "the slot is the default");
        let weak = App::builder(Config::default()).chunk_cache(ChunkCacheKind::Weak).build().unwrap();
        let cache = weak.buffers().chunks().cloned().expect("the weak cache");
        assert_eq!(cache.max_bytes(), storage_engine::DEFAULT_SLOT_BYTES);
        assert_eq!(weak.buffers().slots().cap_bytes(), 0, "the slots keep nothing beside it");
        let ev = weak.governor().signal(Pressure::Critical);
        let names: Vec<_> = ev.iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["decoded chunks", "decoded-chunk slots"]);
        assert_eq!(cache.stats().cap_bytes, 0);
        weak.governor().signal(Pressure::Normal);
        assert_eq!(cache.stats().cap_bytes, storage_engine::DEFAULT_SLOT_BYTES as u64);
        let off = App::builder(Config::builder().pools(false).build().unwrap()).chunk_cache(ChunkCacheKind::Weak).build().unwrap();
        assert!(off.buffers().chunks().is_none(), "pools = off keeps no cache");
        assert_eq!(ChunkCacheKind::parse("weak"), Ok(ChunkCacheKind::Weak));
        assert!(ChunkCacheKind::parse("x").is_err());
    }
}
