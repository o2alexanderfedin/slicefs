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
use crate::id;
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use storage::{FileSync, PackKey, SharedDir, SharedPacks, SnapName, PACK_KEY};
use storage_engine::ObjectId;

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
            other => die(&format!("--store {other}: not built")),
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
        StoreRun { m: self, s, ids, runs, objects, publish }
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
            // Ids that are never in the index.
            let miss = sorted((0..b).map(|k| (id(self.ids + 1_000_000_000 + k), None)).collect());
            let (c, ms) = self.read(shards, &miss);
            out.push(self.entry(miss.len(), "miss", c, ms));
        }
        out
    }

    /// Removes the objects of this shard count and gives its JSON entry.
    pub(crate) fn finish(self, shards: u64, batches: Vec<Value>) -> Value {
        self.m.store.clean(&self.objects);
        json!({
            "shards": shards,
            "backend": self.m.backend,
            "model": "serial",
            "publish": self.publish,
            "batches": batches,
        })
    }
}
