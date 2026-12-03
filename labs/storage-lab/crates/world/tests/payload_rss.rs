//! With `payload_on_disk` a large stream needs no RAM. The peak RSS is of
//! the whole process, so this file has no other test.

use lab_facade::*;
use lab_world::{FaultWorld, rss};

const MIB: u64 = 1 << 20;
const CALL: usize = 1 << 20;

/// Puts `total` bytes as blobs, writes as many to a local file, makes an
/// upload of two parts, reads all back in ranges, and gives the growth of the
/// peak RSS.
fn growth(model: CrashModel, total: u64) -> u64 {
    let before = rss::peak_rss_bytes();
    let spec = WorldSpec {
        model,
        payload_on_disk: true,
        seed: 1,
    };
    let w = FaultWorld::new(spec, None, None);
    let w: &dyn World = &*w;
    let (b, l) = (w.blobs().unwrap(), w.local().unwrap());
    let mut src = SeededSource::new(9, total);
    let mut buf = vec![0; CALL];
    let mut got = vec![0; CALL];
    l.create("file").unwrap();
    let offsets = || (0..total).step_by(CALL);
    for off in offsets() {
        src.read_at(off, &mut buf).unwrap();
        b.put(&format!("b{off}"), &buf, PutCond::Always).unwrap();
        l.write_at("file", off, &buf).unwrap();
    }
    let u = b.upload_begin("joined").unwrap();
    let mut part = vec![0; b.limits().min_part_bytes as usize];
    src.read_at(0, &mut part).unwrap();
    let parts = [1, 2].map(|n| (n, b.upload_part(&u, n, &part).unwrap()));
    b.upload_complete(&u, &parts, PutCond::Always).unwrap();
    b.sync().unwrap();
    l.sync("file").unwrap();
    l.sync_dir().unwrap();
    w.crash();
    for off in offsets() {
        src.read_at(off, &mut buf).unwrap();
        assert_eq!(b.get_range(&format!("b{off}"), 0, &mut got).unwrap(), CALL);
        assert!(got == buf, "blob {off}");
        assert_eq!(l.read_at("file", off, &mut got).unwrap(), CALL);
        assert!(got == buf, "file {off}");
    }
    src.read_at(0, &mut buf).unwrap();
    let n = b.get_range("joined", part.len() as u64, &mut got).unwrap();
    assert!(n == CALL && got == buf, "the second part");
    rss::peak_rss_bytes() - before
}

#[test]
fn payload_on_disk_64mib() {
    let before = rss::peak_rss_bytes();
    assert!((MIB..64 << 30).contains(&before), "the unit: {before}");
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        let n = growth(model, 64 * MIB);
        println!("{model:?}: the peak RSS rose by {} KiB", n >> 10);
        assert!(n < 32 * MIB, "{n}");
    }
}

#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn payload_on_disk_1gib() {
    let n = growth(CrashModel::AckDurable, 1024 * MIB);
    println!("the peak RSS rose by {} KiB", n >> 10);
    assert!(n < 256 * MIB, "{n}");
}
