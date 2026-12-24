//! SliceFS on an S3 store (plan 41-25), on the S3 emulators only: VersityGW and
//! RustFS. The tests are ignored unless `scripts/storage-s3/emulator.sh` runs
//! them: it starts a server, sets `S3_LANE_ENDPOINT`, `S3_LANE_ACCESS_KEY` and
//! `S3_LANE_SECRET_KEY`, and exports the login of the standard chain of AWS
//! (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`), which is the only login of
//! slicefs. The tests need the cargo feature `s3`.
//!
//! Each machine of a test is an `App` with its own local directory
//! (`--local-dir`): a test that plays two machines of one store builds two.
//! The tests of this file run one after the other, and each one sets the peak
//! of the process to its size first.

#![cfg(feature = "s3")]

pub mod common;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chunk_store::engine::{ChunkStore, Options};
use chunk_store::{ChunkProfile, ObjectId};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs::{App, Config, OpenMode};
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::store_spec::{self, S3Options, StoreSpec};
use slicefs_cli::test_flow::{create_seed_clone, create_seed_clone_with};
use slicefs_cli::{gc, header};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

const MIB: usize = 1 << 20;

/// The branch that the writer machine writes.
const BRANCH: &str = "m1";

/// One test at a time: the peak of memory of the process.
static SERIAL: Mutex<()> = Mutex::new(());

/// The emulator that `emulator.sh` started.
struct Lane {
    endpoint: String,
    access: String,
    secret: String,
}

impl Lane {
    fn from_env() -> Lane {
        let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set: run these tests with scripts/storage-s3/emulator.sh"));
        let lane = Lane { endpoint: var("S3_LANE_ENDPOINT"), access: var("S3_LANE_ACCESS_KEY"), secret: var("S3_LANE_SECRET_KEY") };
        // The login of slicefs is the standard chain, so the script exports it.
        assert_eq!(var("AWS_ACCESS_KEY_ID"), lane.access, "emulator.sh exports the login of the lane as AWS_ACCESS_KEY_ID");
        assert_eq!(var("AWS_SECRET_ACCESS_KEY"), lane.secret, "emulator.sh exports the login of the lane as AWS_SECRET_ACCESS_KEY");
        lane
    }

    fn options(&self) -> S3Options {
        S3Options { endpoint: Some(self.endpoint.clone()), region: Some("us-east-1".into()), path_style: true, allow_http: true, ca_file: None }
    }

    /// A new bucket, and the store address of a prefix in it that no other run
    /// uses.
    fn new_store(&self) -> PathBuf {
        let unique = format!("{:08x}{:016x}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64);
        let bucket = format!("slicefs-front-{unique}");
        self.connect(&bucket, "unused").create_bucket().unwrap();
        PathBuf::from(format!("s3://{bucket}/store-{unique}"))
    }

    /// A client of the prefix `prefix` of the bucket `bucket` on the server of
    /// the lane.
    fn connect(&self, bucket: &str, prefix: &str) -> storage_s3::S3Store {
        let config = storage_s3::S3Config {
            endpoint: Some(self.endpoint.clone()),
            region: Some("us-east-1".into()),
            bucket: bucket.to_owned(),
            prefix: prefix.to_owned(),
            login: storage_s3::Login::Keys { access_key: self.access.clone(), secret_key: self.secret.clone() },
            path_style: true,
            allow_http: true,
            ca_file: None,
            page: 1000,
        };
        storage_s3::S3Store::connect(config).unwrap()
    }

    /// The names of the objects of the store `store` (`s3://BUCKET/PREFIX`):
    /// the values of each space and the packs.
    fn objects(&self, store: &Path) -> Vec<String> {
        use storage::{SharedPacks, Space, Values};
        let (bucket, prefix) = store.to_str().unwrap().strip_prefix("s3://").unwrap().split_once('/').unwrap();
        let s3 = self.connect(bucket, prefix);
        let mut out = Vec::new();
        for space in [Space::Name, Space::Lease, Space::Gc, Space::Branch, Space::Moved] {
            out.extend(s3.list(space, "", None, 1000).unwrap().into_iter().map(|(k, _)| format!("{}/{k}", space.dir())));
        }
        s3.each(&mut |l| {
            out.push(format!("pack {l:?}"));
            Ok(())
        })
        .unwrap();
        out
    }

    /// The services of the machine whose directory is `local`: the commands
    /// of the machine work on the branch BRANCH, on the server of the lane.
    fn machine(&self, local: &Path) -> App {
        let o = self.options();
        let config = Config::builder()
            .branch(BRANCH)
            .local_dir(local)
            .s3_endpoint(o.endpoint.unwrap())
            .s3_region(o.region.unwrap())
            .s3_path_style(o.path_style)
            .s3_allow_http(o.allow_http)
            .build()
            .unwrap();
        common::builder(config).build().unwrap()
    }
}

/// The start of every test: one at a time, with the allocator setting that every
/// `slicefs` command has (`main` calls it first): without it each writer thread
/// keeps its own free memory, and the memory of an earlier test stays in the
/// process.
fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    slicefs_cli::alloc_tune::tune_at_start();
    guard
}

// ── The bytes of the tests ────────────────────────────────────────────────────

fn step(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// `n` bytes of the stream of `seed`, from the `at`-th byte of it (`at` is a
/// multiple of 8).
fn stream_block(seed: u64, at: u64, n: usize) -> Vec<u8> {
    assert!(at.is_multiple_of(8));
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for _ in 0..at / 8 {
        step(&mut x);
    }
    let mut v = vec![0u8; n];
    for c in v.chunks_mut(8) {
        c.copy_from_slice(&step(&mut x).to_le_bytes()[..c.len()]);
    }
    v
}

/// The state of a stream after `at` bytes: a writer keeps it from block to
/// block, so a long stream is not run again from its start.
struct Stream(u64);

impl Stream {
    fn new(seed: u64) -> Stream {
        Stream(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn take(&mut self, n: usize) -> Vec<u8> {
        let mut v = vec![0u8; n];
        for c in v.chunks_mut(8) {
            c.copy_from_slice(&step(&mut self.0).to_le_bytes()[..c.len()]);
        }
        v
    }
}

/// The bytes that a `StreamReader` makes at one time (a multiple of 8): small, so
/// the test itself holds little memory.
const BLOCK: usize = 64 << 10;

/// A stream of `left` bytes of the seeded stream, as a `Read`.
struct StreamReader {
    stream: Stream,
    left: usize,
    block: Vec<u8>,
    at: usize,
}

impl StreamReader {
    fn new(seed: u64, total: usize) -> StreamReader {
        StreamReader { stream: Stream::new(seed), left: total, block: Vec::new(), at: 0 }
    }
}

impl std::io::Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.block.len() {
            // A block is a multiple of 8 bytes, so the stream is not cut in a step.
            let n = self.left.min(BLOCK);
            self.block = self.stream.take(n);
            self.left -= n;
            self.at = 0;
        }
        let n = buf.len().min(self.block.len() - self.at);
        buf[..n].copy_from_slice(&self.block[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

// ── The memory of this process ────────────────────────────────────────────────

/// A line of `/proc/self/status` in bytes. Linux only.
fn status_bytes(key: &str) -> u64 {
    let text = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = text.lines().find_map(|l| l.strip_prefix(key)).unwrap();
    line.trim_start_matches(':').trim().trim_end_matches(" kB").parse::<u64>().unwrap() * 1024
}

/// The memory of this process in bytes: the peak (`VmHWM`) on Linux, the
/// current size (`ps`) elsewhere. The Linux number is the one that counts:
/// macOS keeps freed blocks.
fn resident() -> u64 {
    if cfg!(target_os = "linux") {
        return status_bytes("VmHWM");
    }
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().parse::<u64>().unwrap() * 1024
}

/// Sets the peak of this process to its current size (Linux only). It panics
/// when the peak did not drop, so a reset that failed cannot make a
/// measurement look good.
fn reset_peak() {
    if cfg!(target_os = "linux") {
        std::fs::write("/proc/self/clear_refs", "5").expect("the peak of the process could not be reset");
        let (peak, now) = (status_bytes("VmHWM"), status_bytes("VmRSS"));
        assert!(peak <= now + (4 << 20), "the peak ({peak}) is above the size ({now}) after the reset");
    }
}

/// The growth of the memory between `start` and the last `sample`.
struct Meter {
    before: u64,
    peak: u64,
}

impl Meter {
    fn start() -> Meter {
        reset_peak();
        let before = resident();
        Meter { before, peak: before }
    }

    fn sample(&mut self) {
        self.peak = self.peak.max(resident());
    }

    /// The peak now (it has not gone down since the start).
    fn peak_now(&mut self) -> u64 {
        self.sample();
        self.peak
    }

    fn grew(&mut self) -> u64 {
        self.sample();
        self.peak.saturating_sub(self.before)
    }
}

// ── The mount, with no FUSE ───────────────────────────────────────────────────

fn writer(app: &App, store: &Path, local: &Path, args: StartArgs) -> Started {
    start(app, store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), ..args }, None).expect("the writer mount starts")
}

fn reader(app: &App, store: &Path, local: &Path) -> Started {
    start(app, store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() }, None)
        .expect("the reader mount starts")
}

fn create(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    }
}

fn write_at(fs: &SliceFsFilesystem, fh: u64, at: u64, bytes: &[u8]) {
    assert!(matches!(handlers::handle_write(fs, fh, at, bytes), handlers::WriteResult::Ok(_)), "write at {at}");
}

fn release(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release");
}

fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = create(fs, name);
    write_at(fs, fh, 0, bytes);
    release(fs, ino, fh);
}

fn lookup(fs: &SliceFsFilesystem, name: &str) -> Option<u64> {
    match handlers::handle_lookup(fs, 1, name) {
        handlers::EntryResult::Ok(ino, _) => Some(ino),
        _ => None,
    }
}

/// The bytes of `name`, read through the request handlers in blocks.
fn read_file(fs: &SliceFsFilesystem, name: &str) -> Vec<u8> {
    let ino = lookup(fs, name).unwrap_or_else(|| panic!("{name} is not there"));
    let mut out = Vec::new();
    loop {
        match handlers::handle_read(fs, ino, out.len() as u64, 65_536) {
            handlers::DataResult::Ok(block) if block.is_empty() => return out,
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
}

/// A source directory with one small file, for the seed.
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    src
}

// ── Task 1: seed, write, commit and reopen ────────────────────────────────────

/// A store on S3 is seeded, written through a mount, committed and closed. Then
/// another machine (a fresh local directory) opens the branch read-only and
/// reads every file. The header is the tag `sys/format`, as in a directory store.
#[test]
#[ignore = "needs an S3 emulator: scripts/storage-s3/emulator.sh"]
fn seed_write_commit_reopen_on_s3() {
    let _one = one_at_a_time();
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let store = lane.new_store();
    let (a, b) = (dir.path().join("machine-a"), dir.path().join("machine-b"));

    let ma = lane.machine(&a);
    create_seed_clone(&ma, &store, &source(dir.path()), "base", None).unwrap();
    let text = header::read(&ma, &store).unwrap().expect("sys/format is there");
    assert!(text.starts_with("slicefs-store 11 "), "{text}");

    let files: Vec<(String, Vec<u8>)> = (0..20u64).map(|i| (format!("f{i:02}"), stream_block(i + 1, 0, 1000 + 40_000 * i as usize))).collect();
    let w = writer(&ma, &store, &a, StartArgs::default());
    for (name, bytes) in &files {
        write_file(&w.fs, name, bytes);
    }
    w.fs.commit_cut().expect("the writer commits");
    w.stop();

    // Another machine: a fresh local directory, read-only on that branch.
    let mb = lane.machine(&b);
    let r = reader(&mb, &store, &b);
    assert_eq!(read_file(&r.fs, "seed.txt"), b"seed");
    for (name, bytes) in &files {
        assert!(&read_file(&r.fs, name) == bytes, "{name} reads back");
    }
    r.stop();
}

// ── Task 3: bounded memory ────────────────────────────────────────────────────

/// The objects of the stream test are this long.
const OBJECT: usize = 8 << 10;

/// The front of a new store on S3 with packs of `pack_bytes`, on the machine
/// `app`.
fn s3_front(app: &App, store: &Path, pack_bytes: usize) -> ChunkStore {
    let mut es = store_spec::open_store(app, &StoreSpec::parse(store).unwrap(), &OpenMode::bare()).unwrap();
    es.t.pack_bytes = pack_bytes;
    ChunkStore::new(es, Options::default()).unwrap()
}

fn put_objects(s: &ChunkStore, first: u64, n: u64, mut each: impl FnMut()) -> Vec<ObjectId> {
    let mut ids = Vec::with_capacity(n as usize);
    for i in 0..n {
        ids.push(s.put(&stream_block(first + i, 0, OBJECT)).unwrap());
        if i % 1024 == 1023 {
            each();
        }
    }
    s.sync().unwrap();
    ids
}

/// Reads `bytes` of objects from `ids` in an order that jumps, and checks them.
fn read_back(s: &ChunkStore, ids: &[ObjectId], first: u64, bytes: u64, mut each: impl FnMut()) {
    let n = bytes / OBJECT as u64;
    assert!(n <= ids.len() as u64);
    let len = (ids.len() as u64).next_power_of_two();
    let mut at = 1u64;
    let mut done = 0;
    while done < n {
        at = (at * 40_501 + 1) % len;
        if at >= ids.len() as u64 {
            continue;
        }
        assert_eq!(s.read(&ids[at as usize]).unwrap(), stream_block(first + at, 0, OBJECT));
        done += 1;
        if done % 1024 == 0 {
            each();
        }
    }
}

/// Streams `total` bytes of objects through a front on S3, reads `back` bytes
/// out, and checks that the memory grows by less than `most`. The data is more
/// than twice `most`, so a copy of it all would fail the check.
fn stream_and_check(pack_bytes: usize, total: u64, back: u64, most: u64) {
    let _one = one_at_a_time();
    assert!(total > 2 * most, "the data is too small to show a whole copy");
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let app = lane.machine(&dir.path().join("machine"));
    let store = lane.new_store();
    let s = s3_front(&app, &store, pack_bytes);
    // A first small stream makes the buffers that stay: the open pack, the
    // spare one, the table and the compressor.
    let warm = 8 * s.tuning().pack_bytes as u64 / OBJECT as u64;
    put_objects(&s, 1 << 40, warm, || ());
    let mut m = Meter::start();
    let n = total / OBJECT as u64;
    let ids = put_objects(&s, 0, n, || m.sample());
    read_back(&s, &ids, 0, back, || m.sample());
    let grew = m.grew();
    println!("FRONTMEM s3 total_mib={} back_mib={} grew_mib={} peak_rss_mib={}", total >> 20, back >> 20, grew >> 20, resident() >> 20);
    s.close().unwrap();
    assert!(grew < most, "{grew} bytes of memory for {total} bytes of data");
}

/// INT-07 on S3: the memory of the front does not depend on the size of the
/// data (the rules and the bounds of `front_streams_64mib_with_bounded_memory`).
#[test]
#[ignore = "needs an S3 emulator: scripts/storage-s3/emulator.sh"]
fn front_streams_64mib_on_s3_with_bounded_memory() {
    let pack = 4 * MIB;
    let seals = storage_engine::Tuning::default().seals_in_flight as u64;
    // The open pack and the packs in flight, and 16 MiB for the table, the
    // compressor and the reads.
    let most = (1 + seals) * pack as u64 + (16 << 20);
    stream_and_check(pack, 64 << 20, 16 << 20, most);
}

/// The long twin: 1 GiB through a front on S3 with the default packs (see
/// `LONG-TESTS.md`).
#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn front_streams_1gib_on_s3_with_bounded_memory() {
    let pack = storage_engine::Tuning::default().pack_bytes;
    let seals = storage_engine::Tuning::default().seals_in_flight as u64;
    let most = (1 + seals) * pack as u64 + (64 << 20);
    stream_and_check(pack, 1 << 30, 256 << 20, most);
}

/// Owner order 2026-12-04 on S3: a SHA-256 store with the profile 1M/4M/16M
/// (16 MiB chunks, 64 MiB packs, each pack one `put_object` request) is written
/// by 8 files at the same time, committed, opened again on a fresh local
/// directory and read back. Every id of the files has the tag of SHA-256, and
/// on Linux the peak of the process stays below 512 MiB.
#[test]
#[ignore = "needs an S3 emulator: scripts/storage-s3/emulator.sh"]
fn sha256_16mib_chunks_on_s3_stay_below_512mib() {
    let _one = one_at_a_time();
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let store = lane.new_store();
    let (a, b) = (dir.path().join("machine-a"), dir.path().join("machine-b"));
    let profile = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    let (writers, total) = (8usize, 64 * MIB);

    let ma = lane.machine(&a);
    create_seed_clone_with(&ma, &store, &source(dir.path()), "base", Some("sha256"), Some(profile)).unwrap();
    let mut m = Meter::start();
    let w = writer(&ma, &store, &a, StartArgs::default());
    assert_eq!(w.fs.content().tuning().pack_bytes, 64 * MIB, "the packs of this profile");
    // 8 files at the same time through `FileWriter` (`content::put_reader`), on
    // the front of the branch that the mount opened; then the files are named
    // in the tree and the branch is committed. (The handlers of the mount go
    // through the overlay: that path is measured by plan 41-27.)
    let cs = std::sync::Arc::clone(w.fs.content());
    let keys: Vec<(slicefs_traits::key::ObjectKey, u64)> = std::thread::scope(|sc| {
        let cs = &*cs;
        let jobs: Vec<_> = (0..writers)
            .map(|i| sc.spawn(move || slicefs_cli::content::put_reader(cs, &mut StreamReader::new(100 + i as u64, total)).expect("a file is written")))
            .collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    for (i, (key, size)) in keys.iter().enumerate() {
        assert_eq!(*size, total as u64);
        let mut inode = InodeMeta::new_file(0, 501, 20, 0o100_644);
        inode.size = *size;
        let ino = w.fs.meta().create_inode(&inode).unwrap();
        w.fs.meta().link(1, &format!("big{i}"), ino).unwrap();
        w.fs.meta().set_manifest(ino, &[*key]).unwrap();
    }
    println!("S3BIG stage=written peak_rss_mib={}", m.peak_now() >> 20);
    w.fs.commit_cut().expect("the writer commits");
    println!("S3BIG stage=committed peak_rss_mib={}", m.peak_now() >> 20);
    w.stop();
    let grew = m.grew();
    println!("S3BIG stage=stopped peak_rss_mib={}", resident() >> 20);

    // Another machine reads it back, from the objects of the S3 store only.
    let mb = lane.machine(&b);
    let r = reader(&mb, &store, &b);
    println!("S3BIG stage=reader-open peak_rss_mib={}", resident() >> 20);
    let sha = chunk_store::hasher_by_name("sha256").unwrap().tag();
    // The reader mount serves each request from the view of its commit.
    let view = r.fs.following().expect("a read-only mount of a branch follows it").current();
    let cs = std::sync::Arc::clone(view.fs().content());
    let mut biggest = 0;
    for i in 0..writers {
        let name = format!("big{i}");
        let ino = lookup(&r.fs, &name).unwrap_or_else(|| panic!("{name} is not there"));
        let mut stream = Stream::new(100 + i as u64);
        let mut at = 0u64;
        while at < total as u64 {
            let want = stream.take(MIB);
            let got = match handlers::handle_read(&r.fs, ino, at, MIB as u32) {
                handlers::DataResult::Ok(block) => block,
                handlers::DataResult::Error(e) => panic!("read {name}: errno {e}"),
            };
            assert!(got == want, "{name} differs at {at}");
            at += want.len() as u64;
        }
        for key in view.fs().meta().get_manifest(ino).unwrap() {
            for id in chunk_store::file::file_objects(&cs, metadata::store_io::to_id(&key)).unwrap() {
                assert_eq!(id.tag(), sha, "{name}: an id of the file has no SHA-256 tag");
                biggest = biggest.max(cs.stored_len(&id).unwrap_or(0));
            }
        }
    }
    drop(view);
    r.stop();
    let packs = gc::store_usage(&mb, &store).unwrap().packs;
    let rss = resident();
    println!("S3BIG peak_rss_mib={} grew_mib={} packs={packs} biggest_object_bytes={biggest}", rss >> 20, grew >> 20);
    assert!(packs >= 1);
    assert!(biggest as usize > MIB, "the chunks are big: the biggest object has {biggest} bytes");
    if cfg!(target_os = "linux") {
        assert!(rss < 512 << 20, "peak RSS {} MiB with 16 MiB chunks and {writers} writers on S3", rss >> 20);
    }
}

// ── Every command on S3 ───────────────────────────────────────────────────────

/// Runs the `slicefs` binary on the emulator: the login comes from the
/// environment (the standard chain), the server and the local directory from
/// the options.
fn slicefs(lane: &Lane, local: &Path, args: &[&str]) -> std::process::Output {
    // The run folder of the child (R8: `ctl/` of a store at a URL): a temp
    // folder next to `local`, never the state folder of the user.
    let mut run = local.as_os_str().to_owned();
    run.push(".run");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["--local-dir", local.to_str().unwrap(), "--s3-endpoint", &lane.endpoint, "--s3-region", "us-east-1", "--s3-path-style", "--s3-allow-http"])
        .args(args)
        .env("SLICEFS_RUN_DIR", run)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run slicefs");
    // A command that does not end in 4 minutes is stopped (by its PID).
    let start = std::time::Instant::now();
    while child.try_wait().expect("wait").is_none() {
        if start.elapsed() > std::time::Duration::from_secs(240) {
            child.kill().expect("stop the child");
            break;
        }
        // real time: event poll: the end of the slicefs child process (no event; a real process)
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    child.wait_with_output().expect("output")
}

/// The command works, and its standard output has `want` (when given).
fn works(lane: &Lane, local: &Path, args: &[&str], want: Option<&str>) -> String {
    let out = slicefs(lane, local, args);
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{args:?} failed ({:?}): {stderr}", out.status.code());
    if let Some(want) = want {
        assert!(stdout.contains(want), "{args:?}: {want:?} is not in {stdout:?}");
    }
    stdout
}

/// Each command of the CLI runs once on an S3 store: `store create`, `seed`, `stats`, `scrub`,
/// `gc`, `root` (create, list, clone, log, delete, commit), `pin` and
/// `rehash` from a directory to S3 and from S3 to a directory. (`mount` and
/// `unmount` need FUSE: the two-machine test of plan 41-26 runs them.)
#[test]
#[ignore = "needs an S3 emulator: scripts/storage-s3/emulator.sh"]
fn every_command_runs_on_s3() {
    let _one = one_at_a_time();
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    let src = source(dir.path());
    let s3 = lane.new_store();
    let s3 = s3.to_str().unwrap();
    let s3_copy = lane.new_store();
    let s3_copy = s3_copy.to_str().unwrap();
    let (store, back) = (dir.path().join("dir-store"), dir.path().join("back-store"));
    let (store, back) = (store.to_str().unwrap(), back.to_str().unwrap());
    let w = |args: &[&str], want: Option<&str>| works(&lane, &local, args, want);

    w(&["store", "create", s3], Some("created  store"));
    w(&["seed", s3, src.to_str().unwrap(), "--name", "base"], None);
    // The branch of this host, which the old seed made and `root commit` uses.
    w(&["root", "clone", s3, "base", "--name", &common::branch()], None);
    w(&["stats", s3], None);
    w(&["scrub", s3], None);
    w(&["gc", s3], None);
    w(&["root", "create", s3, "--name", "side"], None);
    w(&["root", "list", s3], Some("side"));
    w(&["--json", "root", "list", s3], Some("\"side\""));
    w(&["root", "clone", s3, "side", "--name", "twin"], None);
    w(&["root", "log", s3, "twin"], None);
    w(&["root", "clone", s3, "side", "--kind", "tag", "--name", "tag1"], None);
    w(&["root", "list", s3], Some("tag1"));
    w(&["root", "commit", s3], None);
    w(&["pin", "add", s3, "--ref", "side", "--name", "p1"], None);
    w(&["pin", "list", s3], Some("p1"));
    w(&["pin", "rm", s3, "p1"], None);
    w(&["root", "delete", s3, "twin", "--force"], None);
    w(&["gc", s3], None);
    w(&["scrub", s3], None);

    // A copy from a directory store to an S3 store, and back.
    let app = common::app(None);
    create_seed_clone(&app, Path::new(store), &src, "base", None).unwrap();
    w(&["rehash", "--to", "sha256", store, s3_copy], None);
    w(&["scrub", s3_copy], None);
    w(&["rehash", "--to", "blake3-256", s3_copy, back], None);
    w(&["scrub", back], None);
    let text = header::read(&app, Path::new(back)).unwrap().expect("the copy has a header");
    assert!(text.lines().any(|l| l == "hash blake3-256"), "{text}");
}

/// CLI-03 on S3: a `seed` or an `import` into a prefix with no store header
/// is refused with the `store create` advice (exit 1), and the prefix has no
/// object after it.
#[test]
#[ignore = "needs an S3 emulator: scripts/storage-s3/emulator.sh"]
fn seed_and_import_refuse_an_s3_prefix_with_no_store() {
    let _one = one_at_a_time();
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    let src = source(dir.path());
    let tar = dir.path().join("in.tar");
    let made = std::process::Command::new("tar").arg("-cf").arg(&tar).arg("-C").arg(&src).arg(".").output().unwrap();
    assert!(made.status.success(), "tar: {}", String::from_utf8_lossy(&made.stderr));
    let store = lane.new_store();
    let s3 = store.to_str().unwrap();
    assert_eq!(lane.objects(&store), Vec::<String>::new(), "a new prefix has no object");
    for (cmd, from) in [("seed", &src), ("import", &tar)] {
        let out = slicefs(&lane, &local, &[cmd, s3, from.to_str().unwrap(), "--name", "base"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{cmd}: {stderr}");
        assert_eq!(stderr, format!("slicefs {cmd} error: no store at {s3}; run slicefs store create {s3}\n"), "{cmd}");
        assert!(out.stdout.is_empty(), "{cmd}: {}", String::from_utf8_lossy(&out.stdout));
        assert_eq!(lane.objects(&store), Vec::<String>::new(), "{cmd}: the prefix has no object after the refusal");
    }
    // The positive control of the list: after `store create`, the header is
    // an object of the space of the names.
    works(&lane, &local, &["store", "create", s3], Some("created  store"));
    let made = lane.objects(&store);
    assert!(made.iter().any(|o| o.starts_with("name/")), "store create writes the header under name/: {made:?}");
}
