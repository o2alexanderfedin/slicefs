//! The `layouts` mode (Phase 62): measure the layouts of the chunk index on
//! the same run files.
//!
//! ```text
//! index-bench layouts --ids N --json FILE [--in-ram N] [--cache BYTES]
//!             [--lookups N] [--passes N] [--layouts LIST|all|none] [--shards LIST|none]
//!             [--store none|mem|dir|s3] [--batch LIST] [--latency-ms LIST] [--work DIR]
//! ```
//!
//! The mode builds an index of `--ids` ids with the run code of the engine
//! (`index::settle`, `index::find`) and the same steps as `Index::add`. The
//! ids come one at a time, so there is no list of all entries and 100M ids
//! fit. The layouts are looked up on the same run files, in passes that are
//! interleaved (one warm-up pass of each layout, then `--passes` rounds; the
//! order of the layouts in a round is reversed in every second round). Each
//! pass has hit ids and then miss ids. Every answer of every layout is
//! checked: a wrong answer exits 1.
//!
//! Layouts: `current` is the engine index (filter parts and fence pages are
//! read with pread into the page cache, blocks with pread). `mapped` is
//! option 2 of #110: filter parts, fence pages and blocks are read in place
//! from a read-only map of the same run files (`mapped.rs`), with no copy into
//! the heap. `mapped-checked` is `mapped` plus the page checks of the engine
//! (the hash of each filter part, fence page and block that a lookup reads),
//! so that the cost of the check shows apart from the cost of the copy into
//! the page cache. For the mapped layouts the reads of a pass are the filter parts, fence pages
//! and blocks that a lookup touches, and the runs checked are the runs whose
//! filter it read.
//!
//! Output lines:
//!
//! ```text
//! build ids=<n> in_ram=<n> cache=<n> ms=<n> runs=<n> files=<n> file_bytes=<n> bytes_written=<n> heap_after=<n>
//! pass layout=<l> pass=<k> order=<p> kind=<hit|miss> ns_per_op=<x> reads_per_op=<y>
//! ram layout=<l> heap=<n> heap_per_id=<x> mapped=<n> mapped_per_id=<x>
//! ```
//!
//! The JSON has `mode` "layouts", the commit, the machine, the load before
//! and after, the arguments, the build facts and for each layout its RAM and
//! its passes. The byte counts and the counts of reads are exact; the ns
//! values depend on the load of the machine.

use crate::mapped::{Map, MappedRun, RunLayout, Stat};
use crate::sharded;
use crate::store::Model;
use crate::{bad, commit, id, loc, num, CUR, PEAK};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use storage::{ErrorKind, Result, Scratch, StoreError};
use storage_engine::index::{self, Runs};
use storage_engine::{Loc, ObjectId, Tuning};

/// The layouts that the mode knows, in the order of `--layouts all`.
const KNOWN: [&str; 3] = ["current", "mapped", "mapped-checked"];

/// The work folder, so that a failure can remove it.
static WORK: OnceLock<PathBuf> = OnceLock::new();

/// Removes the work folder, then exits 1 with the message.
pub(crate) fn die(msg: &str) -> ! {
    if let Some(w) = WORK.get() {
        let _ = fs::remove_dir_all(w);
    }
    bad(msg)
}

struct Args {
    ids: u64,
    in_ram: usize,
    cache: usize,
    lookups: u64,
    passes: u64,
    layouts: Vec<String>,
    /// The shard counts, ascending and without repeats.
    shards: Vec<u64>,
    /// The store model: none, mem, dir or s3.
    store: String,
    /// The sizes of a lookup batch.
    batch: Vec<u64>,
    /// The added latency of one request, in ms: the text and the number.
    latency: Vec<(String, f64)>,
    work: Option<PathBuf>,
    json: String,
}

fn parse(args: Vec<String>) -> Args {
    let tuning = Tuning::default();
    let mut a = Args {
        ids: 0,
        in_ram: tuning.index_in_ram,
        cache: tuning.index_cache,
        lookups: 200_000,
        passes: 3,
        layouts: vec!["current".to_string()],
        shards: vec![1],
        store: "none".to_string(),
        batch: vec![1000, 100_000],
        latency: ["0", "10", "40"].map(|t| (t.to_string(), t.parse().expect("a number"))).to_vec(),
        work: None,
        json: String::new(),
    };
    let mut no_shards = false;
    let mut it = args.into_iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--ids" => a.ids = num(&flag, it.next()),
            "--in-ram" => a.in_ram = num(&flag, it.next()),
            "--cache" => a.cache = num(&flag, it.next()),
            "--lookups" => a.lookups = num(&flag, it.next()),
            "--passes" => a.passes = num(&flag, it.next()),
            "--layouts" => {
                let v: String = num(&flag, it.next());
                a.layouts = match v.as_str() {
                    "all" => KNOWN.map(String::from).to_vec(),
                    "none" => Vec::new(),
                    _ => v.split(',').map(String::from).collect(),
                };
            }
            "--shards" => {
                let v: String = num(&flag, it.next());
                // `none`: no shard stage (IDX-01 only), so that a capped case holds only the memory of the layouts.
                a.shards = if v == "none" { Vec::new() } else { v.split(',').map(|x| num::<u64>(&flag, Some(x.to_string()))).collect() };
                no_shards = a.shards.is_empty();
            }
            "--store" => a.store = num(&flag, it.next()),
            "--batch" => {
                let v: String = num(&flag, it.next());
                a.batch = v.split(',').map(|x| num::<u64>(&flag, Some(x.to_string()))).collect();
            }
            "--latency-ms" => {
                let v: String = num(&flag, it.next());
                a.latency = v.split(',').map(|x| (x.to_string(), num::<f64>(&flag, Some(x.to_string())))).collect();
            }
            "--work" => a.work = Some(PathBuf::from(num::<String>(&flag, it.next()))),
            "--json" => a.json = num(&flag, it.next()),
            _ => bad(&format!("unknown flag {flag}")),
        }
    }
    if a.ids == 0 || a.lookups == 0 || a.passes == 0 {
        bad("--ids, --lookups and --passes must be above 0");
    }
    if a.in_ram < 64 {
        bad("--in-ram must be at least 64");
    }
    if a.json.is_empty() {
        bad("--json FILE is required");
    }
    a.shards.sort_unstable();
    a.shards.dedup();
    if (a.shards.is_empty() && !no_shards) || a.shards.contains(&0) {
        bad("--shards needs shard counts of at least 1, or none");
    }
    if let Some(s) = a.shards.iter().find(|&&s| a.in_ram as u64 / s < 64) {
        bad(&format!("--shards {s}: --in-ram {} / {s} is below 64, one block for each flush is needed", a.in_ram));
    }
    if !["none", "mem", "dir", "s3"].contains(&a.store.as_str()) {
        bad(&format!("--store {}: use none, mem, dir or s3", a.store));
    }
    if a.batch.is_empty() || a.batch.contains(&0) {
        bad("--batch needs sizes of at least 1");
    }
    if a.latency.iter().any(|(_, l)| !l.is_finite() || *l < 0.0) {
        bad("--latency-ms needs numbers of 0 or more");
    }
    if let Some(l) = a.layouts.iter().find(|l| !KNOWN.contains(&l.as_str())) {
        bad(&format!("unknown layout {l}; known: {}", KNOWN.join(",")));
    }
    a
}

/// A file of the scratch: the open file, its path and its length.
struct Entry {
    file: File,
    path: PathBuf,
    /// The largest end of a write.
    len: AtomicU64,
}

/// A scratch with named files, so that a reader can map them. It counts
/// exactly: the bytes written, and the read calls and bytes read.
pub(crate) struct Files {
    dir: PathBuf,
    files: Mutex<HashMap<String, Arc<Entry>>>,
    written: AtomicU64,
    reads: AtomicU64,
    read_bytes: AtomicU64,
    /// The largest length that any file of this scratch reached.
    largest: AtomicU64,
}

impl Files {
    pub(crate) fn new(dir: &Path) -> Self {
        Files {
            dir: dir.to_path_buf(),
            files: Mutex::default(),
            written: AtomicU64::new(0),
            reads: AtomicU64::new(0),
            read_bytes: AtomicU64::new(0),
            largest: AtomicU64::new(0),
        }
    }

    /// The bytes written since the start: all flushes and merges.
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Relaxed)
    }

    /// The bytes read since the start.
    pub(crate) fn read_bytes(&self) -> u64 {
        self.read_bytes.load(Relaxed)
    }

    /// The largest length that any file reached, also a file that is gone.
    pub(crate) fn largest(&self) -> u64 {
        self.largest.load(Relaxed)
    }

    fn entry(&self, op: &'static str, name: &str) -> Result<Arc<Entry>> {
        let files = self.files.lock().unwrap();
        files.get(name).cloned().ok_or_else(|| StoreError::new(ErrorKind::NotFound, op))
    }

    /// The live files: name, path and length, by name.
    pub(crate) fn live(&self) -> Vec<(String, PathBuf, u64)> {
        let files = self.files.lock().unwrap();
        let mut v: Vec<_> = files.iter().map(|(n, e)| (n.clone(), e.path.clone(), e.len.load(Relaxed))).collect();
        v.sort();
        v
    }
}

fn io(op: &'static str) -> impl Fn(std::io::Error) -> StoreError {
    move |e| {
        let kind = match e.kind() {
            std::io::ErrorKind::AlreadyExists => ErrorKind::AlreadyExists,
            std::io::ErrorKind::NotFound => ErrorKind::NotFound,
            _ => ErrorKind::Io,
        };
        StoreError::with(kind, op, e)
    }
}

impl Scratch for Files {
    fn create(&self, name: &str) -> Result<()> {
        let op = "files.create";
        let mut files = self.files.lock().unwrap();
        if files.contains_key(name) {
            return Err(StoreError::new(ErrorKind::AlreadyExists, op));
        }
        let path = self.dir.join(name);
        let file = File::options().read(true).write(true).create_new(true).open(&path).map_err(io(op))?;
        files.insert(name.to_string(), Arc::new(Entry { file, path, len: AtomicU64::new(0) }));
        Ok(())
    }

    fn write(&self, name: &str, off: u64, data: &[u8]) -> Result<()> {
        let op = "files.write";
        let e = self.entry(op, name)?;
        e.file.write_all_at(data, off).map_err(io(op))?;
        let end = off + data.len() as u64;
        e.len.fetch_max(end, Relaxed);
        self.largest.fetch_max(end, Relaxed);
        self.written.fetch_add(data.len() as u64, Relaxed);
        Ok(())
    }

    fn read(&self, name: &str, off: u64, buf: &mut [u8]) -> Result<()> {
        let op = "files.read";
        let e = self.entry(op, name)?;
        self.reads.fetch_add(1, Relaxed);
        self.read_bytes.fetch_add(buf.len() as u64, Relaxed);
        e.file.read_exact_at(buf, off).map_err(|err| match err.kind() {
            std::io::ErrorKind::UnexpectedEof => StoreError::with(ErrorKind::Corrupt, op, err),
            _ => io(op)(err),
        })
    }

    fn remove(&self, name: &str) -> Result<()> {
        let removed = self.files.lock().unwrap().remove(name);
        if let Some(e) = removed {
            // The disk space comes back at once, also at 100M ids.
            let _ = fs::remove_file(&e.path);
        }
        Ok(())
    }
}

/// What the layouts look up in: the map in RAM and the runs of the index.
pub(crate) struct Shared {
    pub(crate) map: BTreeMap<ObjectId, Loc>,
    pub(crate) runs: Runs,
    pub(crate) files: Arc<Files>,
}

/// One way to look up an id on the run files.
pub(crate) trait Layout {
    fn name(&self) -> &'static str;
    /// The answer for an id; a failed read or check ends the run.
    fn find(&mut self, sh: &Shared, id: &ObjectId) -> Option<Loc>;
    /// The reads (or pages) and the runs checked, summed since the start.
    /// The second is None when the layout does not count it.
    fn counts(&self, sh: &Shared) -> (u64, Option<u64>);
    /// The heap bytes of the tables of the layout, besides the index.
    fn table_heap(&self) -> usize {
        0
    }
    /// True when lookups fill the page cache of the index.
    fn uses_cache(&self) -> bool {
        false
    }
    /// The bytes of the side regions (filter parts and fence pages) that the
    /// layout reads in place from a map.
    fn mapped(&self) -> u64 {
        0
    }
    /// All bytes of the mapped files.
    fn mapped_total(&self) -> u64 {
        0
    }
    /// The resident bytes of the side region and of the data region, by
    /// `mincore`; null when the layout has no map.
    fn resident(&self) -> Value {
        Value::Null
    }
}

/// The engine index of `develop`: filter parts and fence pages through the
/// page cache, blocks with pread.
struct Current;

impl Layout for Current {
    fn name(&self) -> &'static str {
        "current"
    }

    fn find(&mut self, sh: &Shared, id: &ObjectId) -> Option<Loc> {
        match sh.map.get(id) {
            Some(l) => Some(*l),
            None => index::find(&sh.runs, id).unwrap_or_else(|e| die(&format!("current: find: {e:?}"))),
        }
    }

    fn counts(&self, sh: &Shared) -> (u64, Option<u64>) {
        (sh.files.reads.load(Relaxed), None)
    }

    fn uses_cache(&self) -> bool {
        true
    }
}

/// Option 2: the runs are read in place from maps of their files, newest
/// run first, as `index::find` does.
pub(crate) struct Mapped {
    name: &'static str,
    check: bool,
    runs: Vec<MappedRun<Map>>,
    stat: Stat,
    table_heap: usize,
}

/// The run files and the runs of the index, paired by size, the largest (the
/// oldest) first: name, path, length and layout. A run file has the length
/// that the layout gives for the count of its run; a mismatch ends the run.
pub(crate) fn pair_files(sh: &Shared) -> Vec<(String, PathBuf, u64, RunLayout)> {
    let mut live = sh.files.live();
    live.sort_by_key(|f| std::cmp::Reverse(f.2));
    let mut counts: Vec<u64> = sh.runs.iter().map(|r| r.count()).collect();
    counts.sort_by_key(|c| std::cmp::Reverse(*c));
    fn no_match(why: String) -> ! {
        die(&format!("the copied run layout of mapped.rs no longer matches index.rs: {why}"))
    }
    if live.len() != counts.len() {
        no_match(format!("{} files and {} runs", live.len(), counts.len()));
    }
    live.into_iter()
        .zip(&counts)
        .map(|((name, path, len), &count)| {
            let layout = RunLayout::new(count);
            if layout.len != len {
                no_match(format!("{name} has {len} bytes, the layout of {count} entries has {}", layout.len));
            }
            (name, path, len, layout)
        })
        .collect()
}

fn pair(sh: &Shared) -> Vec<MappedRun<Map>> {
    pair_files(sh)
        .into_iter()
        .map(|(_, path, len, layout)| {
            let src = Map::open(&path, len).unwrap_or_else(|e| die(&format!("map: {e}")));
            MappedRun { layout, src }
        })
        .collect()
}

impl Mapped {
    pub(crate) fn new(name: &'static str, check: bool, sh: &Shared) -> Self {
        let before = CUR.load(Relaxed);
        let runs = pair(sh);
        let table_heap = CUR.load(Relaxed).saturating_sub(before);
        Mapped { name, check, runs, stat: Stat::default(), table_heap }
    }
}

impl Layout for Mapped {
    fn name(&self) -> &'static str {
        self.name
    }

    fn find(&mut self, sh: &Shared, id: &ObjectId) -> Option<Loc> {
        if let Some(l) = sh.map.get(id) {
            return Some(*l);
        }
        for r in self.runs.iter().rev() {
            self.stat.runs += 1;
            match r.find(id, self.check, &mut self.stat) {
                Ok(Some(l)) => return Some(l),
                Ok(None) => {}
                Err(e) => die(&format!("{}: {e}", self.name)),
            }
        }
        None
    }

    fn counts(&self, _sh: &Shared) -> (u64, Option<u64>) {
        (self.stat.pages, Some(self.stat.runs))
    }

    fn table_heap(&self) -> usize {
        self.table_heap
    }

    fn mapped(&self) -> u64 {
        self.runs.iter().map(|r| r.layout.side_bytes()).sum()
    }

    fn mapped_total(&self) -> u64 {
        self.runs.iter().map(|r| r.layout.len).sum()
    }

    fn resident(&self) -> Value {
        let (mut side, mut data) = (0, 0);
        for r in &self.runs {
            let (d, s) = r.src.resident(r.layout.data_bytes()).unwrap_or_else(|e| die(&e));
            side += s;
            data += d;
        }
        json!({"side": side, "data": data})
    }
}

pub(crate) type Want = (ObjectId, Option<Loc>);

/// What one pass measured.
struct Pass {
    ns: f64,
    reads: f64,
    runs: Option<f64>,
    /// Per lookup; None when the system has no /proc.
    major_faults: Option<f64>,
    read_bytes: Option<f64>,
}

/// The major faults of this process: field 12 of /proc/self/stat. The name
/// of the process is in brackets and can hold spaces, so the fields are
/// counted from the last bracket.
fn major_faults() -> Option<u64> {
    let t = text("/proc/self/stat")?;
    let rest = &t[t.rfind(')')? + 1..];
    // The first field after the bracket is field 3.
    rest.split_whitespace().nth(12 - 3)?.parse().ok()
}

/// The bytes that this process read from storage: `read_bytes` of /proc/self/io.
fn storage_read_bytes() -> Option<u64> {
    let t = text("/proc/self/io")?;
    t.lines().find_map(|l| l.strip_prefix("read_bytes:")?.trim().parse().ok())
}

/// A number of a file of the cgroup, as text; None when the file is not there.
fn cgroup_text(name: &str) -> Option<String> {
    text(&format!("/sys/fs/cgroup/{name}")).map(|s| s.trim().to_string())
}

/// The value of a key of /sys/fs/cgroup/memory.stat.
fn cgroup_stat(key: &str) -> Option<u64> {
    let t = text("/sys/fs/cgroup/memory.stat")?;
    t.lines().find_map(|l| l.strip_prefix(key)?.trim().parse().ok())
}

/// The MemAvailable bytes of /proc/meminfo.
fn mem_available() -> Option<u64> {
    let t = text("/proc/meminfo")?;
    let line = t.lines().find(|l| l.starts_with("MemAvailable:"))?;
    Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
}

/// Looks up the ids, checks each answer, gives the values per lookup.
fn pass(l: &mut dyn Layout, sh: &Shared, ids: &[Want]) -> Pass {
    let before = l.counts(sh);
    let (faults0, bytes0) = (major_faults(), storage_read_bytes());
    let t = Instant::now();
    for (id, want) in ids {
        let got = l.find(sh, id);
        if got != *want {
            die(&format!("{}: wrong answer for {id:?}: {got:?}, not {want:?}", l.name()));
        }
    }
    let ns = t.elapsed().as_nanos() as f64;
    let (faults1, bytes1) = (major_faults(), storage_read_bytes());
    let after = l.counts(sh);
    let n = ids.len() as f64;
    let per = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| b.saturating_sub(a) as f64 / n);
    Pass {
        ns: ns / n,
        reads: (after.0 - before.0) as f64 / n,
        runs: after.1.zip(before.1).map(|(a, b)| (a - b) as f64 / n),
        major_faults: per(faults0, faults1),
        read_bytes: per(bytes0, bytes1),
    }
}

fn text(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn run_text(prog: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(prog).args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The model and the RAM of the machine.
fn machine() -> Value {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let (model, ram) = if cfg!(target_os = "macos") {
        let ram = run_text("sysctl", &["-n", "hw.memsize"]).and_then(|s| s.parse::<u64>().ok());
        (run_text("sysctl", &["-n", "hw.model"]), ram)
    } else {
        let model = text("/proc/cpuinfo").and_then(|t| {
            let line = t.lines().find(|l| l.starts_with("model name"))?;
            Some(line.split_once(':')?.1.trim().to_string())
        });
        let ram = text("/proc/meminfo").and_then(|t| {
            let line = t.lines().find(|l| l.starts_with("MemTotal:"))?;
            Some(line.split_whitespace().nth(1)?.parse::<u64>().ok()? * 1024)
        });
        (model, ram)
    };
    json!({"os": std::env::consts::OS, "arch": std::env::consts::ARCH, "cores": cores, "model": model, "ram_bytes": ram})
}

/// The load average as the text of the system.
fn load() -> Value {
    let t = if cfg!(target_os = "macos") { run_text("sysctl", &["-n", "vm.loadavg"]) } else { text("/proc/loadavg").map(|s| s.trim().to_string()) };
    json!(t)
}

pub(crate) fn main(args: Vec<String>) {
    let a = parse(args);
    let n = a.ids;
    let hits: Vec<Want> = (0..a.lookups).map(|k| k * n / a.lookups).map(|i| (id(i), Some(loc(i)))).collect();
    let misses: Vec<Want> = (n..n + a.lookups).map(|i| (id(i), None)).collect();
    let base = CUR.load(Relaxed);
    PEAK.store(base, Relaxed);

    let parent = a.work.clone().unwrap_or_else(std::env::temp_dir);
    fs::create_dir_all(&parent).unwrap_or_else(|e| bad(&format!("{}: {e}", parent.display())));
    let tmp = tempfile::Builder::new()
        .prefix("index-bench-layouts-")
        .tempdir_in(&parent)
        .unwrap_or_else(|e| bad(&format!("work folder in {}: {e}", parent.display())));
    let _ = WORK.set(tmp.path().to_path_buf());

    let model = Model::new(&a.store, &a.batch, &a.latency, tmp.path());
    let load_before = load();
    let available = mem_available();

    // The index of one shard, the one of IDX-01, is built for the passes of the
    // layouts and for S = 1 of the shard counts: one build for both.
    let mut one = (!a.layouts.is_empty() || a.shards.contains(&1)).then(|| sharded::build(1, n, a.in_ram, a.cache, tmp.path(), base));

    let mut build_json = Value::Null;
    let mut out_layouts = Vec::new();
    let mut cgroup = Value::Null;
    if let Some(ix) = &one {
        let sh = &ix.shards[0];
        let f = &ix.facts;
        println!(
            "build ids={n} in_ram={} cache={} ms={} runs={} files={} file_bytes={} bytes_written={} heap_after={}",
            a.in_ram,
            a.cache,
            f.ms,
            sh.runs.len(),
            f.files,
            f.file_bytes,
            f.bytes_written,
            f.heap_after
        );
        build_json = json!({
            "ms": f.ms,
            "runs": sh.runs.len(),
            "files": f.files,
            "file_bytes": f.file_bytes,
            "bytes_written": f.bytes_written,
            "side_bytes": f.side_bytes,
            "data_bytes": f.data_bytes,
            "heap_after": f.heap_after,
        });

        let mut layouts: Vec<Box<dyn Layout>> = a
            .layouts
            .iter()
            .map(|name| -> Box<dyn Layout> {
                match name.as_str() {
                    "current" => Box::new(Current),
                    "mapped" => Box::new(Mapped::new("mapped", false, sh)),
                    "mapped-checked" => Box::new(Mapped::new("mapped-checked", true, sh)),
                    other => die(&format!("unknown layout {other}")),
                }
            })
            .collect();

        // One warm-up pass of each layout, not recorded.
        for l in layouts.iter_mut() {
            for ids in [&hits, &misses] {
                pass(l.as_mut(), sh, ids);
            }
        }
        let mut records: Vec<Vec<Value>> = layouts.iter().map(|_| Vec::new()).collect();
        let mut last_heap = vec![0usize; layouts.len()];
        for k in 1..=a.passes {
            let mut order: Vec<usize> = (0..layouts.len()).collect();
            if k % 2 == 0 {
                order.reverse();
            }
            for (pos, &i) in order.iter().enumerate() {
                for (kind, ids) in [("hit", &hits), ("miss", &misses)] {
                    let p = pass(layouts[i].as_mut(), sh, ids);
                    println!(
                        "pass layout={} pass={k} order={pos} kind={kind} ns_per_op={:.1} reads_per_op={:.3} runs_checked={}",
                        layouts[i].name(),
                        p.ns,
                        p.reads,
                        p.runs.map_or("-".to_string(), |r| format!("{r:.3}"))
                    );
                    records[i].push(json!({
                        "pass": k, "order": pos, "kind": kind, "ns": p.ns, "reads": p.reads, "runs_checked": p.runs,
                        "major_faults": p.major_faults, "read_bytes": p.read_bytes,
                    }));
                }
                last_heap[i] = CUR.load(Relaxed);
            }
        }

        // The heap of a layout that fills the page cache: the live heap after its
        // last pass, less the base and the tables of the layouts. The heap of the
        // others: the heap after the build, when the cache is empty, and their
        // tables.
        let tables: usize = layouts.iter().map(|l| l.table_heap()).sum();
        for (i, l) in layouts.iter().enumerate() {
            // The resident bytes come after the heap numbers: the query allocates.
            let heap = if l.uses_cache() {
                last_heap[i].saturating_sub(base).saturating_sub(tables)
            } else {
                f.heap_after + l.table_heap()
            };
            let mapped = l.mapped();
            println!(
                "ram layout={} heap={heap} heap_per_id={:.3} mapped={mapped} mapped_per_id={:.3}",
                l.name(),
                heap as f64 / n as f64,
                mapped as f64 / n as f64
            );
            out_layouts.push(json!({
                "name": l.name(),
                "heap": heap,
                "heap_per_id": heap as f64 / n as f64,
                "mapped": mapped,
                "mapped_per_id": mapped as f64 / n as f64,
                "mapped_total": l.mapped_total(),
                "resident": l.resident(),
                "passes": records[i],
            }));
        }
        // Read after the last pass of all layouts.
        cgroup = json!({
            "memory_max": cgroup_text("memory.max"),
            "memory_peak": cgroup_text("memory.peak"),
            "after_passes": {"anon": cgroup_stat("anon "), "file": cgroup_stat("file ")},
        });
        // The maps go before the full merge of the shard counts: a merge
        // removes the files that they map.
        drop(layouts);
    }
    let heap_peak = PEAK.load(Relaxed).saturating_sub(base);

    // Option 1: each shard count is built, measured and dropped before the next.
    let mut shard_json = Vec::new();
    let mut store_json = Vec::new();
    for &s in &a.shards {
        let mut ix = if s == 1 {
            one.take().unwrap_or_else(|| die("S = 1 was not built"))
        } else {
            drop(one.take());
            sharded::build(s, n, a.in_ram, a.cache, tmp.path(), base)
        };
        let (shard, st) = sharded::measure(&mut ix, &hits, &misses, a.passes, model.as_ref());
        shard_json.push(shard);
        store_json.extend(st);
        drop(ix);
    }
    drop(one);

    let load_after = load();
    let exe_bytes = std::env::current_exe().and_then(fs::metadata).map(|m| m.len()).ok();

    let out = json!({
        "mode": "layouts",
        "commit": commit(),
        "machine": machine(),
        "load": {"before": load_before, "after": load_after},
        "mem_available": available,
        "cgroup": cgroup,
        "heap_peak": heap_peak,
        "exe_bytes": exe_bytes,
        "args": {"ids": n, "in_ram": a.in_ram, "cache": a.cache, "lookups": a.lookups, "passes": a.passes, "layouts": a.layouts, "shards": a.shards, "store": a.store, "batch": a.batch, "latency_ms": a.latency.iter().map(|l| &l.0).collect::<Vec<_>>()},
        "build": build_json,
        "layouts": out_layouts,
        "shards": shard_json,
        "store": store_json,
    });
    let body = serde_json::to_string_pretty(&out).unwrap_or_else(|e| die(&format!("json: {e}")));
    fs::write(&a.json, body + "\n").unwrap_or_else(|e| die(&format!("{}: {e}", a.json)));
    drop(tmp);
}
