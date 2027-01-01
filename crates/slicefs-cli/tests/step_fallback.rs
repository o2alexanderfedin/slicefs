//! The criterion tests of Phase 72 (#655): a write whose steps are dropped K
//! times in a row runs its next step with the cell locked, and finishes.
//!
//! A step is dropped when the state it checked changed while its I/O ran with
//! the cell unlocked. `test_drop_steps` makes a step look like that. With the
//! old rule, 16 dropped steps in a row gave EIO. With the fallback, the step
//! after the K-th drop runs with the cell locked: nothing can change the state
//! then, so it cannot be dropped, and the write returns success.

mod common;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::step_policy::{After, Off, StepDecision, StepPolicy};
use storage_engine::BusySnapshot;
use tempfile::TempDir;

const KIB: usize = 1 << 10;

fn fresh_fs() -> (SliceFsFilesystem, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(meta, io, None);
    (fs, dir)
}

fn seeded(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn put(model: &mut Vec<u8>, off: usize, bytes: &[u8]) {
    if model.len() < off + bytes.len() {
        model.resize(off + bytes.len(), 0);
    }
    model[off..off + bytes.len()].copy_from_slice(bytes);
}

/// What one in-order write with `drops` armed drops left behind.
struct InOrder {
    fs: SliceFsFilesystem,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
}

/// A new stream file with 16 KiB in it, then a second in-order 16 KiB write
/// with `drops` dropped steps armed. The drop hook is off again at once: after
/// a fallback it can have drops left, and they must not hit the release.
fn in_order(drops: usize) -> InOrder {
    let (fs, dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 16 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_write(fh, 16 * KIB as u64, &more);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    if result.is_ok() {
        put(&mut model, 16 * KIB, &more);
    }
    InOrder { fs, _dir: dir, ino, fh, model, result, before, after }
}

/// The checks of the four in-order tests: the write went in whole, in order,
/// with no `step_tries`, and the content is right before and after the release.
fn check_in_order(r: InOrder) {
    assert_eq!(r.result, Ok(16 * KIB as u32), "the write returns success");
    // The default policy `After(3)`: 3 dropped steps, then one locked step.
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 3, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "3 steps_dropped, 1 step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert!(r.fs.test_is_streaming(r.fh), "the write stayed in order");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// A declared control: 15 dropped steps in a row end with the 16th step
/// published, with the old rule and with the fallback. Green before and
/// after the change of Phase 72.
#[test]
fn sites_a_in_order_drop_15() {
    check_in_order(in_order(15));
}

/// 16 dropped steps in a row: EIO with the old rule (red on the code base).
#[test]
fn sites_a_in_order_drop_16() {
    check_in_order(in_order(16));
}

/// 17 dropped steps in a row: EIO with the old rule (red on the code base).
#[test]
fn sites_a_in_order_drop_17() {
    check_in_order(in_order(17));
}

/// A step that is dropped each time it is unlocked: EIO with the old rule
/// (red on the code base). The locked step does not consult the hook.
#[test]
fn sites_a_in_order_drop_1000() {
    check_in_order(in_order(1000));
}

// ---- the policy: injected fakes, the per-call rule, `off` -----------------------

/// A test policy that asks for the locked step at every step.
#[derive(Debug)]
struct AlwaysLocked;

impl StepPolicy for AlwaysLocked {
    fn decide(&self, _dropped: usize) -> StepDecision {
        StepDecision::Locked
    }
}

/// A test policy that counts its calls and gives the decision of `inner`.
#[derive(Debug)]
struct Counting {
    inner: Box<dyn StepPolicy>,
    calls: AtomicUsize,
}

impl Counting {
    fn new(inner: impl StepPolicy + 'static) -> Self {
        Counting { inner: Box::new(inner), calls: AtomicUsize::new(0) }
    }
}

impl StepPolicy for Counting {
    fn decide(&self, dropped: usize) -> StepDecision {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.decide(dropped)
    }
}

/// A new stream file with 16 KiB in it (written), on `fs`. Returns the inode,
/// the handle and the model.
fn stream_file(fs: &SliceFsFilesystem) -> (u64, u64, Vec<u8>) {
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let model = seeded(95, 16 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    (ino, fh, model)
}

/// D-07: the fallback is per call. A write with 3 dropped steps falls back
/// once. The next write starts optimistic again: its one dropped step is
/// tried again unlocked, with no fallback.
#[test]
fn policy_fallback_is_per_call() {
    let (fs, _dir) = fresh_fs();
    let (ino, fh, mut model) = stream_file(&fs);
    let counters = fs.busy_counters();

    let (a, b) = (seeded(96, 16 * KIB), seeded(97, 16 * KIB));
    let before = counters.snapshot();
    fs.test_drop_steps(3);
    assert_eq!(fs.test_write(fh, 16 * KIB as u64, &a), Ok(a.len() as u32));
    fs.test_drop_steps(0);
    let mid = counters.snapshot();
    assert_eq!(
        mid,
        BusySnapshot { steps_dropped: before.steps_dropped + 3, step_fallbacks: before.step_fallbacks + 1, ..before },
        "3 dropped steps, then one fallback"
    );

    fs.test_drop_steps(1);
    assert_eq!(fs.test_write(fh, 32 * KIB as u64, &b), Ok(b.len() as u32));
    fs.test_drop_steps(0);
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { steps_dropped: mid.steps_dropped + 1, ..mid },
        "the next write starts optimistic: 1 dropped step, no fallback"
    );

    put(&mut model, 16 * KIB, &a);
    put(&mut model, 32 * KIB, &b);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// An injected policy is the one that decides: `Counting` is asked at least
/// once by each write, and its inner `After(1)` makes a write with one dropped
/// step fall back once.
#[test]
fn policy_counting_fake_is_asked_and_its_decision_is_used() {
    let (mut fs, _dir) = fresh_fs();
    let counting = Arc::new(Counting::new(After(1)));
    fs.set_step_policy(counting.clone());
    let (ino, fh, mut model) = stream_file(&fs);
    let asked = counting.calls.load(Ordering::SeqCst);
    assert!(asked >= 1, "the create write asked the policy");

    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(1);
    assert_eq!(fs.test_write(fh, 16 * KIB as u64, &more), Ok(more.len() as u32));
    fs.test_drop_steps(0);
    assert!(counting.calls.load(Ordering::SeqCst) > asked, "the write asked the policy");
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { steps_dropped: before.steps_dropped + 1, step_fallbacks: before.step_fallbacks + 1, ..before },
        "After(1): one dropped step, then the fallback"
    );

    put(&mut model, 16 * KIB, &more);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// `AlwaysLocked`: the second in-order write (the stream has bytes already,
/// so no content check step runs) with no drop hook runs its step locked: one
/// fallback and no dropped step.
#[test]
fn policy_always_locked_runs_the_in_order_step_locked() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh, mut model) = stream_file(&fs);
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    assert_eq!(fs.test_write(fh, 16 * KIB as u64, &more), Ok(more.len() as u32));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_fallbacks: before.step_fallbacks + 1, ..before },
        "one fallback step, no dropped step, no step_tries"
    );
    put(&mut model, 16 * KIB, &more);
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// The policy `Off` is the old rule: 16 dropped steps in a row give EIO,
/// count one `step_tries` and 16 `steps_dropped`, no fallback, and change
/// nothing in the file.
#[test]
fn policy_off_in_order_drop_16_gives_eio() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(Off));
    let (ino, fh, model) = stream_file(&fs);
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(16);
    let r = fs.test_write(fh, 16 * KIB as u64, &more);
    fs.test_drop_steps(0);
    assert_eq!(r, Err(libc::EIO));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_tries: before.step_tries + 1, steps_dropped: before.steps_dropped + 16, ..before },
        "one step_tries, 16 steps_dropped, no step_fallbacks"
    );
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "the failed write changed nothing");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

// ---- site A: the switch to an overlay (Plan 72-04) ---------------------------------

/// What one random write that switches a stream to an overlay left behind,
/// with `drops` dropped steps armed.
struct Switch {
    fs: SliceFsFilesystem,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
}

/// A new stream file with 64 KiB in it, then a 4 KiB write at offset 0 (below
/// the end of the stream: the first step of that write is the switch to an
/// overlay) with `drops` dropped steps armed. The hook is off again at once.
fn switch(drops: usize) -> Switch {
    let (fs, dir) = fresh_fs();
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let patch = seeded(97, 4 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_write(fh, 0, &patch);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    if result.is_ok() {
        put(&mut model, 0, &patch);
    }
    Switch { fs, _dir: dir, ino, fh, model, result, before, after }
}

fn check_switch(r: Switch) {
    assert_eq!(r.result, Ok(4 * KIB as u32), "the write returns success");
    // The default policy `After(3)`: 3 dropped switches, then one locked
    // switch. The next turn applies the write to the overlay (no step).
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 3, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "3 steps_dropped, 1 step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert!(!r.fs.test_is_streaming(r.fh), "the write switched the file to an overlay");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// A declared control: 15 dropped steps in a row end with the 16th step
/// published, with the old rule and with the fallback.
#[test]
fn sites_a_switch_drop_15() {
    check_switch(switch(15));
}

/// 16 dropped steps in a row: EIO with the old rule (red on the code base).
#[test]
fn sites_a_switch_drop_16() {
    check_switch(switch(16));
}

#[test]
fn sites_a_switch_drop_17() {
    check_switch(switch(17));
}

#[test]
fn sites_a_switch_drop_1000() {
    check_switch(switch(1000));
}

// ---- site A: the cap step (Plan 72-04) ---------------------------------------------

const MIB: usize = 1 << 20;
/// The dirty limit of the cap tests. The hard cap is `CAP_LIMIT + CAP_LIMIT /
/// GROW_DIV + 2 * REBASE_STEP` (6.5 MiB for 4 MiB).
const CAP_LIMIT: usize = 8 * MIB;

fn hard_cap() -> usize {
    CAP_LIMIT + CAP_LIMIT / slicefs_cli::overlay::GROW_DIV + 2 * slicefs_cli::filesystem::REBASE_STEP
}

/// What one write at the hard cap left behind, with `drops` dropped steps
/// armed.
struct Cap {
    fs: SliceFsFilesystem,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
    /// The dirty cost just before the write, and on its return.
    cost_before: usize,
    cost_after: usize,
}

/// A 1 MiB file, closed, then open with a dirty limit of 4 MiB. A 3 MiB write
/// at offset 0 puts it in overlay mode with dirty cost near 3 MiB (under the
/// limit: no step). Then one 4 MiB write at 8 MiB: the dirty cost before it
/// is above 0 and the predicted cost (about 7 MiB) is above the hard cap
/// (6.5 MiB), so the cap gate runs a rebase step first. `drops` dropped steps
/// are armed for that write only.
fn cap(drops: usize) -> Cap {
    cap_with(None, drops)
}

/// `cap` with an injected step policy.
fn cap_with(policy: Option<Arc<dyn StepPolicy>>, drops: usize) -> Cap {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(1, MIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(CAP_LIMIT);
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let a = seeded(2, 8 * MIB - 64 * KIB);
    fs.test_write(fh, 0, &a).unwrap();
    put(&mut model, 0, &a);
    let b = seeded(3, 10 * MIB);
    let cost_before = fs.test_dirty_cost(ino);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_write(fh, 16 * MIB as u64, &b);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    let cost_after = fs.test_dirty_cost(ino);
    if result.is_ok() {
        put(&mut model, 16 * MIB, &b);
    }
    Cap { fs, _dir: dir, ino, fh, model, result, before, after, cost_before, cost_after }
}

/// The value of `key=` in the `steps:` line.
fn steps_val(fs: &SliceFsFilesystem, key: &str) -> u64 {
    let line = fs.steps_line();
    let at = line.find(&format!("{key}=")).unwrap_or_else(|| panic!("{key} in {line}")) + key.len() + 1;
    line[at..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
}

fn check_cap(r: Cap) {
    assert_eq!(r.result, Ok(10 * MIB as u32), "the write returns success");
    assert_eq!(r.after.step_tries, r.before.step_tries, "no EIO exit of the call");
    // The default policy `After(3)`: one cap step (it frees 7 MiB of the
    // 8 MiB of dirty cost, and then the write fits under the hard cap), which
    // is dropped 3 times and then runs locked. The step of the over-limit rule
    // after the apply (`rebase_cell`) is no `Tries` step and counts nothing here.
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 3, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "3 steps_dropped, 1 step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert!(r.cost_before > 0, "the cap gate ran with dirty cost before the write");
    assert!(r.cost_after <= hard_cap(), "dirty cost {} on return is above the cap {}", r.cost_after, hard_cap());
    assert!(r.fs.test_read(r.ino, 0, 32 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 32 << 20).unwrap() == r.model, "content after the release");
}

/// A declared control: 15 dropped steps in a row end with the 16th step
/// published, with the old rule and with the fallback.
#[test]
fn sites_a_cap_drop_15() {
    check_cap(cap(15));
}

/// 16 dropped steps in a row of the cap step: EIO with the old rule.
#[test]
fn sites_a_cap_drop_16() {
    check_cap(cap(16));
}

#[test]
fn sites_a_cap_drop_17() {
    check_cap(cap(17));
}

#[test]
fn sites_a_cap_drop_1000() {
    check_cap(cap(1000));
}

/// The locked cap step counts what the unlocked one counts (planning decision
/// 7): `save_steps`, `freed_bytes` and the bounded-copy mark. Two file systems
/// run the same cap write with no drop hook, one with the default policy (the
/// step runs unlocked) and one with `AlwaysLocked` (the step runs locked).
#[test]
fn policy_always_locked_cap_step_keeps_the_step_accounting() {
    let run = |policy: Option<Arc<dyn StepPolicy>>| {
        let locked = policy.is_some();
        let r = cap_with(policy, 0);
        assert_eq!(r.result, Ok(10 * MIB as u32));
        // The first cap step frees 7 MiB; the over-limit step after the apply
        // frees about 4 MiB (it is the second step). The cap step copied more
        // than that, so the mark is the one of the cap step.
        let copy = r.fs.test_last_write_max_copy();
        let (steps, freed) = (steps_val(&r.fs, "save_steps"), steps_val(&r.fs, "freed_bytes"));
        let fallbacks = r.after.step_fallbacks - r.before.step_fallbacks;
        assert_eq!(fallbacks, u64::from(locked), "the locked run falls back once, the other never");
        assert_eq!(r.after.steps_dropped, r.before.steps_dropped, "no dropped step");
        assert!(r.fs.test_read(r.ino, 0, 32 << 20).unwrap() == r.model, "content before the release");
        r.fs.test_release(r.ino, r.fh).unwrap();
        assert!(r.fs.test_read(r.ino, 0, 32 << 20).unwrap() == r.model, "content after the release");
        (steps, freed, copy, r.model)
    };
    let unlocked = run(None);
    let locked = run(Some(Arc::new(AlwaysLocked)));
    assert_eq!(unlocked.0, 2, "the cap step and the over-limit step");
    assert!(unlocked.2 >= 6 * MIB as u64, "the cap step copied about 7 MiB (and the over-limit step 4 MiB), the mark says {}", unlocked.2);
    assert_eq!(locked.0, unlocked.0, "save_steps");
    assert_eq!(locked.1, unlocked.1, "freed_bytes");
    assert_eq!(locked.2, unlocked.2, "the bounded-copy mark");
    assert!(locked.3 == unlocked.3, "the content");
}

/// A step that fails (`test_fail_steps`) gives EIO through the locked cap step
/// too, and the write changes nothing.
#[test]
fn policy_always_locked_cap_step_failure_gives_eio() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(1, MIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(CAP_LIMIT);
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let a = seeded(2, 8 * MIB - 64 * KIB);
    fs.test_write(fh, 0, &a).unwrap();
    put(&mut model, 0, &a);
    fs.test_fail_steps(1);
    let r = fs.test_write(fh, 16 * MIB as u64, &seeded(3, 10 * MIB));
    fs.test_fail_steps(0);
    assert_eq!(r, Err(libc::EIO), "the failed locked step gives EIO");
    assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "the failed write changed nothing");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "content after the release");
}

// ---- site A: the gap fill, the content check, the append size read (Plan 72-04) ------

/// What one write with a gap past the reorder window left behind, with `drops`
/// dropped steps armed.
struct Gap {
    fs: SliceFsFilesystem,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    at: usize,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
}

/// A new stream file with 16 KiB in order, then a 4 KiB write at `16 KiB +
/// REORDER_WINDOW + 4 KiB`: a jump past the reorder window, so the write first
/// streams the gap as zeros (one step), then pushes its bytes in order (a
/// second step). `drops` dropped steps are armed for that write only.
fn gap(drops: usize) -> Gap {
    let (fs, dir) = fresh_fs();
    let (ino, fh, _) = stream_file(&fs);
    let at = 16 * KIB + slicefs_cli::filesystem::REORDER_WINDOW + 4 * KIB;
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_write(fh, at as u64, &seeded(98, 4 * KIB));
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    Gap { fs, _dir: dir, ino, fh, at, result, before, after }
}

fn check_gap(r: Gap) {
    assert_eq!(r.result, Ok(4 * KIB as u32), "the write returns success");
    // The default policy `After(3)`: the gap step is dropped 3 times and then
    // runs locked; the in-order step after it is dropped 3 times and then runs
    // locked. 6 dropped steps, 2 fallbacks, and no EIO exit.
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 6, step_fallbacks: r.before.step_fallbacks + 2, ..r.before },
        "6 steps_dropped, 2 step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert!(r.fs.test_is_streaming(r.fh), "the write stayed in order");
    let mut model = seeded(95, 16 * KIB);
    put(&mut model, r.at, &seeded(98, 4 * KIB));
    let len = model.len() as u32;
    assert!(r.fs.test_read(r.ino, 0, len).unwrap() == model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, len).unwrap() == model, "content after the release");
}

/// A declared control: 15 dropped steps in a row end with the 16th step
/// published, with the old rule and with the fallback.
#[test]
fn sites_a_gap_drop_15() {
    check_gap(gap(15));
}

/// 16 dropped steps in a row of the gap step: EIO with the old rule.
#[test]
fn sites_a_gap_drop_16() {
    check_gap(gap(16));
}

#[test]
fn sites_a_gap_drop_17() {
    check_gap(gap(17));
}

#[test]
fn sites_a_gap_drop_1000() {
    check_gap(gap(1000));
}

/// K above 16 is valid (D-05): with `After(20)`, 1000 armed drops give 20
/// dropped steps, then one locked step. No interim exit at 16 is left.
#[test]
fn policy_after_20_in_order_drop_1000() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(After(20)));
    let (ino, fh, mut model) = stream_file(&fs);
    let more = seeded(96, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(1000);
    let r = fs.test_write(fh, 16 * KIB as u64, &more);
    fs.test_drop_steps(0);
    assert_eq!(r, Ok(more.len() as u32), "the write returns success");
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { steps_dropped: before.steps_dropped + 20, step_fallbacks: before.step_fallbacks + 1, ..before },
        "20 steps_dropped, 1 step_fallbacks, no step_tries"
    );
    put(&mut model, 16 * KIB, &more);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// The policy `Off` is the old rule for the switch too: 16 dropped steps in a
/// row give EIO, count one `step_tries` and 16 `steps_dropped`, no fallback,
/// and change nothing in the file.
#[test]
fn policy_off_switch_drop_16_gives_eio() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(Off));
    let (ino, fh) = fs.test_create(1, "s", 0o644, 0, 0, 0).unwrap();
    let model = seeded(95, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(16);
    let r = fs.test_write(fh, 0, &seeded(97, 4 * KIB));
    fs.test_drop_steps(0);
    assert_eq!(r, Err(libc::EIO));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_tries: before.step_tries + 1, steps_dropped: before.steps_dropped + 16, ..before },
        "one step_tries, 16 steps_dropped, no step_fallbacks"
    );
    assert!(fs.test_is_streaming(fh), "the failed write changed nothing");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "the failed write changed nothing");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// `AlwaysLocked`, the first write of a new file: the content check (is there
/// committed content that a fresh stream would lose?) and the in-order step
/// both run locked. Two fallbacks, no dropped step.
#[test]
fn policy_always_locked_first_write_of_a_new_file() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh) = fs.test_create(1, "n", 0o644, 0, 0, 0).unwrap();
    let data = seeded(95, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_fallbacks: before.step_fallbacks + 2, ..before },
        "two fallback steps (the content check and the in-order step), no dropped step"
    );
    assert!(fs.test_is_streaming(fh), "the write stayed in order");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == data, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == data, "content after the release");
}

/// `AlwaysLocked`, an `O_APPEND` write to a file with 64 KiB of committed
/// content: the size read, the content check and the switch to an overlay run
/// locked. Three fallbacks, no dropped step; the bytes land at 64 KiB.
#[test]
fn policy_always_locked_append_to_a_file_with_content() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh) = fs.test_create(1, "a", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    let (fh, _) = fs.test_open(ino, libc::O_WRONLY | libc::O_APPEND).unwrap();
    let tail = seeded(99, 4 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    assert_eq!(fs.test_write_at(fh, 0, &tail), Ok((tail.len() as u32, 64 * KIB as u64)), "the bytes land at 64 KiB");
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_fallbacks: before.step_fallbacks + 3, ..before },
        "three fallback steps (size read, content check, switch), no dropped step"
    );
    put(&mut model, 64 * KIB, &tail);
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content before the release");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

// ---- site B: drain_lined_up (Plan 72-05) ---------------------------------------------

/// What one write that lines a pending write up left behind, with `drops`
/// dropped drain steps armed.
struct Drain {
    fs: Arc<SliceFsFilesystem>,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
    /// The dirty cost of the file on return (the bytes of its pending writes).
    cost_after: usize,
}

/// A new stream file with 16 KiB in order at 0, then 16 KiB at 32 KiB (ahead
/// of the stream: a pending write), then 16 KiB at 16 KiB (in order: it
/// publishes, and `drain_lined_up` then streams the entry at 32 KiB). A push
/// hook arms `test_drop_steps(drops)` at its second call only: the first call
/// is the in-order step of the last write, the second is the first drain step,
/// whose Phase C then sees the drop. The hook is removed and the drops are
/// disarmed after the write.
fn drain_with(policy: Option<Arc<dyn StepPolicy>>, drops: usize) -> Drain {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh) = fs.test_create(1, "d", 0o644, 0, 0, 0).unwrap();
    let mut model = Vec::new();
    for (seed, off) in [(95, 0), (96, 32 * KIB)] {
        let part = seeded(seed, 16 * KIB);
        fs.test_write(fh, off as u64, &part).unwrap();
        put(&mut model, off, &part);
    }
    assert_eq!(fs.test_dirty_cost(ino), 16 * KIB, "the write at 32 KiB is pending");
    let calls = Arc::new(AtomicUsize::new(0));
    let hook = {
        let (fs, calls) = (fs.clone(), calls.clone());
        Arc::new(move || {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                fs.test_drop_steps(drops);
            }
        })
    };
    fs.test_set_push_hook(Some(hook));
    let mid = seeded(97, 16 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let result = fs.test_write(fh, 16 * KIB as u64, &mid);
    fs.test_set_push_hook(None);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    if result.is_ok() {
        put(&mut model, 16 * KIB, &mid);
    }
    let cost_after = fs.test_dirty_cost(ino);
    Drain { fs, _dir: dir, ino, fh, model, result, before, after, cost_after }
}

fn drain(drops: usize) -> Drain {
    drain_with(None, drops)
}

/// The checks of the site B tests: the write is in, the lined-up entry was
/// streamed (no pending bytes left), `step_tries` did not move, and the
/// content is right before and after the release.
fn check_drain(r: Drain) {
    assert_eq!(r.result, Ok(16 * KIB as u32), "the write returns success");
    assert_eq!(r.cost_after, 0, "the lined-up pending write was streamed (no pending bytes left)");
    // The default policy `After(3)`: 3 dropped drain steps, then one locked
    // step. The in-order step of the write itself was not dropped.
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 3, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "3 steps_dropped, 1 step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// A declared control: 15 dropped drain steps in a row end with the 16th step
/// published, with the old rule and with the fallback.
#[test]
fn sites_b_drain_drop_15() {
    check_drain(drain(15));
}

/// 16 dropped drain steps in a row: the old rule leaves the entry pending.
#[test]
fn sites_b_drain_drop_16() {
    check_drain(drain(16));
}

#[test]
fn sites_b_drain_drop_17() {
    check_drain(drain(17));
}

#[test]
fn sites_b_drain_drop_1000() {
    check_drain(drain(1000));
}

/// The policy `Off` is the old rule at the drain: 16 dropped steps in a row
/// end the drain with EIO (it only prints it), count one `step_tries` and 16
/// `steps_dropped`, no fallback. The write is in and returns success, and the
/// entry stays pending (a read composes it).
#[test]
fn policy_off_drain_drop_16_leaves_the_entry_pending() {
    let r = drain_with(Some(Arc::new(Off)), 16);
    assert_eq!(r.result, Ok(16 * KIB as u32), "the write returns success");
    assert_eq!(
        r.after,
        BusySnapshot { step_tries: r.before.step_tries + 1, steps_dropped: r.before.steps_dropped + 16, ..r.before },
        "one step_tries, 16 steps_dropped, no step_fallbacks"
    );
    assert_eq!(r.cost_after, 16 * KIB, "the entry stays pending");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "a read composes the pending write");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// K above 16 is valid at the drain too: with `After(20)`, 1000 armed drops
/// give 20 dropped steps, then one locked step, and the entry is streamed.
#[test]
fn policy_after_20_drain_drop_1000() {
    let r = drain_with(Some(Arc::new(After(20))), 1000);
    assert_eq!(r.result, Ok(16 * KIB as u32), "the write returns success");
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 20, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "20 steps_dropped, 1 step_fallbacks, no step_tries"
    );
    assert_eq!(r.cost_after, 0, "the entry was streamed");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

// ---- site C: the post-apply hard-cap loop (Plan 72-05) -------------------------------

/// The dirty limit of the site C tests. The hard cap is `PA_LIMIT + PA_LIMIT /
/// GROW_DIV + 2 * REBASE_STEP`.
const PA_LIMIT: usize = 256 * KIB;

fn pa_hard_cap() -> usize {
    PA_LIMIT + PA_LIMIT / slicefs_cli::overlay::GROW_DIV + 2 * slicefs_cli::filesystem::REBASE_STEP
}

/// What one write that passes the hard cap in its apply left behind.
struct PostApply {
    fs: Arc<SliceFsFilesystem>,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    result: Result<u32, i32>,
    before: BusySnapshot,
    after: BusySnapshot,
    /// The dirty cost of the file on return.
    cost_after: usize,
}

/// The shape that reaches the post-apply loop: a stream file with 1 MiB in
/// order, a dirty limit of 256 KiB, then one random write of 3 MiB at 0. The
/// write itself switches the stream to an overlay with no dirty cost (the
/// base is the stored stream), so the gate (`cost_before > 0`) does not step,
/// the apply puts 3 MiB in, and the cost is above the hard cap (about 2.28
/// MiB). The post-apply loop then runs the cap steps. A rebase hook arms
/// `test_drop_steps(drops)` at its first call only (the I/O phase of the
/// first cap step, before its drop check); the hook is removed and the drops
/// are disarmed after the write.
fn post_apply_with(policy: Option<Arc<dyn StepPolicy>>, drops: usize) -> PostApply {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh) = fs.test_create(1, "c", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(1, MIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_set_dirty_limit(PA_LIMIT);
    let calls = Arc::new(AtomicUsize::new(0));
    let hook: Arc<dyn Fn() + Send + Sync> = {
        let (fs, calls) = (fs.clone(), calls.clone());
        Arc::new(move || {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                fs.test_drop_steps(drops);
            }
        })
    };
    fs.test_set_rebase_hook(Some(hook));
    let big = seeded(2, 3 * MIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let result = fs.test_write(fh, 0, &big);
    fs.test_set_rebase_hook(None);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    let cost_after = fs.test_dirty_cost(ino);
    if result.is_ok() {
        put(&mut model, 0, &big);
    }
    PostApply { fs, _dir: dir, ino, fh, model, result, before, after, cost_after }
}

fn post_apply(drops: usize) -> PostApply {
    post_apply_with(None, drops)
}

/// The checks of the site C tests: the write is in, it returns with the dirty
/// cost at or under the hard cap, `step_tries` did not move, and the content
/// is right before and after the release.
fn check_post_apply(r: &PostApply) {
    assert_eq!(r.result, Ok(3 * MIB as u32), "the write returns success");
    assert_eq!(r.after.step_tries, r.before.step_tries, "no EIO exit of the loop");
    assert!(r.cost_after <= pa_hard_cap(), "dirty cost {} on return is above the cap {}", r.cost_after, pa_hard_cap());
    assert!(r.fs.test_read(r.ino, 0, 8 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 8 << 20).unwrap() == r.model, "content after the release");
}

/// The default policy `After(3)`: the cap step of the loop is dropped 3 times
/// and then runs locked (one step is enough to get under the cap). The step
/// of the over-limit rule after the loop (`rebase_cell`) is no `Tries` step.
fn check_post_apply_default(r: PostApply) {
    check_post_apply(&r);
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 3, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "3 steps_dropped, 1 step_fallbacks, and no step_tries"
    );
}

/// A declared control: 15 dropped cap steps in a row.
#[test]
fn sites_c_post_apply_drop_15() {
    check_post_apply_default(post_apply(15));
}

/// 16 dropped cap steps in a row. With the default policy the loop falls back
/// at 3 (through `cap_step`, since Plan 72-04), so it never reaches 16: this
/// test is green on the code base too. The red case is `After(K)` with K
/// above 16 (`policy_after_20_post_apply_drop_1000`).
#[test]
fn sites_c_post_apply_drop_16() {
    check_post_apply_default(post_apply(16));
}

#[test]
fn sites_c_post_apply_drop_17() {
    check_post_apply_default(post_apply(17));
}

#[test]
fn sites_c_post_apply_drop_1000() {
    check_post_apply_default(post_apply(1000));
}

/// K above 16 is valid at the post-apply loop too (D-05): with `After(20)`,
/// 1000 armed drops give 20 dropped cap steps, then one locked step, and the
/// write returns under the hard cap. The old interim exit of the loop ended it
/// at 16 drops with the cost above the cap (red on the code base).
#[test]
fn policy_after_20_post_apply_drop_1000() {
    let r = post_apply_with(Some(Arc::new(After(20))), 1000);
    check_post_apply(&r);
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 20, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "20 steps_dropped, 1 step_fallbacks, no step_tries"
    );
}

/// The boundary just above the old exit: `After(17)`.
#[test]
fn policy_after_17_post_apply_drop_1000() {
    let r = post_apply_with(Some(Arc::new(After(17))), 1000);
    check_post_apply(&r);
    assert_eq!(
        r.after,
        BusySnapshot { steps_dropped: r.before.steps_dropped + 17, step_fallbacks: r.before.step_fallbacks + 1, ..r.before },
        "17 steps_dropped, 1 step_fallbacks, no step_tries"
    );
}

/// The policy `Off` is the old rule at the loop: 16 dropped cap steps in a row
/// end the loop; the write is in and returns success (the rule of WR-01: the
/// error goes to the notes of the guard, which print it), one `step_tries`,
/// 16 `steps_dropped`, no fallback, and the cost stays above the hard cap. The
/// armed drops are 1000, so the over-limit step after the loop is dropped too.
#[test]
fn policy_off_post_apply_drop_16_keeps_the_old_note() {
    let r = post_apply_with(Some(Arc::new(Off)), 1000);
    assert_eq!(r.result, Ok(3 * MIB as u32), "the write is in and returns success");
    assert_eq!(
        r.after,
        BusySnapshot { step_tries: r.before.step_tries + 1, steps_dropped: r.before.steps_dropped + 16, ..r.before },
        "one step_tries, 16 steps_dropped, no step_fallbacks"
    );
    assert!(r.cost_after > pa_hard_cap(), "dirty cost {} stays above the cap {}", r.cost_after, pa_hard_cap());
    assert!(r.fs.test_read(r.ino, 0, 8 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 8 << 20).unwrap() == r.model, "content after the release");
}

// ---- site D: setattr_size_open (Plan 72-05) ------------------------------------------

/// What one size change with `drops` dropped steps armed left behind.
struct Cut {
    fs: Arc<SliceFsFilesystem>,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    /// The content the file must have after the change (empty on an error:
    /// then `before_model` is the content).
    model: Vec<u8>,
    before_model: Vec<u8>,
    result: Result<(), i32>,
    before: BusySnapshot,
    after: BusySnapshot,
}

/// The model of a size change: cut or zero-extended.
fn resized(mut m: Vec<u8>, size: usize) -> Vec<u8> {
    m.resize(size, 0);
    m
}

/// A stream file with 64 KiB in order on an open handle, then a cut to
/// 32 KiB with `drops` dropped steps armed (the switch to an overlay is the
/// step). The hook is off again at once.
fn cut_with(policy: Option<Arc<dyn StepPolicy>>, drops: usize) -> Cut {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh) = fs.test_create(1, "u", 0o644, 0, 0, 0).unwrap();
    let before_model = seeded(95, 64 * KIB);
    fs.test_write(fh, 0, &before_model).unwrap();
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_setattr_size(ino, Some(fh), 32 * KIB as u64);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    let model = resized(before_model.clone(), 32 * KIB);
    Cut { fs, _dir: dir, ino, fh, model, before_model, result, before, after }
}

fn cut(drops: usize) -> Cut {
    cut_with(None, drops)
}

/// A stream file with 16 KiB at 0 and 16 KiB at 32 KiB (a pending write),
/// then a cut to 40 KiB with `drops` dropped steps armed: the pending step
/// and the switch are two steps.
fn cut_pending_with(policy: Option<Arc<dyn StepPolicy>>, drops: usize) -> Cut {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh) = fs.test_create(1, "p", 0o644, 0, 0, 0).unwrap();
    let mut before_model = Vec::new();
    for (seed, off) in [(95, 0), (96, 32 * KIB)] {
        let part = seeded(seed, 16 * KIB);
        fs.test_write(fh, off as u64, &part).unwrap();
        put(&mut before_model, off, &part);
    }
    assert_eq!(fs.test_dirty_cost(ino), 16 * KIB, "the write at 32 KiB is pending");
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_drop_steps(drops);
    let result = fs.test_setattr_size(ino, Some(fh), 40 * KIB as u64);
    fs.test_drop_steps(0);
    let after = counters.snapshot();
    let model = resized(before_model.clone(), 40 * KIB);
    Cut { fs, _dir: dir, ino, fh, model, before_model, result, before, after }
}

fn cut_pending(drops: usize) -> Cut {
    cut_pending_with(None, drops)
}

/// The checks of the site D tests: the change returned success with exactly
/// `dropped` dropped steps and `fallbacks` locked steps (and no `step_tries`),
/// the size and the content are the new ones, also after the release.
fn check_cut(r: &Cut, dropped: u64, fallbacks: u64) {
    assert_eq!(r.result, Ok(()), "the size change returns success");
    assert_eq!(
        r.after,
        BusySnapshot {
            steps_dropped: r.before.steps_dropped + dropped,
            step_fallbacks: r.before.step_fallbacks + fallbacks,
            ..r.before
        },
        "{dropped} steps_dropped, {fallbacks} step_fallbacks, and no step_tries (no EIO exit)"
    );
    assert_eq!(r.fs.test_getattr(r.ino).unwrap().size, r.model.len() as u64, "the size");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content before the release");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// A declared control: 15 dropped steps in a row end with the 16th step
/// published, with the old rule and with the fallback.
#[test]
fn sites_d_cut_drop_15() {
    // The default policy `After(3)`: the switch is dropped 3 times, then runs locked.
    check_cut(&cut(15), 3, 1);
}

/// 16 dropped steps in a row of the switch of a cut: EIO with the old rule.
#[test]
fn sites_d_cut_drop_16() {
    // The default policy `After(3)`: the switch is dropped 3 times, then runs locked.
    check_cut(&cut(16), 3, 1);
}

#[test]
fn sites_d_cut_drop_17() {
    // The default policy `After(3)`: the switch is dropped 3 times, then runs locked.
    check_cut(&cut(17), 3, 1);
}

#[test]
fn sites_d_cut_drop_1000() {
    // The default policy `After(3)`: the switch is dropped 3 times, then runs locked.
    check_cut(&cut(1000), 3, 1);
}

/// A cut with a pending write: the pending step and the switch both fall back.
#[test]
fn sites_d_pending_drop_16() {
    // Two steps (the pending write, then the switch), each dropped 3 times and then locked.
    check_cut(&cut_pending(16), 6, 2);
}

#[test]
fn sites_d_pending_drop_1000() {
    // Two steps (the pending write, then the switch), each dropped 3 times and then locked.
    check_cut(&cut_pending(1000), 6, 2);
}

/// `AlwaysLocked`, a size extension of a fresh stream on a file with committed
/// content (written, released, opened again): the content check and the
/// switch to an overlay run locked. Two fallbacks, no dropped step. The old
/// bytes stay and the new size is the extension. The content check has no
/// forced drop, so only this policy shows that it runs locked (planning
/// decision 2).
#[test]
fn policy_always_locked_extension_of_a_fresh_stream_runs_locked() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh) = fs.test_create(1, "e", 0o644, 0, 0, 0).unwrap();
    let old = seeded(95, 16 * KIB);
    fs.test_write(fh, 0, &old).unwrap();
    fs.test_release(ino, fh).unwrap();
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    assert_eq!(fs.test_setattr_size(ino, Some(fh), 32 * KIB as u64), Ok(()));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_fallbacks: before.step_fallbacks + 2, ..before },
        "two fallback steps (the content check and the switch), no dropped step"
    );
    let model = resized(old, 32 * KIB);
    assert_eq!(fs.test_getattr(ino).unwrap().size, 32 * KIB as u64, "the new size");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "the old bytes stay, the rest is zeros");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap() == model, "content after the release");
}

/// `AlwaysLocked`, a truncate to 0 of a dirty stream: the empty manifest runs
/// locked. One fallback, no dropped step; the size is 0 and a read gives no
/// bytes, also after the release.
#[test]
fn policy_always_locked_truncate_to_zero_runs_locked() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh, _) = stream_file(&fs);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    assert_eq!(fs.test_setattr_size(ino, Some(fh), 0), Ok(()));
    assert_eq!(
        counters.snapshot(),
        BusySnapshot { step_fallbacks: before.step_fallbacks + 1, ..before },
        "one fallback step (the empty manifest), no dropped step"
    );
    assert_eq!(fs.test_getattr(ino).unwrap().size, 0, "the size is 0");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap().is_empty(), "a read gives no bytes");
    fs.test_release(ino, fh).unwrap();
    assert_eq!(fs.test_getattr(ino).unwrap().size, 0, "the size is 0 after the release");
    assert!(fs.test_read(ino, 0, 1 << 20).unwrap().is_empty(), "no bytes after the release");
}

/// The policy `Off` is the old rule at the size change: 16 dropped steps in a
/// row give EIO, count one `step_tries` and 16 `steps_dropped`, no fallback,
/// and change nothing in the file.
#[test]
fn policy_off_cut_drop_16_gives_eio() {
    let r = cut_with(Some(Arc::new(Off)), 16);
    assert_eq!(r.result, Err(libc::EIO));
    assert_eq!(
        r.after,
        BusySnapshot { step_tries: r.before.step_tries + 1, steps_dropped: r.before.steps_dropped + 16, ..r.before },
        "one step_tries, 16 steps_dropped, no step_fallbacks"
    );
    assert!(r.fs.test_is_streaming(r.fh), "the failed size change changed nothing");
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.before_model, "the content is the old one");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.before_model, "content after the release");
}

/// K above 16 is valid at the size change: with `After(20)`, 1000 armed drops
/// give 20 dropped steps, then one locked step.
#[test]
fn policy_after_20_cut_drop_1000() {
    let r = cut_with(Some(Arc::new(After(20))), 1000);
    check_cut(&r, 20, 1);
}

// ---- the unmount `steps:` line shows the step counters ---------------------------

/// The `steps:` line of the unmount ends with the two step counters of the
/// write path. After one in-order write with 16 drops armed: 3 and 1. The
/// start of the line stays as it was (`flusher_tests` reads it).
#[test]
fn steps_line_shows_the_step_counters() {
    let r = in_order(16);
    assert_eq!(r.result, Ok(16 * KIB as u32), "the write finishes");
    let line = r.fs.steps_line();
    assert!(line.starts_with("steps: save_steps="), "{line}");
    assert!(line.ends_with(" steps_dropped=3 step_fallbacks=1"), "the counters are the last fields: {line}");
}

// ---- a real contender: an fsync of the same file inside the I/O phase (Plan 72-07) ----

/// What one write (or size change) left behind when a REAL `fsync` of the
/// same file ran inside the I/O phase of its step.
struct Real {
    fs: Arc<SliceFsFilesystem>,
    _dir: TempDir,
    ino: u64,
    fh: u64,
    model: Vec<u8>,
    /// The result of the write or of the size change.
    result: Result<(), i32>,
    /// The result of the fsync of the other handle, run by the hook: `None`
    /// if the hook never ran it.
    fsync: Option<Result<(), i32>>,
    before: BusySnapshot,
    after: BusySnapshot,
}

/// A hook for the test seam in the I/O phase of a step: at its FIRST call it
/// runs `fsync` of `other` (a second handle of the same file) inline and keeps
/// the result. A call that comes from that fsync itself (its own I/O phase runs
/// the push hook) and every later call (the retry of the step) do nothing: the
/// flag is swapped before the fsync runs.
fn fsync_once(fs: &Arc<SliceFsFilesystem>, ino: u64, other: u64) -> Arc<Mutex<Option<Result<(), i32>>>> {
    let armed = Arc::new(AtomicBool::new(true));
    let seen = Arc::new(Mutex::new(None));
    let hook = {
        let (fs, seen) = (fs.clone(), seen.clone());
        Arc::new(move || {
            if armed.swap(false, Ordering::SeqCst) {
                let r = fs.test_fsync(ino, other);
                *seen.lock().unwrap() = Some(r);
            }
        })
    };
    fs.test_set_push_hook(Some(hook));
    seen
}

/// A stream file with 64 KiB in order and no committed root, a second handle,
/// then a 4 KiB write at 0 (a switch to an overlay) with a real fsync inside
/// the I/O phase of the switch.
fn real_fsync_switch(policy: Option<Arc<dyn StepPolicy>>) -> Real {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh) = fs.test_create(1, "r", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(95, 64 * KIB);
    fs.test_write(fh, 0, &model).unwrap();
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let seen = fsync_once(&fs, ino, other);
    let patch = seeded(96, 4 * KIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let result = fs.test_write(fh, 0, &patch).and_then(|n| if n as usize == patch.len() { Ok(()) } else { Err(-1) });
    let after = counters.snapshot();
    fs.test_set_push_hook(None);
    if result.is_ok() {
        put(&mut model, 0, &patch);
    }
    fs.test_release(ino, other).unwrap();
    let fsync = *seen.lock().unwrap();
    Real { fs, _dir: dir, ino, fh, model, result, fsync, before, after }
}

/// The checks of the three switch tests: the write went in whole, the fsync
/// ran and succeeded, the content is the model (open and after the release),
/// and the counters moved by `dropped` and `fallbacks` (no `step_tries`).
fn check_real(r: Real, dropped: u64, fallbacks: u64) {
    assert_eq!(r.fsync, Some(Ok(())), "the hook ran a real fsync inside the I/O phase, and it succeeded");
    assert_eq!(r.result, Ok(()), "the write returns success, with no EIO");
    assert_eq!(
        r.after,
        BusySnapshot {
            steps_dropped: r.before.steps_dropped + dropped,
            step_fallbacks: r.before.step_fallbacks + fallbacks,
            ..r.before
        },
        "the real contender dropped the step {dropped} time(s), {fallbacks} locked step(s), no step_tries"
    );
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content with the handle open");
    r.fs.test_release(r.ino, r.fh).unwrap();
    assert!(r.fs.test_read(r.ino, 0, 1 << 20).unwrap() == r.model, "content after the release");
}

/// A real fsync of the same file that installs a snapshot inside the I/O
/// phase of a switch to an overlay moves `last_committed_root`, so the switch
/// is dropped once (D-10, planning decision 1). Its retry finds a clean
/// stream and publishes. The errno part (no EIO) is a declared control: it is
/// green on the old code too, because a real fsync drops at most one step per
/// file state. The observable is the count: before the test seam of
/// `overlay_base` exists, no drop is seen.
#[test]
fn real_fsync_inside_a_switch_gives_one_counted_drop() {
    check_real(real_fsync_switch(None), 1, 0);
}

/// The same with `After(1)`: the retry after the one drop runs locked, so
/// there is one fallback. The hook does not run a second fsync (the cell is
/// held in a locked step, and its lock is not reentrant).
#[test]
fn real_fsync_inside_a_switch_with_after_1_falls_back() {
    check_real(real_fsync_switch(Some(Arc::new(After(1)))), 1, 1);
}

/// The same with `off` (the old rule): one drop is far below 16, so there is
/// no EIO and no `step_tries`; the retry runs unlocked. A declared control for
/// the errno, as above.
#[test]
fn real_fsync_inside_a_switch_with_off_gives_no_eio() {
    check_real(real_fsync_switch(Some(Arc::new(Off))), 1, 0);
}

/// A dirty stream file (16 KiB, no committed root), a second handle, then a
/// truncate to 0 with a real fsync inside the I/O phase of its empty-manifest
/// step. The fsync installs a snapshot (`last_committed_root` moves), so the
/// step is dropped once; the retry sees a clean stream and publishes.
fn real_fsync_truncate(policy: Option<Arc<dyn StepPolicy>>) -> Real {
    let (mut fs, dir) = fresh_fs();
    if let Some(p) = policy {
        fs.set_step_policy(p);
    }
    let fs = Arc::new(fs);
    let (ino, fh, mut model) = stream_file(&fs);
    let (other, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let seen = fsync_once(&fs, ino, other);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let result = fs.test_setattr_size(ino, Some(fh), 0);
    let after = counters.snapshot();
    fs.test_set_push_hook(None);
    if result.is_ok() {
        model.clear();
    }
    fs.test_release(ino, other).unwrap();
    let fsync = *seen.lock().unwrap();
    Real { fs, _dir: dir, ino, fh, model, result, fsync, before, after }
}

/// A real fsync of the same file inside the I/O phase of the empty-manifest
/// step of a truncate to 0 drops that step once; the truncate succeeds and the
/// file is empty. As for the switch, the errno part is a declared control
/// (green on the old code); the observable is the count, red until the second
/// test seam (after `prepare_manifest(&[])` in `setattr_size_open`) exists.
#[test]
fn real_fsync_inside_a_truncate_to_zero_gives_one_counted_drop() {
    check_real(real_fsync_truncate(None), 1, 0);
}

/// The same with `After(1)`: the retry of the empty-manifest step runs locked,
/// one fallback.
#[test]
fn real_fsync_inside_a_truncate_to_zero_with_after_1_falls_back() {
    check_real(real_fsync_truncate(Some(Arc::new(After(1)))), 1, 1);
}

// ---- a real step error keeps its errno through a locked step (Plan 72-07) ----------

/// STEP-01, SC1 (D-09): a failed cap step (`test_fail_steps`) gives EIO
/// through the locked twin of the cap step with the cell held. The failed write
/// changes nothing, drops no step, gives up no call and moves no counter of a
/// busy source. After the failure the SAME write works (the cell lock was given
/// back and the state is whole) and the content is the model. The store
/// errors of the stream step and the switch are in `patient_wait_tests.rs`
/// (`step_fallback_locked_steps_keep_the_errno_of_a_store_error`).
#[test]
fn policy_always_locked_cap_step_store_error_gives_eio() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let (ino, fh) = fs.test_create(1, "f", 0o644, 0, 0, 0).unwrap();
    let mut model = seeded(1, MIB);
    fs.test_write(fh, 0, &model).unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.test_set_dirty_limit(CAP_LIMIT);
    let (fh, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let a = seeded(2, 8 * MIB - 64 * KIB);
    fs.test_write(fh, 0, &a).unwrap();
    put(&mut model, 0, &a);
    let b = seeded(3, 10 * MIB);
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    fs.test_fail_steps(1);
    let failed = fs.test_write(fh, 16 * MIB as u64, &b);
    fs.test_fail_steps(0);
    let after = counters.snapshot();
    assert_eq!(failed, Err(libc::EIO), "the failed locked cap step gives EIO");
    assert_eq!(
        (after.steps_dropped, after.step_tries, after.slot_wait, after.step_wait),
        (before.steps_dropped, before.step_tries, before.slot_wait, before.step_wait),
        "no dropped step, no give-up, no busy source moved"
    );
    assert!(after.step_fallbacks > before.step_fallbacks, "the locked cap step ran");
    assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "the failed write changed nothing");
    // The same write now: no partial state is left, and the cell is free.
    assert_eq!(fs.test_write(fh, 16 * MIB as u64, &b), Ok(b.len() as u32), "the write after the failure");
    put(&mut model, 16 * MIB, &b);
    assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "content with the handle open");
    fs.test_release(ino, fh).unwrap();
    assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "content after the release");
}

// ---- the broad regression of every locked twin (Plan 72-07) ----------------------------

/// Planning decision 2: under `AlwaysLocked` every step of every write shape
/// of `lock_free_io` runs locked, so each locked twin is used. After each
/// operation the content equals a plain byte model, and again after the
/// release. A locked step cannot be dropped, so no step is dropped, and the
/// fallbacks are counted. The shapes: in order, ahead and drain, a sparse jump
/// past the reorder window, a random write (switch), a write at the hard cap
/// and a write that passes it in its apply, `O_APPEND` on a file with content,
/// a cut, an extension and a truncate to 0, fsync between writes, two handles,
/// and the release. A lost write (a locked switch that does not move the
/// pending writes into the overlay) turns it red (M41).
#[test]
fn policy_always_locked_write_shapes_read_back() {
    let (mut fs, _dir) = fresh_fs();
    fs.set_step_policy(Arc::new(AlwaysLocked));
    let counters = fs.busy_counters();
    let before = counters.snapshot();
    let same = |ino: u64, model: &[u8], what: &str| {
        assert!(fs.test_read(ino, 0, 32 << 20).unwrap() == model, "{what}: content");
    };
    let write = |fh: u64, model: &mut Vec<u8>, off: usize, seed: u64, n: usize| {
        let bytes = seeded(seed, n);
        assert_eq!(fs.test_write(fh, off as u64, &bytes), Ok(n as u32), "write of {n} bytes at {off}");
        put(model, off, &bytes);
    };
    let new = |name: &str| fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();

    // In order.
    let (ino, fh) = new("in-order");
    let mut m = Vec::new();
    for (i, off) in [0, 16 * KIB, 32 * KIB].into_iter().enumerate() {
        write(fh, &mut m, off, 10 + i as u64, 16 * KIB);
        same(ino, &m, "in order");
    }
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "in order after the release");

    // Ahead (a pending write), then the write that lines it up (the drain).
    let (ino, fh) = new("ahead");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 20, 16 * KIB);
    write(fh, &mut m, 32 * KIB, 21, 16 * KIB);
    same(ino, &m, "ahead, pending");
    write(fh, &mut m, 16 * KIB, 22, 16 * KIB);
    same(ino, &m, "ahead, drained");
    assert_eq!(fs.test_dirty_cost(ino), 0, "the drain stored the pending write");
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "ahead after the release");

    // A pending write that a random write finds: the switch moves it into the
    // overlay.
    let (ino, fh) = new("ahead-switch");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 25, 16 * KIB);
    write(fh, &mut m, 32 * KIB, 26, 16 * KIB);
    write(fh, &mut m, 4 * KIB, 27, 4 * KIB);
    same(ino, &m, "a switch with a pending write");
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "a switch with a pending write, after the release");

    // A sparse jump past the reorder window (the gap is streamed as zeros).
    let (ino, fh) = new("sparse");
    let first = seeded(30, 16 * KIB);
    fs.test_write(fh, 0, &first).unwrap();
    let at = 16 * KIB + slicefs_cli::filesystem::REORDER_WINDOW + 4 * KIB;
    let tail = seeded(31, 4 * KIB);
    assert_eq!(fs.test_write(fh, at as u64, &tail), Ok(tail.len() as u32));
    let spot = |ino: u64, what: &str| {
        assert_eq!(fs.test_getattr(ino).unwrap().size, (at + tail.len()) as u64, "{what}: size");
        assert!(fs.test_read(ino, 0, 16 * KIB as u32).unwrap() == first, "{what}: head");
        assert!(fs.test_read(ino, at as u64, 4 * KIB as u32).unwrap() == tail, "{what}: tail");
        assert!(fs.test_read(ino, 20 * MIB as u64, 4 * KIB as u32).unwrap().iter().all(|b| *b == 0), "{what}: the gap is zeros");
    };
    spot(ino, "sparse jump");
    fs.test_release(ino, fh).unwrap();
    spot(ino, "sparse jump after the release");

    // Random writes on a stream (the switch), then on the overlay.
    let (ino, fh) = new("random");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 40, 64 * KIB);
    for (i, (off, n)) in [(0, 4 * KIB), (100 * KIB, 4 * KIB), (10 * KIB, 8 * KIB), (60 * KIB, 16 * KIB)].into_iter().enumerate() {
        write(fh, &mut m, off, 41 + i as u64, n);
        same(ino, &m, "random");
    }
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "random after the release");

    // O_APPEND on a file with content.
    let (ino, fh) = new("append");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 50, 64 * KIB);
    fs.test_release(ino, fh).unwrap();
    let (fh, _) = fs.test_open(ino, libc::O_WRONLY | libc::O_APPEND).unwrap();
    for (i, n) in [4 * KIB, 8 * KIB].into_iter().enumerate() {
        let bytes = seeded(51 + i as u64, n);
        let end = m.len() as u64;
        assert_eq!(fs.test_write_at(fh, 0, &bytes), Ok((n as u32, end)), "the bytes land at the end");
        m.extend_from_slice(&bytes);
        same(ino, &m, "append");
    }
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "append after the release");

    // A cut, an extension and a truncate to 0, with writes between them.
    let (ino, fh) = new("sizes");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 60, 64 * KIB);
    for (size, what) in [(32 * KIB, "cut"), (48 * KIB, "extension"), (0, "truncate to 0")] {
        assert_eq!(fs.test_setattr_size(ino, Some(fh), size as u64), Ok(()), "{what}");
        m.resize(size, 0);
        same(ino, &m, what);
        write(fh, &mut m, size / 2, 61 + size as u64, 8 * KIB);
        same(ino, &m, "a write after the size change");
    }
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "sizes after the release");

    // fsync between writes, including a write that switches after a flush.
    let (ino, fh) = new("fsync");
    let mut m = Vec::new();
    write(fh, &mut m, 0, 70, 16 * KIB);
    fs.test_fsync(ino, fh).unwrap();
    write(fh, &mut m, 16 * KIB, 71, 16 * KIB);
    fs.test_fsync(ino, fh).unwrap();
    write(fh, &mut m, 4 * KIB, 72, 4 * KIB);
    same(ino, &m, "fsync, switch after a flush");
    fs.test_fsync(ino, fh).unwrap();
    write(fh, &mut m, 40 * KIB, 73, 4 * KIB);
    fs.test_release(ino, fh).unwrap();
    same(ino, &m, "fsync after the release");

    // Two handles of one file.
    let (ino, a) = new("two");
    let (b, _) = fs.test_open(ino, libc::O_RDWR).unwrap();
    let mut m = Vec::new();
    write(a, &mut m, 0, 80, 16 * KIB);
    write(b, &mut m, 16 * KIB, 81, 16 * KIB);
    write(a, &mut m, 4 * KIB, 82, 4 * KIB);
    write(b, &mut m, 64 * KIB, 83, 4 * KIB);
    same(ino, &m, "two handles");
    fs.test_release(ino, a).unwrap();
    same(ino, &m, "two handles, one released");
    write(b, &mut m, 8 * KIB, 84, 4 * KIB);
    fs.test_release(ino, b).unwrap();
    same(ino, &m, "two handles after the release");

    let mid = counters.snapshot();
    assert_eq!(mid.steps_dropped, before.steps_dropped, "a locked step cannot be dropped");
    assert_eq!(mid.step_tries, before.step_tries, "no call gave up");
    assert!(mid.step_fallbacks > before.step_fallbacks, "the locked twins ran");
    assert!(fs.test_last_write_max_copy() as usize <= slicefs_cli::filesystem::FINAL_STEP, "a step copied at most FINAL_STEP");

    // The hard cap: the gate (a write that would pass it) and the post-apply loop.
    let gate = cap_with(Some(Arc::new(AlwaysLocked)), 0);
    assert_eq!(gate.result, Ok(10 * MIB as u32), "the write at the hard cap");
    assert!(gate.fs.test_read(gate.ino, 0, 32 << 20).unwrap() == gate.model, "the hard-cap gate: content");
    assert_eq!(gate.after.steps_dropped, gate.before.steps_dropped, "the gate: no dropped step");
    assert!(gate.after.step_fallbacks > gate.before.step_fallbacks, "the gate ran a locked cap step");
    gate.fs.test_release(gate.ino, gate.fh).unwrap();
    assert!(gate.fs.test_read(gate.ino, 0, 32 << 20).unwrap() == gate.model, "the hard-cap gate after the release");
    let post = post_apply_with(Some(Arc::new(AlwaysLocked)), 0);
    check_post_apply(&post);
    assert_eq!(post.after.steps_dropped, post.before.steps_dropped, "the post-apply loop: no dropped step");
    assert!(post.after.step_fallbacks > post.before.step_fallbacks, "the post-apply loop ran a locked cap step");
}

// ---- a read error of the committed state is an errno (Plan 72-09, CR-01) -----------

/// CR-01 of the Phase 72 review, on a store in a directory: a file with 64 KiB
/// of committed content is opened again (a fresh stream), and the inode reads
/// of the request fail (`test_fail_inode_reads`). An append (one and two
/// failed reads), a write at 0 and a size extension must each give EIO and
/// keep the file, with the default policy and with every step locked. Before
/// the fix the failed read was "size 0" or "no content": the request returned
/// success and the committed bytes were lost.
#[test]
fn a_read_error_of_the_committed_state_gives_eio_and_keeps_the_file() {
    const OLD: usize = 64 * KIB;
    let mut wrong = Vec::new();
    for locked in [false, true] {
        for (what, append, fails) in [("append", true, 1), ("append", true, 2), ("write at 0", false, 1), ("extend", false, 1)] {
            let case = format!("{what}, {fails} failed reads, locked={locked}");
            let (mut fs, _dir) = fresh_fs();
            if locked {
                fs.set_step_policy(Arc::new(AlwaysLocked));
            }
            let (ino, fh) = fs.test_create(1, "c", 0o644, 0, 0, 0).unwrap();
            let old = seeded(97, OLD);
            fs.test_write(fh, 0, &old).unwrap();
            fs.test_release(ino, fh).unwrap();
            let fh = fs.test_open(ino, libc::O_RDWR | if append { libc::O_APPEND } else { 0 }).unwrap().0;
            fs.meta().test_fail_inode_reads(ino, fails);
            let r = if what == "extend" {
                fs.test_setattr(ino, None, None, None, Some(2 * OLD as u64), Some(fh), None).map(|_| ())
            } else {
                fs.test_write(fh, 0, &seeded(98, 4 * KIB)).map(|_| ())
            };
            fs.meta().test_fail_inode_reads(ino, 0);
            fs.test_release(ino, fh).unwrap();
            let kept = fs.test_read(ino, 0, 1 << 20).is_ok_and(|b| b == old);
            if r != Err(libc::EIO) || !kept {
                wrong.push(format!("{case}: result {r:?}, file kept: {kept}"));
            }
        }
    }
    assert!(wrong.is_empty(), "wrong cases:\n{}", wrong.join("\n"));
}
