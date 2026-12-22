//! The store model of IDX-03 (Phase 62): the run files of the index are
//! objects of a store, and a lookup batch or a merge is counted in requests.
//!
//! The runs of each shard are put as snapshot objects (`SharedPacks::snap_write`)
//! of a backend: `mem` (RAM), `dir` (a folder) or `s3` (an S3 server). The
//! bench is the only caller of the backend, through [`Store`], which counts
//! exactly: the GETs and their bytes, the put requests and their bytes, and the
//! removal requests.
//!
//! One lookup batch: B ids, all hits or all misses, sorted by id. For each shard
//! the map in RAM first, then the runs newest first, each only for the ids that
//! no newer run had. One GET (`snap_read` of the page range) for each distinct
//! page that the batch needs in a run: a filter part, a fence page or a block.
//! The ids go in sorted order, so the pages of a run come in order and the reader
//! keeps only the last page of each kind ([`StoreSource`]). Nothing is kept
//! between batches: each batch starts cold, as a writer after a branch open.
//!
//! Time is modelled, not measured on a network: `model_ms = local_ms +
//! requests x L` for each added latency L of one request. The requests are
//! counted as serial, so the model is an upper bound (`model` is "serial" in the
//! JSON). `local_ms` is the wall time of the batch on the backend of the run.

use crate::layouts::{die, pair_files, Shared, Want};
use crate::mapped::{MappedRun, RunLayout, Source, Stat};
use crate::sharded::shard_of;
use crate::{id, loc};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use storage::{FileSync, PackKey, SharedDir, SharedPacks, SnapName, PACK_KEY};
use storage_engine::ObjectId;

/// The S3 backend, on a local emulator only: the endpoint is on 127.0.0.1 and the
/// keys are the test keys of the emulator, from the environment. The standard
/// login chain of AWS is not used.
#[cfg(feature = "s3")]
fn s3_backend() -> Arc<dyn SharedPacks> {
    use storage_s3::{Login, S3Config, S3Store};
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| die(&format!("--store s3: {name} is not set")));
    let endpoint = var("INDEX_BENCH_S3_ENDPOINT");
    if !endpoint.starts_with("http://127.0.0.1:") {
        die("--store s3: INDEX_BENCH_S3_ENDPOINT must start with http://127.0.0.1: (a local emulator only)");
    }
    let login = Login::Keys { access_key: var("INDEX_BENCH_S3_ACCESS_KEY"), secret_key: var("INDEX_BENCH_S3_SECRET_KEY") };
    let config = S3Config {
        endpoint: Some(endpoint),
        region: Some("us-east-1".to_string()),
        bucket: "index-bench".to_string(),
        prefix: format!("run-{}", std::process::id()),
        login,
        path_style: true,
        allow_http: true,
        ca_file: None,
        page: 1000,
    };
    let store = S3Store::connect(config).unwrap_or_else(|e| die(&format!("--store s3: connect: {e:?}")));
    store.create_bucket().unwrap_or_else(|e| die(&format!("--store s3: create bucket: {e:?}")));
    Arc::new(store)
}

#[cfg(not(feature = "s3"))]
fn s3_backend() -> Arc<dyn SharedPacks> {
    die("--store s3: this bench was built without the feature s3")
}

/// The bytes of one part of an S3 upload (`PART` in crates/storage-s3/src/shared.rs).
const PART: u64 = 16 << 20;

/// The requests that a put of `len` bytes needs, in the form of S3
/// (crates/storage-s3/src/shared.rs): an object of at most one part goes up with
/// 1 PUT; a larger one is a multipart upload: create, the parts, complete. The
/// parts are 16 MiB for the parts 1 to 1,000 and twice as large after each 1,000
/// parts (`part_size`); this is counted the same way.
fn put_requests(len: u64) -> u64 {
    if len <= PART {
        return 1;
    }
    let (mut off, mut n) = (0u64, 1u32);
    while off < len {
        off += PART << ((n - 1) / 1000);
        n += 1;
    }
    2 + u64::from(n - 1)
}

/// What the backend was asked for.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Counts {
    pub(crate) gets: u64,
    pub(crate) get_bytes: u64,
    /// The put requests: see [`put_requests`].
    pub(crate) puts: u64,
    pub(crate) put_bytes: u64,
    /// The removal requests.
    pub(crate) deletes: u64,
}

impl Counts {
    fn since(self, before: Counts) -> Counts {
        Counts {
            gets: self.gets - before.gets,
            get_bytes: self.get_bytes - before.get_bytes,
            puts: self.puts - before.puts,
            put_bytes: self.put_bytes - before.put_bytes,
            deletes: self.deletes - before.deletes,
        }
    }
}

/// The backend with exact counters. It does not implement `SharedPacks`: the
/// bench counts the calls that it makes, and a request of the S3 form is one
/// call of this type (the default `snap_copy` of `mem` and `dir` reads ranges, S3
/// does one GET).
pub(crate) struct Store {
    inner: Arc<dyn SharedPacks>,
    counts: Cell<Counts>,
}

impl Store {
    fn counts(&self) -> Counts {
        self.counts.get()
    }

    fn add(&self, f: impl FnOnce(&mut Counts)) {
        let mut c = self.counts.get();
        f(&mut c);
        self.counts.set(c);
    }

    /// Puts a run file as one object.
    fn put(&self, name: SnapName, file: &File) {
        self.inner.snap_write(name, file).unwrap_or_else(|e| die(&format!("store put: {e:?}")));
        self.add(|c| {
            c.puts += put_requests(name.len);
            c.put_bytes += name.len;
        });
    }

    /// One GET of a range. A short read ends the run.
    fn get_range(&self, name: SnapName, off: u64, buf: &mut [u8]) {
        let n = self.inner.snap_read(name, off, buf).unwrap_or_else(|e| die(&format!("store get: {e:?}")));
        if n != buf.len() {
            die(&format!("store get: {n} bytes at {off}, not {}", buf.len()));
        }
        self.add(|c| {
            c.gets += 1;
            c.get_bytes += n as u64;
        });
    }

    /// All bytes of an object, given to a sink that only counts them: one GET in
    /// the form of S3 (`snap_copy` does one GET there; `mem` and `dir` read
    /// ranges, and this call counts one GET for them too).
    fn get_whole(&self, name: SnapName) {
        let mut seen = 0u64;
        let sink = &mut |_off: u64, piece: &[u8]| {
            seen += piece.len() as u64;
            Ok(())
        };
        self.inner.snap_copy(name, sink).unwrap_or_else(|e| die(&format!("store get whole: {e:?}")));
        // A retry could start at 0, but the backends of this bench do not retry.
        if seen != name.len {
            die(&format!("store get whole: {seen} bytes, not {}", name.len));
        }
        self.add(|c| {
            c.gets += 1;
            c.get_bytes += name.len;
        });
    }

    /// One removal call for the objects. It is one request for up to 1,000 keys
    /// (the page of the S3 backend of the bench).
    fn remove(&self, names: &[SnapName]) {
        self.inner.snap_remove(names).unwrap_or_else(|e| die(&format!("store remove: {e:?}")));
        self.add(|c| c.deletes += (names.len() as u64).div_ceil(1000));
    }

    /// Removes objects. Not counted: the end of the work of one shard count.
    fn clean(&self, names: &[SnapName]) {
        self.inner.snap_remove(names).unwrap_or_else(|e| die(&format!("store clean: {e:?}")));
    }
}

/// The key of an object: a tag byte of 1 (as the keys of the conformance tests)
/// and the BLAKE3 hash of a text.
fn key_of(text: &str) -> PackKey {
    let mut key = [1u8; PACK_KEY];
    key[1..].copy_from_slice(blake3::hash(text.as_bytes()).as_bytes());
    PackKey(key)
}

/// A page and its offset.
type Page = (u64, Rc<[u8]>);

/// The pages of one run object, read by GETs. It keeps the last page of each
/// kind (block, filter part, fence level) and gives it again when the same page
/// is asked for: one GET for each distinct page of a batch whose ids are sorted.
pub(crate) struct StoreSource {
    store: Rc<Store>,
    name: SnapName,
    layout: RunLayout,
    last: RefCell<Vec<Option<Page>>>,
}

impl StoreSource {
    fn new(store: Rc<Store>, name: SnapName, count: u64) -> Self {
        let layout = RunLayout::new(count);
        let last = RefCell::new(vec![None; layout.slots()]);
        StoreSource { store, name, layout, last }
    }

    /// Forgets all pages: the start of a cold batch.
    fn clear(&self) {
        self.last.borrow_mut().iter_mut().for_each(|p| *p = None);
    }
}

impl Source for StoreSource {
    type Bytes<'a> = Rc<[u8]>;

    fn at(&self, off: u64, len: usize) -> Rc<[u8]> {
        let slot = self.layout.slot(off);
        if let Some((o, page)) = &self.last.borrow()[slot] {
            if *o == off && page.len() == len {
                return page.clone();
            }
        }
        let mut buf = vec![0; len];
        self.store.get_range(self.name, off, &mut buf);
        let page: Rc<[u8]> = buf.into();
        self.last.borrow_mut()[slot] = Some((off, page.clone()));
        page
    }
}

/// One run of a shard as an object.
struct ShardRun {
    run: MappedRun<StoreSource>,
}

/// The settings of the store model and the backend, for the whole process.
pub(crate) struct Model {
    store: Rc<Store>,
    backend: &'static str,
    batches: Vec<u64>,
    latency: Vec<(String, f64)>,
}

impl Model {
    /// The model for `--store`; None for `none`. `work` holds the folder of
    /// the `dir` backend.
    pub(crate) fn new(kind: &str, batches: &[u64], latency: &[(String, f64)], work: &Path) -> Option<Model> {
        let (backend, inner): (&'static str, Arc<dyn SharedPacks>) = match kind {
            "none" => return None,
            "mem" => ("mem", Arc::new(storage::mem_shared::MemShared::new())),
            // No fsync: the folder is temporary, so the local time has no sync cost.
            "dir" => ("dir", SharedDir::shared_with(&work.join("store"), FileSync::Skip).unwrap_or_else(|e| die(&format!("store dir: {e:?}")))),
            "s3" => ("s3", s3_backend()),
            other => die(&format!("--store {other}: unknown")),
        };
        let store = Rc::new(Store { inner, counts: Cell::new(Counts::default()) });
        Some(Model { store, backend, batches: batches.to_vec(), latency: latency.to_vec() })
    }

    /// The modelled time for each latency: local ms + requests x L.
    fn model_ms(&self, local_ms: f64, requests: u64) -> Value {
        let mut m = Map::new();
        for (text, l) in &self.latency {
            m.insert(text.clone(), json!(local_ms + requests as f64 * l));
        }
        Value::Object(m)
    }

    /// Puts the runs of all shards as objects, newest run of a shard first in
    /// `runs`.
    pub(crate) fn start<'m>(&'m self, s: u64, ids: u64, shards: &[Shared]) -> StoreRun<'m> {
        let store = &self.store;
        let before = store.counts();
        let pid = std::process::id();
        let mut objects = Vec::new();
        let mut runs = Vec::new();
        for (k, sh) in shards.iter().enumerate() {
            let mut v = Vec::new();
            for (fname, path, len, layout) in pair_files(sh) {
                let name = SnapName { key: key_of(&format!("{pid}/{s}/{k}/{fname}")), len };
                let f = File::open(&path).unwrap_or_else(|e| die(&format!("{}: {e}", path.display())));
                store.put(name, &f);
                objects.push(name);
                let src = StoreSource::new(store.clone(), name, layout.count);
                v.push(ShardRun { run: MappedRun { layout, src } });
            }
            // The pairing gives the oldest (largest) run first.
            v.reverse();
            runs.push(v);
        }
        let d = store.counts().since(before);
        let publish = json!({"objects": objects.len(), "bytes": d.put_bytes, "requests": d.puts});
        println!("store shards={s} backend={} publish objects={} bytes={} requests={}", self.backend, objects.len(), d.put_bytes, d.puts);
        StoreRun { m: self, s, ids, runs, objects, publish, shard0: Vec::new(), merge_in: Vec::new(), merge_start: None }
    }
}

/// The objects of one shard count, and what was counted on them.
pub(crate) struct StoreRun<'m> {
    m: &'m Model,
    s: u64,
    /// The ids of the index.
    ids: u64,
    /// For each shard, its runs, newest first.
    runs: Vec<Vec<ShardRun>>,
    /// The objects that are in the backend.
    objects: Vec<SnapName>,
    publish: Value,
    /// The lookup ids of shard 0 only, by kind: the same before and after its
    /// merge.
    shard0: Vec<(&'static str, Vec<Want>)>,
    /// The objects of the runs of shard 0 that the merge reads, the counts when
    /// the merge began, and the ms of its gets.
    merge_in: Vec<SnapName>,
    merge_start: Option<(Counts, f64)>,
}

/// The ids sorted by id, so that the pages of a run come in order.
fn sorted(mut v: Vec<Want>) -> Vec<Want> {
    v.sort_by_key(|a| a.0);
    v
}

fn check(id: &ObjectId, got: Option<storage_engine::Loc>, want: &Option<storage_engine::Loc>) {
    if got != *want {
        die(&format!("store: wrong answer for {id:?}: {got:?}, not {want:?}"));
    }
}

impl StoreRun<'_> {
    /// Reads one cold batch. Gives what the backend counted and the wall ms.
    fn read(&self, shards: &[Shared], ids: &[Want]) -> (Counts, f64) {
        self.runs.iter().flatten().for_each(|r| r.run.src.clear());
        let store = &self.m.store;
        let before = store.counts();
        let t = Instant::now();
        let mut groups: Vec<Vec<&Want>> = vec![Vec::new(); self.s as usize];
        for w in ids {
            groups[shard_of(&w.0, self.s)].push(w);
        }
        let mut stat = Stat::default();
        for (k, group) in groups.into_iter().enumerate() {
            // The map in RAM first.
            let mut pending = Vec::new();
            for w in group {
                match shards[k].map.get(&w.0) {
                    Some(l) => check(&w.0, Some(*l), &w.1),
                    None => pending.push(w),
                }
            }
            // The runs newest first, each for the ids that no newer run had.
            for r in &self.runs[k] {
                let mut next = Vec::new();
                for w in pending {
                    match r.run.find(&w.0, true, &mut stat) {
                        Ok(Some(l)) => check(&w.0, Some(l), &w.1),
                        Ok(None) => next.push(w),
                        Err(e) => die(&format!("store: {e}")),
                    }
                }
                pending = next;
            }
            for w in pending {
                check(&w.0, None, &w.1);
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        (store.counts().since(before), ms)
    }

    /// One batch entry of the JSON; prints its line.
    fn entry(&self, size: usize, kind: &str, c: Counts, ms: f64) -> Value {
        println!(
            "store shards={} backend={} batch kind={kind} size={size} gets={} get_bytes={} local_ms={ms:.3}",
            self.s, self.m.backend, c.gets, c.get_bytes
        );
        json!({
            "size": size,
            "kind": kind,
            "gets": c.gets,
            "get_bytes": c.get_bytes,
            "local_ms": ms,
            "model_ms": self.m.model_ms(ms, c.gets),
        })
    }

    /// The batches of all sizes over all ids of the index.
    pub(crate) fn batches(&self, shards: &[Shared]) -> Vec<Value> {
        let mut out = Vec::new();
        for &b in &self.m.batches {
            // Ids that are in the index (spread over it, so that two can be equal when B is above the ids) ...
            let hit = sorted((0..b).map(|k| k * self.ids / b).map(|i| (id(i), Some(loc(i)))).collect());
            let (c, ms) = self.read(shards, &hit);
            out.push(self.entry(hit.len(), "hit", c, ms));
            // ... and ids that are never in it.
            let miss = sorted((0..b).map(|k| (id(self.ids + 1_000_000_000 + k), None)).collect());
            let (c, ms) = self.read(shards, &miss);
            out.push(self.entry(miss.len(), "miss", c, ms));
        }
        out
    }

    /// The lookup ids of shard 0 only, for the first batch size B: hits are the
    /// ids `i` from 0 in steps of `max(1, N / (2 B S))` that belong to shard 0,
    /// until B are found or `i` reaches N; misses are the ids `N + 1e9 + k` that
    /// belong to shard 0, until B are found.
    fn shard0_ids(&self) -> Vec<(&'static str, Vec<Want>)> {
        let (n, s, b) = (self.ids, self.s, self.m.batches[0]);
        let step = (n / (2 * b * s)).max(1);
        let (mut hit, mut i) = (Vec::new(), 0);
        while i < n && (hit.len() as u64) < b {
            let o = id(i);
            if shard_of(&o, s) == 0 {
                hit.push((o, Some(loc(i))));
            }
            i += step;
        }
        let (mut miss, mut k) = (Vec::new(), 0);
        while (miss.len() as u64) < b {
            let o = id(n + 1_000_000_000 + k);
            if shard_of(&o, s) == 0 {
                miss.push((o, None));
            }
            k += 1;
        }
        vec![("hit", sorted(hit)), ("miss", sorted(miss))]
    }

    /// The cold batches of the ids of shard 0 only, with the runs that shard 0
    /// has now. The ids are made the first time.
    pub(crate) fn shard0_batches(&mut self, shards: &[Shared]) -> Vec<Value> {
        if self.shard0.is_empty() {
            self.shard0 = self.shard0_ids();
        }
        let mut out = Vec::new();
        for (kind, ids) in &self.shard0 {
            let (c, ms) = self.read(shards, ids);
            out.push(self.entry(ids.len(), kind, c, ms));
        }
        out
    }

    /// The start of the merge of shard 0: each input object is got whole into
    /// a sink. The merge reads the local copies of the same bytes.
    pub(crate) fn merge_begin(&mut self) {
        self.merge_in = self.runs[0].iter().map(|r| r.run.src.name).collect();
        let before = self.m.store.counts();
        let t = Instant::now();
        for &name in &self.merge_in {
            self.m.store.get_whole(name);
        }
        self.merge_start = Some((before, t.elapsed().as_secs_f64() * 1000.0));
    }

    /// The end of the merge of shard 0: the output file is put as a new object
    /// and the input objects are removed with one call. `merge_ms` is the time
    /// of `index::merged`. Shard 0 then has one run, the new object. Gives the
    /// JSON of the merge.
    pub(crate) fn merge_end(&mut self, out: &Path, entries: u64, merge_ms: f64) -> Value {
        let (before, get_ms) = self.merge_start.take().unwrap_or_else(|| die("merge_end without merge_begin"));
        let store = &self.m.store;
        let t = Instant::now();
        let len = std::fs::metadata(out).unwrap_or_else(|e| die(&format!("{}: {e}", out.display()))).len();
        let fname = out.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let name = SnapName { key: key_of(&format!("{}/{}/0/merged/{fname}", std::process::id(), self.s)), len };
        let f = File::open(out).unwrap_or_else(|e| die(&format!("{}: {e}", out.display())));
        store.put(name, &f);
        store.remove(&self.merge_in);
        let after_ms = t.elapsed().as_secs_f64() * 1000.0;
        let c = store.counts().since(before);
        let ms = get_ms + merge_ms + after_ms;
        let inputs = json!({"objects": self.merge_in.len(), "bytes": self.merge_in.iter().map(|n| n.len).sum::<u64>()});
        self.objects.retain(|o| !self.merge_in.contains(o));
        self.objects.push(name);
        let layout = RunLayout::new(entries);
        let src = StoreSource::new(store.clone(), name, entries);
        self.runs[0] = vec![ShardRun { run: MappedRun { layout, src } }];
        println!(
            "store shards={} backend={} merge gets={} get_bytes={} puts={} put_bytes={} deletes={} local_ms={ms:.3}",
            self.s, self.m.backend, c.gets, c.get_bytes, c.puts, c.put_bytes, c.deletes
        );
        json!({
            "gets": c.gets,
            "get_bytes": c.get_bytes,
            "puts": c.puts,
            "put_bytes": c.put_bytes,
            "deletes": c.deletes,
            "local_ms": ms,
            "model_ms": self.m.model_ms(ms, c.gets + c.puts + c.deletes),
            "inputs": inputs,
        })
    }

    /// Removes the objects of this shard count and gives its JSON entry.
    pub(crate) fn finish(self, shards: u64, batches: Vec<Value>, shard0: (Vec<Value>, Vec<Value>), merge: Value) -> Value {
        self.m.store.clean(&self.objects);
        json!({
            "shards": shards,
            "backend": self.m.backend,
            "model": "serial",
            "publish": self.publish,
            "batches": batches,
            "shard0_batches": {"before": shard0.0, "after": shard0.1},
            "merge": merge,
            "merge_input": "whole objects into a sink; the merge reads the local copies",
        })
    }
}
