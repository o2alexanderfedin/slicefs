//! The cost of many refs that share one big state (GC-03, REG-06, #86).
//!
//! One store of `FILES` files is built with the metadata API (no FUSE). Then
//! for each ref one file is edited, the state is committed, and a tag is made
//! at that commit, so N tags name N distinct commits that share the rest of
//! the state. At each size in `REFS` the bench prints the registry size, the
//! cost of a commit, the cost of `gc_roots` and the cost of the GC mark. The
//! mark runs to the end and is then aborted: nothing is deleted.
//!
//! Run by hand, in release mode (the recorded full run took about 20
//! minutes on its host):
//!
//! ```text
//! cargo test --release -p metadata --test ref_scale_bench ref_scale -- --ignored --nocapture
//! ```
//!
//! The case `raw_hash_verify` times a ref made from a raw commit hash, which
//! verifies the whole state of that commit, against a ref at the head, which
//! does not. It prints one table:
//!
//! ```text
//! FILES=1000000 cargo test --release -p metadata --test ref_scale_bench raw_hash_verify -- --ignored --nocapture
//! ```
//!
//! Environment variables:
//! - `FILES`: files in the store (default 1,000,000).
//! - `REFS`: sizes to measure, a comma list in ascending order (default `1,100,10000`).
//! - `BENCH_DIR`: the folder for the temporary store (default the system
//!   temporary folder). It needs about 10 GB free for the default sizes.
//!
//! Output is two markdown tables on stdout. The folder of the store is never
//! printed.

use std::io::Write as _;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use metadata::gc::{live_objects_exact, GcRoots};
use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{put_value, StoreIo};
use metadata::testkit::{self, BulkSpec};
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;

fn env_or(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().map(|v| v.parse().unwrap_or_else(|_| panic!("{name} is not a number: {v}"))).unwrap_or(default)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn say(line: &str) {
    println!("{line}");
    std::io::stdout().flush().unwrap();
}

/// A tag named `t{i}` at `commit`, with an ID that is distinct for each `i`.
fn tag(i: u64, commit: ObjectKey) -> RefEntry {
    let mut rand = [0u8; 10];
    rand[..8].copy_from_slice(&i.to_be_bytes());
    RefEntry {
        id: RefId::new_v7(1_700_000_000_000 + i, rand),
        kind: RefKind::Tag,
        target: commit,
        created_at: 1_700_000_000,
        parent: None,
        props: [("name".to_owned(), format!("t{i}"))].into(),
    }
}

/// Edit one file and commit: a new commit object that shares the rest of the
/// state. Returns the commit and the time of `commit_head` alone.
fn edit_and_commit(cs: &chunk_store::ChunkStore, spec: &BulkSpec, store: &DictMetadataStore, files: u64, i: u64) -> (ObjectKey, Duration) {
    let ino = spec.file_ino((i * 7_919) % files);
    let value = put_value(cs, format!("bench edit {i}").as_bytes()).unwrap();
    store.set_manifest(ino, &[value]).unwrap();
    let t = Instant::now();
    let commit = store.commit_head().unwrap();
    (commit, t.elapsed())
}

/// A store of `files` files with an attached registry and a write log.
struct Bench {
    dir: tempfile::TempDir,
    cs: Arc<chunk_store::ChunkStore>,
    store: DictMetadataStore,
    spec: BulkSpec,
    build: Duration,
    objects: u64,
}

fn build_bench(files: u64) -> Bench {
    let dir = match std::env::var("BENCH_DIR") {
        Ok(d) => tempfile::TempDir::new_in(d).unwrap(),
        Err(_) => tempfile::TempDir::new().unwrap(),
    };
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let spec = BulkSpec { files, dirs: (files / 1_000).max(1), xattr_every: 10, refcounts_per_file: 1 };
    let t = Instant::now();
    let root = testkit::bulk_store(&io, &spec).unwrap();
    let build = t.elapsed();
    let cs = Arc::clone(io.lock().unwrap().store());
    let mut store = DictMetadataStore::load_from_root(io, &root).unwrap();
    // A ref change needs a write log and an attached registry.
    store.attach_refs(RefsInit { owner: RefId::NIL, node_id: [0; 16], head: None, registry: Registry::new() });
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    store.set_wal(create_wal(WalConfig::PerOp, dir.path(), 1).unwrap());
    let objects = cs.stats().objects;
    Bench { dir, cs, store, spec, build, objects }
}

#[test]
#[ignore = "by hand, see the module doc"]
fn ref_scale() {
    let files = env_or("FILES", 1_000_000);
    let sizes: Vec<u64> = std::env::var("REFS")
        .unwrap_or_else(|_| "1,100,10000".to_owned())
        .split(',')
        .map(|s| s.trim().parse().unwrap_or_else(|_| panic!("REFS has a bad number: {s}")))
        .collect();
    assert!(!sizes.is_empty() && sizes.windows(2).all(|w| w[0] < w[1]) && sizes[0] >= 1, "REFS: ascending, from 1");
    let top = *sizes.last().unwrap();

    let Bench { dir: _dir, cs, store, spec, build, objects } = build_bench(files);
    say(&format!(
        "os={} arch={} files={files} objects={objects} bulk_store_s={:.2} refs={sizes:?}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        build.as_secs_f64()
    ));
    say("");
    say("| refs | checkpoint B | B per ref | put_ref ms | commit ms (min-max) | gc_roots ms | meta roots | mark s | marked objects | mark s per extra root |");
    say("|---|---|---|---|---|---|---|---|---|---|");

    let stop = AtomicBool::new(false);
    let mut put_total = Duration::ZERO;
    let mut put_count = 0u64;
    let mut first_mark: Option<(u64, f64)> = None;
    let mut next = 0usize;
    for i in 1..=top {
        let (commit, _) = edit_and_commit(&cs, &spec, &store, files, i);
        let t = Instant::now();
        store.put_ref(tag(i, commit)).unwrap();
        put_total += t.elapsed();
        put_count += 1;
        if i % 500 == 0 {
            say(&format!("# {i} refs made"));
        }
        if i != sizes[next] {
            continue;
        }
        next += 1;

        // The head is the commit of this ref.
        let checkpoint = store.registry().checkpoint_len();
        let put_ms = ms(put_total) / put_count as f64;
        (put_total, put_count) = (Duration::ZERO, 0);

        let t = Instant::now();
        let roots = store.gc_roots().unwrap();
        let roots_ms = ms(t.elapsed());

        let _boundary = cs.gc_begin_full().unwrap();
        let t = Instant::now();
        let mark = live_objects_exact(&cs, &roots.meta_roots, &roots.file_roots, &stop).unwrap().unwrap();
        let mark_s = t.elapsed().as_secs_f64();
        let marked = mark.inserted();
        drop(mark);
        cs.gc_abort();
        let per_extra = match first_mark {
            None => {
                first_mark = Some((i, mark_s));
                String::new()
            }
            Some((n0, s0)) => format!("{:.5}", (mark_s - s0) / (i - n0) as f64),
        };

        // Commit time with i refs: three commits after one more edit each.
        // They move the head and are not tagged.
        let mut commits = Vec::new();
        for k in 0..3 {
            let (_, took) = edit_and_commit(&cs, &spec, &store, files, top + 1 + i * 3 + k);
            commits.push(ms(took));
        }
        let (lo, hi) = commits.iter().fold((f64::MAX, 0f64), |(lo, hi), &c| (lo.min(c), hi.max(c)));
        say(&format!(
            "| {i} | {checkpoint} | {:.1} | {put_ms:.1} | {lo:.0}-{hi:.0} | {roots_ms:.1} | {} | {mark_s:.2} | {marked} | {per_extra} |",
            checkpoint as f64 / i as f64,
            roots.meta_roots.len(),
        ));
        if next == sizes.len() {
            break;
        }
    }

    say("");
    say("| push_commit pairs | ms |");
    say("|---|---|");
    for pairs in [10_000u32, 16_384] {
        let mut roots = GcRoots::default();
        let t = Instant::now();
        for n in 0..pairs {
            roots.push_commit(ObjectKey::example(n), ObjectKey::example(n + 1_000_000));
        }
        say(&format!("| {pairs} | {:.0} |", ms(t.elapsed())));
        assert_eq!(roots.meta_roots.len(), pairs as usize);
    }
}

/// The cost of a ref made from a raw commit hash (Phase 32 review IN-04).
/// `put_ref` of a tag at a commit that is neither the head nor named by a ref
/// verifies the whole closure of the commit. A tag at the head takes no walk.
#[test]
#[ignore = "by hand, see the module doc"]
fn raw_hash_verify() {
    let files = env_or("FILES", 1_000_000);
    let Bench { dir: _dir, cs, store, spec, build, objects } = build_bench(files);
    // `a` stops being the head when `b` is committed, and no ref names it.
    let (a, _) = edit_and_commit(&cs, &spec, &store, files, 1);
    let (b, _) = edit_and_commit(&cs, &spec, &store, files, 2);

    let t = Instant::now();
    store.put_ref(tag(1, a)).unwrap();
    let raw_ms = ms(t.elapsed());
    let t = Instant::now();
    store.put_ref(tag(2, b)).unwrap();
    let head_ms = ms(t.elapsed());

    say(&format!(
        "os={} arch={} files={files} objects={objects} bulk_store_s={:.2}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        build.as_secs_f64()
    ));
    say("");
    say(&format!(
        "| files | objects | raw-hash put_ref ms | head put_ref ms |\n|---|---|---|---|\n| {files} | {objects} | {raw_ms:.1} | {head_ms:.1} |"
    ));
}
