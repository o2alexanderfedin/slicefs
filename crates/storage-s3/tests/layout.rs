//! One layout on all backends (#419, D-02, D-04): one engine workload gives
//! the same names under the store root on the directory backend and on S3,
//! and a store moves between the two by a plain copy of its files.
//!
//! The S3 side is the stub of `common/stub.rs`: its waits run on paused
//! tokio time. The engine runs on a `ManualClock`. Each test has a real-time
//! watchdog.

mod common;
#[path = "common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use common::{config, paused_shared};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use storage::{check_key, PackKey, SharedDir, Space, Values};
use storage_engine::conformance::{node, TestRefs};
use storage_engine::{collect, Clock, CollectOptions, ManualClock, ObjectId, Reader, Store, Writer};
use stub_server::Stub;

const LIMIT: Duration = Duration::from_secs(300);
/// The bucket of `common::config`.
const BUCKET: &str = "storage-s3";
/// The spaces of the values.
const SPACES: [Space; 7] = [Space::Name, Space::Lease, Space::Gc, Space::Branch, Space::Moved, Space::Index, Space::BadCopy];

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// An engine store on these backends, on `clock`, whose writer ids come from
/// a counter that starts at `base`: one workload gives the same ids on each
/// backend.
fn engine(shared: storage::conformance::Shared, scratch: &Path, clock: &Arc<ManualClock>, base: u64) -> Store {
    let (packs, values) = shared;
    let mut s = Store::new(packs, values, scratch.to_path_buf());
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    let next = Arc::new(AtomicU64::new(base));
    s.ids = Arc::new(move || Ok((1u128 << 100) | u128::from(next.fetch_add(1, Ordering::SeqCst))));
    s
}

/// A directory store at `dir`.
fn dir_store(dir: &Path, scratch: &Path, clock: &Arc<ManualClock>, base: u64) -> Store {
    let d = SharedDir::shared(dir).unwrap();
    engine((d.clone(), d), scratch, clock, base)
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The objects of one tree: `small` objects of 100 to 3,000 bytes and
/// `large` objects of 1 MiB (each in a pack of its own), from `seed`.
fn objects(seed: u64, small: u64, large: u64) -> Vec<Vec<u8>> {
    let small = (0..small).map(|n| noise(seed + n, 100 + (n as usize * 37) % 2900));
    let large = (0..large).map(|n| noise(seed + 1_000_000 + n, 1 << 20));
    small.chain(large).collect()
}

/// Puts the objects and one node over them: the root, of kind 1.
fn put_tree(w: &Writer, objects: &[Vec<u8>]) -> ObjectId {
    let ids: Vec<ObjectId> = objects.iter().map(|o| w.put(o).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    w.put_node(&node(&ids), &refs).unwrap()
}

/// Every object of the tree of `r` reads back with its bytes.
fn reads_all(s: &Store, r: &Reader, objects: &[Vec<u8>]) {
    let ids: Vec<ObjectId> = objects.iter().map(|o| s.object_id(o)).collect();
    let root = r.commit().root;
    assert_eq!(r.get(&root).unwrap(), node(&ids), "the root reads back");
    for (id, want) in ids.iter().zip(objects) {
        assert!(r.get(id).unwrap() == *want, "object {id:?} reads back");
    }
}

/// The workload of the parity tests: an old tag; a branch with 200 small and
/// 3 large objects; a tag with a snapshot object over the same tree; the old
/// tag deleted; one round of the collector.
fn workload(s: &Store) -> Vec<Vec<u8>> {
    let w = Writer::open(s).unwrap();
    let old = put_tree(&w, &objects(5_000, 30, 0));
    w.publish("old", old, 1, b"").unwrap();
    w.close().unwrap();

    let tree = objects(0, 200, 3);
    let b = Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap();
    let root = put_tree(&b, &tree);
    b.commit(root, 1, b"").unwrap();
    b.close().unwrap();

    let w = Writer::open(s).unwrap();
    let root = put_tree(&w, &tree);
    let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    assert!(tag.snap.is_some(), "the tag has a snapshot object");

    s.delete_tag("old").unwrap();
    collect(s, &TestRefs, &CollectOptions::default()).unwrap();
    tree
}

/// The files of a directory store, as names relative to its root, without
/// the per-medium parts (`temp/`, `local/`, `ctl/`, the lock files). Folders
/// are not names: `open` makes the folders of the spaces, and the `<h2>`
/// folders stay.
fn dir_names(root: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(base).unwrap().to_str().unwrap().replace('\\', "/");
            let medium = ["temp", "local", "ctl"].contains(&rel.as_str()) || rel.starts_with("lock-");
            if medium {
                continue;
            }
            match p.is_dir() {
                true => walk(base, &p, out),
                false => {
                    out.insert(rel);
                }
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// The keys of the store at `prefix` on the stub, relative to `prefix/`. S3
/// has no per-medium part under the prefix, so nothing is taken out.
fn s3_names(stub: &Stub, prefix: &str) -> BTreeSet<String> {
    let start = format!("{prefix}/");
    let keys: Vec<String> = stub.keys();
    keys.iter().filter_map(|k| k.strip_prefix(&start)).map(str::to_string).collect()
}

/// The part of a shared name: `pack`, `snap` or the folder of a space. Panics
/// on a name of another form.
fn part_of(name: &str) -> &'static str {
    let (first, rest) = name.split_once('/').unwrap_or_else(|| panic!("{name}: not in a part"));
    match first {
        "pack" | "snap" => {
            assert!(PackKey::of_path(rest).is_some(), "{name}: not of the form {first}/<h2>/<hex>");
            if first == "pack" { "pack" } else { "snap" }
        }
        _ => {
            let space = SPACES.iter().find(|s| s.dir() == first);
            let space = space.unwrap_or_else(|| panic!("{name}: no shared part"));
            check_key("layout", rest).unwrap_or_else(|e| panic!("{name}: not a key of a value: {e}"));
            space.dir()
        }
    }
}

/// The count of names in each part.
fn parts(names: &BTreeSet<String>) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for n in names {
        *out.entry(part_of(n)).or_insert(0) += 1;
    }
    out
}

/// The text of a key in the path of a request.
fn escape(key: &str) -> String {
    key.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// One plain PUT of `data` at `key` (the whole key, with the prefix), with no
/// signature and no mark; with `If-None-Match: *` when `once`. Gives the
/// status code.
fn raw_put(stub: &Stub, key: &str, data: &[u8], once: bool) -> u16 {
    let addr = stub.url.trim_start_matches("http://");
    let mut conn = TcpStream::connect(addr).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let cond = if once { "if-none-match: *\r\n" } else { "" };
    let head = format!(
        "PUT /{BUCKET}/{} HTTP/1.1\r\nhost: {addr}\r\ncontent-length: {}\r\n{cond}\r\n",
        escape(key),
        data.len()
    );
    conn.write_all(head.as_bytes()).unwrap();
    conn.write_all(data).unwrap();
    let mut status = String::new();
    BufReader::new(conn).read_line(&mut status).unwrap();
    status.split(' ').nth(1).unwrap().parse().unwrap()
}

/// D-04, D-02: one workload through the engine gives the same names under the
/// store root on the directory backend and on S3 (the stub), after the
/// per-medium parts are taken out.
#[test]
fn the_same_workload_gives_the_same_names() {
    let _dog = watchdog("the_same_workload_gives_the_same_names", LIMIT);
    let clock = ManualClock::new();

    let dir = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let d = dir_store(dir.path(), scratch.path(), &clock, 1);
    workload(&d);
    let on_dir = dir_names(dir.path());

    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let scratch = tempfile::tempdir().unwrap();
    let s = engine(paused_shared(&cfg), scratch.path(), &clock, 1);
    workload(&s);
    let on_s3 = s3_names(&stub, &cfg.prefix);

    // No pack file stops before its last rename: a copy would take it as it
    // is, and the S3 names do not have the `.new` form.
    assert!(on_dir.iter().all(|n| !n.ends_with(".new") && !n.ends_with(".part")), "{on_dir:?}");
    let (dir_parts, s3_parts) = (parts(&on_dir), parts(&on_s3));
    eprintln!("directory: {dir_parts:?}");
    eprintln!("S3:        {s3_parts:?}");
    for part in ["pack", "snap", "name", "branch", "gc"] {
        assert!(dir_parts.get(part).is_some_and(|n| *n > 0), "the workload wrote no {part}/ name");
    }
    assert_eq!(dir_parts, s3_parts, "the same parts with the same count of names");
    let only_dir: Vec<_> = on_dir.difference(&on_s3).collect();
    let only_s3: Vec<_> = on_s3.difference(&on_dir).collect();
    assert!(only_dir.is_empty() && only_s3.is_empty(), "only on the directory: {only_dir:?}\nonly on S3: {only_s3:?}");
}

/// D-04: a directory store with a branch and a snapshot tag goes to S3 by a
/// plain copy (one PUT per file, at the same relative key), and an engine
/// store on S3 reads all of it. The S3 objects go back to a new folder by a
/// plain copy, and that store reads all of it too.
#[test]
fn a_directory_store_moves_to_s3_and_back_by_copy() {
    let _dog = watchdog("a_directory_store_moves_to_s3_and_back_by_copy", LIMIT);
    let clock = ManualClock::new();
    let dir = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let tree = workload(&dir_store(dir.path(), scratch.path(), &clock, 1));
    let names = dir_names(dir.path());

    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    for name in &names {
        let data = fs::read(dir.path().join(name)).unwrap();
        assert_eq!(raw_put(&stub, &format!("{}/{name}", cfg.prefix), &data, false), 200, "{name}");
    }
    assert_eq!(s3_names(&stub, &cfg.prefix), names);

    // The ids of new writers do not meet those of the source store.
    let read = |s: &Store, more_tag: &str| {
        let r = Reader::open_tag(s, "t", false).unwrap();
        assert!(r.commit().snap.is_some(), "the tag of the copy has its snapshot object");
        reads_all(s, &r, &tree);
        r.close().unwrap();
        let r = Reader::open_branch(s, "b", false).unwrap();
        reads_all(s, &r, &tree);
        r.close().unwrap();
        // The copy also takes new writes and a round of the collector.
        let w = Writer::open(s).unwrap();
        let more = objects(9_000, 20, 0);
        let root = put_tree(&w, &more);
        w.publish(more_tag, root, 1, b"").unwrap();
        w.close().unwrap();
        collect(s, &TestRefs, &CollectOptions::default()).unwrap();
        let r = Reader::open_tag(s, more_tag, false).unwrap();
        reads_all(s, &r, &more);
        r.close().unwrap();
    };
    let scratch = tempfile::tempdir().unwrap();
    let s3 = engine(paused_shared(&cfg), scratch.path(), &clock, 1_000);
    read(&s3, "more-s3");

    let back = tempfile::tempdir().unwrap();
    let start = format!("{}/", cfg.prefix);
    for key in stub.keys() {
        let Some(name) = key.strip_prefix(&start) else { continue };
        let to = back.path().join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, stub.object(&key).unwrap()).unwrap();
    }
    let scratch = tempfile::tempdir().unwrap();
    // The copy back has the tag that the S3 store published too.
    let d = dir_store(back.path(), scratch.path(), &clock, 2_000);
    read(&d, "more-dir");
    let r = Reader::open_tag(&d, "more-s3", false).unwrap();
    reads_all(&d, &r, &objects(9_000, 20, 0));
    r.close().unwrap();
}

/// The files of the OBJ-01 tests: `n` files of 2 KiB of random bytes.
fn small_files(n: u64) -> Vec<Vec<u8>> {
    (0..n).map(|i| noise(70_000 + i, 2 << 10)).collect()
}

/// A snapshot object of `len` bytes, from a spool file.
fn spool(len: usize) -> (std::fs::File, Vec<u8>) {
    let data = noise(99, len);
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(&data).unwrap();
    (f, data)
}

/// OBJ-01, D-07, D-08: 5,000 files of 2 KiB through the engine (the default
/// tiers) go into a few small packs, not one object for each file. Each PUT
/// of a pack or a snapshot object, and each complete of a multipart upload,
/// has `If-None-Match: *`; each other PUT has `If-None-Match` or `If-Match`.
#[test]
fn small_files_go_into_a_few_packs() {
    let _dog = watchdog("small_files_go_into_a_few_packs", LIMIT);
    let clock = ManualClock::new();
    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let scratch = tempfile::tempdir().unwrap();
    let s = engine(paused_shared(&cfg), scratch.path(), &clock, 1);
    let files = small_files(5_000);
    let w = Writer::open(&s).unwrap();
    let root = put_tree(&w, &files);
    let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();

    let names = s3_names(&stub, &cfg.prefix);
    let packs: Vec<&String> = names.iter().filter(|n| part_of(n) == "pack").collect();
    eprintln!("5,000 files of 2 KiB: {} objects under pack/: {packs:?}", packs.len());
    assert!(!packs.is_empty() && packs.len() <= 4, "{} pack objects, not a few", packs.len());
    assert_eq!(packs.len(), storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap().len(), "each pack object is a pack of the tag");

    // A snapshot object above one part goes up as a multipart upload.
    let (f, data) = spool((16 << 20) + 1000);
    let big = storage::SnapName { key: storage::conformance::test_key(1, b"big"), len: data.len() as u64 };
    s.packs.snap_write(big, &f).unwrap();

    let puts = stub.puts();
    let start = format!("{}/", cfg.prefix);
    let once = Some("*".to_string());
    let mut create_once = 0;
    for p in &puts {
        let name = p.key.strip_prefix(&start).unwrap_or_else(|| panic!("{}: not of the store", p.key));
        match part_of(name) {
            "pack" | "snap" => {
                assert_eq!(p.if_none_match, once, "{name}: a pack or snapshot PUT has If-None-Match: *");
                create_once += 1;
            }
            _ => assert!(p.if_none_match.is_some() || p.if_match.is_some(), "{name}: an unconditional PUT"),
        }
    }
    assert!(puts.iter().any(|p| p.key.starts_with(&format!("{start}snap/"))), "the tag wrote a snapshot object");
    assert_eq!(create_once, packs.len() + 1, "one PUT for each pack and for the snapshot object of the tag");
    let completes = stub.completes();
    assert_eq!(completes, vec![once], "one multipart complete, with If-None-Match: *");
}

/// OBJ-01, D-08: a second PUT to a pack key with `If-None-Match: *` and other
/// bytes gets 412, and the engine reads every file back with its bytes.
#[test]
fn a_second_put_keeps_the_first_bytes() {
    let _dog = watchdog("a_second_put_keeps_the_first_bytes", LIMIT);
    let clock = ManualClock::new();
    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let scratch = tempfile::tempdir().unwrap();
    let s = engine(paused_shared(&cfg), scratch.path(), &clock, 1);
    let files = small_files(500);
    let w = Writer::open(&s).unwrap();
    let root = put_tree(&w, &files);
    w.publish("t", root, 1, b"").unwrap();
    w.close().unwrap();

    let start = format!("{}/", cfg.prefix);
    let packs: Vec<String> = stub.keys().into_iter().filter(|k| k.starts_with(&format!("{start}pack/"))).collect();
    assert!(!packs.is_empty());
    for key in &packs {
        let first = stub.object(key).unwrap();
        let other = noise(1, first.len());
        assert_eq!(raw_put(&stub, key, &other, true), 412, "{key}");
        assert!(stub.object(key).unwrap() == first, "{key}: the first bytes stay");
    }
    let r = Reader::open_tag(&s, "t", false).unwrap();
    reads_all(&s, &r, &files);
    r.close().unwrap();
}

/// The space of the store index maps to its folder: `PREFIX/sindex/<key>` on
/// S3 and `sindex/<key>` under the root of a directory store. Both have no
/// such name before the first key.
#[test]
fn a_value_of_the_index_space_is_under_its_folder() {
    let _dog = watchdog("a_value_of_the_index_space_is_under_its_folder", LIMIT);
    assert_eq!(Space::Index.dir(), "sindex");
    let key = "m-fffffffffffffffe";

    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let (_, values) = paused_shared(&cfg);
    assert_eq!(values.list(Space::Index, "m-", None, 1).unwrap(), []);
    assert!(s3_names(&stub, &cfg.prefix).is_empty());
    values.swap(Space::Index, key, None, b"manifest").unwrap();
    let names = s3_names(&stub, &cfg.prefix);
    assert_eq!(names, BTreeSet::from([format!("sindex/{key}")]));
    assert_eq!(parts(&names), BTreeMap::from([("sindex", 1)]));
    // The object holds the value after the mark of the S3 backend.
    assert!(stub.object(&format!("{}/sindex/{key}", cfg.prefix)).unwrap().ends_with(b"manifest"));
    assert_eq!(values.get(Space::Index, key).unwrap().unwrap().0, b"manifest");

    let dir = tempfile::tempdir().unwrap();
    let d = SharedDir::shared(dir.path()).unwrap();
    assert_eq!(d.list(Space::Index, "m-", None, 1).unwrap(), []);
    assert!(!dir.path().join("sindex").exists());
    d.swap(Space::Index, key, None, b"manifest").unwrap();
    assert!(dir_names(dir.path()).contains(&format!("sindex/{key}")));
    assert!(fs::read(dir.path().join("sindex").join(key)).unwrap().ends_with(b"manifest"));
    assert_eq!(d.get(Space::Index, key).unwrap().unwrap().0, b"manifest");
}

/// #719: the space of the records of bad copies maps to its folder:
/// `PREFIX/badcopy/<key>` on S3 and `badcopy/<key>` under the root of a
/// directory store. Both have no such name before the first key.
#[test]
fn a_record_of_a_bad_copy_is_under_its_folder() {
    let _dog = watchdog("a_record_of_a_bad_copy_is_under_its_folder", LIMIT);
    assert_eq!(Space::BadCopy.dir(), "badcopy");
    let key = format!("{}-{}", "1e".repeat(33), "1e".repeat(33));

    let stub = Stub::start();
    let cfg = config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT");
    let (_, values) = paused_shared(&cfg);
    assert_eq!(values.list(Space::BadCopy, "", None, 1).unwrap(), []);
    assert!(s3_names(&stub, &cfg.prefix).is_empty());
    values.swap(Space::BadCopy, &key, None, b"").unwrap();
    let names = s3_names(&stub, &cfg.prefix);
    assert_eq!(names, BTreeSet::from([format!("badcopy/{key}")]));
    assert_eq!(parts(&names), BTreeMap::from([("badcopy", 1)]));
    assert_eq!(values.get(Space::BadCopy, &key).unwrap().unwrap().0, b"");

    let dir = tempfile::tempdir().unwrap();
    let d = SharedDir::shared(dir.path()).unwrap();
    assert_eq!(d.list(Space::BadCopy, "", None, 1).unwrap(), []);
    assert!(!dir.path().join("badcopy").exists());
    d.swap(Space::BadCopy, &key, None, b"").unwrap();
    assert!(dir_names(dir.path()).contains(&format!("badcopy/{key}")));
    assert_eq!(d.get(Space::BadCopy, &key).unwrap().unwrap().0, b"");
}
