//! Measure the lookups and the RAM of the engine index (#227).
//!
//! ```text
//! index-bench [--sizes N,N] [--in-ram N] [--cache BYTES] [--lookups N]
//!             [--json FILE] [--compare BASE.json]
//! index-bench layouts --ids N --json FILE [--in-ram N] [--cache BYTES]
//!             [--lookups N] [--passes N] [--layouts LIST|all] [--work DIR]
//! ```
//!
//! The `layouts` mode (Phase 62) measures the layouts of the chunk index on
//! the same run files, with the ids made one at a time; see `layouts.rs`.
//! Its output lines are `build ...`, `pass ...` and `ram ...`, and its JSON
//! has `mode` "layouts". The old command line below does not change.
//!
//! For each size the tool adds that many ids to a new index, then looks up
//! `--lookups` ids that are in it (hit) and `--lookups` ids that are not
//! (miss), warm (after one pass) and cold (`clear_cache` before each
//! lookup; this is an empty index cache, not a cold OS cache). Every answer
//! is checked: a wrong answer exits 1.
//!
//! Output lines:
//!
//! ```text
//! size ids=<n> in_ram=<n> cache=<n> build_ms=<n> heap_peak=<n> model_peak=<n> held=<n>
//! lookup ids=<n> kind=<hit_warm|miss_warm|hit_cold|miss_cold> ns_per_op=<x> reads_per_op=<y>
//! ratio heap=<x> model=<y>                     (largest size over smallest)
//! compare ids=<n> kind=<k> ns_ratio=<x> reads_ratio=<y>   (with --compare)
//! ```
//!
//! `heap_peak` is from the counting allocator of this binary, from after the
//! id lists are made. `model_peak` is `Index::peak_bytes`. `--compare` exits 2
//! when a warm ns ratio is above `INDEX_LOOKUP_MARGIN` or the model ratio of
//! this run is above `INDEX_RAM_MARGIN`. The tool is run by hand; CI runs
//! only its smoke test, with no gate on time.

use serde_json::{json, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::process::exit;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Instant;
use storage::{Result, Scratch, TempScratch};
use storage_engine::index::{Index, INDEX_LOOKUP_MARGIN, INDEX_RAM_MARGIN};
use storage_engine::{object_id, Loc, ObjectId};

mod layouts;
mod mapped;
mod sharded;
mod store;

/// Live heap bytes and their most since the last base.
pub(crate) static CUR: AtomicUsize = AtomicUsize::new(0);
pub(crate) static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grow(n: usize) {
    let now = CUR.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(now, Relaxed);
}

/// Counts the heap bytes of this binary and passes each call to `System`.
struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grow(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        CUR.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                grow(new_size - layout.size());
            } else {
                CUR.fetch_sub(layout.size() - new_size, Relaxed);
            }
        }
        p
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// A scratch that counts its reads.
struct CountReads {
    inner: TempScratch,
    reads: AtomicU64,
}

impl Scratch for CountReads {
    fn create(&self, name: &str) -> Result<()> {
        self.inner.create(name)
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        self.inner.write(name, off, data)
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        self.reads.fetch_add(1, Relaxed);
        self.inner.read(name, off, buf)
    }

    fn remove(&self, name: &str) -> Result<()> {
        self.inner.remove(name)
    }
}

struct Args {
    sizes: Vec<u64>,
    in_ram: usize,
    cache: usize,
    lookups: u64,
    json: Option<String>,
    compare: Option<String>,
}

pub(crate) fn bad(msg: &str) -> ! {
    eprintln!("index-bench: {msg}");
    exit(1)
}

pub(crate) fn num<T: std::str::FromStr>(flag: &str, v: Option<String>) -> T {
    let v = v.unwrap_or_else(|| bad(&format!("{flag} needs a value")));
    v.parse().unwrap_or_else(|_| bad(&format!("{flag}: not a number: {v}")))
}

fn parse() -> Args {
    let mut a = Args {
        sizes: vec![1_000_000, 4_000_000],
        in_ram: 32_768,
        cache: 16 << 20,
        lookups: 200_000,
        json: None,
        compare: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--sizes" => {
                let v: String = num(&flag, it.next());
                a.sizes = v.split(',').map(|s| num(&flag, Some(s.to_string()))).collect();
            }
            "--in-ram" => a.in_ram = num(&flag, it.next()),
            "--cache" => a.cache = num(&flag, it.next()),
            "--lookups" => a.lookups = num(&flag, it.next()),
            "--json" => a.json = Some(num(&flag, it.next())),
            "--compare" => a.compare = Some(num(&flag, it.next())),
            _ => bad(&format!("unknown flag {flag}")),
        }
    }
    if a.sizes.is_empty() || a.sizes.contains(&0) || a.in_ram == 0 || a.lookups == 0 {
        bad("sizes, --in-ram and --lookups must be above 0");
    }
    a
}

pub(crate) fn id(i: u64) -> ObjectId {
    object_id(&i.to_le_bytes())
}

pub(crate) fn loc(i: u64) -> Loc {
    Loc { pack: i, off: i as u32, stored: 1, raw: 2, kind: 0 }
}

const KINDS: [&str; 4] = ["hit_warm", "miss_warm", "hit_cold", "miss_cold"];

/// Looks up the ids and checks each answer; gives ns and scratch reads per
/// lookup. Cold: the index cache is emptied before each lookup.
fn time(ix: &Index, s: &CountReads, ids: &[(ObjectId, Option<Loc>)], cold: bool) -> (f64, f64) {
    let reads = s.reads.load(Relaxed);
    let t = Instant::now();
    for (id, want) in ids {
        if cold {
            ix.clear_cache();
        }
        let got = ix.find(id).unwrap_or_else(|e| bad(&format!("find: {e:?}")));
        if got != *want {
            bad(&format!("wrong answer for {id:?}: {got:?}, not {want:?}"));
        }
    }
    let n = ids.len() as f64;
    (t.elapsed().as_nanos() as f64 / n, (s.reads.load(Relaxed) - reads) as f64 / n)
}

/// One size: build, look up, report.
fn run(a: &Args, n: u64) -> Value {
    let entries: Vec<(ObjectId, Loc)> = (0..n).map(|i| (id(i), loc(i))).collect();
    let hits: Vec<(ObjectId, Option<Loc>)> =
        (0..a.lookups).map(|k| k * n / a.lookups).map(|i| (id(i), Some(loc(i)))).collect();
    let misses: Vec<(ObjectId, Option<Loc>)> = (n..n + a.lookups).map(|i| (id(i), None)).collect();
    let dir = tempfile::tempdir().unwrap_or_else(|e| bad(&format!("temp dir: {e}")));

    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);
    let t = Instant::now();
    let s = Arc::new(CountReads { inner: TempScratch::new(dir.path()), reads: AtomicU64::new(0) });
    let mut ix = Index::new(s.clone(), a.in_ram, a.cache);
    // By reference: the list stays alive until the report, so its free does
    // not hide the bytes that the index takes after the build.
    for &(id, l) in &entries {
        ix.add(id, l).unwrap_or_else(|e| bad(&format!("add: {e:?}")));
    }
    let build_ms = t.elapsed().as_millis() as u64;

    let mut model_peak = ix.peak_bytes();
    let mut lookups = serde_json::Map::new();
    let mut lines = Vec::new();
    for kind in KINDS {
        let ids = if kind.starts_with("hit") { &hits } else { &misses };
        let cold = kind.ends_with("cold");
        if !cold {
            time(&ix, &s, ids, false);
        }
        let (ns, reads) = time(&ix, &s, ids, cold);
        // The cache is full after the warm kinds and empty after the cold
        // ones, so the model peak is read after each kind.
        model_peak = model_peak.max(ix.peak_bytes());
        lines.push(format!("lookup ids={n} kind={kind} ns_per_op={ns:.1} reads_per_op={reads:.3}"));
        lookups.insert(kind.to_string(), json!({"ns": ns, "reads": reads}));
    }
    let heap_peak = PEAK.load(Relaxed).saturating_sub(base);
    let (model_peak, held) = (model_peak.max(ix.peak_bytes()), ix.held_bytes());
    println!(
        "size ids={n} in_ram={} cache={} build_ms={build_ms} heap_peak={heap_peak} model_peak={model_peak} held={held}",
        a.in_ram, a.cache
    );
    for l in lines {
        println!("{l}");
    }
    json!({
        "ids": n,
        "build_ms": build_ms,
        "heap_peak": heap_peak,
        "model_peak": model_peak,
        "held": held,
        "lookups": lookups,
    })
}

fn f(v: &Value, key: &str) -> f64 {
    v[key].as_f64().unwrap_or_else(|| bad(&format!("no number {key} in {v}")))
}

/// New over base; 1 when both are 0.
fn ratio(new: f64, base: f64) -> f64 {
    if base == 0.0 {
        if new == 0.0 {
            1.0
        } else {
            f64::INFINITY
        }
    } else {
        new / base
    }
}

pub(crate) fn commit() -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Prints the compare lines; gives true when a gated ratio is above its
/// margin.
fn compare(path: &str, sizes: &[Value], model_ratio: f64) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| bad(&format!("{path}: {e}")));
    let base: Value = serde_json::from_str(&text).unwrap_or_else(|e| bad(&format!("{path}: {e}")));
    let base_sizes = base["sizes"].as_array().unwrap_or_else(|| bad(&format!("{path}: no sizes")));
    let mut over = false;
    for new in sizes {
        let Some(old) = base_sizes.iter().find(|b| b["ids"] == new["ids"]) else {
            continue;
        };
        for kind in KINDS {
            let (nk, ok) = (&new["lookups"][kind], &old["lookups"][kind]);
            let ns = ratio(f(nk, "ns"), f(ok, "ns"));
            let reads = ratio(f(nk, "reads"), f(ok, "reads"));
            println!("compare ids={} kind={kind} ns_ratio={ns:.3} reads_ratio={reads:.3}", new["ids"]);
            if kind.ends_with("warm") && ns > INDEX_LOOKUP_MARGIN {
                eprintln!("index-bench: ids={} {kind} ns ratio {ns:.3} > INDEX_LOOKUP_MARGIN {INDEX_LOOKUP_MARGIN}", new["ids"]);
                over = true;
            }
        }
    }
    if model_ratio > INDEX_RAM_MARGIN {
        eprintln!("index-bench: model ratio {model_ratio:.3} > INDEX_RAM_MARGIN {INDEX_RAM_MARGIN}");
        over = true;
    }
    over
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("layouts") {
        layouts::main(std::env::args().skip(2).collect());
        return;
    }
    let a = parse();
    let sizes: Vec<Value> = a.sizes.iter().map(|&n| run(&a, n)).collect();
    let ids = |v: &&Value| v["ids"].as_u64().unwrap_or(0);
    let small = sizes.iter().min_by_key(ids).unwrap_or_else(|| bad("no size"));
    let large = sizes.iter().max_by_key(ids).unwrap_or_else(|| bad("no size"));
    let heap = ratio(f(large, "heap_peak"), f(small, "heap_peak"));
    let model = ratio(f(large, "model_peak"), f(small, "model_peak"));
    println!("ratio heap={heap:.3} model={model:.3}");

    if let Some(path) = &a.json {
        let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
        let out = json!({
            "commit": commit(),
            "machine": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "cores": cores},
            "args": {"sizes": a.sizes, "in_ram": a.in_ram, "cache": a.cache, "lookups": a.lookups},
            "sizes": sizes,
            "ratio": {"heap": heap, "model": model},
        });
        let text = serde_json::to_string_pretty(&out).unwrap_or_else(|e| bad(&format!("json: {e}")));
        std::fs::write(path, text + "\n").unwrap_or_else(|e| bad(&format!("{path}: {e}")));
    }
    if let Some(path) = &a.compare {
        if compare(path, &sizes, model) {
            exit(2);
        }
    }
}
