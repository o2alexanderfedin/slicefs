//! The criterion tests of Phase 72 (#655): a write whose steps are dropped K
//! times in a row runs its next step with the cell locked, and finishes.
//!
//! A step is dropped when the state it checked changed while its I/O ran with
//! the cell unlocked. `test_drop_steps` makes a step look like that. With the
//! old rule, 16 dropped steps in a row gave EIO. With the fallback, the step
//! after the K-th drop runs with the cell locked: nothing can change the state
//! then, so it cannot be dropped, and the write returns success.

mod common;

use std::sync::{Arc, Mutex};

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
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
