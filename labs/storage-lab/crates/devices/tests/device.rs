//! Limits, order, use, memory, zones, power loss and counters.

pub mod common;

use common::*;
use lab_devices::{DEVICE_INFO, DeviceMock};
use lab_facade::*;

fn kind<T>(r: Result<T>) -> ErrorKind {
    r.err().expect("an error").kind
}

fn range(off: u64, len: u64) -> SlmRange {
    SlmRange { off, len }
}

#[test]
fn the_stock_limits() {
    let i = DeviceMock::new(DEVICE_INFO, 1).info();
    assert_eq!(i.slm_bytes, 16 << 20);
    assert_eq!(i.max_transfer_bytes, 4 << 20);
    assert_eq!((i.max_ranges, i.max_range_sets), (64, 32));
    assert_eq!((i.max_active, i.max_param_bytes), (8, 4096));
}

#[test]
fn a_program_that_is_not_active_does_not_run() {
    let c = case(DevOp::GcFilter, 1);
    assert_eq!(c.dev.activate(c.op, false).unwrap(), CmdStatus::Ok);
    assert_eq!(c.run(Knob::Normal), (CmdStatus::NotActive, 0));
    assert_eq!(c.out(), c.nothing());
    c.dev.activate(c.op, true).unwrap();
    assert_eq!(c.run(Knob::Normal).0, CmdStatus::Ok);
}

#[test]
fn one_program_over_max_active_is_refused() {
    let mut info = DEVICE_INFO;
    info.max_active = 2;
    let dev = DeviceMock::new(info, 1);
    let on = |op| dev.activate(op, true).unwrap();
    assert_eq!(on(DevOp::Chunk), CmdStatus::Ok);
    assert_eq!(on(DevOp::GcFilter), CmdStatus::Ok);
    assert_eq!(on(DevOp::Chunk), CmdStatus::Ok, "it is active already");
    assert_eq!(on(DevOp::Decompress), CmdStatus::Refused);
    dev.activate(DevOp::Chunk, false).unwrap();
    assert_eq!(on(DevOp::Decompress), CmdStatus::Ok);
}

#[test]
fn a_set_or_a_program_in_use_stays() {
    let c = case(DevOp::GcFilter, 1);
    c.submit();
    assert_eq!(c.dev.drop_range_set(c.set).unwrap(), CmdStatus::InUse);
    assert_eq!(c.dev.activate(c.op, false).unwrap(), CmdStatus::InUse);
    assert_eq!(c.dev.poll().unwrap().status, CmdStatus::Ok);
    assert_eq!(c.dev.drop_range_set(c.set).unwrap(), CmdStatus::Ok);
    assert_eq!(c.dev.activate(c.op, false).unwrap(), CmdStatus::Ok);
    let again = c.dev.drop_range_set(c.set).unwrap();
    assert_eq!(again, CmdStatus::InvalidRange);
}

#[test]
fn a_command_needs_a_set_with_the_right_number_of_ranges() {
    let c = case(DevOp::GcFilter, 1);
    let none = RangeSet(999);
    let empty = c.dev.make_range_set(&[]).unwrap();
    let long = c.dev.make_range_set(&[range(0, 1); 4]).unwrap();
    for set in [none, empty, long] {
        c.dev.submit(c.op, set, &c.params).unwrap();
        assert_eq!(c.dev.poll().unwrap().status, CmdStatus::InvalidRange);
    }
}

#[test]
fn ranges_and_sets_over_the_limits_are_refused() {
    let dev = device(1);
    let slm = DEVICE_INFO.slm_bytes;
    assert!(dev.make_range_set(&[range(slm, 0), range(0, slm)]).is_ok());
    for bad in [range(slm, 1), range(0, slm + 1), range(u64::MAX, 2)] {
        assert_eq!(kind(dev.make_range_set(&[bad])), ErrorKind::Io);
    }
    let many = [range(0, 1); 65];
    assert!(dev.make_range_set(&many[..64]).is_ok());
    assert_eq!(kind(dev.make_range_set(&many)), ErrorKind::Unsupported);
    let sets: Vec<_> = (2..32).map(|_| dev.make_range_set(&[]).unwrap()).collect();
    assert_eq!(kind(dev.make_range_set(&[])), ErrorKind::Unsupported);
    dev.drop_range_set(sets[0]).unwrap();
    assert!(dev.make_range_set(&[]).is_ok());
}

#[test]
fn parameters_over_the_limit_are_refused() {
    let dev = device(1);
    let set = dev.make_range_set(&[]).unwrap();
    let end = |len: usize| {
        dev.submit(DevOp::CompactCopy, set, &vec![0; len]).unwrap();
        dev.poll().unwrap().status
    };
    // 4096 bytes get to the program, and it finds them bad.
    assert_eq!(end(4096), CmdStatus::ProgramFailed);
    assert_eq!(end(4097), CmdStatus::Refused);
}

#[test]
fn a_host_transfer_over_the_limit_or_outside_is_refused() {
    let dev = device(1);
    let max = DEVICE_INFO.max_transfer_bytes as usize;
    let slm = DEVICE_INFO.slm_bytes;
    let mut big = vec![0; max + 1];
    assert_eq!(kind(dev.slm_write(0, &big)), ErrorKind::Unsupported);
    assert_eq!(kind(dev.slm_read(0, &mut big)), ErrorKind::Unsupported);
    assert_eq!(kind(dev.zone_append(0, &big)), ErrorKind::Unsupported);
    assert_eq!(kind(dev.zone_read(0, 0, &mut big)), ErrorKind::Unsupported);
    dev.slm_write(slm - max as u64, &big[..max]).unwrap();
    assert_eq!(kind(dev.slm_write(slm, &[0])), ErrorKind::Io);
    assert_eq!(kind(dev.slm_read(u64::MAX, &mut [0])), ErrorKind::Io);
    assert_eq!(dev.counters().host_to_device, max as u64);
}

#[test]
fn zones_give_the_offset_and_have_an_end() {
    let mut info = DEVICE_INFO;
    (info.zones, info.zone_bytes) = (2, 10);
    let dev = DeviceMock::new(info, 1);
    assert_eq!(dev.zone_append(0, b"abcd").unwrap(), 0);
    assert_eq!(dev.zone_append(0, b"efgh").unwrap(), 4);
    assert_eq!(dev.zone_append(1, b"z").unwrap(), 0);
    assert_eq!(kind(dev.zone_append(0, b"ijk")), ErrorKind::NoSpace);
    assert_eq!(dev.zone_append(0, b"ij").unwrap(), 8);
    let mut buf = [0; 4];
    dev.zone_read(0, 3, &mut buf).unwrap();
    assert_eq!(&buf, b"defg");
    assert_eq!(kind(dev.zone_read(0, 7, &mut buf)), ErrorKind::Io);
    assert_eq!(kind(dev.zone_read(2, 0, &mut [])), ErrorKind::Io);
    assert_eq!(kind(dev.zone_append(2, b"")), ErrorKind::Io);
    assert_eq!(kind(dev.zone_reset(2)), ErrorKind::Io);
    dev.zone_reset(0).unwrap();
    assert_eq!(kind(dev.zone_read(0, 0, &mut [0])), ErrorKind::Io);
    assert_eq!(dev.zone_append(0, b"new").unwrap(), 0);
}

#[test]
fn copies_stay_inside_and_check_both_sides() {
    let dev = device(1);
    dev.zone_append(0, b"abcdef").unwrap();
    dev.copy_zone_to_slm(0, 2, range(100, 3)).unwrap();
    let mut buf = [0; 3];
    dev.slm_read(100, &mut buf).unwrap();
    assert_eq!(&buf, b"cde");
    assert_eq!(dev.copy_slm_to_zone(range(101, 2), 0).unwrap(), 6);
    let mut buf = [0; 8];
    dev.zone_read(0, 0, &mut buf).unwrap();
    assert_eq!(&buf, b"abcdefde");
    let slm = DEVICE_INFO.slm_bytes;
    for bad in [
        dev.copy_zone_to_slm(0, 6, range(0, 3)),
        dev.copy_zone_to_slm(0, 0, range(slm - 1, 2)),
        dev.copy_zone_to_slm(99, 0, range(0, 0)),
        dev.copy_slm_to_zone(range(slm - 1, 2), 0).map(drop),
        dev.copy_slm_to_zone(range(0, 1), 99).map(drop),
    ] {
        assert_eq!(kind(bad), ErrorKind::Io);
    }
    let full = dev.copy_slm_to_zone(range(0, DEVICE_INFO.zone_bytes), 0);
    assert_eq!(kind(full), ErrorKind::NoSpace);
    // Only the two good copies count.
    assert_eq!(dev.counters().internal, 5);
}

#[test]
fn two_commands_can_end_in_the_other_order() {
    let mut other = 0;
    for seed in 0..20 {
        let c = case(DevOp::GcFilter, seed);
        let ids = [c.submit(), c.submit()];
        let ends = [c.dev.poll().unwrap().id, c.dev.poll().unwrap().id];
        assert!(c.dev.poll().is_none());
        if ends != ids {
            assert_eq!(ends, [ids[1], ids[0]]);
            other += 1;
        }
    }
    assert!(0 < other && other < 20, "{other} of 20");
}

#[test]
fn the_same_seed_gives_the_same_order() {
    let order = |seed| {
        let c = case(DevOp::GcFilter, seed);
        (0..10).for_each(|_| {
            c.submit();
        });
        std::iter::from_fn(move || c.dev.poll().map(|e| e.id.0)).collect::<Vec<_>>()
    };
    assert_eq!(order(7), order(7));
    assert_ne!(order(7), order(8));
}

#[test]
fn a_program_reads_its_input_when_it_runs() {
    let c = case(DevOp::VerifyHash, 1);
    c.submit();
    // The bad object gets one more error on the first one.
    c.dev.slm_write(0, b"F").unwrap();
    assert_eq!(c.dev.poll().unwrap().result, 2);
}

#[test]
fn memory_sets_activation_and_commands_are_gone_after_power_loss() {
    let c = case(DevOp::GcFilter, 1);
    c.submit();
    c.dev.power_loss();
    assert!(c.dev.poll().is_none(), "a command in the queue is gone");
    let mut buf = [1; 33];
    c.dev.slm_read(0, &mut buf).unwrap();
    assert_eq!(buf, [0; 33]);
    assert_eq!(c.run(Knob::Normal).0, CmdStatus::NotActive);
    c.dev.activate(c.op, true).unwrap();
    assert_eq!(c.run(Knob::Normal).0, CmdStatus::InvalidRange);
    let dropped = c.dev.drop_range_set(c.set).unwrap();
    assert_eq!(dropped, CmdStatus::InvalidRange);
    assert_ne!(c.dev.make_range_set(&[]).unwrap(), c.set);
}

/// The bytes of zone 0.
fn zone(dev: &DeviceMock) -> Vec<u8> {
    let mut all = Vec::new();
    let mut byte = [0];
    while dev.zone_read(0, all.len() as u64, &mut byte).is_ok() {
        all.push(byte[0]);
    }
    all
}

#[test]
fn zone_data_after_a_flush_stays_and_before_a_flush_may_be_lost() {
    let mut lengths = std::collections::BTreeSet::new();
    for seed in 0..40 {
        let dev = DeviceMock::new(DEVICE_INFO, seed);
        dev.zone_append(0, b"safe").unwrap();
        dev.flush().unwrap();
        dev.zone_append(0, b"not").unwrap();
        dev.power_loss();
        let data = zone(&dev);
        assert!(b"safenot".starts_with(&data[..]) && data.len() >= 4);
        lengths.insert(data.len());
        // What is there after a power loss is durable.
        dev.power_loss();
        assert_eq!(zone(&dev), data);
        let at = dev.zone_append(0, b"x").unwrap();
        assert_eq!(at, data.len() as u64);
    }
    assert!(lengths.contains(&4) && lengths.contains(&7), "{lengths:?}");
}

#[test]
fn a_reset_with_no_flush_may_be_lost() {
    let (mut lost, mut kept) = (0, 0);
    for seed in 0..40 {
        let dev = DeviceMock::new(DEVICE_INFO, seed);
        dev.zone_append(0, b"old").unwrap();
        dev.flush().unwrap();
        dev.zone_append(0, b"er").unwrap();
        dev.zone_reset(0).unwrap();
        dev.zone_append(0, b"new").unwrap();
        dev.zone_reset(0).unwrap();
        dev.power_loss();
        match &zone(&dev)[..] {
            b"old" => lost += 1,
            b"" => kept += 1,
            other => panic!("{other:?}"),
        }
    }
    assert!(lost > 0 && kept > 0, "{lost} and {kept}");
    let dev = DeviceMock::new(DEVICE_INFO, 1);
    dev.zone_append(0, b"old").unwrap();
    dev.flush().unwrap();
    dev.zone_reset(0).unwrap();
    dev.flush().unwrap();
    dev.power_loss();
    assert!(zone(&dev).is_empty());
}

#[test]
fn the_counters_show_the_three_ways_of_the_bytes() {
    let dev = DeviceMock::new(DEVICE_INFO, 1);
    let mut want = DeviceCounters::default();
    dev.slm_write(0, &[0; 10]).unwrap();
    want.host_to_device += 10;
    assert_eq!(dev.counters(), want);
    dev.zone_append(0, &[0; 100]).unwrap();
    want.host_to_device += 100;
    assert_eq!(dev.counters(), want);
    dev.slm_read(0, &mut [0; 7]).unwrap();
    want.device_to_host += 7;
    assert_eq!(dev.counters(), want);
    dev.zone_read(0, 0, &mut [0; 70]).unwrap();
    want.device_to_host += 70;
    assert_eq!(dev.counters(), want);
    dev.copy_zone_to_slm(0, 0, range(0, 50)).unwrap();
    want.internal += 50;
    assert_eq!(dev.counters(), want);
    dev.copy_slm_to_zone(range(0, 30), 1).unwrap();
    want.internal += 30;
    assert_eq!(dev.counters(), want);
    // A compaction moves its bytes inside. Only its parameters are sent.
    dev.activate(DevOp::CompactCopy, true).unwrap();
    let set = dev.make_range_set(&[]).unwrap();
    let params = [le(&[2]), zone_range(0, 0, 100), zone_range(1, 0, 30)].concat();
    dev.submit(DevOp::CompactCopy, set, &params).unwrap();
    assert_eq!(dev.poll().unwrap().status, CmdStatus::Ok);
    want.internal += 130;
    want.host_to_device += 36;
    want.commands += 1;
    assert_eq!(dev.counters(), want);
    // A call that fails moves nothing.
    assert!(dev.slm_read(u64::MAX, &mut [0]).is_err());
    assert!(dev.zone_append(99, &[0]).is_err());
    assert_eq!(dev.counters(), want);
}
