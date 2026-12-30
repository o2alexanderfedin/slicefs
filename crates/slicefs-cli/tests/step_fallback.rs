//! The criterion tests of Phase 72 (#655): a write whose steps are dropped K
//! times in a row runs its next step with the cell locked, and finishes.
//!
//! A step is dropped when the state it checked changed while its I/O ran with
//! the cell unlocked. `test_drop_steps` makes a step look like that. With the
//! old rule, 16 dropped steps in a row gave EIO. With the fallback, the step
//! after the K-th drop runs with the cell locked: nothing can change the state
//! then, so it cannot be dropped, and the write returns success.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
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
