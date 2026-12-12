//! The conformance tests on a real S3 server. `scripts/s3-emulator.sh` starts
//! one and runs them. The variables are S3_LANE_ENDPOINT, S3_LANE_ACCESS_KEY
//! and S3_LANE_SECRET_KEY.

mod common;

use common::{config, shared};
use std::collections::BTreeSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use storage::PackName;
use storage::conformance as c;
use storage_engine::conformance::model::{options, tuning};
use storage_engine::conformance::{TestRefs, blob};
use storage_engine::{Collected, Reader, Store, Tuning, Writer, collect};
use storage_s3::{S3Config, S3Store};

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
#[ignore = "needs an S3 server"]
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
#[ignore = "needs an S3 server"]
fn shared_store() {
    let s = server();
    c::shared(&|| shared(&s), true);
}

/// D-09, D-18: snapshot objects on a real server: the conformance group
/// (the stub tests put the names of another form), and one object of 20 MiB
/// that goes up as a multipart upload, once.
#[test]
#[ignore = "needs an S3 server"]
fn snapshot_objects() {
    use std::io::Write;
    use storage::SnapName;
    let s = server();
    let (p, _) = shared(&s);
    let spools = tempfile::tempdir().unwrap();
    c::snap_objects(&*p, spools.path(), &|| {});
    let spool = |seed: u64| {
        let data: Vec<u8> = (0..20u64 << 20).map(|i| ((i / 7) ^ seed).wrapping_mul(31) as u8).collect();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(&data).unwrap();
        (f, data)
    };
    let (f, data) = spool(1);
    let name = SnapName { key: c::test_key(200, &[]), len: data.len() as u64 };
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
    p.snap_remove(&[name]).unwrap();
    p.snap_each(&mut |n| panic!("{n}")).unwrap();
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
#[ignore = "needs an S3 server"]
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
    assert!(!commit.packs.is_empty());
    for name in &commit.packs {
        assert!(dead_packs.contains(name) && kept.contains(name), "{name}");
    }

    round(&s);
    round(&s);
    let r = Reader::open_tag(&s, "t", false).unwrap();
    assert_eq!(r.get(&r.commit().root).unwrap(), blob(3));
}
