//! One crash of the world acts on both mocks.

use lab_devices::{DEVICE_INFO, DeviceMock, KV_INFO, KvLowerMock};
use lab_facade::*;
use lab_world::FaultWorld;
use std::sync::Arc;

#[test]
fn one_crash_acts_on_the_world_and_on_both_mocks() {
    let spec = WorldSpec {
        model: CrashModel::DirtyWindow,
        payload_on_disk: false,
        seed: 1,
    };
    let device = Arc::new(DeviceMock::new(DEVICE_INFO, 1));
    let kv = Arc::new(KvLowerMock::new(KV_INFO, 1));
    let w = FaultWorld::new(spec, Some(device.clone()), Some(kv.clone()));
    let (blobs, refs, log) = (w.blobs().unwrap(), w.refs().unwrap(), w.log().unwrap());
    let (d, k) = (w.device().unwrap(), w.kv().unwrap());

    d.zone_append(0, b"safe").unwrap();
    d.flush().unwrap();
    k.store(b"safe", b"1", KvCond::Always).unwrap();
    k.flush().unwrap();

    blobs.put("a", b"1", PutCond::Always).unwrap();
    refs.cas("r", None, b"1").unwrap();
    log.append(b"1").unwrap();
    d.slm_write(0, b"gone").unwrap();
    d.activate(DevOp::CompactCopy, true).unwrap();
    d.zone_append(0, b"more").unwrap();
    k.store(b"gone", b"1", KvCond::Always).unwrap();
    k.delete(b"safe").unwrap();

    w.crash();
    assert!(blobs.head("a").unwrap().is_none());
    assert!(refs.get("r").unwrap().is_none());
    log.read(Lsn(0), &mut |_, _| panic!("a log record"))
        .unwrap();
    let mut buf = [1; 4];
    d.slm_read(0, &mut buf).unwrap();
    assert_eq!(buf, [0; 4]);
    d.zone_read(0, 0, &mut buf).unwrap();
    assert_eq!(&buf, b"safe");
    let end = d.zone_append(0, b"").unwrap();
    assert!(end < 8, "a part of the bytes with no flush is lost");
    let set = d.make_range_set(&[]).unwrap();
    d.submit(DevOp::CompactCopy, set, &[]).unwrap();
    assert_eq!(d.poll().unwrap().status, CmdStatus::NotActive);
    assert!(!k.exist(b"gone").unwrap());
    assert!(k.exist(b"safe").unwrap());
}
