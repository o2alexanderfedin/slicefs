//! First-commit bench for the upload slots (BOPEN-05, Phase 57), in process on
//! the chunk store API: no mount. `scripts/upload-slots/ab.sh` drives it. It
//! runs by hand, never in `cargo test` (the test run only builds it).
//!
//! One run writes N files from N threads (one file each) into a new store
//! whose backend really waits a fixed time for each request, then makes the
//! first commit (a sync and a tag), and prints one JSON object.
//!
//! ```text
//! first_commit_ab --profile MIN/AVG/MAX [--files N] [--jobs N] [--bytes N]
//!     [--delay-ms D] [--backend dir|mem] [--work DIR] [--json FILE]
//!     [--large-slots N] [--background-uploads on|off] [--direct BYTES]
//! ```
//!
//! The profile is in whole KiB. `--jobs N` is the number of putting threads
//! (the files are `--files`, default `--jobs`; jobs 1 is the case of one big
//! file, as in #709). `--bytes` is the total, split in equal files.
//! `--large-slots N` sets `Tuning::large_seals_in_flight` (the override of
//! the slot count; the injection point: the `Store` tuning before the front
//! is made); without it the default of the build stays (the slots come from
//! `Tuning::large_seal_bytes_in_flight` and the max chunk, see
//! `Tuning::large_slots`). `--background-uploads on|off` sets
//! `Tuning::background_uploads` (plan 57-07, #709) in the same way; without it
//! the default of the build stays. `--direct BYTES` puts objects of that size
//! straight into the chunk store with `ChunkStore::put`, from the same
//! threads, and does not use the file writer (a diagnosis: the file writer
//! holds one lock while it puts a chunk of a big-chunk profile, see the
//! SUMMARY of plan 57-02). A bad argument exits 2, a store failure exits 1.
//!
//! The delaying backend wraps the backend of the store. It waits `D` ms in
//! real time on each request, then forwards it. It counts the PUT requests
//! (`write` and `snap_write`), the most PUTs in flight at one time, and the
//! distinct threads that made a PUT. The wrapper is bench code only.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use chunk_store::engine::{ChunkStore, Options};
use chunk_store::file::{FileWriter, K_CHUNK};
use chunk_store::ChunkProfile;
use storage::{
    Listed, PackName, SharedDir, SharedPacks, Space, SnapName, Values, Version,
};
use storage::mem_shared::MemShared;
use storage_engine::Store;

/// The size of a writer feed.
const PIECE: usize = 1 << 20;

const USAGE: &str = "usage: first_commit_ab --profile MIN/AVG/MAX [--files N] [--jobs N] [--bytes N] [--delay-ms D] [--backend dir|mem] [--work DIR] [--json FILE] [--large-slots N] [--background-uploads on|off] [--direct BYTES]
(profile sizes in KiB, bytes in bytes)";

/// Why a run stopped.
enum Fail {
    /// A bad argument: print the usage, exit 2.
    Usage(String),
    /// A store failure: exit 1.
    Run(String),
}

impl<E: std::fmt::Display> From<E> for Fail {
    fn from(e: E) -> Self {
        Fail::Run(e.to_string())
    }
}

type Res<T> = Result<T, Fail>;

fn usage<T>(msg: impl Into<String>) -> Res<T> {
    Err(Fail::Usage(msg.into()))
}

/// The xorshift64 of the other benches: the state is `seed * 0x9E37_79B9_7F4A_7C15`, or 1.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Bytes that do not compress.
    fn fill(&mut self, buf: &mut [u8]) {
        for c in buf.chunks_mut(8) {
            let b = self.next().to_le_bytes();
            c.copy_from_slice(&b[..c.len()]);
        }
    }
}

/// What the delaying backend counts.
#[derive(Default)]
struct Counts {
    puts: AtomicU64,
    /// The PUTs that are packs (`write`), not snapshot objects.
    packs: AtomicU64,
    gets: AtomicU64,
    other: AtomicU64,
    now: AtomicU64,
    max: AtomicU64,
    threads: Mutex<HashSet<ThreadId>>,
}

impl Counts {
    /// Starts a PUT: counts it, notes its thread and raises the gauge.
    fn put_start(&self) {
        self.puts.fetch_add(1, Ordering::SeqCst);
        self.threads.lock().unwrap().insert(thread::current().id());
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.max.fetch_max(now, Ordering::SeqCst);
    }

    fn put_end(&self) {
        self.now.fetch_sub(1, Ordering::SeqCst);
    }

    fn put_threads(&self) -> usize {
        self.threads.lock().unwrap().len()
    }
}

/// A backend that waits `delay` in real time on each request.
struct Delay<B> {
    inner: Arc<B>,
    delay: Duration,
    c: Arc<Counts>,
}

impl<B> Delay<B> {
    fn wait(&self) {
        if !self.delay.is_zero() {
            thread::sleep(self.delay);
        }
    }

    fn note_get(&self) {
        self.c.gets.fetch_add(1, Ordering::Relaxed);
        self.wait();
    }

    fn note_other(&self) {
        self.c.other.fetch_add(1, Ordering::Relaxed);
        self.wait();
    }

    fn note_put<T>(&self, f: impl FnOnce() -> T) -> T {
        self.c.put_start();
        self.wait();
        let r = f();
        self.c.put_end();
        r
    }
}

impl<B: SharedPacks> SharedPacks for Delay<B> {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.c.packs.fetch_add(1, Ordering::SeqCst);
        self.note_put(|| self.inner.write(name, data))
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.note_get();
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.note_other();
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.note_other();
        self.inner.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &fs::File) -> storage::Result<()> {
        self.note_put(|| self.inner.snap_write(name, from))
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.note_get();
        self.inner.snap_read(name, off, buf)
    }
    fn snap_copy(&self, name: SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        self.note_get();
        self.inner.snap_copy(name, to)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.note_other();
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.note_other();
        self.inner.snap_remove(names)
    }
}

impl<B: Values> Values for Delay<B> {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.note_get();
        self.inner.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        self.note_other();
        self.inner.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.note_other();
        self.inner.remove(space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.note_other();
        self.inner.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.note_other();
        self.inner.list(space, prefix, after, limit)
    }
}

/// Parsed arguments: `--name value` flags.
struct Args(BTreeMap<String, String>);

impl Args {
    fn parse(argv: &[String]) -> Res<Args> {
        let mut m = BTreeMap::new();
        let mut i = 0;
        while i < argv.len() {
            let Some(name) = argv[i].strip_prefix("--") else { return usage(format!("not an option: {}", argv[i])) };
            let Some(v) = argv.get(i + 1) else { return usage(format!("--{name} needs a value")) };
            m.insert(name.to_string(), v.clone());
            i += 2;
        }
        let known = ["profile", "files", "jobs", "bytes", "delay-ms", "backend", "work", "json", "large-slots", "background-uploads", "direct"];
        match m.keys().find(|k| !known.contains(&k.as_str())) {
            Some(k) => usage(format!("unknown option --{k}")),
            None => Ok(Args(m)),
        }
    }

    fn num(&self, name: &str, default: Option<u64>) -> Res<u64> {
        match (self.0.get(name), default) {
            (Some(v), _) => v.parse::<u64>().or_else(|_| usage(format!("--{name}: not a number: {v}"))),
            (None, Some(d)) => Ok(d),
            (None, None) => usage(format!("--{name} is required")),
        }
    }

    fn profile(&self) -> Res<(String, ChunkProfile)> {
        let Some(p) = self.0.get("profile") else { return usage("--profile is required") };
        let kib: Vec<u32> = p.split('/').map(|s| s.parse::<u32>()).collect::<Result<_, _>>().unwrap_or_default();
        let [min, avg, max] = kib[..] else { return usage(format!("--profile: want MIN/AVG/MAX in KiB, got {p}")) };
        let bytes = |k: u32| k.checked_mul(1024);
        let (Some(min), Some(avg), Some(max)) = (bytes(min), bytes(avg), bytes(max)) else {
            return usage(format!("--profile: too large: {p}"));
        };
        let profile = ChunkProfile::new(min, avg, max).or_else(|reason| usage(format!("--profile {p} KiB: {reason}")))?;
        Ok((p.clone(), profile))
    }
}

/// The output of a command, trimmed, or `unknown`.
fn cmd(prog: &str, args: &[&str]) -> String {
    std::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string())
}

/// The load average text of this machine.
fn load() -> String {
    if let Ok(s) = fs::read_to_string("/proc/loadavg") {
        return s.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
    }
    cmd("sysctl", &["-n", "vm.loadavg"]).trim_matches(|c| c == '{' || c == '}' || c == ' ').to_string()
}

/// The machine: os, arch, cores, model, RAM. No host name, no user, no path.
fn machine() -> String {
    let cores = thread::available_parallelism().map(std::num::NonZeroUsize::get).unwrap_or(0);
    let (model, ram) = if let Ok(c) = fs::read_to_string("/proc/cpuinfo") {
        let model = c.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split_once(':')).map(|x| x.1.trim().to_string());
        let ram = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|m| m.lines().find(|l| l.starts_with("MemTotal")).map(|l| l.split_whitespace().nth(1).unwrap_or("0").to_string()))
            .and_then(|k| k.parse::<u64>().ok())
            .map(|k| k * 1024);
        (model.unwrap_or_else(|| "unknown".into()), ram)
    } else {
        (cmd("sysctl", &["-n", "machdep.cpu.brand_string"]), cmd("sysctl", &["-n", "hw.memsize"]).parse::<u64>().ok())
    };
    format!(
        "{{\"os\":{},\"arch\":{},\"cores\":{cores},\"model\":{},\"ram_bytes\":{}}}",
        js(std::env::consts::OS),
        js(std::env::consts::ARCH),
        js(&model),
        ram.map_or("null".to_string(), |r| r.to_string())
    )
}

/// A JSON string.
fn js(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// One file: `bytes` of random data from its own generator, through the file writer.
fn write_file(cs: &ChunkStore, seed: u64, mut bytes: u64) -> chunk_store::Result<chunk_store::ObjectId> {
    let mut rng = Rng::new(seed);
    let mut buf = vec![0u8; PIECE];
    let mut w = FileWriter::new();
    while bytes > 0 {
        let n = bytes.min(PIECE as u64) as usize;
        rng.fill(&mut buf[..n]);
        w.write(cs, &buf[..n])?;
        bytes -= n as u64;
    }
    w.finish(cs)
}

/// One file of objects put straight into the chunk store, `size` bytes each:
/// no chunker, so no lock of the file writer. The key is the id of the last object.
fn put_direct(cs: &ChunkStore, seed: u64, mut bytes: u64, size: u64) -> chunk_store::Result<chunk_store::ObjectId> {
    let mut rng = Rng::new(seed);
    let mut buf = vec![0u8; size as usize];
    let mut last = None;
    while bytes > 0 {
        rng.fill(&mut buf);
        last = Some(cs.put(&buf)?);
        bytes = bytes.saturating_sub(size);
    }
    last.ok_or_else(|| chunk_store::Error::Corrupt("no object".into()))
}

fn run(argv: &[String]) -> Res<()> {
    let a = Args::parse(argv)?;
    let (profile_text, profile) = a.profile()?;
    let jobs = a.num("jobs", Some(1))?;
    let files = a.num("files", Some(jobs))?;
    let bytes = a.num("bytes", Some(1 << 30))?;
    let delay_ms = a.num("delay-ms", Some(0))?;
    if jobs == 0 || files == 0 || bytes < files {
        return usage("--jobs, --files and --bytes must be at least 1 (and bytes at least files)");
    }
    let backend = a.0.get("backend").map_or("dir", String::as_str);
    if backend != "dir" && backend != "mem" {
        return usage(format!("--backend: want dir or mem, got {backend}"));
    }
    let work = PathBuf::from(a.0.get("work").map_or_else(|| std::env::temp_dir().to_string_lossy().into_owned(), Clone::clone));
    let dir = tempdir_in(&work)?;
    let large_slots = match a.0.get("large-slots") {
        Some(_) => match a.num("large-slots", None)? {
            0 => return usage("--large-slots must be at least 1"),
            n => Some(n as usize),
        },
        None => None,
    };
    let background = match a.0.get("background-uploads").map(String::as_str) {
        None => None,
        Some("on") => Some(true),
        Some("off") => Some(false),
        Some(v) => return usage(format!("--background-uploads: want on or off, got {v}")),
    };
    let direct = a.num("direct", Some(0))?;
    if direct > 8 << 20 {
        return usage("--direct: at most 8 MiB");
    }
    let result = measure(&Run { profile_text, profile, jobs, files, bytes, delay_ms, backend, large_slots, background, direct }, &dir);
    let _ = fs::remove_dir_all(&dir);
    let json = result?;
    match a.0.get("json") {
        Some(f) => fs::write(f, format!("{json}\n"))?,
        None => println!("{json}"),
    }
    Ok(())
}

/// A new empty folder below `base`, made by this process.
fn tempdir_in(base: &Path) -> Res<PathBuf> {
    fs::create_dir_all(base)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = base.join(format!("first_commit_ab.{}.{stamp}", std::process::id()));
    fs::create_dir(&dir)?;
    Ok(dir)
}

/// What one run does.
struct Run<'a> {
    profile_text: String,
    profile: ChunkProfile,
    jobs: u64,
    files: u64,
    bytes: u64,
    delay_ms: u64,
    backend: &'a str,
    large_slots: Option<usize>,
    background: Option<bool>,
    direct: u64,
}

fn measure(run: &Run<'_>, dir: &Path) -> Res<String> {
    let Run { profile_text, profile, jobs, files, bytes, delay_ms, backend, large_slots, background, direct } = run;
    let (profile, jobs, files, bytes, delay_ms, backend, direct) = (*profile, *jobs, *files, *bytes, *delay_ms, *backend, *direct);
    let counts = Arc::new(Counts::default());
    let delay = Duration::from_millis(delay_ms);
    let scratch = dir.join("local").join("scratch");
    let mut store = if backend == "mem" {
        let mem = Arc::new(MemShared::new());
        let d = Arc::new(Delay { inner: mem, delay, c: counts.clone() });
        Store::new(d.clone(), d, scratch)
    } else {
        let shared = Arc::new(SharedDir::open(&dir.join("store"))?);
        let d = Arc::new(Delay { inner: shared, delay, c: counts.clone() });
        Store::new(d.clone(), d, scratch)
    };
    if let Some(n) = large_slots {
        store.t.large_seals_in_flight = Some(*n);
    }
    if let Some(b) = background {
        store.t.background_uploads = *b;
    }
    // The store is open before the clock starts (the lease and the first
    // reads are not the first commit).
    let cs = ChunkStore::new(store, Options { profile, ..Options::default() })?;
    cs.wait_for_upload_slots()?;
    let (puts0, packs0, gets0, other0) = (
        counts.puts.load(Ordering::SeqCst),
        counts.packs.load(Ordering::SeqCst),
        counts.gets.load(Ordering::SeqCst),
        counts.other.load(Ordering::SeqCst),
    );
    counts.max.store(0, Ordering::SeqCst);
    counts.threads.lock().unwrap().clear();
    let load_before = load();
    let per = bytes / files;
    let next = AtomicU64::new(0);
    let start = Instant::now();
    let keys: Mutex<Vec<(u64, chunk_store::ObjectId)>> = Mutex::new(Vec::new());
    let failed: Mutex<Option<String>> = Mutex::new(None);
    thread::scope(|s| {
        for _ in 0..jobs.min(files) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= files {
                    break;
                }
                let made = if direct > 0 { put_direct(&cs, 0xAB00 + i, per, direct) } else { write_file(&cs, 0xAB00 + i, per) };
                match made {
                    Ok(k) => keys.lock().unwrap().push((i, k)),
                    Err(e) => {
                        *failed.lock().unwrap() = Some(e.to_string());
                        break;
                    }
                }
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(Fail::Run(e));
    }
    let write_ms = start.elapsed().as_secs_f64() * 1e3;
    let threads_writing = counts.put_threads();
    let mut keys = keys.into_inner().unwrap();
    keys.sort();
    // The first commit: the objects are made durable, then one tag.
    cs.sync()?;
    cs.publish_tag("first", keys[0].1, K_CHUNK)?;
    let first_commit_ms = start.elapsed().as_secs_f64() * 1e3;
    let load_after = load();
    let put_counts = cs.put_counts();
    let (puts, gets, other) = (
        counts.puts.load(Ordering::SeqCst) - puts0,
        counts.gets.load(Ordering::SeqCst) - gets0,
        counts.other.load(Ordering::SeqCst) - other0,
    );
    let packs = counts.packs.load(Ordering::SeqCst) - packs0;
    cs.close()?;
    let commit = cmd("git", &["rev-parse", "HEAD"]);
    let dirty = cmd("git", &["status", "--porcelain", "--untracked-files=no"]);
    let dirty = dirty != "unknown" && !dirty.is_empty();
    Ok(format!(
        "{{\"commit\":{},\"dirty\":{dirty},\"machine\":{},\"load\":{{\"before\":{},\"after\":{}}},\
\"args\":{{\"profile\":{},\"jobs\":{jobs},\"files\":{files},\"bytes\":{bytes},\"delay_ms\":{delay_ms},\"backend\":{},\"large_slots\":{},\"background_uploads\":{},\"direct\":{direct}}},\
\"first_commit_ms\":{first_commit_ms:.1},\"write_ms\":{write_ms:.1},\"puts\":{puts},\"gets\":{gets},\"other_requests\":{other},\
\"max_in_flight\":{},\"put_threads\":{},\"put_threads_writing\":{threads_writing},\"objects\":{},\"packs\":{packs}}}",
        js(&commit),
        machine(),
        js(&load_before),
        js(&load_after),
        js(profile_text),
        js(backend),
        large_slots.map_or("null".to_string(), |n| n.to_string()),
        background.map_or("null".to_string(), |b| b.to_string()),
        counts.max.load(Ordering::SeqCst),
        counts.put_threads(),
        put_counts.puts
    ))
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match run(&argv) {
        Ok(()) => {}
        Err(Fail::Usage(m)) => {
            eprintln!("first_commit_ab: {m}\n{USAGE}");
            std::process::exit(2);
        }
        Err(Fail::Run(m)) => {
            eprintln!("first_commit_ab: {m}");
            std::process::exit(1);
        }
    }
}
