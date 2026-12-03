//! The fault switches of a world in memory.

use crate::error::Result;
use crate::spaces::Space;

/// A fault of one call.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fault {
    /// The server answers 412: the condition does not hold. Nothing changes.
    Precondition412,
    /// The server answers 409: another change is in progress.
    Conflict409,
    /// The server answers 404 to a conditional put.
    Missing404,
    /// The change is done, but the caller gets Ambiguous.
    LostResponse,
    /// Only a part of the bytes reaches the storage.
    TornWrite,
    /// One byte of a read is wrong.
    CorruptRead,
    /// The call gives NoSpace.
    NoSpace,
    /// The call gives Transient.
    Transient,
    /// The call gives TimedOut.
    TimedOut,
    /// A sync fails, and the bytes that it did not save count as clean.
    SyncFails,
    /// A list leaves names out.
    ListSkips,
    /// A list gives names twice.
    ListRepeats,
}

/// Which calls a fault changes.
#[derive(Clone, Copy, Debug)]
pub struct FaultRule {
    /// The space of the call.
    pub space: Space,
    /// The method name of the trait of the space.
    pub op: &'static str,
    /// The fault.
    pub fault: Fault,
    /// How many matching calls stay good first.
    pub skip: u32,
    /// How many calls after that the fault changes.
    pub times: u32,
}

/// The handle of an injected rule.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RuleId(pub u64);

/// The switches.
///
/// A property takes its fault target from a clean run of the candidate
/// (`ops_seen`), and a fault that never fired (`fired`) is never a Pass. So
/// a design that does not use one space cannot pass a fault property with
/// no test.
pub trait Faults: Send + Sync {
    /// True when `inject` knows this fault in this space.
    fn supports(&self, space: Space, fault: Fault) -> bool;
    /// Adds a rule. A rule that is not supported gives Unsupported.
    fn inject(&self, rule: FaultRule) -> Result<RuleId>;
    /// How often this rule changed a call.
    fn fired(&self, rule: RuleId) -> u64;
    /// Every (space, op) called so far, with its count, in a fixed order.
    fn ops_seen(&self) -> Vec<(Space, &'static str, u64)>;
    /// Ends all rules, holds and limits. `steps`, `ops_seen` and an armed
    /// crash stay.
    fn clear(&self);
    /// How many steps were done since the world was made. A crash does not
    /// set it back. [`crate::spaces`] says what a step is.
    fn steps(&self) -> u64;
    /// `Some(n)`: the step that comes when `steps()` is `n` (the first step
    /// is number 0) does not happen. That call and every later call fail
    /// with Crashed until `World::crash`, which also ends the order. `None`
    /// ends the order.
    fn crash_at_step(&self, step: Option<u64>);
    /// Parks every caller of this op while `on`.
    fn hold(&self, space: Space, op: &'static str, on: bool) -> Result<()>;
    /// How many callers are parked at this op.
    fn parked(&self, space: Space, op: &'static str) -> usize;
    /// The bytes that writes may still add. `None`: no limit.
    fn set_space_left(&self, bytes: Option<u64>) -> Result<()>;
    /// The most items of a list page.
    fn set_list_page(&self, items: usize) -> Result<()>;
    /// Flips one byte of a stored value, now and for good.
    fn damage(&self, space: Space, name: &str, off: u64) -> Result<()>;
    /// The names of the values in a space, in order.
    fn names(&self, space: Space) -> Vec<String>;
}
