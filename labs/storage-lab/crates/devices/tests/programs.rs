//! The edges of the programs: empty input, bad input, ranges that are too
//! small, and lies when the usual lie is not possible.

pub mod common;

use common::*;
use lab_devices::DeviceMock;
use lab_facade::*;

fn run(dev: &DeviceMock, op: DevOp, set: RangeSet, params: &[u8]) -> (CmdStatus, u64) {
    let id = dev.submit(op, set, params).unwrap();
    let c = dev.poll().unwrap();
    assert_eq!(c.id, id);
    (c.status, c.result)
}

fn status(op: DevOp, inputs: &[&[u8]], out_len: usize, params: &[u8]) -> CmdStatus {
    let dev = device(1);
    let set = load(&dev, inputs, out_len);
    run(&dev, op, set, params).0
}

fn read_out(dev: &DeviceMock, len: usize) -> Vec<u8> {
    let mut buf = vec![0; len];
    dev.slm_read(OUT, &mut buf).unwrap();
    buf
}

type Inputs<'a> = &'a [&'a [u8]];

#[test]
fn empty_input_is_good_and_a_lie_about_it_is_still_a_lie() {
    let frame = zstd::bulk::compress(b"", 3).unwrap();
    let cases: [(DevOp, Inputs, Vec<u8>); 5] = [
        (DevOp::VerifyHash, &[b""], vec![]),
        (DevOp::Decompress, &[&frame], vec![]),
        (DevOp::GcFilter, &[b"", b""], le(&[0, 0])),
        (DevOp::ExistsBatch, &[b"", b""], le(&[0, 0])),
        (DevOp::Chunk, &[b""], le(&[64, 256, 1024])),
    ];
    for (op, inputs, params) in cases {
        let dev = device(1);
        let set = load(&dev, inputs, 0);
        assert_eq!(run(&dev, op, set, &params), (CmdStatus::Ok, 0), "{op:?}");
        dev.set_knob(op, Knob::Wrong);
        assert_eq!(run(&dev, op, set, &params), (CmdStatus::Ok, 1), "{op:?}");
    }
    let dev = device(1);
    let set = dev.make_range_set(&[]).unwrap();
    let op = DevOp::CompactCopy;
    assert_eq!(run(&dev, op, set, &le(&[0])), (CmdStatus::Ok, 0));
    dev.set_knob(op, Knob::Wrong);
    assert_eq!(run(&dev, op, set, &le(&[0])), (CmdStatus::Ok, 1));
}

#[test]
fn with_no_error_that_loses_data_the_lie_goes_the_other_way() {
    let dev = device(1);
    for op in dev.programs() {
        dev.set_knob(op, Knob::Wrong);
    }
    // Only good objects.
    let set = load(&dev, &[b"one"], 1);
    let params = objects(&[(ObjId::of(b"one"), 3)]);
    let got = run(&dev, DevOp::VerifyHash, set, &params);
    assert_eq!((got, read_out(&dev, 1)), ((CmdStatus::Ok, 1), vec![0]));
    // Only dead ids.
    let set = load(&dev, &[&ids(&[1]), b""], 1);
    let got = run(&dev, DevOp::GcFilter, set, &le(&[1, 0]));
    assert_eq!((got, read_out(&dev, 1)), ((CmdStatus::Ok, 0), vec![0]));
    // Only ids that are there.
    let set = load(&dev, &[&ids(&[1]), &ids(&[1])], 1);
    let got = run(&dev, DevOp::ExistsBatch, set, &le(&[1, 1]));
    assert_eq!((got, read_out(&dev, 1)), ((CmdStatus::Ok, 0), vec![0]));
    // One chunk has no cut to move.
    let set = load(&dev, &[b"one"], 37);
    let got = run(&dev, DevOp::Chunk, set, &le(&[64, 256, 1024]));
    assert_eq!(got, (CmdStatus::Ok, 1));
    let out = read_out(&dev, 37);
    assert_eq!(out[..4], le(&[3]));
    assert_ne!(out[4..], ObjId::of(b"one").0);
}

#[test]
fn chunks_are_the_ones_of_the_stream_chunker() {
    let mut data = vec![0; 300_000];
    Rng::new(5).fill(&mut data);
    let dev = device(1);
    let set = load(&dev, &[&data], 100 * 37);
    let (end, n) = run(&dev, DevOp::Chunk, set, &le(&[4096, 8192, 32768]));
    assert_eq!(end, CmdStatus::Ok);
    let mut want = Vec::new();
    for c in fastcdc::v2020::StreamCDC::new(&data[..], 4096, 8192, 32768) {
        let c = c.unwrap();
        want.extend(le(&[c.length as u32]));
        want.extend(ObjId::of(&c.data).0);
    }
    assert!(n > 10);
    assert_eq!(want.len(), n as usize * 37);
    assert_eq!(read_out(&dev, want.len()), want);
}

#[test]
fn the_bitmap_of_a_smaller_count_leaves_the_rest_of_the_range() {
    let dev = device(1);
    let set = load(&dev, &[&ids(&[1, 2, 3]), &ids(&[2, 3])], 3);
    // Two of the three ids of the table, one of the two live ids.
    let got = run(&dev, DevOp::GcFilter, set, &le(&[2, 1]));
    assert_eq!(got, (CmdStatus::Ok, 1));
    assert_eq!(read_out(&dev, 3), [0b01, 0xaa, 0xaa]);
}

#[test]
fn a_wrong_tag_byte_is_a_bad_object() {
    let mut id = ObjId::of(b"one");
    id.0[0] = 0;
    let dev = device(1);
    let set = load(&dev, &[b"one"], 1);
    let got = run(&dev, DevOp::VerifyHash, set, &objects(&[(id, 3)]));
    assert_eq!(got, (CmdStatus::Ok, 1));
}

#[test]
fn bad_parameters_and_bad_input_fail() {
    let frame = zstd::bulk::compress(b"text", 3).unwrap();
    let long = [&frame[..], b"x"].concat();
    let two = ids(&[2, 1]);
    let pair = le(&[2, 2]);
    let cases: &[(DevOp, Inputs, &[u8])] = &[
        (DevOp::VerifyHash, &[b""], &[0; 36]),
        (DevOp::Decompress, &[&frame], &[1]),
        (DevOp::Decompress, &[b"no frame"], &[]),
        (DevOp::Decompress, &[b""], &[]),
        (DevOp::Decompress, &[&frame[..frame.len() - 1]], &[]),
        (DevOp::Decompress, &[&long], &[]),
        (DevOp::GcFilter, &[b"", b""], &[0; 7]),
        // Lists that are not in order.
        (DevOp::GcFilter, &[&two, &ids(&[1, 2])], &pair),
        (DevOp::GcFilter, &[&ids(&[1, 2]), &two], &pair),
        (DevOp::ExistsBatch, &[&two, &two], &pair),
        (DevOp::ExistsBatch, &[b"", b""], &[0; 9]),
        (DevOp::Chunk, &[b"x"], &[0; 11]),
        (DevOp::Chunk, &[b"x"], &le(&[0, 0, 0])),
        (DevOp::Chunk, &[b"x"], &le(&[63, 256, 1024])),
        (DevOp::Chunk, &[b"x"], &le(&[64, 255, 1024])),
        (DevOp::Chunk, &[b"x"], &le(&[64, 256, 1023])),
        (DevOp::Chunk, &[b"x"], &le(&[64, 256, u32::MAX])),
        (DevOp::Chunk, &[b"x"], &le(&[512, 256, 1024])),
        (DevOp::Chunk, &[b"x"], &le(&[64, 2048, 1024])),
    ];
    for (op, inputs, params) in cases {
        let got = status(*op, inputs, 100, params);
        assert_eq!(got, CmdStatus::ProgramFailed, "{op:?} {params:?}");
    }
}

#[test]
fn a_range_that_is_too_small_is_invalid() {
    let frame = zstd::bulk::compress(b"text", 3).unwrap();
    let one = objects(&[(ObjId::of(b"one"), 3)]);
    let huge = le(&[u32::MAX, 0]);
    let cases: &[(DevOp, Inputs, usize, &[u8])] = &[
        (DevOp::VerifyHash, &[b"one"], 0, &one),
        (DevOp::VerifyHash, &[b"on"], 1, &one),
        (DevOp::Decompress, &[&frame], 3, &[]),
        (DevOp::GcFilter, &[&ids(&[1]), b""], 0, &le(&[1, 0])),
        (DevOp::GcFilter, &[&ids(&[1])[..32], b""], 1, &le(&[1, 0])),
        (DevOp::GcFilter, &[b"", b""], 1, &le(&[0, 1])),
        (DevOp::GcFilter, &[b"", b""], 1, &huge),
        (DevOp::ExistsBatch, &[b"", &ids(&[1])], 0, &le(&[0, 1])),
        (DevOp::ExistsBatch, &[b"", b""], 1, &le(&[0, u32::MAX])),
        (DevOp::Chunk, &[b"x"], 36, &le(&[64, 256, 1024])),
    ];
    for (op, inputs, out_len, params) in cases {
        let got = status(*op, inputs, *out_len, params);
        assert_eq!(got, CmdStatus::InvalidRange, "{op:?} {params:?}");
    }
    // A frame that fits with no byte to spare is good.
    assert_eq!(status(DevOp::Decompress, &[&frame], 4, &[]), CmdStatus::Ok);
}

#[test]
fn a_bad_compaction_copies_nothing() {
    let dev = device(1);
    dev.zone_append(1, b"data").unwrap();
    let set = dev.make_range_set(&[]).unwrap();
    let good = [le(&[2]), zone_range(1, 0, 4)].concat();
    let no_zone = dev.info().zones;
    for (params, end) in [
        (vec![], CmdStatus::ProgramFailed),
        (vec![0; 3], CmdStatus::ProgramFailed),
        ([&good[..], &[0]].concat(), CmdStatus::ProgramFailed),
        (le(&[no_zone]), CmdStatus::ProgramFailed),
        (
            [&good[..], &zone_range(1, 1, 4)].concat(),
            CmdStatus::InvalidRange,
        ),
        (
            [&good[..], &zone_range(1, u64::MAX, 4)].concat(),
            CmdStatus::InvalidRange,
        ),
        (
            [&good[..], &zone_range(no_zone, 0, 0)].concat(),
            CmdStatus::InvalidRange,
        ),
    ] {
        assert_eq!(run(&dev, DevOp::CompactCopy, set, &params), (end, 0));
    }
    assert!(dev.zone_read(2, 0, &mut [0]).is_err());
    assert_eq!(dev.counters().internal, 0);
}

#[test]
fn a_compaction_stops_at_the_end_of_the_zone() {
    let mut info = lab_devices::DEVICE_INFO;
    info.zone_bytes = 6;
    let dev = DeviceMock::new(info, 1);
    dev.activate(DevOp::CompactCopy, true).unwrap();
    dev.zone_append(1, b"abc").unwrap();
    let set = dev.make_range_set(&[]).unwrap();
    let copy = [le(&[2]), zone_range(1, 0, 3)].concat();
    let run = || run(&dev, DevOp::CompactCopy, set, &copy);
    assert_eq!(run(), (CmdStatus::Ok, 0));
    assert_eq!(run(), (CmdStatus::Ok, 3));
    assert_eq!(run(), (CmdStatus::ProgramFailed, 0));
}
