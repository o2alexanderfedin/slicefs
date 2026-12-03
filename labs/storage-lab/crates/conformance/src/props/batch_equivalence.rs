//! put, get, exists and verify give the same for batch sizes 1, 2,
//! max_batch_items, and through the split helper over the limit.
//!
//! A session with a limit over [`MOST`] items or [`MOST_BYTES`] bytes gets
//! batches of that size only, so that the memory of the test is bounded.

use super::common::{Check, Got, Say, data, get, ids, outcome, slices, writer};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Exec, ObjId, Session, Verdict, exists_all, put_all, verify_all};

pub(crate) const PROPERTY: Property = Property {
    name: "batch_equivalence",
    rule: "put, get, exists and verify give the same for batch sizes 1, 2, max_batch_items, and through the split helper over the limit",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// The most items of a batch of this test.
const MOST: usize = 4096;
/// The most bytes of a batch of this test.
const MOST_BYTES: usize = 16 << 20;
/// The items for the small batches.
const FEW: usize = 25;
/// The most bytes of a small item.
const ITEM: usize = 48;

/// Small items. Each fifth one is the same as the one before.
fn items(n: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| {
            let i = if i % 5 == 4 { i - 1 } else { i };
            data(50_000 + i as u64, 16 + i % 32)
        })
        .collect()
}

/// What to ask for, and the right answers.
struct Questions {
    ids: Vec<ObjId>,
    data: Vec<Option<Vec<u8>>>,
    there: Vec<bool>,
    verdicts: Vec<Verdict>,
}

impl Questions {
    /// The ids of the items. Each third one is an id that was never put.
    fn new(items: &[Vec<u8>]) -> Self {
        let mut q = Questions {
            ids: ids(items),
            data: items.iter().cloned().map(Some).collect(),
            there: vec![true; items.len()],
            verdicts: vec![Verdict::Good; items.len()],
        };
        for i in (2..items.len()).step_by(3) {
            q.ids[i] = ObjId::of(&data(90_000 + i as u64, ITEM + 1));
            q.data[i] = None;
            q.there[i] = false;
            q.verdicts[i] = Verdict::Missing;
        }
        q
    }
}

/// Compares answers with the right ones.
fn same<T: PartialEq>(call: &str, got: &[T], want: &[T]) -> Check {
    if got.len() != want.len() {
        return Err(format!(
            "{call} gave {} answers for {} items",
            got.len(),
            want.len()
        ));
    }
    match got.iter().zip(want).position(|(a, b)| a != b) {
        Some(i) => Err(format!("{call} gave a wrong answer for item {i}")),
        None => Ok(()),
    }
}

/// Direct calls with batches of `size` items.
fn direct(s: &dyn Session, items: &[Vec<u8>], size: usize) -> Check {
    let mut put = Vec::new();
    for part in items.chunks(size) {
        let mut out = Vec::new();
        s.put(&slices(part), &mut out).say("put")?;
        same("put", &out, &ids(part))?;
        put.extend(out);
    }
    same("put", &put, &ids(items))?;
    let q = Questions::new(items);
    for via in [Exec::Host, Exec::Auto] {
        let (mut data, mut there, mut verdicts) = (Vec::new(), Vec::new(), Vec::new());
        let mut out = Vec::new();
        for part in q.ids.chunks(size) {
            let mut got = Got::new(part.len());
            s.get(part, via, &mut |i, d| got.add(i, d)).say("get")?;
            data.extend(got.done()?);
            s.exists(part, via, &mut out).say("exists")?;
            there.append(&mut out);
            let mut out = Vec::new();
            s.verify(part, via, &mut out).say("verify")?;
            verdicts.append(&mut out);
        }
        same("get", &data, &q.data)?;
        same("exists", &there, &q.there)?;
        same("verify", &verdicts, &q.verdicts)?;
    }
    Ok(())
}

/// The helpers that split, with more items than a limit.
fn split(s: &dyn Session, items: &[Vec<u8>]) -> Check {
    let mut out = Vec::new();
    put_all(s, &slices(items), &mut out).say("put_all")?;
    same("put_all", &out, &ids(items))?;
    let q = Questions::new(items);
    for via in [Exec::Host, Exec::Auto] {
        same("get_all", &get(s, &q.ids, via)?, &q.data)?;
        let mut there = Vec::new();
        exists_all(s, &q.ids, via, &mut there).say("exists_all")?;
        same("exists_all", &there, &q.there)?;
        let mut verdicts = Vec::new();
        verify_all(s, &q.ids, via, &mut verdicts).say("verify_all")?;
        same("verify_all", &verdicts, &q.verdicts)?;
    }
    Ok(())
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    // Each size gets a new store, so each put is a first put.
    let on_new = |what: String, f: &dyn Fn(&dyn Session) -> Check| {
        let s = writer(lab, &lab.new_world(model))?;
        f(&*s).map_err(|e| format!("{what}: {e}"))
    };
    let info = writer(lab, &lab.new_world(model))?.info();
    let max = info
        .max_batch_items
        .min(info.max_batch_bytes / ITEM)
        .clamp(1, MOST);
    for (size, n) in [(1, FEW), (2, FEW), (max, max)] {
        if size <= max {
            on_new(format!("batches of {size}"), &|s| {
                direct(s, &items(n), size)
            })?;
        }
    }
    on_new(format!("{} items, the limit is {max}", max + 1), &|s| {
        split(s, &items(max + 1))
    })?;
    // Over the limit of the bytes.
    let bytes = info.max_batch_bytes.min(MOST_BYTES);
    let one = info.max_object_bytes.min(bytes).clamp(1, 64 << 10);
    let large: Vec<Vec<u8>> = (0..bytes / one + 1)
        .map(|i| data(70_000 + i as u64, one))
        .collect();
    on_new(
        format!("{} bytes, the limit is {bytes}", large.len() * one),
        &|s| split(s, &large),
    )
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model))
}
