//! The workloads that only count: N1 (calls of the contract) and D3 (requests
//! of a ref change).

use crate::measure::{Cost, Mark, median};
use crate::report::Metric;
use crate::scratch::Sorter;
use crate::workloads::{Ctx, Head, Outcome, feed, feed_and_finish, outcome};
use crate::{Run, check};
use lab_facade::{
    Exec, HeadRecord, ObjId, Rng, SeededSource, Session, Source, Verdict, World, get_all, put_all,
};
use std::collections::BTreeMap;

/// The object sizes of the sweep.
const SMALL: u64 = 16;
/// The objects of one put of a set-up.
const PUT: u64 = 256;

/// One operation of N1.
struct Part {
    name: &'static str,
    items: u64,
    cost: Cost,
}

/// Object `i` of the set `tag`.
fn object(seed: u64, tag: u64, i: u64, bytes: u64) -> Run<Vec<u8>> {
    let mut data = vec![0; bytes as usize];
    SeededSource::new(seed ^ tag.rotate_left(56) ^ i, bytes).read_at(0, &mut data)?;
    // The number makes small objects differ.
    data[..8].copy_from_slice(&i.to_le_bytes());
    data[8..16].copy_from_slice(&tag.to_le_bytes());
    Ok(data)
}

/// Puts `count` objects. Every second one goes into `live`.
fn fill(s: &dyn Session, seed: u64, tag: u64, count: u64, bytes: u64) -> Run<Sorter> {
    let mut live = Sorter::new()?;
    let mut ids = Vec::new();
    let mut at = 0;
    while at < count {
        let end = (at + PUT).min(count);
        let data = (at..end)
            .map(|i| object(seed, tag, i, bytes))
            .collect::<Run<Vec<_>>>()?;
        let items: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
        put_all(s, &items, &mut ids)?;
        check(ids.len() == items.len(), || "a put lost an id".into())?;
        for (id, _) in ids.iter().zip(at..).filter(|(_, i)| i.is_multiple_of(2)) {
            live.push(id)?;
        }
        at = end;
    }
    publish(s)?;
    Ok(live)
}

/// Publishes a head, so that a GC can remove the objects that were put. Until
/// a commit, each put pins its objects. This is set-up and is not counted.
fn publish(s: &dyn Session) -> Run<()> {
    let version = s.head()?.map(|(_, v)| v);
    let head = HeadRecord {
        number: 1,
        root: None,
        payload: Vec::new(),
    };
    s.commit(version.as_ref(), &head)?;
    Ok(())
}

/// Removes every object.
fn clear(s: &dyn Session) -> Run<()> {
    publish(s)?;
    let t = s.gc_begin()?;
    feed_and_finish(s, t, Sorter::new()?).map(|_| ())
}

/// The call counts of five operations. The set-up calls are not counted.
pub(crate) fn n1(ctx: &Ctx<'_>) -> Run<Outcome> {
    let z = &ctx.sizes;
    let world = (ctx.make)()?;
    let (s, _files) = ctx.seeded(&world)?;
    let (s, world) = (&*s, &*world);
    let mut parts = vec![verify(s, world)?];
    parts.extend(put_and_read(ctx, s, world)?);
    ctx.quiet(|| clear(s))?;

    // Compact: the candidate does it in `gc_finish`, so only that call
    // counts. Every second object of each pack is dead.
    let objects = z.packs * (z.pack_bytes / z.chunk_bytes);
    let live = ctx.quiet(|| fill(s, z.seed, 2, objects, z.chunk_bytes))?;
    let ticket = s.gc_begin()?;
    feed(s, ticket, live)?;
    let mark = Mark::new(world);
    let report = s.gc_finish(ticket, Exec::Auto)?;
    parts.push(Part {
        name: "compact",
        items: z.packs,
        cost: mark.cost(world),
    });
    let mut checks = check(report.removed_objects == objects / 2, || {
        format!("compact removed {} objects", report.removed_objects)
    });
    ctx.quiet(|| clear(s))?;

    let live = ctx.quiet(|| fill(s, z.seed, 3, z.objects, SMALL))?;
    let mark = Mark::new(world);
    let ticket = s.gc_begin()?;
    let report = feed_and_finish(s, ticket, live)?;
    parts.push(Part {
        name: "sweep",
        items: z.objects,
        cost: mark.cost(world),
    });
    checks = checks.and(check(report.removed_objects == z.objects / 2, || {
        format!("sweep removed {} objects", report.removed_objects)
    }));

    outcome(n1_metrics(&parts, s.info().max_batch_items as u64), checks)
}

/// Verifies every object of the store. The ids come from `scan`; the scan
/// calls are not part of the operation.
fn verify(s: &dyn Session, world: &dyn World) -> Run<Part> {
    let n = s.info().max_batch_items.clamp(1, 1 << 16);
    let mut part = Part {
        name: "verify",
        items: 0,
        cost: Cost::default(),
    };
    let mut ids: Vec<ObjId> = Vec::new();
    let mut out = Vec::new();
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = s.scan(after.as_deref(), n)?;
        ids.extend(page.items);
        while ids.len() >= n || page.next.is_none() && !ids.is_empty() {
            let batch = &ids[..n.min(ids.len())];
            let mark = Mark::new(world);
            s.verify(batch, Exec::Auto, &mut out)?;
            part.cost.add(&mark.cost(world));
            check(
                out.len() == batch.len() && out.iter().all(|v| *v == Verdict::Good),
                || "verify found an object that is not good".into(),
            )?;
            part.items += batch.len() as u64;
            ids.drain(..out.len());
        }
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(part),
        }
    }
}

fn put_and_read(ctx: &Ctx<'_>, s: &dyn Session, world: &dyn World) -> Run<[Part; 2]> {
    let z = &ctx.sizes;
    let data = (0..z.chunks)
        .map(|i| object(z.seed, 1, i, z.chunk_bytes))
        .collect::<Run<Vec<_>>>()?;
    let items: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
    let mut ids = Vec::new();
    let mark = Mark::new(world);
    put_all(s, &items, &mut ids)?;
    let put = Part {
        name: "put",
        items: z.chunks,
        cost: mark.cost(world),
    };
    let mut good = 0;
    let mark = Mark::new(world);
    get_all(s, &ids, Exec::Auto, &mut |i, d| {
        good += u64::from(d == Some(items[i]));
        Ok(())
    })?;
    let read = Part {
        name: "read",
        items: z.chunks,
        cost: mark.cost(world),
    };
    check(good == z.chunks, || {
        format!("{good} of {} chunks are right", z.chunks)
    })?;
    Ok([put, read])
}

fn n1_metrics(parts: &[Part], max_batch_items: u64) -> Vec<Metric> {
    let mut sum = Cost::default();
    let mut calls: BTreeMap<String, u64> = BTreeMap::new();
    let mut own = Vec::new();
    for p in parts {
        sum.add(&p.cost);
        let mut all = 0;
        for (name, n) in p.cost.calls() {
            all += n;
            *calls.entry(call_metric(name)).or_default() += n;
        }
        let metric = |end: &str, n: u64| Metric::new(format!("n1_{}_{end}", p.name), n as f64);
        own.push(metric("calls_count", all));
        own.push(metric("items_info", p.items));
    }
    let mut out = sum.metrics();
    out.extend(calls.into_iter().map(|(n, c)| Metric::new(n, c as f64)));
    out.extend(own);
    out.push(Metric::new("max_batch_items_info", max_batch_items as f64));
    out
}

/// The metric of a contract call, with only the letters that a metric name
/// may have.
fn call_metric(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c if c.is_ascii_lowercase() || c.is_ascii_digit() => c,
            _ => '_',
        })
        .collect();
    format!("call_{name}_count")
}

/// The requests of a ref change: a commit whose payload is a whole registry
/// checkpoint.
pub(crate) fn d3(ctx: &Ctx<'_>) -> Run<Outcome> {
    let z = &ctx.sizes;
    let world = (ctx.make)()?;
    let s = ctx.open_new(&world)?;
    let mut head = Head::of(&*s)?;
    let mut payload = vec![0; z.payload_bytes as usize];
    let mut rng = Rng::new(z.seed);
    rng.fill(&mut payload);
    let mut requests = Vec::new();
    let start = Mark::new(&*world);
    for i in 0..z.ref_changes {
        let at = rng.below(z.payload_bytes - 7) as usize;
        payload[at..at + 8].copy_from_slice(&i.to_le_bytes());
        let mark = Mark::new(&*world);
        head.commit(&*s, None, payload.clone())?;
        requests.push(mark.cost(&*world).requests() as f64);
    }
    let cost = start.cost(&*world);
    let mut metrics = cost.metrics();
    metrics.push(Metric::new(
        "req_per_ref_change_count",
        median(&mut requests),
    ));
    let last = s.head()?.map(|(h, _)| h);
    let checks = check(
        last.is_some_and(|h| h.payload == payload && h.number == z.ref_changes),
        || "the head is not the last ref change".into(),
    );
    outcome(metrics, checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::valid_name;

    #[test]
    fn every_n1_metric_name_is_valid() {
        let part = |name| Part {
            name,
            items: 1,
            cost: Cost::default(),
        };
        let parts = ["put", "read", "sweep", "compact", "verify"].map(part);
        for m in n1_metrics(&parts, 1) {
            assert!(valid_name(&m.name), "{}", m.name);
        }
        for call in ["put", "gc.Finish", "open-reader", "9"] {
            assert!(valid_name(&call_metric(call)), "{call}");
        }
        assert!(valid_name("req_per_ref_change_count"));
    }
}
