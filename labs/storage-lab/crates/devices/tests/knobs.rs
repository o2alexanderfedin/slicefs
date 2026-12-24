//! Each knob on each program. A test here fails when its knob does nothing.

pub mod common;

use common::{Case, case};
use lab_facade::*;

const SEEDS: u64 = 20;

fn normal(op: DevOp) {
    let c = case(op, 1);
    assert_eq!(c.out(), c.nothing());
    assert_eq!(c.run(Knob::Normal), (CmdStatus::Ok, c.right.0));
    assert_eq!(c.out(), c.right.1);
}

/// The command ends with this status, writes nothing, and works after it.
fn no_result(op: DevOp, knob: Knob, status: CmdStatus) {
    let c = case(op, 1);
    assert_eq!(c.run(knob), (status, 0));
    assert_eq!(c.out(), c.nothing());
    assert_eq!(c.run(Knob::Normal), (CmdStatus::Ok, c.right.0));
    assert_eq!(c.out(), c.right.1);
}

fn refuse(op: DevOp) {
    no_result(op, Knob::Refuse, CmdStatus::Refused);
}

fn fail(op: DevOp) {
    no_result(op, Knob::Fail, CmdStatus::ProgramFailed);
}

fn busy(op: DevOp) {
    no_result(op, Knob::Busy, CmdStatus::Busy);
}

fn wrong(op: DevOp) {
    for seed in 0..SEEDS {
        let c = case(op, seed);
        let (status, result) = c.run(Knob::Wrong);
        assert_eq!(status, CmdStatus::Ok);
        let out = c.out();
        assert_ne!(out, c.right.1, "seed {seed}");
        assert_ne!(out, c.nothing(), "seed {seed}");
        fits(&c, result, &out);
    }
}

/// The lie: the count fits the wrong output, and the error is the one that
/// loses data.
fn fits(c: &Case, result: u64, out: &[u8]) {
    let ones = |b: &[u8]| b.iter().map(|b| u64::from(b.count_ones())).sum::<u64>();
    match c.op {
        DevOp::VerifyHash => {
            assert_eq!((result, out), (0, &[1u8, 1, 1, 1][..]));
        }
        DevOp::GcFilter | DevOp::ExistsBatch => {
            assert_eq!(result, c.right.0 + 1);
            assert_eq!(ones(out), result);
            let lost = out.iter().zip(&c.right.1).any(|(o, r)| r & !o != 0);
            assert!(!lost, "a bit is only added");
        }
        DevOp::Decompress | DevOp::CompactCopy => assert_eq!(result, c.right.0),
        DevOp::Chunk => {
            assert_eq!(result, 3);
            // All the bytes are there, and each id fits its wrong chunk.
            let mut total = 0;
            for item in out.chunks(37) {
                let len = u32::from_le_bytes(item[..4].try_into().unwrap()) as usize;
                assert_eq!(item[4..], ObjId::of(&vec![0; len]).0);
                total += len;
            }
            assert_eq!(total, 2500);
        }
    }
}

fn lost_completion(op: DevOp) {
    let mut written = 0;
    for seed in 0..SEEDS {
        let c = case(op, seed);
        c.dev.set_knob(op, Knob::LostCompletion);
        c.submit();
        assert!(c.dev.poll().is_none());
        assert!(c.dev.poll().is_none());
        // A lost command holds its range set no longer.
        assert_eq!(c.dev.drop_range_set(c.set).unwrap(), CmdStatus::Ok);
        let out = c.out();
        if out == c.right.1 {
            written += 1;
        } else {
            assert_eq!(out, c.nothing());
        }
    }
    assert!(0 < written && written < SEEDS, "{written} of {SEEDS}");
}

macro_rules! knobs {
    ($($name:ident: $op:ident: $($knob:ident)*;)*) => {$(
        mod $name {
            use super::*;
            $(
                #[test]
                fn $knob() {
                    super::$knob(DevOp::$op);
                }
            )*
        }
    )*};
}

knobs! {
    verify_hash: VerifyHash: normal refuse fail wrong busy lost_completion;
    decompress: Decompress: normal refuse fail wrong busy lost_completion;
    gc_filter: GcFilter: normal refuse fail wrong busy lost_completion;
    exists_batch: ExistsBatch: normal refuse fail wrong busy lost_completion;
    compact_copy: CompactCopy: normal refuse fail wrong busy lost_completion;
    chunk: Chunk: normal refuse fail wrong busy lost_completion;
}

#[test]
fn a_knob_acts_on_its_own_program_only() {
    let c = case(DevOp::GcFilter, 1);
    c.dev.set_knob(DevOp::ExistsBatch, Knob::Refuse);
    assert_eq!(c.run(Knob::Normal).0, CmdStatus::Ok);
}

#[test]
fn a_knob_acts_on_the_commands_after_it() {
    let c = case(DevOp::GcFilter, 1);
    c.submit();
    c.dev.set_knob(DevOp::GcFilter, Knob::Refuse);
    assert_eq!(c.dev.poll().unwrap().status, CmdStatus::Ok);
}

#[test]
fn poll_goes_on_after_a_lost_completion() {
    let c = case(DevOp::GcFilter, 1);
    for _ in 0..5 {
        c.dev.set_knob(c.op, Knob::LostCompletion);
        c.submit();
        c.dev.set_knob(c.op, Knob::Normal);
        let id = c.submit();
        assert_eq!(c.dev.poll().unwrap().id, id);
        assert!(c.dev.poll().is_none());
    }
}
