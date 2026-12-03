//! Holds: a held call parks its caller before it does anything.

use crate::{FaultWorld, State};
use lab_facade::{ErrorKind, Result, Space, StoreError};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::MutexGuard;
use std::time::Duration;

/// A parked caller waits at most this long, so a test that fails before it
/// lets go still ends.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(crate) struct Holds {
    on: BTreeSet<(Space, &'static str)>,
    parked: BTreeMap<(Space, &'static str), usize>,
}

impl Holds {
    pub fn parked(&self, space: Space, op: &'static str) -> usize {
        self.parked.get(&(space, op)).copied().unwrap_or(0)
    }
}

impl FaultWorld {
    /// Waits while the call is held. A caller of before a crash does not go
    /// on after it.
    pub(crate) fn park<'a>(
        &'a self,
        mut s: MutexGuard<'a, State>,
        space: Space,
        op: &'static str,
    ) -> Result<MutexGuard<'a, State>> {
        let key = (space, op);
        if !s.holds.on.contains(&key) {
            return Ok(s);
        }
        let crashes = s.crashes;
        *s.holds.parked.entry(key).or_default() += 1;
        let held = |s: &mut State| s.holds.on.contains(&key);
        let (mut s, _) = self
            .wake
            .wait_timeout_while(s, self.hold_max, held)
            .unwrap();
        *s.holds.parked.entry(key).or_default() -= 1;
        if s.crashes != crashes {
            return Err(StoreError::new(ErrorKind::Crashed, op));
        }
        s.alive(op)?;
        Ok(s)
    }

    pub(crate) fn set_hold(&self, space: Space, op: &'static str, on: bool) {
        let mut s = self.state();
        if on {
            s.holds.on.insert((space, op));
        } else {
            s.holds.on.remove(&(space, op));
        }
        self.wake.notify_all();
    }

    pub(crate) fn end_holds(&self) {
        self.state().holds.on.clear();
        self.wake.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::{CrashModel, Faults, World, WorldSpec};
    use std::sync::Arc;

    #[test]
    fn a_hold_ends_by_itself() {
        assert_eq!(HOLD_MAX, Duration::from_secs(10));
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let mut w = FaultWorld::new(spec, None, None);
        let max = Duration::from_millis(50);
        assert_eq!(w.hold_max, HOLD_MAX);
        Arc::get_mut(&mut w).unwrap().hold_max = max;
        w.hold(Space::Blob, "head", true).unwrap();
        let start = std::time::Instant::now();
        w.blobs().unwrap().head("a").unwrap();
        assert!(start.elapsed() >= max);
        assert_eq!(w.parked(Space::Blob, "head"), 0);
    }
}
