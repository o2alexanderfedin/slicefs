//! Option 1 of #110 (Phase 62): the index in S shards by id range.
//!
//! A shard is the bench index of IDX-01 (`layouts::Shared`): its own map in
//! RAM of `--in-ram / S` entries, its own runs, its own scratch folder
//! `shard-<k>`. All shards share one page cache of `--cache` bytes. The shard
//! of an id is made from the same bytes as the filter part of the engine
//! (id bytes 1..9, big-endian): `shard = (prefix * S) >> 64`. Each shard puts
//! its runs together with the merge rule of the product (`index::settle`).
//! S = 1 is the unsharded index of IDX-01 and is built once for both.
//!
//! The RAM of the maps is the same for all S (S maps of `in_ram / S`
//! entries), so each shard gets about `ids / in_ram` flushes, as the index
//! with no shards does.
//!
//! Output line for each S:
//!
//! ```text
//! shard shards=<S> ms=<n> runs_min=<n> runs_max=<n> runs_mean=<x> bytes_written=<n> largest_file=<n> hit_runs=<x> miss_runs=<x> hit_ns=<x> miss_ns=<x>
//! ```
//!
//! The JSON entry of an S (the list `shards` of the layouts JSON):
//! `shards`, `shard_in_ram`, `build_ms`, `bytes_written` (all shards, all
//! flushes and merges), `largest_file` (the largest length that any file
//! reached, before the full merge), `runs` and `flushes` ({min, max, mean} over the shards), `files`,
//! `file_bytes`, `side_bytes`, `heap_after`, and `lookup` with `hit` and
//! `miss`, each {`runs_checked`: the mean runs checked per lookup (mapped
//! reader of each shard), `ns`: the ns per lookup of the current layout
//! through the shards, one value for each measured pass}, and `full_merge`:
//! the merge of all runs of shard 0 into one run (`index::merged`, the merge
//! size of one shard): `shard` (0), `runs_in`, `entries`, `bytes_read` and
//! `bytes_written` (the counters of the scratch of shard 0 over the merge),
//! `out_bytes` (the length of the new file), `ms`, and `before` and `after`,
//! each {`hit`, `miss`}: the mean runs checked per lookup for the ids of
//! shard 0 (null when no lookup id belongs to shard 0). The counts are exact;
//! the ns values depend on the load of the machine.

use crate::layouts::{die, Files, Layout, Mapped, Shared, Want};
use crate::mapped::RunLayout;
use crate::store::{Model, StoreRun};
use crate::{id, loc, CUR};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::Instant;
use storage::Scratch;
use storage_engine::index::{self, PageCache};
use storage_engine::{Loc, ObjectId};

/// The shard of an id: the bytes of the filter part of the engine, as a
/// number of `0..shards`.
pub(crate) fn shard_of(id: &ObjectId, shards: u64) -> usize {
    let prefix = u64::from_be_bytes(id.0[1..9].try_into().expect("8 bytes"));
    ((u128::from(prefix) * u128::from(shards)) >> 64) as usize
}

/// What the build of all shards gave.
pub(crate) struct Facts {
    pub(crate) ms: u64,
    pub(crate) files: usize,
    pub(crate) file_bytes: u64,
    pub(crate) bytes_written: u64,
    pub(crate) largest_file: u64,
    pub(crate) side_bytes: u64,
    pub(crate) data_bytes: u64,
    pub(crate) heap_after: usize,
}

/// The index in S shards, with one page cache.
pub(crate) struct Sharded {
    pub(crate) s: u64,
    /// The ids of the index.
    pub(crate) ids: u64,
    /// The entries of the map of a shard.
    pub(crate) per: usize,
    pub(crate) shards: Vec<Shared>,
    /// The flushes of the map of each shard.
    pub(crate) flushes: Vec<u64>,
    /// Last: the runs go first, each removes its file.
    pub(crate) cache: Arc<PageCache>,
    pub(crate) facts: Facts,
}

/// Builds the index of `ids` ids in `s` shards, with one map of `in_ram / s`
/// entries for each shard. `base` is the live heap before the build.
pub(crate) fn build(s: u64, ids: u64, in_ram: usize, cache_bytes: usize, work: &Path, base: usize) -> Sharded {
    let per = in_ram / s as usize;
    let cache = Arc::new(PageCache::new(cache_bytes));
    let mut shards = Vec::new();
    let mut scratches: Vec<Arc<dyn Scratch>> = Vec::new();
    for k in 0..s {
        let dir = work.join(format!("shard-{k}"));
        fs::create_dir_all(&dir).unwrap_or_else(|e| die(&format!("{}: {e}", dir.display())));
        let files = Arc::new(Files::new(&dir));
        scratches.push(files.clone());
        shards.push(Shared { map: BTreeMap::new(), runs: Vec::new(), files });
    }
    let mut flushes = vec![0u64; s as usize];

    // The steps of `Index::add` in each shard: a full map becomes a run in
    // RAM, and `settle` moves it to a file and puts the files together.
    let t = Instant::now();
    for i in 0..ids {
        let oid = id(i);
        let k = shard_of(&oid, s);
        let sh = &mut shards[k];
        sh.map.insert(oid, loc(i));
        if sh.map.len() >= per {
            let full = std::mem::take(&mut sh.map);
            sh.runs.push(Arc::new(index::Run::Mem(full)));
            index::settle(&scratches[k], &cache, &mut sh.runs).unwrap_or_else(|e| die(&format!("settle: {e:?}")));
            flushes[k] += 1;
        }
    }
    let ms = t.elapsed().as_millis() as u64;
    let heap_after = CUR.load(Relaxed).saturating_sub(base);
    let live: Vec<_> = shards.iter().flat_map(|sh| sh.files.live()).collect();
    let layouts: Vec<RunLayout> = shards.iter().flat_map(|sh| sh.runs.iter().map(|r| RunLayout::new(r.count()))).collect();
    let facts = Facts {
        ms,
        files: live.len(),
        file_bytes: live.iter().map(|f| f.2).sum(),
        bytes_written: shards.iter().map(|sh| sh.files.written()).sum(),
        largest_file: shards.iter().map(|sh| sh.files.largest()).max().unwrap_or(0),
        side_bytes: layouts.iter().map(RunLayout::side_bytes).sum(),
        data_bytes: layouts.iter().map(RunLayout::data_bytes).sum(),
        heap_after,
    };
    Sharded { s, ids, per, shards, flushes, cache, facts }
}

/// min, max and mean of counts, as JSON.
fn spread(v: &[u64]) -> Value {
    let sum: u64 = v.iter().sum();
    json!({"min": v.iter().min(), "max": v.iter().max(), "mean": sum as f64 / v.len() as f64})
}

/// The answer of the current layout: the map of the shard, then its runs.
fn find_current(shards: &[Shared], s: u64, id: &ObjectId) -> Option<Loc> {
    let sh = &shards[shard_of(id, s)];
    match sh.map.get(id) {
        Some(l) => Some(*l),
        None => index::find(&sh.runs, id).unwrap_or_else(|e| die(&format!("sharded: find: {e:?}"))),
    }
}

/// ns per lookup of the current layout through the shards; every answer is
/// checked.
fn ns_pass(shards: &[Shared], s: u64, ids: &[Want]) -> f64 {
    let t = Instant::now();
    for (id, want) in ids {
        let got = find_current(shards, s, id);
        if got != *want {
            die(&format!("sharded: wrong answer for {id:?}: {got:?}, not {want:?}"));
        }
    }
    t.elapsed().as_nanos() as f64 / ids.len() as f64
}

/// The runs checked, summed over the mapped readers.
fn runs_total(mapped: &[Mapped], shards: &[Shared]) -> u64 {
    mapped.iter().zip(shards).map(|(m, sh)| m.counts(sh).1.unwrap_or(0)).sum()
}

/// The mean runs checked per lookup, by the mapped reader of the shard of
/// each id; every answer is checked. None when there are no ids.
pub(crate) fn runs_checked(mapped: &mut [Mapped], shards: &[Shared], s: u64, ids: &[Want]) -> Option<f64> {
    if ids.is_empty() {
        return None;
    }
    let before = runs_total(mapped, shards);
    for (id, want) in ids {
        let k = shard_of(id, s);
        let got = mapped[k].find(&shards[k], id);
        if got != *want {
            die(&format!("sharded: mapped: wrong answer for {id:?}: {got:?}, not {want:?}"));
        }
    }
    Some((runs_total(mapped, shards) - before) as f64 / ids.len() as f64)
}

/// The full merge of shard 0: all its runs become one run. Gives the JSON of
/// `full_merge`. The maps of the shard must be dropped by the caller.
fn full_merge(
    ix: &mut Sharded,
    hits: &[Want],
    misses: &[Want],
    before: (Option<f64>, Option<f64>),
    mut store: Option<&mut StoreRun>,
) -> (Value, Option<Value>) {
    let s = ix.s;
    let sh = &mut ix.shards[0];
    if sh.runs.is_empty() {
        die("full merge: shard 0 has no run; use more ids or fewer shards");
    }
    let runs_in = sh.runs.len();
    let total: u64 = sh.runs.iter().map(|r| r.count()).sum();
    let files = sh.files.clone();
    let scratch: Arc<dyn Scratch> = files.clone();
    let (read0, written0) = (files.read_bytes(), files.written());
    // The store model gets each input object whole before the merge.
    if let Some(r) = store.as_mut() {
        r.merge_begin();
    }
    let t = Instant::now();
    let run = index::merged(&scratch, &ix.cache, &sh.runs).unwrap_or_else(|e| die(&format!("full merge: {e:?}")));
    let ms_f64 = t.elapsed().as_secs_f64() * 1000.0;
    let ms = ms_f64 as u64;
    let (bytes_read, bytes_written) = (files.read_bytes() - read0, files.written() - written0);
    let entries = run.count();
    // The old runs go here: each removes its file.
    sh.runs = vec![Arc::new(run)];
    if entries != total {
        die(&format!("full merge: {total} entries in, {entries} out"));
    }
    // The new file is the only file of the shard, and has the length that the
    // copied layout gives for its count.
    let live = files.live();
    if live.len() != 1 {
        die(&format!("full merge: {} files after the merge, not 1", live.len()));
    }
    let out_bytes = live[0].2;
    // The store model puts the output file and removes the inputs.
    let merge_store = store.map(|r| r.merge_end(&live[0].1, entries, ms_f64));
    let want = RunLayout::new(entries).len;
    if out_bytes != want {
        die(&format!("full merge: the new file has {out_bytes} bytes, the layout of {entries} entries has {want}"));
    }
    // The mapped reader on the new file; every answer is checked, so a lost
    // entry ends the run.
    let mut m = [Mapped::new("mapped", false, &ix.shards[0])];
    let after = (
        runs_checked(&mut m, &ix.shards[..1], s, &of_shard_0(hits, s)),
        runs_checked(&mut m, &ix.shards[..1], s, &of_shard_0(misses, s)),
    );
    let merge = json!({
        "shard": 0,
        "runs_in": runs_in,
        "entries": entries,
        "bytes_read": bytes_read,
        "bytes_written": bytes_written,
        "out_bytes": out_bytes,
        "ms": ms,
        "before": {"hit": before.0, "miss": before.1},
        "after": {"hit": after.0, "miss": after.1},
    });
    (merge, merge_store)
}

/// The lookups whose id belongs to shard 0.
fn of_shard_0(ids: &[Want], s: u64) -> Vec<Want> {
    ids.iter().filter(|(id, _)| shard_of(id, s) == 0).cloned().collect()
}

/// Measures one built index: the lookups through the shards, then the full
/// merge of shard 0. Gives the JSON entry of this shard count, and with a store
/// model the JSON entry of the store for it.
pub(crate) fn measure(ix: &mut Sharded, hits: &[Want], misses: &[Want], passes: u64, model: Option<&Model>) -> (Value, Option<Value>) {
    let s = ix.s;
    let mut mapped: Vec<Mapped> = ix.shards.iter().map(|sh| Mapped::new("mapped", false, sh)).collect();

    // The ns of the current layout: one warm-up pass, then the measured passes.
    for ids in [hits, misses] {
        ns_pass(&ix.shards, s, ids);
    }
    let (mut hit_ns, mut miss_ns) = (Vec::new(), Vec::new());
    for _ in 0..passes {
        hit_ns.push(ns_pass(&ix.shards, s, hits));
        miss_ns.push(ns_pass(&ix.shards, s, misses));
    }
    // The runs checked, exact: one pass of the mapped readers.
    let hit_runs = runs_checked(&mut mapped, &ix.shards, s, hits);
    let miss_runs = runs_checked(&mut mapped, &ix.shards, s, misses);
    // The same count for the ids of shard 0 only, before the merge.
    let before = (
        runs_checked(&mut mapped[..1], &ix.shards[..1], s, &of_shard_0(hits, s)),
        runs_checked(&mut mapped[..1], &ix.shards[..1], s, &of_shard_0(misses, s)),
    );
    // The maps go first: the merge removes the files that they map.
    drop(mapped);

    // The store model: the runs are put as objects before the merge, and the
    // batches are read on them.
    let mut store = model.map(|m| m.start(s, ix.ids, &ix.shards));
    let batches = store.as_ref().map(|r| r.batches(&ix.shards));
    let shard0_before = store.as_mut().map(|r| r.shard0_batches(&ix.shards));

    let runs: Vec<u64> = ix.shards.iter().map(|sh| sh.runs.len() as u64).collect();
    let flushes = spread(&ix.flushes);
    let rs = spread(&runs);
    let (merge, merge_store) = full_merge(ix, hits, misses, before, store.as_mut());
    // Shard 0 has one run now: the new object.
    let shard0_after = store.as_mut().map(|r| r.shard0_batches(&ix.shards));
    let f = &ix.facts;
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    println!(
        "shard shards={s} ms={} runs_min={} runs_max={} runs_mean={:.3} bytes_written={} largest_file={} hit_runs={} miss_runs={} hit_ns={:.1} miss_ns={:.1}",
        f.ms,
        rs["min"],
        rs["max"],
        rs["mean"].as_f64().unwrap_or(0.0),
        f.bytes_written,
        f.largest_file,
        hit_runs.map_or("-".to_string(), |x| format!("{x:.3}")),
        miss_runs.map_or("-".to_string(), |x| format!("{x:.3}")),
        mean(&hit_ns),
        mean(&miss_ns)
    );
    println!(
        "full_merge shard=0 runs_in={} entries={} bytes_read={} bytes_written={} out_bytes={} ms={} hit_runs_before={} hit_runs_after={} miss_runs_before={} miss_runs_after={}",
        merge["runs_in"],
        merge["entries"],
        merge["bytes_read"],
        merge["bytes_written"],
        merge["out_bytes"],
        merge["ms"],
        merge["before"]["hit"],
        merge["after"]["hit"],
        merge["before"]["miss"],
        merge["after"]["miss"]
    );
    let store_json = store.zip(batches).zip(shard0_before).zip(shard0_after).zip(merge_store).map(|((((r, b), before), after), m)| r.finish(s, b, (before, after), m));
    let shard_json = json!({
        "shards": s,
        "shard_in_ram": ix.per,
        "build_ms": f.ms,
        "bytes_written": f.bytes_written,
        "largest_file": f.largest_file,
        "runs": rs,
        "flushes": flushes,
        "files": f.files,
        "file_bytes": f.file_bytes,
        "side_bytes": f.side_bytes,
        "heap_after": f.heap_after,
        "lookup": {
            "hit": {"runs_checked": hit_runs, "ns": hit_ns},
            "miss": {"runs_checked": miss_runs, "ns": miss_ns},
        },
        "full_merge": merge,
    });
    (shard_json, store_json)
}
