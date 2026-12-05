//! The owner's limits, measured early on the engine front: the open of a 10 GB
//! store below 10 s, and the peak RSS below 512 MiB. Plan 41-27 measures the
//! real mount and decides; this is the first answer.
//!
//! `front_open_of_a_10gb_store` builds the store through `EngineStore` (four
//! sessions in a row, so the packs come from more than one writer, with four
//! threads in each session), then opens it in a child process, so the peak RSS
//! of the open is not mixed with that of the write. It prints one line:
//!
//! `LIMITS store_gib=<g> profile=<p> open_s=<t> write_peak_rss_mib=<m> open_peak_rss_mib=<o>`
//!
//! Environment:
//! - `SLICEFS_LIMITS_DIR`: the directory of the store (default: a temp dir).
//! - `SLICEFS_LIMITS_PROFILE`: `default` (8 KiB objects, the 4/8/32 KiB
//!   profile) or `1M/4M/16M` (objects are chunks of the 1/4/16 MiB profile).
//! - `SLICEFS_LIMITS_GIB`: the size of the store (default 10).

mod common;

use chunk_store::engine::{EngineStore, FrontOptions};
use chunk_store::{ChunkProfile, ObjectId};
use common::{big_dir, random, resident, write_stream, MIB};
use std::path::Path;
use std::time::Instant;

const TEST: &str = "front_open_of_a_10gb_store";
/// Set in the child process: the directory of the store to open.
const CHILD: &str = "SLICEFS_LIMITS_CHILD";
/// Sessions of writers, and threads in each.
const SESSIONS: u64 = 4;
const THREADS: u64 = 4;

/// The options of the front for a profile name.
fn options(name: &str) -> FrontOptions {
    let profile = match name {
        "default" => ChunkProfile::DEFAULT,
        "1M/4M/16M" => ChunkProfile::new(MIB as u32, 4 * MIB as u32, 16 * MIB as u32).unwrap(),
        other => panic!("SLICEFS_LIMITS_PROFILE is `default` or `1M/4M/16M`, not `{other}`"),
    };
    FrontOptions { profile, ..FrontOptions::default() }
}

/// One thread of a session: its share of the bytes as objects. Returns the id
/// of its first object.
fn write_share(s: &EngineStore, name: &str, seed: u64, bytes: u64) -> ObjectId {
    if name == "default" {
        let n = bytes / (8 << 10);
        let first = s.put(&random(8 << 10, seed << 32)).unwrap();
        for i in 1..n {
            s.put(&random(8 << 10, (seed << 32) + i)).unwrap();
        }
        first
    } else {
        write_stream(s, s.profile(), seed, bytes as usize)[0].0
    }
}

/// The parent: builds the store, then starts the child that opens it.
fn build_and_measure(name: &str, gib: u64) {
    let dir = big_dir();
    let probe = dir.path().join("probe.id");
    let share = gib * (1 << 30) / (SESSIONS * THREADS);
    let started = Instant::now();
    for session in 0..SESSIONS {
        let s = EngineStore::open_dir(&dir.path().join("store"), options(name)).unwrap();
        let firsts: Vec<ObjectId> = std::thread::scope(|sc| {
            let front = &s;
            let jobs: Vec<_> = (0..THREADS)
                .map(|t| {
                    let seed = 1 + session * THREADS + t;
                    sc.spawn(move || write_share(front, name, seed, share))
                })
                .collect();
            jobs.into_iter().map(|j| j.join().unwrap()).collect()
        });
        s.close().unwrap();
        if session == 0 {
            std::fs::write(&probe, firsts[0].0).unwrap();
        }
    }
    let write_peak = resident() >> 20;
    println!("built {gib} GiB in {:.1} s, write peak RSS {write_peak} MiB", started.elapsed().as_secs_f64());
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([TEST, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD, dir.path().join("store"))
        .env("SLICEFS_LIMITS_PROFILE", name)
        .env("SLICEFS_LIMITS_DIR", dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "the child failed: {text} {}", String::from_utf8_lossy(&out.stderr));
    let opened = text.lines().find_map(|l| l.strip_prefix("OPEN ")).expect("the child printed no OPEN line");
    println!(
        "\nLIMITS store_gib={gib} profile={name} {} write_peak_rss_mib={write_peak} {}",
        field(opened, "open_s"),
        field(opened, "open_peak_rss_mib")
    );
}

/// `key=value` of a line of `key=value` words.
fn field(line: &str, key: &str) -> String {
    let w = line.split_whitespace().find(|w| w.starts_with(&format!("{key}="))).unwrap_or_else(|| panic!("no {key} in `{line}`"));
    w.to_string()
}

/// The child: opens the store, reads one object, and prints the time and the
/// peak RSS of the process.
fn open_and_report(store: &Path, name: &str) {
    let probe = store.parent().unwrap().join("probe.id");
    let id = ObjectId(std::fs::read(&probe).unwrap().try_into().unwrap());
    let t = Instant::now();
    let s = EngineStore::open_dir(store, options(name)).unwrap();
    let open_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    let bytes = s.read(&id).unwrap();
    let read_s = t.elapsed().as_secs_f64();
    assert!(!bytes.is_empty());
    println!("\nOPEN open_s={open_s:.2} read_s={read_s:.3} open_peak_rss_mib={}", resident() >> 20);
    s.close().unwrap();
}

#[test]
#[ignore = "long: see LONG-TESTS.md"]
fn front_open_of_a_10gb_store() {
    let name = std::env::var("SLICEFS_LIMITS_PROFILE").unwrap_or_else(|_| "default".into());
    if let Some(store) = std::env::var_os(CHILD) {
        open_and_report(Path::new(&store), &name);
        return;
    }
    let gib = std::env::var("SLICEFS_LIMITS_GIB").ok().map_or(10, |g| g.parse().unwrap());
    build_and_measure(&name, gib);
}
