//! The plan of a seeded round (D-02, D-06, D-07).
//!
//! A round is a pure function of one 64-bit seed: the ops (the generator
//! `Gen` of `crash_load`), the clock script (the load moves the clock by
//! `STEP` after some ops, so the renew thread and the commit timer of host A
//! make their store calls during the load), and the stop target. The class
//! of the stop is `seed % 6`. The count `n` of a stop inside a store call is
//! drawn from 1 to the count of calls of that class that the clock script
//! makes sure of (`Sure`), so each stop target is reached.

use std::time::Duration;

use crate::content::{splitmix, Rng};
use crate::fault::{Class, StopAt};
use crate::hosts::RENEW;
use crate::load::Gen;
use crate::model::{Model, Op};

/// The op count of a round: in tens, so that a round stays short.
pub const OPS_MIN: u64 = 16;
pub const OPS_MAX: u64 = 40;
/// The count of clock steps of a round.
pub const STEPS_MIN: u64 = 3;
pub const STEPS_MAX: u64 = 5;
/// One clock step of the load: more than `RENEW / 2` (the renew period).
pub const STEP: Duration = Duration::from_secs(6);
/// The commit interval of host A in a seeded round. Its deadlines (5.5 s,
/// 11 s, ...) are not on a deadline of the renew thread (5 s, 10 s, ...)
/// before 55 s, and the load moves the clock by at most 30 s; so the clock
/// wakes the two threads one after the other, in a fixed order. Each step
/// holds exactly one commit deadline.
pub const COMMIT_EVERY: Duration = Duration::from_millis(5500);
/// The first `n` of an `Any` stop: the open of host A makes 2 calls that
/// change the store, on the thread of the test, before the load starts.
pub const FIRST_ANY: u64 = 3;
/// The count of the stop classes.
pub const CLASSES: u64 = 6;

/// The stop target of a round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The n-th call that changes the store.
    Any { n: u64 },
    /// The n-th pack write.
    PackWrite { n: u64 },
    /// The n-th swap of the branch record by the commit timer.
    CommitSwap { n: u64 },
    /// The n-th swap of the branch record by the renew thread.
    RenewSwap { n: u64 },
    /// After op `k` of the load (k is less than the op count).
    AfterOp { k: u64 },
    /// After the last op of the load.
    End,
}

impl Stop {
    /// The class index: `seed % 6` gives it.
    pub fn index(self) -> u64 {
        match self {
            Stop::Any { .. } => 0,
            Stop::PackWrite { .. } => 1,
            Stop::CommitSwap { .. } => 2,
            Stop::RenewSwap { .. } => 3,
            Stop::AfterOp { .. } => 4,
            Stop::End => 5,
        }
    }

    /// The name of the class, for the output and the failure line.
    pub fn name(self) -> &'static str {
        ["any", "pack-write", "commit-swap", "renew-swap", "after-op", "end"][self.index() as usize]
    }

    /// `n` of a stop inside a store call, `k` of an after-op stop, else 0.
    pub fn count(self) -> u64 {
        match self {
            Stop::Any { n } | Stop::PackWrite { n } | Stop::CommitSwap { n } | Stop::RenewSwap { n } => n,
            Stop::AfterOp { k } => k,
            Stop::End => 0,
        }
    }

    /// The stop of the fault of host A.
    pub fn at(self) -> StopAt {
        let visit = |class, n| StopAt::Visit { class, n };
        match self {
            Stop::Any { n } => visit(Class::Any, n),
            Stop::PackWrite { n } => visit(Class::PackWrite, n),
            Stop::CommitSwap { n } => visit(Class::CommitSwap, n),
            Stop::RenewSwap { n } => visit(Class::RenewSwap, n),
            Stop::AfterOp { .. } | Stop::End => StopAt::AfterOp,
        }
    }
}

/// The calls of the background threads of host A that the clock script of
/// a round makes sure of (lower bounds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sure {
    /// The deadlines of the renew thread: each one is a swap of the branch record.
    pub renews: u64,
    /// The deadlines of the commit timer with a change since the last
    /// commit: each one is at least one pack write and a swap of the branch record.
    pub commits: u64,
}

/// The plan of one round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoundPlan {
    pub seed: u64,
    pub ops: Vec<Op>,
    pub stop: Stop,
    /// The load moves the clock by `.1` after op `.0` (op indices from 1).
    pub script: Vec<(u64, Duration)>,
    pub commit_interval: Duration,
    pub sure: Sure,
}

/// The class of the stop of `seed`.
pub fn class_of(seed: u64) -> u64 {
    seed % CLASSES
}

/// The calls that the clock script makes sure of: the renew thread wakes
/// each `RENEW / 2` and swaps the branch record; the commit timer wakes each
/// `commit` and commits when an op that is not a sync ran since its last commit.
pub fn sure_calls(ops: &[Op], script: &[(u64, Duration)], commit: Duration) -> Sure {
    let (mut now, mut ran, mut dirty, mut commits, mut deadline) = (Duration::ZERO, 0, false, 0, commit);
    for &(k, step) in script {
        dirty |= ops[ran as usize..k as usize].iter().any(|op| !op.is_sync());
        ran = k;
        now += step;
        while deadline <= now {
            if dirty {
                commits += 1;
                dirty = false;
            }
            deadline += commit;
        }
    }
    let renews = (now.as_millis() / (RENEW / 2).as_millis()) as u64;
    Sure { renews, commits }
}

/// The plan of the round of `seed`: a pure function of the seed.
pub fn plan(seed: u64) -> RoundPlan {
    let mut rng = Rng::new(splitmix(seed ^ 0x4602_5eed_0000_0000));
    let count = rng.range(OPS_MIN, OPS_MAX);
    let mut draws = Gen::new(seed, 0);
    let mut model = Model::empty();
    let ops: Vec<Op> = (0..count)
        .map(|i| {
            let op = draws.next_op(&model);
            model.apply(&op).unwrap_or_else(|e| panic!("plan {seed:016x}: op {} ({}) does not apply: {e}", i + 1, op.text()));
            op
        })
        .collect();

    // The clock steps come after ops that change the tree (so each step
    // has a change to commit), and before the last op (so each call of a
    // step comes inside the load).
    let mut changes: Vec<u64> = (1..count).filter(|&k| !ops[k as usize - 1].is_sync()).collect();
    let steps = rng.range(STEPS_MIN, STEPS_MAX).min(changes.len() as u64);
    let mut at = Vec::new();
    for _ in 0..steps {
        at.push(changes.remove(rng.below(changes.len() as u64) as usize));
    }
    at.sort_unstable();
    let script: Vec<(u64, Duration)> = at.into_iter().map(|k| (k, STEP)).collect();
    let sure = sure_calls(&ops, &script, COMMIT_EVERY);

    let mut draw = |lo: u64, hi: u64, what: &str| {
        assert!(lo <= hi, "plan {seed:016x}: no {what} is sure ({sure:?}, {steps} steps of {count} ops)");
        rng.range(lo, hi)
    };
    let stop = match class_of(seed) {
        0 => Stop::Any { n: draw(FIRST_ANY, FIRST_ANY - 1 + sure.renews + sure.commits, "call") },
        1 => Stop::PackWrite { n: draw(1, sure.commits, "pack write") },
        2 => Stop::CommitSwap { n: draw(1, sure.commits, "commit") },
        3 => Stop::RenewSwap { n: draw(1, sure.renews, "renewal") },
        4 => Stop::AfterOp { k: draw(1, count - 1, "op") },
        _ => Stop::End,
    };
    RoundPlan { seed, ops, stop, script, commit_interval: COMMIT_EVERY, sure }
}

/// The env value that runs one round again.
pub const SEED_VAR: &str = "SLICEFS_CRASH_SEED";

/// `Some(seed)` of a value of exactly 16 hex digits.
pub fn parse_seed(value: &str) -> Option<u64> {
    (value.len() == 16 && value.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u64::from_str_radix(value, 16).ok()).flatten()
}

/// The seed of `SLICEFS_CRASH_SEED`, or `None` when it is not set. Any
/// other value than 16 hex digits panics with the usage line.
pub fn seed_from_env() -> Option<u64> {
    let value = std::env::var_os(SEED_VAR)?;
    let seed = value.to_str().and_then(parse_seed);
    Some(seed.unwrap_or_else(|| panic!("{SEED_VAR}={value:?}: use exactly 16 hex digits, for example {SEED_VAR}=4602000000000002")))
}

/// The env value with the count of the rounds of `crash_rounds`.
pub const COUNT_VAR: &str = "SLICEFS_CRASH_SEEDS";
/// The count of rounds when `SLICEFS_CRASH_SEEDS` is not set: one of each
/// class, so `cargo test --workspace` stays fast.
pub const DEFAULT_ROUNDS: u64 = 6;
/// The most rounds of one run.
pub const MAX_ROUNDS: u64 = 1000;
/// The base of the seed list.
const BASE: u64 = 0x4602_0000_5eed_0000;

/// The seeds of a run of `count` rounds: round `i` has the class `i % 6`,
/// so each run of at least 6 rounds has each class.
pub fn seed_list(count: u64) -> Vec<u64> {
    (0..count).map(|i| (splitmix(BASE ^ i) >> 4) * CLASSES + i % CLASSES).collect()
}

/// `Some(count)` of a value of decimal digits from 1 to `MAX_ROUNDS`.
pub fn parse_count(value: &str) -> Option<u64> {
    let digits = !value.is_empty() && value.len() <= 4 && value.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| value.parse().ok()).flatten().filter(|n| (1..=MAX_ROUNDS).contains(n))
}

/// The count of `SLICEFS_CRASH_SEEDS`, or `DEFAULT_ROUNDS` when it is not
/// set. Any other value than a count from 1 to 1000 panics with the usage line.
pub fn count_from_env() -> u64 {
    let Some(value) = std::env::var_os(COUNT_VAR) else { return DEFAULT_ROUNDS };
    let count = value.to_str().and_then(parse_count);
    count.unwrap_or_else(|| panic!("{COUNT_VAR}={value:?}: use a count from 1 to {MAX_ROUNDS} in decimal digits, for example {COUNT_VAR}=30"))
}
