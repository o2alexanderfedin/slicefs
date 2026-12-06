//! SliceFS on an S3 store (plan 41-25), on the S3 emulators only: VersityGW and
//! RustFS. The tests are ignored unless `scripts/storage-s3/emulator.sh` runs
//! them: it starts a server, sets `S3_LANE_ENDPOINT`, `S3_LANE_ACCESS_KEY` and
//! `S3_LANE_SECRET_KEY`, and exports the login of the standard chain of AWS
//! (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`), which is the only login of
//! slicefs. The tests need the cargo feature `s3`.
//!
//! A process is one machine: a test that plays two machines of one store sets
//! the local directory of the machine (`--local-dir`) between the two. So the
//! tests of this file run one after the other, and each one sets the peak of
//! the process to its size first.

#![cfg(feature = "s3")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chunk_store::engine::{ChunkStore, Options};
use chunk_store::{ChunkProfile, ObjectId};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::store_spec::{self, S3Options};
use slicefs_cli::{gc, header, host, seed};
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

const MIB: usize = 1 << 20;

/// The branch that the writer machine writes.
const BRANCH: &str = "m1";

/// One test at a time: the machine of the process, and its peak of memory.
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
        let config = storage_s3::S3Config {
            endpoint: Some(self.endpoint.clone()),
            region: Some("us-east-1".into()),
            bucket: bucket.clone(),
            prefix: "unused".into(),
            login: storage_s3::Login::Keys { access_key: self.access.clone(), secret_key: self.secret.clone() },
            path_style: true,
            allow_http: true,
            ca_file: None,
            page: 1000,
        };
        storage_s3::S3Store::connect(config).unwrap().create_bucket().unwrap();
        PathBuf::from(format!("s3://{bucket}/store-{unique}"))
    }

    /// This process is now the machine whose directory is `local`.
    fn machine(&self, local: &Path) {
        // Seed and the other commands of the machine work on the branch BRANCH.
        host::select(Some(BRANCH.into()), Some(local.to_path_buf()), None);
        store_spec::select(self.options());
    }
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
    assert!(at % 8 == 0);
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

    fn grew(&mut self) -> u64 {
        self.sample();
        self.peak.saturating_sub(self.before)
    }
}

// ── The mount, with no FUSE ───────────────────────────────────────────────────

fn writer(store: &Path, local: &Path, args: StartArgs) -> Started {
    start(store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), ..args }, None).expect("the writer mount starts")
}

fn reader(store: &Path, local: &Path) -> Started {
    start(store, &StartArgs { branch: Some(BRANCH.into()), local_dir: Some(local.to_path_buf()), read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() }, None)
        .expect("the reader mount starts")
}

fn create(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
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
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let store = lane.new_store();
    let (a, b) = (dir.path().join("machine-a"), dir.path().join("machine-b"));

    lane.machine(&a);
    seed::run_seed(&store, &source(dir.path()), None).unwrap();
    let text = header::read(&store).unwrap().expect("sys/format is there");
    assert!(text.starts_with("slicefs-store 10 "), "{text}");

    let files: Vec<(String, Vec<u8>)> = (0..20u64).map(|i| (format!("f{i:02}"), stream_block(i + 1, 0, 1000 + 40_000 * i as usize))).collect();
    let w = writer(&store, &a, StartArgs::default());
    for (name, bytes) in &files {
        write_file(&w.fs, name, bytes);
    }
    w.fs.commit_cut().expect("the writer commits");
    w.stop();

    // Another machine: a fresh local directory, read-only on that branch.
    lane.machine(&b);
    let r = reader(&store, &b);
    assert_eq!(read_file(&r.fs, "seed.txt"), b"seed");
    for (name, bytes) in &files {
        assert!(&read_file(&r.fs, name) == bytes, "{name} reads back");
    }
    r.stop();
}

// ── Task 3: bounded memory ────────────────────────────────────────────────────

/// The objects of the stream test are this long.
const OBJECT: usize = 8 << 10;

/// The front of a new store on S3 with packs of `pack_bytes`.
fn s3_front(store: &Path, pack_bytes: usize) -> ChunkStore {
    let mut es = store_spec::engine_store(store).unwrap();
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
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert!(total > 2 * most, "the data is too small to show a whole copy");
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    lane.machine(&dir.path().join("machine"));
    let store = lane.new_store();
    let s = s3_front(&store, pack_bytes);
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
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let lane = Lane::from_env();
    let dir = TempDir::new().unwrap();
    let store = lane.new_store();
    let (a, b) = (dir.path().join("machine-a"), dir.path().join("machine-b"));
    let profile = ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap();
    let (writers, total) = (8usize, 64 * MIB);

    lane.machine(&a);
    seed::run_seed_with(&store, &source(dir.path()), Some("sha256"), Some(profile)).unwrap();
    let mut m = Meter::start();
    let w = writer(&store, &a, StartArgs::default());
    assert_eq!(w.fs.content().tuning().pack_bytes, 64 * MIB, "the packs of this profile");
    std::thread::scope(|sc| {
        let fs: &SliceFsFilesystem = &w.fs;
        let jobs: Vec<_> = (0..writers)
            .map(|i| {
                sc.spawn(move || {
                    let (ino, fh) = create(fs, &format!("big{i}"));
                    let mut stream = Stream::new(100 + i as u64);
                    let mut at = 0u64;
                    while at < total as u64 {
                        let block = stream.take(MIB);
                        write_at(fs, fh, at, &block);
                        at += block.len() as u64;
                    }
                    release(fs, ino, fh);
                })
            })
            .collect();
        for j in jobs {
            j.join().unwrap();
        }
    });
    w.fs.commit_cut().expect("the writer commits");
    w.stop();
    let grew = m.grew();

    // Another machine reads it back, from the objects of the S3 store only.
    lane.machine(&b);
    let r = reader(&store, &b);
    let sha = chunk_store::hasher_by_name("sha256").unwrap().tag();
    let cs = std::sync::Arc::clone(r.fs.content());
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
        for key in r.fs.meta().get_manifest(ino).unwrap() {
            for id in chunk_store::file::file_objects(&cs, metadata::store_io::to_id(&key)).unwrap() {
                assert_eq!(id.tag(), sha, "{name}: an id of the file has no SHA-256 tag");
                biggest = biggest.max(cs.stored_len(&id).unwrap_or(0));
            }
        }
    }
    r.stop();
    let packs = gc::store_usage(&store).unwrap().packs;
    let rss = resident();
    println!("S3BIG peak_rss_mib={} grew_mib={} packs={packs} biggest_object_bytes={biggest}", rss >> 20, grew >> 20);
    assert!(packs >= 1);
    if cfg!(target_os = "linux") {
        assert!(rss < 512 << 20, "peak RSS {} MiB with 16 MiB chunks and {writers} writers on S3", rss >> 20);
    }
}
