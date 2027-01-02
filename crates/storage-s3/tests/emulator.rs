//! The conformance tests on a real S3 server. `scripts/storage-s3/emulator.sh` starts
//! one and runs them. The variables are S3_LANE_ENDPOINT, S3_LANE_ACCESS_KEY
//! and S3_LANE_SECRET_KEY.

mod common;

use common::{config, shared};
use std::collections::BTreeSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use storage::{PackKey, PackName, SharedPacks, SnapName};
use storage::conformance as c;
use storage_engine::conformance::model::{options, tuning};
use storage_engine::conformance::{TestRefs, blob, node};
use storage_engine::{Collected, ObjectId, Reader, Store, Tuning, Writer, collect};
use storage_s3::{Login, S3Config, S3Store};

fn server() -> S3Config {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let c = config(
        &var("S3_LANE_ENDPOINT"),
        &var("S3_LANE_ACCESS_KEY"),
        &var("S3_LANE_SECRET_KEY"),
    );
    let s = S3Store::connect(c.clone()).unwrap();
    s.create_bucket().unwrap();
    s.create_bucket().unwrap();
    c
}

/// One page has the most items of S3, so the limits of the server count too.
#[test]
fn full_pages() {
    let mut s = server();
    s.page = 1000;
    let (p, _) = shared(&s);
    let mut names: Vec<PackName> = (0..1001)
        .map(|num| PackName {
            key: c::test_key(num, b"x"),
            len: 1,
        })
        .collect();
    // The keys are not in the order of the numbers.
    names.sort();
    for name in &names {
        p.write(*name, b"x").unwrap();
    }
    let mut listed = Vec::new();
    p.each(&mut |l| {
        listed.push(l.name);
        Ok(())
    })
    .unwrap();
    listed.sort();
    assert_eq!(listed, names);
    p.remove(&names).unwrap();
    p.each(&mut |l| panic!("{}", l.name)).unwrap();
}

#[test]
fn shared_store() {
    let s = server();
    c::shared(&|| shared(&s), true);
}

/// D-09, D-18: snapshot objects on a real server: the conformance group
/// (the stub tests put the names of another form), and one object of 20 MiB
/// that goes up as a multipart upload, once.
#[test]
fn snapshot_objects() {
    let s = server();
    let (p, _) = shared(&s);
    let spools = tempfile::tempdir().unwrap();
    c::snap_objects(&*p, spools.path(), &|| {});
    let name = big_snapshot_once(&*p, 200);
    p.snap_remove(&[name]).unwrap();
    p.snap_each(&mut |n| panic!("{n}")).unwrap();
}

/// A snapshot object of 20 MiB goes up as a multipart upload, reads back by
/// ranges, and a second upload of other bytes to its key gives
/// `AlreadyExists` and changes nothing (If-None-Match: * on the complete).
fn big_snapshot_once(p: &dyn SharedPacks, n: u64) -> SnapName {
    use std::io::Write;
    let spool = |seed: u64| {
        let data: Vec<u8> = (0..20u64 << 20).map(|i| ((i / 7) ^ seed).wrapping_mul(31) as u8).collect();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&data).unwrap();
        (f, data)
    };
    let (f, data) = spool(1);
    let name = SnapName { key: c::test_key(n, &[]), len: data.len() as u64 };
    p.snap_write(name, &f).unwrap();
    for off in [0, (16 << 20) - 500, data.len() - 700] {
        let mut b = vec![0; 1000];
        let n = p.snap_read(name, off as u64, &mut b).unwrap();
        assert_eq!(b[..n], data[off..(off + 1000).min(data.len())], "at {off}");
    }
    let (other, _) = spool(2);
    let e = p.snap_write(name, &other).unwrap_err();
    assert_eq!(e.kind, storage::ErrorKind::AlreadyExists, "{e}");
    let mut b = vec![0; 100];
    assert_eq!(p.snap_read(name, 0, &mut b).unwrap(), 100);
    assert_eq!(b, data[..100]);
    name
}

/// All keys under the prefix of the store, with no prefix: a plain list of
/// the server, not a list of the backend, which skips names of another form.
fn raw_keys(c: &S3Config) -> Vec<String> {
    use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
    let Login::Keys { access_key, secret_key } = &c.login else { panic!("test keys") };
    let conf = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .endpoint_url(c.endpoint.clone().unwrap())
        .region(Region::new("us-east-1"))
        .credentials_provider(Credentials::new(access_key, secret_key, None, None, "test"))
        .force_path_style(true)
        .http_client(aws_smithy_http_client::Builder::new().build_http())
        .build();
    let client = aws_sdk_s3::Client::from_conf(conf);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let start = format!("{}/", c.prefix);
    let mut keys = Vec::new();
    let mut token = None;
    loop {
        let list = client.list_objects_v2().bucket(&c.bucket).prefix(&start);
        let out = rt.block_on(list.set_continuation_token(token).send()).unwrap();
        keys.extend(out.contents().iter().map(|o| o.key().unwrap()[start.len()..].to_string()));
        token = out.next_continuation_token().map(str::to_string);
        if token.is_none() {
            return keys;
        }
    }
}

/// OBJ-01, D-07, D-08 on a real server (ROADMAP criterion 2): 1,000 files of
/// 2 KiB go into a few packs at `pack/<h2>/<hex>`; a second write of other
/// bytes to a pack key gives `AlreadyExists` and the first bytes read back;
/// a snapshot object above one part goes up once as a multipart upload.
#[test]
fn pack_layout_on_a_server() {
    let c = server();
    let (p, v) = shared(&c);
    let scratch = tempfile::tempdir().unwrap();
    let s = Store::new(p.clone(), v, scratch.path().to_path_buf());
    // Random bytes, which do not compress.
    let files: Vec<Vec<u8>> = (0..1000u64).map(|i| storage_engine::conformance::Rng::new(i).bytes(2 << 10)).collect();
    let w = Writer::open(&s).unwrap();
    let ids: Vec<ObjectId> = files.iter().map(|f| w.put(f).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();

    let keys = raw_keys(&c);
    println!("PACKS keys on the server: {keys:?}");
    let packs: Vec<&String> = keys.iter().filter(|k| k.starts_with("pack/")).collect();
    for k in &keys {
        let (first, rest) = k.split_once('/').unwrap();
        match first {
            "pack" | "snap" => assert!(PackKey::of_path(rest).is_some(), "{k}: not of the form {first}/<h2>/<hex>"),
            "name" | "lease" | "gc" | "branch" | "moved" => storage::check_key("layout", rest).unwrap(),
            _ => panic!("{k}: no part of the layout"),
        }
    }
    assert!(!packs.is_empty() && packs.len() <= 4, "{} pack objects, not a few", packs.len());
    let tag_packs = storage_engine::pack_list::commit_pack_vec(&s, &tag).unwrap();
    assert_eq!(packs.len(), tag_packs.len(), "each pack object is a pack of the tag");
    assert_eq!(keys.iter().filter(|k| k.starts_with("snap/")).count(), 1, "one snapshot object");

    // No overwrite: a second write of other bytes to a pack key.
    let first = tag_packs[0];
    let mut want = vec![0; first.len as usize];
    assert_eq!(p.read(first, 0, &mut want).unwrap(), want.len());
    let e = p.write(first, &vec![7; first.len as usize]).unwrap_err();
    assert_eq!(e.kind, storage::ErrorKind::AlreadyExists, "{e}");
    let mut got = vec![0; first.len as usize];
    assert_eq!(p.read(first, 0, &mut got).unwrap(), got.len());
    assert!(got == want, "the first bytes stay");

    let r = Reader::open_tag(&s, "t", false).unwrap();
    for (id, f) in ids.iter().zip(&files) {
        assert!(r.get(id).unwrap() == *f, "a file reads back");
    }
    r.close().unwrap();
    big_snapshot_once(&*p, 300);
}

/// The packs on the server now.
fn packs(s: &Store) -> BTreeSet<PackName> {
    let mut all = BTreeSet::new();
    s.packs
        .each(&mut |l| {
            all.insert(l.name);
            Ok(())
        })
        .unwrap();
    all
}

/// One round of the product collector. No pack is damaged and no live object
/// is lost.
fn round(s: &Store) -> Collected {
    let done = collect(s, &TestRefs, &options()).unwrap();
    println!("PARKED round {done:?}");
    assert_eq!((done.damaged, done.missing), (0, 0), "{done:?}");
    done
}

/// A writer gets a dedup hit in a dead pack and stops before its publish. It
/// only renews its lease. Two whole rounds of the product collector run beside
/// it. Then it publishes, and two more rounds run. The object must read back
/// (S3-04: `a_hit_is_saved` of the engine, on a real server and clock).
#[test]
fn a_parked_writer_loses_nothing() {
    let c = server();
    let (p, v) = shared(&c);
    let scratch = tempfile::tempdir().unwrap();
    let mut s = Store::new(p, v, scratch.path().to_path_buf());
    s.t = Tuning {
        expire: Duration::from_secs(20),
        renew: Duration::from_secs(1),
        poll: Duration::from_millis(200),
        ..tuning()
    };
    // Dead objects: packs of a writer that published nothing. A flush after
    // each put gives many packs, so a round has dead packs to delete.
    let dead = Writer::open(&s).unwrap();
    for i in 0..8 {
        dead.put(&blob(i)).unwrap();
        dead.flush().unwrap();
    }
    dead.close().unwrap();
    let dead_packs = packs(&s);
    assert!(dead_packs.len() > 1, "{dead_packs:?}");

    let (hit_tx, hit_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel();
    let (parked, kept) = std::thread::scope(|scope| {
        // Owned here: a failure on this side ends the park of the writer.
        let go_tx = go_tx;
        let writer = scope.spawn(|| {
            // Owned here: a failure on this side ends the wait for the hit.
            let (hit_tx, go_rx) = (hit_tx, go_rx);
            let w = Writer::open(&s).unwrap();
            let root = w.put(&blob(3)).unwrap();
            w.flush().unwrap();
            hit_tx.send(()).unwrap();
            // Parked: only renew, until the rounds are over.
            let end = Instant::now() + Duration::from_secs(120);
            loop {
                // real time: event poll: renew until the rounds end; a real S3 server
                match go_rx.recv_timeout(s.t.renew) {
                    Ok(()) => break,
                    Err(RecvTimeoutError::Timeout) => {
                        assert!(Instant::now() < end, "the rounds did not end");
                        w.renew().unwrap();
                    }
                    Err(RecvTimeoutError::Disconnected) => panic!("the collector stopped"),
                }
            }
            w.publish("t", root, 0, b"").unwrap();
            w.close().unwrap();
        });
        hit_rx.recv().unwrap();
        // A hit: the writer made no pack of its own.
        assert_eq!(packs(&s), dead_packs);
        let parked = [round(&s), round(&s)];
        let kept = packs(&s);
        go_tx.send(()).unwrap();
        writer.join().unwrap();
        (parked, kept)
    });
    // The rounds deleted dead packs, but not a pack of the hit.
    assert!(parked.iter().map(|r| r.packs).sum::<u64>() > 0, "{parked:?}");
    let commit = Reader::open_tag(&s, "t", false).unwrap().commit().clone();
    let listed = storage_engine::pack_list::commit_pack_vec(&s, &commit).unwrap();
    assert!(!listed.is_empty());
    for name in &listed {
        assert!(dead_packs.contains(name) && kept.contains(name), "{name}");
    }

    round(&s);
    round(&s);
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), blob(3));
}

/// The S3 backend, with a count of each call that sends a GET of a snapshot
/// object (`snap_read`, `snap_copy`) and of each read of a pack table (a read
/// that ends at the end of the pack). The client has no request counters, so
/// the test counts the calls of the backend: on a server that answers each
/// request, one call is one GET (`snap_copy` is one GET of the whole object).
struct Counted {
    s: std::sync::Arc<dyn SharedPacks>,
    snap_gets: std::sync::atomic::AtomicUsize,
    table_gets: std::sync::atomic::AtomicUsize,
    data_gets: std::sync::atomic::AtomicUsize,
}

impl Counted {
    fn add(n: &std::sync::atomic::AtomicUsize) {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn take(n: &std::sync::atomic::AtomicUsize) -> usize {
        n.swap(0, std::sync::atomic::Ordering::SeqCst)
    }
}

impl SharedPacks for Counted {
    fn max_pack(&self) -> u64 {
        self.s.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.s.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        match off + buf.len() as u64 >= name.len {
            true => Self::add(&self.table_gets),
            false => Self::add(&self.data_gets),
        }
        self.s.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.s.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.s.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.s.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        Self::add(&self.snap_gets);
        self.s.snap_read(name, off, buf)
    }
    fn snap_copy(&self, name: SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        Self::add(&self.snap_gets);
        self.s.snap_copy(name, to)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.s.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.s.snap_remove(names)
    }
}

/// OBJ-05, D-7 (49-OWNER-DECISIONS) on a real server: a tag with a snapshot
/// object of more than 64 KiB and less than `Tuning::snapshot_whole_max`. The
/// open of a reader of the tag and the reads of its root node and of every
/// object make one GET of the snapshot object and no GET of a pack table.
/// The test prints the counts of the calls of the backend (see `Counted`).
#[test]
fn fixed_commit_one_get() {
    let c = server();
    let (p, v) = shared(&c);
    let counted = std::sync::Arc::new(Counted {
        s: p,
        snap_gets: Default::default(),
        table_gets: Default::default(),
        data_gets: Default::default(),
    });
    let scratch = tempfile::tempdir().unwrap();
    let packs: std::sync::Arc<dyn SharedPacks> = counted.clone();
    let s = Store::new(packs, v, scratch.path().to_path_buf());
    let files: Vec<Vec<u8>> = (0..2000u64).map(|i| storage_engine::conformance::Rng::new(i).bytes(100 + (i as usize * 37) % 2900)).collect();
    let w = Writer::open(&s).unwrap();
    let ids: Vec<ObjectId> = files.iter().map(|f| w.put(f).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    let len = tag.snap.expect("a snapshot object").len;
    assert!(len > 64 << 10 && len <= Tuning::default().snapshot_whole_max, "{len} bytes");
    for n in [&counted.snap_gets, &counted.table_gets, &counted.data_gets] {
        Counted::take(n);
    }

    let r = Reader::open_tag(&s, "t", true).unwrap();
    assert_eq!(r.get(&root).unwrap(), node(&ids), "the root reads back");
    for (chunk, want) in ids.chunks(500).zip(files.chunks(500)) {
        assert!(r.get_many(chunk).unwrap() == want, "the files read back");
    }
    let (snap, table, data) = (Counted::take(&counted.snap_gets), Counted::take(&counted.table_gets), Counted::take(&counted.data_gets));
    println!("FIXED-COMMIT object {len} bytes: snap_get={snap} pack_table_get={table} pack_data_get={data}");
    assert_eq!(snap, 1, "one GET of the snapshot object");
    assert_eq!(table, 0, "no GET of a pack table");
    r.close().unwrap();
}

/// Same timed upload on a real S3-compatible endpoint. Fixture, readback
/// and cleanup are deliberately outside the measured interval.
#[test]
fn s3_multipart_real_ab() {
    use std::io::Write;
    let cfg = server();
    let store = S3Store::connect(cfg).unwrap();
    let mib = std::env::var("SLICEFS_S3_AB_MIB").ok()
        .map(|v| v.parse::<usize>().unwrap()).unwrap_or(40);
    assert!((17..=128).contains(&mib));
    let data: Vec<u8> = (0..(mib << 20)).map(|i| {
        ((i as u64 / 7) ^ ((i as u64) >> 17)).wrapping_mul(31) as u8
    }).collect();
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(&data).unwrap();
    let name = SnapName { key: c::test_key(501, b"backend-ab"), len: data.len() as u64 };
    let start = Instant::now();
    store.snap_write(name, &f).unwrap();
    let elapsed = start.elapsed();
    let mut buf = vec![0; 1 << 20];
    for (i, expected) in data.chunks(1 << 20).enumerate() {
        let n = store.snap_read(name, (i << 20) as u64, &mut buf).unwrap();
        assert_eq!(&buf[..n], expected);
    }
    store.snap_remove(&[name]).unwrap();
    println!("BACKEND_AB s3 server=real mib={mib} ns={}", elapsed.as_nanos());
}
