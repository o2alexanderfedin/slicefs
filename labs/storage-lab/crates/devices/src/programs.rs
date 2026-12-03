//! The programs that work on the device memory, by the table in
//! `lab_facade::device`, and the lie that each one tells with `Knob::Wrong`.
//!
//! A program gets its input ranges and a copy of its output range, which is
//! the last range of the set. It never panics: a range that is too small is
//! InvalidRange, and bad parameters or bad input are ProgramFailed.
//!
//! A lie fits together: the output and the count agree. It goes in the
//! direction that loses data, when there is one.

use fastcdc::v2020;
use lab_facade::{CmdStatus, DevOp, Rng};
use std::io::Read;

type Done = Result<u64, CmdStatus>;

const ID: usize = 33;
/// The length and the id of an object or of a chunk.
const ITEM: usize = ID + 4;

/// How many ranges a set of this program has.
pub fn ranges(op: DevOp) -> usize {
    match op {
        DevOp::VerifyHash | DevOp::Decompress | DevOp::Chunk => 2,
        DevOp::GcFilter | DevOp::ExistsBatch => 3,
        DevOp::CompactCopy => 0,
    }
}

/// Runs a program of the device memory. `CompactCopy` is not one of them.
pub fn run(op: DevOp, input: &[&[u8]], out: &mut [u8], params: &[u8]) -> Done {
    match op {
        DevOp::VerifyHash => verify_hash(input[0], out, params),
        DevOp::Decompress => decompress(input[0], out, params),
        DevOp::GcFilter => gc_filter(input[0], input[1], out, params),
        DevOp::ExistsBatch => exists_batch(input[0], input[1], out, params),
        DevOp::Chunk => chunk(input[0], out, params),
        DevOp::CompactCopy => Err(CmdStatus::ProgramFailed),
    }
}

/// Makes the right output wrong, and gives the wrong result.
pub fn lie(
    op: DevOp,
    rng: &mut Rng,
    input: &[&[u8]],
    out: &mut [u8],
    params: &[u8],
    right: u64,
) -> u64 {
    match op {
        DevOp::VerifyHash => {
            // A bad object is called good. With no bad one, a good one is bad.
            let verdicts = &mut out[..params.len() / ITEM];
            let Some(i) = pick(rng, verdicts.len(), |i| verdicts[i] == 0) else {
                return right + 1;
            };
            verdicts[i] ^= 1;
            match verdicts[i] {
                1 => right - 1,
                _ => right + 1,
            }
        }
        DevOp::GcFilter | DevOp::ExistsBatch => {
            // A live id is called dead, or an absent id is called found.
            // With none of these, the other way round.
            let at = if op == DevOp::GcFilter { 0 } else { 4 };
            let n = u32_at(params, at) as usize;
            let Some(i) = pick(rng, n, |i| !bit(out, i)) else {
                return right + 1;
            };
            out[i / 8] ^= 1 << (i % 8);
            match bit(out, i) {
                true => right + 1,
                false => right - 1,
            }
        }
        DevOp::Decompress => match flip(rng, &mut out[..right as usize]) {
            true => right,
            false => right + 1,
        },
        DevOp::Chunk => match right {
            0 => 1,
            1 => {
                flip(rng, &mut out[4..ITEM]);
                right
            }
            _ => {
                early_cut(rng, input[0], out, right);
                right
            }
        },
        DevOp::CompactCopy => right + 1,
    }
}

/// Moves one cut a byte back. Both ids fit the wrong cut.
fn early_cut(rng: &mut Rng, data: &[u8], out: &mut [u8], chunks: u64) {
    let len = |out: &[u8], i: usize| u32_at(out, i * ITEM) as usize;
    let cut = rng.below(chunks - 1) as usize;
    let start: usize = (0..cut).map(|i| len(out, i)).sum();
    let end = start + len(out, cut) + len(out, cut + 1);
    let wrong = start + len(out, cut) - 1;
    put_item(out, cut, &data[start..wrong]);
    put_item(out, cut + 1, &data[wrong..end]);
}

/// Changes one byte. False when there is none.
pub fn flip(rng: &mut Rng, data: &mut [u8]) -> bool {
    if data.is_empty() {
        return false;
    }
    let at = rng.below(data.len() as u64) as usize;
    data[at] ^= 1 + rng.below(255) as u8;
    true
}

/// One of the `n` items that `wanted` takes, or else any of them.
fn pick(rng: &mut Rng, n: usize, wanted: impl Fn(usize) -> bool) -> Option<usize> {
    let good: Vec<usize> = (0..n).filter(|i| wanted(*i)).collect();
    match (n, good.len()) {
        (0, _) => None,
        (_, 0) => Some(rng.below(n as u64) as usize),
        (_, k) => Some(good[rng.below(k as u64) as usize]),
    }
}

fn bit(bits: &[u8], i: usize) -> bool {
    bits[i / 8] >> (i % 8) & 1 == 1
}

/// The number at a place that the caller knows is there.
pub fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn id_of(data: &[u8]) -> [u8; ID] {
    let mut id = [0x1e; ID];
    id[1..].copy_from_slice(blake3::hash(data).as_bytes());
    id
}

fn put_item(out: &mut [u8], i: usize, data: &[u8]) {
    let item = &mut out[i * ITEM..(i + 1) * ITEM];
    item[..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
    item[4..].copy_from_slice(&id_of(data));
}

fn verify_hash(data: &[u8], out: &mut [u8], params: &[u8]) -> Done {
    if !params.len().is_multiple_of(ITEM) {
        return Err(CmdStatus::ProgramFailed);
    }
    if out.len() < params.len() / ITEM {
        return Err(CmdStatus::InvalidRange);
    }
    let mut rest = data;
    let mut bad = 0;
    for (item, verdict) in params.as_chunks::<ITEM>().0.iter().zip(out) {
        let (id, len) = item.split_at(ID);
        let Some((object, after)) = rest.split_at_checked(u32_at(len, 0) as usize) else {
            return Err(CmdStatus::InvalidRange);
        };
        rest = after;
        let good = id == id_of(object);
        *verdict = u8::from(good);
        bad += u64::from(!good);
    }
    Ok(bad)
}

fn decompress(frame: &[u8], out: &mut [u8], params: &[u8]) -> Done {
    if !params.is_empty() {
        return Err(CmdStatus::ProgramFailed);
    }
    let failed = |_| CmdStatus::ProgramFailed;
    let mut d = zstd::stream::read::Decoder::with_buffer(frame)
        .map_err(failed)?
        .single_frame();
    let mut n = 0;
    while n < out.len() {
        match d.read(&mut out[n..]).map_err(failed)? {
            0 => break,
            k => n += k,
        }
    }
    if n == out.len() && d.read(&mut [0]).map_err(failed)? != 0 {
        return Err(CmdStatus::InvalidRange);
    }
    // Bytes after the frame are not a part of it.
    if !d.finish().is_empty() {
        return Err(CmdStatus::ProgramFailed);
    }
    Ok(n as u64)
}

/// The first `count` ids of a range.
fn ids(range: &[u8], count: u32) -> Result<&[[u8; ID]], CmdStatus> {
    let all = range.as_chunks().0;
    all.get(..count as usize).ok_or(CmdStatus::InvalidRange)
}

/// The same, for a list that must be in order.
fn sorted(range: &[u8], count: u32) -> Result<&[[u8; ID]], CmdStatus> {
    let list = ids(range, count)?;
    if !list.is_sorted() {
        return Err(CmdStatus::ProgramFailed);
    }
    Ok(list)
}

/// Writes the bitmap of `n` items and gives the count of the set bits.
fn write_bits(out: &mut [u8], n: usize, mut set: impl FnMut(usize) -> bool) -> Done {
    let Some(bits) = out.get_mut(..n.div_ceil(8)) else {
        return Err(CmdStatus::InvalidRange);
    };
    bits.fill(0);
    let mut count = 0;
    for i in (0..n).filter(|i| set(*i)) {
        bits[i / 8] |= 1 << (i % 8);
        count += 1;
    }
    Ok(count)
}

/// A merge of two sorted lists.
fn gc_filter(table: &[u8], live: &[u8], out: &mut [u8], params: &[u8]) -> Done {
    if params.len() != 8 {
        return Err(CmdStatus::ProgramFailed);
    }
    let table = sorted(table, u32_at(params, 0))?;
    let mut live = sorted(live, u32_at(params, 4))?;
    write_bits(out, table.len(), |i| {
        while live.first().is_some_and(|l| *l < table[i]) {
            live = &live[1..];
        }
        live.first() != Some(&table[i])
    })
}

/// The queries have no order.
fn exists_batch(table: &[u8], queries: &[u8], out: &mut [u8], params: &[u8]) -> Done {
    if params.len() != 8 {
        return Err(CmdStatus::ProgramFailed);
    }
    let table = sorted(table, u32_at(params, 0))?;
    let queries = ids(queries, u32_at(params, 4))?;
    write_bits(out, queries.len(), |i| {
        table.binary_search(&queries[i]).is_ok()
    })
}

fn chunk(data: &[u8], out: &mut [u8], params: &[u8]) -> Done {
    if params.len() != 12 {
        return Err(CmdStatus::ProgramFailed);
    }
    let [min, avg, max] = [0, 4, 8].map(|at| u32_at(params, at));
    // Outside these limits the chunker panics.
    if !(v2020::MINIMUM_MIN..=v2020::MINIMUM_MAX).contains(&min)
        || !(v2020::AVERAGE_MIN..=v2020::AVERAGE_MAX).contains(&avg)
        || !(v2020::MAXIMUM_MIN..=v2020::MAXIMUM_MAX).contains(&max)
        || min > avg
        || avg > max
    {
        return Err(CmdStatus::ProgramFailed);
    }
    let mut n = 0;
    for c in v2020::FastCDC::new(data, min, avg, max) {
        if out.len() < (n + 1) * ITEM {
            return Err(CmdStatus::InvalidRange);
        }
        put_item(out, n, &data[c.offset..c.offset + c.length]);
        n += 1;
    }
    Ok(n as u64)
}
