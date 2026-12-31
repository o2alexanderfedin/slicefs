//! What a write does when its unlocked steps are dropped (#655).
//!
//! A write step does its I/O with the cell of the file unlocked. The step is
//! dropped when the state it checked changed meanwhile: a real contender, or
//! a test hook. The write then tries the step again. A [`StepPolicy`] tells the
//! write what to do after it has dropped `n` steps in a row:
//!
//! - [`StepDecision::Unlocked`]: try again the same way (the optimistic way);
//! - [`StepDecision::Locked`]: run the next step with the cell locked. A locked
//!   step cannot be dropped, so the write finishes;
//! - [`StepDecision::GiveUp`]: end the call with EIO.
//!
//! The policy is an object that the composition root gives to the file system
//! once (`SliceFsFilesystem::set_step_policy`). There is no global and no
//! build switch on the hot path, and a test gives its own policy.

/// Most dropped steps in a row that [`Off`] tries again (with the I/O
/// unlocked), then EIO. Every other code that counts a limit of drops uses
/// this one value.
pub const STEP_TRIES: usize = 16;

/// The default of `write.step_fallback`: the number of dropped steps in a
/// row after which the next step of a call runs with the cell locked.
pub const STEP_FALLBACK_AFTER_DEFAULT: u32 = 3;

/// What the write does with its next step.
///
/// The enum is `#[non_exhaustive]`: a later version can add a decision. A
/// program that embeds SliceFS and matches it outside this crate needs a
/// wildcard arm:
///
/// ```
/// use slicefs::step_policy::StepDecision;
/// fn locked(d: StepDecision) -> bool {
///     match d {
///         StepDecision::Locked => true,
///         _ => false,
///     }
/// }
/// assert!(locked(StepDecision::Locked));
/// assert!(!locked(StepDecision::GiveUp));
/// ```
///
/// A match with no wildcard arm does not compile outside this crate:
///
/// ```compile_fail,E0004
/// use slicefs::step_policy::StepDecision;
/// fn code(d: StepDecision) -> u8 {
///     match d {
///         StepDecision::Unlocked => 0,
///         StepDecision::Locked => 1,
///         StepDecision::GiveUp => 2,
///     }
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StepDecision {
    /// Run the step with the cell unlocked, as before.
    Unlocked,
    /// Run the step with the cell locked across its I/O. It takes no step
    /// token and cannot be dropped.
    Locked,
    /// Stop the call: it gives EIO (counted in `step_tries`).
    GiveUp,
}

/// The rule of one file system for dropped steps (see the module doc).
pub trait StepPolicy: Send + Sync + std::fmt::Debug {
    /// The decision for the next step of a call that has dropped `dropped`
    /// steps in a row. A published step resets the count of its call.
    fn decide(&self, dropped: usize) -> StepDecision;
}

/// The old rule (`write.step_fallback = off`): try again with the I/O
/// unlocked, and give EIO after [`STEP_TRIES`] dropped steps in a row.
#[derive(Debug, Clone, Copy, Default)]
pub struct Off;

impl StepPolicy for Off {
    fn decide(&self, dropped: usize) -> StepDecision {
        if dropped >= STEP_TRIES { StepDecision::GiveUp } else { StepDecision::Unlocked }
    }
}

/// The fallback (`write.step_fallback = K`): after `K` dropped steps in a row
/// the next step runs with the cell locked. It never gives up, so `K` can be
/// larger than [`STEP_TRIES`].
#[derive(Debug, Clone, Copy)]
pub struct After(pub u32);

impl StepPolicy for After {
    fn decide(&self, dropped: usize) -> StepDecision {
        if dropped >= self.0 as usize { StepDecision::Locked } else { StepDecision::Unlocked }
    }
}

/// The policy object of the value of `write.step_fallback`. The composition
/// root (`App`) calls it once.
pub fn policy_of(f: crate::config::StepFallback) -> std::sync::Arc<dyn StepPolicy> {
    use crate::config::StepFallback;
    match f {
        StepFallback::Off => std::sync::Arc::new(Off),
        StepFallback::After(k) => std::sync::Arc::new(After(k)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_gives_up_at_sixteen() {
        for n in 0..STEP_TRIES {
            assert_eq!(Off.decide(n), StepDecision::Unlocked, "n={n}");
        }
        for n in [16, 17, 1000] {
            assert_eq!(Off.decide(n), StepDecision::GiveUp, "n={n}");
        }
    }

    #[test]
    fn after_three_locks_from_the_third_drop() {
        let p = After(3);
        for n in 0..3 {
            assert_eq!(p.decide(n), StepDecision::Unlocked, "n={n}");
        }
        for n in [3, 4, 1000] {
            assert_eq!(p.decide(n), StepDecision::Locked, "n={n}");
        }
    }

    #[test]
    fn after_one_locks_at_the_first_drop() {
        assert_eq!(After(1).decide(0), StepDecision::Unlocked);
        assert_eq!(After(1).decide(1), StepDecision::Locked);
    }

    /// K above `STEP_TRIES` is valid: no EIO is left in the fallback mode.
    #[test]
    fn after_twenty_is_valid_and_never_gives_up() {
        let p = After(20);
        for n in 16..20 {
            assert_eq!(p.decide(n), StepDecision::Unlocked, "n={n}");
        }
        assert_eq!(p.decide(20), StepDecision::Locked);
        assert_eq!(p.decide(1000), StepDecision::Locked);
    }

    /// `policy_of` maps the data of the key to the policy object.
    #[test]
    fn policy_of_maps_the_data_of_the_key_to_the_policy() {
        use crate::config::StepFallback;
        let off = policy_of(StepFallback::Off);
        assert_eq!(off.decide(15), StepDecision::Unlocked);
        assert_eq!(off.decide(16), StepDecision::GiveUp);
        let five = policy_of(StepFallback::After(5));
        assert_eq!(five.decide(4), StepDecision::Unlocked);
        assert_eq!(five.decide(5), StepDecision::Locked);
        assert_eq!(five.decide(16), StepDecision::Locked, "no EIO exit in the fallback mode");
    }

    #[test]
    fn the_default_is_three() {
        assert_eq!(STEP_FALLBACK_AFTER_DEFAULT, 3);
        assert_eq!(STEP_TRIES, 16);
    }
}
