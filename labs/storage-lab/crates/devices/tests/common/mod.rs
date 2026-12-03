//! One small example per program. The right answers are written by hand.

#![allow(dead_code)]

use lab_devices::{DEVICE_INFO, DeviceMock};
use lab_facade::*;

/// Where the output range of an example starts.
pub const OUT: u64 = 8 << 20;
/// What the output range holds before the program runs.
const OLD: u8 = 0xaa;

/// One command, ready to run.
pub struct Case {
    pub dev: DeviceMock,
    pub op: DevOp,
    pub set: RangeSet,
    pub params: Vec<u8>,
    /// The right result and the right output.
    pub right: (u64, Vec<u8>),
}

impl Case {
    pub fn submit(&self) -> CmdId {
        self.dev.submit(self.op, self.set, &self.params).unwrap()
    }

    /// Runs the command with a knob and gives the status and the result.
    pub fn run(&self, knob: Knob) -> (CmdStatus, u64) {
        self.dev.set_knob(self.op, knob);
        let id = self.submit();
        let c = self.dev.poll().expect("a completion");
        assert_eq!(c.id, id);
        assert!(self.dev.poll().is_none(), "one completion per command");
        (c.status, c.result)
    }

    /// The output as it is now. Empty when a zone has no such bytes.
    pub fn out(&self) -> Vec<u8> {
        let mut buf = vec![0; self.right.1.len()];
        if self.op == DevOp::CompactCopy {
            match self.dev.zone_read(3, self.right.0, &mut buf) {
                Ok(()) => buf,
                Err(_) => Vec::new(),
            }
        } else {
            self.dev.slm_read(OUT, &mut buf).unwrap();
            buf
        }
    }

    /// The output when nothing was written.
    pub fn nothing(&self) -> Vec<u8> {
        match self.op {
            DevOp::CompactCopy => Vec::new(),
            _ => vec![OLD; self.right.1.len()],
        }
    }
}

/// An id that is made from one number, so ids are in the order of numbers.
pub fn id(n: u8) -> [u8; 33] {
    let mut id = [n; 33];
    id[0] = 0x1e;
    id
}

pub fn ids(list: &[u8]) -> Vec<u8> {
    list.iter().flat_map(|n| id(*n)).collect()
}

pub fn le(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|n| n.to_le_bytes()).collect()
}

/// The parameters of VerifyHash.
pub fn objects(list: &[(ObjId, usize)]) -> Vec<u8> {
    let item = |(id, len): &(ObjId, usize)| [&id.0[..], &(*len as u32).to_le_bytes()].concat();
    list.iter().flat_map(item).collect()
}

/// A range of a zone, in the parameters of CompactCopy.
pub fn zone_range(zone: u32, off: u64, len: u32) -> Vec<u8> {
    let mut v = zone.to_le_bytes().to_vec();
    v.extend(off.to_le_bytes());
    v.extend(len.to_le_bytes());
    v
}

/// Puts the input in the SLM, with an output range of `out_len` bytes.
pub fn load(dev: &DeviceMock, inputs: &[&[u8]], out_len: usize) -> RangeSet {
    let mut ranges = Vec::new();
    let mut off = 0;
    for data in inputs {
        dev.slm_write(off, data).unwrap();
        let len = data.len() as u64;
        ranges.push(SlmRange { off, len });
        off += len;
    }
    dev.slm_write(OUT, &vec![OLD; out_len]).unwrap();
    ranges.push(SlmRange {
        off: OUT,
        len: out_len as u64,
    });
    dev.make_range_set(&ranges).unwrap()
}

pub fn device(seed: u64) -> DeviceMock {
    let dev = DeviceMock::new(DEVICE_INFO, seed);
    for op in dev.programs() {
        assert_eq!(dev.activate(op, true).unwrap(), CmdStatus::Ok);
    }
    dev
}

/// The example of a program.
pub fn case(op: DevOp, seed: u64) -> Case {
    let dev = device(seed);
    let (set, params, right) = match op {
        DevOp::VerifyHash => {
            let params = objects(&[
                (ObjId::of(b"first"), 5),
                (ObjId::of(b"not this"), 6),
                (ObjId::of(b""), 0),
                (ObjId::of(b"last one"), 8),
            ]);
            let set = load(&dev, &[b"firstsecondlast one"], 4);
            (set, params, (1, vec![1, 0, 1, 1]))
        }
        DevOp::Decompress => {
            let plain = b"many words ".repeat(100);
            let frame = zstd::bulk::compress(&plain, 3).unwrap();
            let set = load(&dev, &[&frame], plain.len());
            (set, Vec::new(), (1100, plain))
        }
        DevOp::GcFilter => {
            let table = ids(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
            let live = ids(&[0, 2, 4, 6, 8, 100]);
            let set = load(&dev, &[&table, &live], 2);
            (set, le(&[10, 6]), (5, vec![0b1010_1010, 0b10]))
        }
        DevOp::ExistsBatch => {
            let table = ids(&[0, 2, 4, 6, 8]);
            let queries = ids(&[3, 2, 9, 0, 8, 2, 1, 5, 6]);
            let set = load(&dev, &[&table, &queries], 2);
            (set, le(&[5, 9]), (5, vec![0b0011_1010, 1]))
        }
        DevOp::CompactCopy => {
            dev.zone_append(1, b"aaaabbbbcccc").unwrap();
            dev.zone_append(2, b"ddddeeee").unwrap();
            dev.zone_append(3, b"xx").unwrap();
            let set = dev.make_range_set(&[]).unwrap();
            let params = [le(&[3]), zone_range(2, 4, 4), zone_range(1, 0, 4)].concat();
            (set, params, (2, b"eeeeaaaa".to_vec()))
        }
        DevOp::Chunk => {
            // Zeros have no cut, so each chunk has the greatest size.
            let data = [0; 2500];
            let set = load(&dev, &[&data], 3 * 37);
            let item = |len: usize| [le(&[len as u32]), ObjId::of(&data[..len]).0.to_vec()];
            let right = [1024, 1024, 452].map(|len| item(len).concat()).concat();
            (set, le(&[64, 256, 1024]), (3, right))
        }
    };
    Case {
        dev,
        op,
        set,
        params,
        right,
    }
}
