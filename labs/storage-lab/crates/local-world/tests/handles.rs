//! Two handles on one directory, and two processes.

pub mod common;

use common::{TempWorld, blob, fails, list, records};
use lab_facade::*;
use lab_local_world::LocalWorld;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Barrier;
use std::time::{Duration, Instant};

const THREADS: usize = 8;

/// Runs the call on several threads, every second one on another handle, and
/// gives the results.
fn race<T: Send>(
    w: &TempWorld,
    call: impl Fn(&LocalWorld, usize) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    let handles = [w.world.clone(), w.handle()];
    let start = Barrier::new(THREADS);
    std::thread::scope(|t| {
        let threads: Vec<_> = (0..THREADS)
            .map(|i| {
                let (h, start, call) = (&handles[i % 2], &start, &call);
                t.spawn(move || {
                    start.wait();
                    call(h, i)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    })
}

/// The only winner. All others have this error.
#[track_caller]
fn winner<T>(results: Vec<Result<T>>, kind: ErrorKind) -> (usize, T) {
    let mut won = None;
    for (i, r) in results.into_iter().enumerate() {
        match r {
            Ok(t) => assert!(won.replace((i, t)).is_none(), "two winners"),
            Err(e) => assert_eq!(e.kind, kind),
        }
    }
    won.expect("a winner")
}

#[test]
fn one_create_wins() {
    let w = TempWorld::unsynced();
    for round in 0..50 {
        let key = format!("k{round}");
        let data = |i: usize| vec![i as u8; 1000];
        let r = race(&w, |h, i| h.put(&key, &data(i), PutCond::IfAbsent));
        let (i, v) = winner(r, ErrorKind::AlreadyExists);
        assert_eq!(blob(w.blobs(), &key), data(i));
        assert_eq!(w.blobs().head(&key).unwrap().unwrap().1, v);
        let r = race(&w, |h, _| h.create(&key));
        winner(r, ErrorKind::AlreadyExists);
        let r = race(&w, |h, i| h.cas(&key, None, &data(i)));
        let (i, v) = winner(r, ErrorKind::CasConflict);
        assert_eq!(w.refs().get(&key).unwrap().unwrap(), (data(i), v));
    }
}

#[test]
fn one_swap_wins() {
    for w in [TempWorld::new(), TempWorld::unsynced()] {
        let mut at_ref = w.refs().cas("r", None, b"").unwrap();
        let mut at_blob = w.blobs().put("b", b"", PutCond::Always).unwrap();
        for _ in 0..10 {
            let r = race(&w, |h, i| h.cas("r", Some(&at_ref), &[i as u8]));
            let (i, v) = winner(r, ErrorKind::CasConflict);
            let now = w.refs().get("r").unwrap().unwrap();
            assert_eq!(now, (vec![i as u8], v.clone()));
            at_ref = v;
            let r = race(&w, |h, i| {
                h.put("b", &[i as u8], PutCond::IfMatch(&at_blob))
            });
            let (i, v) = winner(r, ErrorKind::CasConflict);
            assert_eq!(blob(w.blobs(), "b"), [i as u8]);
            at_blob = v;
        }
    }
}

#[test]
fn one_complete_or_put_wins() {
    let w = TempWorld::unsynced();
    let other = w.handle();
    for round in 0..20 {
        let key = format!("k{round}");
        let ups: Vec<_> = (0..THREADS)
            .map(|i| {
                let u = w.blobs().upload_begin(&key).unwrap();
                let v = other.upload_part(&u, 1, &[i as u8]).unwrap();
                (u, v)
            })
            .collect();
        let r = race(&w, |h, i| match i {
            0 => h.put(&key, &[0], PutCond::IfAbsent),
            _ => {
                let (u, v) = &ups[i];
                h.upload_complete(u, &[(1, v.clone())], PutCond::IfAbsent)
            }
        });
        let (i, _) = winner(r, ErrorKind::AlreadyExists);
        assert_eq!(blob(w.blobs(), &key), [i as u8]);
    }
}

#[test]
fn one_complete_of_one_upload_wins() {
    let w = TempWorld::unsynced();
    for _ in 0..20 {
        let u = w.blobs().upload_begin("k").unwrap();
        let v = w.blobs().upload_part(&u, 1, b"1").unwrap();
        let parts = [(1, v)];
        let r = race(&w, |h, _| h.upload_complete(&u, &parts, PutCond::Always));
        winner(r, ErrorKind::NotFound);
        fails(w.blobs().upload_part(&u, 1, b"2"), ErrorKind::NotFound);
        assert_eq!(blob(w.blobs(), "k"), b"1");
    }
}

#[test]
fn readers_see_whole_values_and_lists_miss_nothing() {
    let w = TempWorld::unsynced();
    let b = w.blobs();
    for i in 0..20 {
        b.put(&format!("s{i:02}"), b"", PutCond::Always).unwrap();
    }
    b.put("v", &[0; 5000], PutCond::Always).unwrap();
    std::thread::scope(|t| {
        t.spawn(|| {
            for n in 1..=100 {
                b.put("v", &[n; 5000], PutCond::Always).unwrap();
                b.put("s10x", b"", PutCond::Always).unwrap();
                b.delete(&["s10x"]).unwrap();
            }
        });
        for _ in 0..100 {
            let mut buf = [0; 5000];
            assert_eq!(b.get_range("v", 0, &mut buf).unwrap(), 5000);
            assert!(buf.iter().all(|x| *x == buf[0]));
            let names = list(b, "s", 7);
            assert_eq!(names.iter().filter(|n| *n != "s10x").count(), 20);
        }
    });
}

#[test]
fn handles_share_the_log_and_the_files() {
    let w = TempWorld::new();
    let h = w.handle();
    let (a, b): (&dyn LogSpace, &dyn LogSpace) = (w.log(), &*h);
    assert_eq!(a.append(b"0").unwrap(), Lsn(0));
    assert_eq!(b.append(b"1").unwrap(), Lsn(1));
    let r = race(&w, |h, _| h.append(b"x"));
    let mut at: Vec<u64> = r.into_iter().map(|r| r.unwrap().0).collect();
    at.sort_unstable();
    assert!(at.into_iter().eq(2..2 + THREADS as u64));
    assert_eq!(records(b, 0).unwrap().len(), 2 + THREADS);
    w.local().create("f").unwrap();
    h.write_at("f", 0, b"1").unwrap();
    assert_eq!(w.local().len("f").unwrap(), 1);
    // The last handle that goes lets the directory go, not the first one.
    let TempWorld { world, dir, .. } = w;
    drop(world);
    h.sync_dir().unwrap();
    drop(h);
    let h = LocalWorld::open(dir.path()).unwrap();
    assert_eq!(records(&*h, 0).unwrap().len(), 2 + THREADS);
}

#[test]
fn the_two_kinds_of_sync_do_not_mix() {
    let w = TempWorld::unsynced();
    fails(LocalWorld::open(w.dir.path()).map(drop), ErrorKind::Io);
}

#[test]
fn opens_and_drops_race() {
    let w = TempWorld::unsynced();
    let TempWorld { world, dir, .. } = w;
    drop(world);
    std::thread::scope(|t| {
        for _ in 0..4 {
            t.spawn(|| {
                for _ in 0..50 {
                    let h = LocalWorld::open_unsynced(dir.path()).unwrap();
                    h.append(b"1").unwrap();
                }
            });
        }
    });
    let h = LocalWorld::open_unsynced(dir.path()).unwrap();
    assert_eq!(records(&*h, 0).unwrap().len(), 200);
}

const DIR: &str = "LAB_LOCAL_WORLD_DIR";

/// The other process. It does nothing in a usual run.
#[test]
fn child() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        return;
    };
    let h = match LocalWorld::open(&dir) {
        Ok(h) => h,
        // The code of "the directory is in use".
        Err(e) if e.kind == ErrorKind::Io => std::process::exit(21),
        Err(_) => std::process::exit(22),
    };
    h.put("a", b"1", PutCond::Always).unwrap();
    h.cas("r", None, b"1").unwrap();
    h.append(b"1").unwrap();
    LogSpace::sync(&*h).unwrap();
    h.create("ready").unwrap();
    // The other side kills it. If not, it ends by itself.
    std::thread::sleep(Duration::from_secs(60));
}

fn spawn(dir: &Path) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child"])
        .env(DIR, dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn another_process_stays_out_and_a_kill_frees_the_directory() {
    let w = TempWorld::new();
    assert_eq!(spawn(w.dir.path()).wait().unwrap().code(), Some(21));
    // Now the child has it, and is killed.
    let TempWorld { world, dir, .. } = w;
    drop(world);
    let mut c = spawn(dir.path());
    let until = Instant::now() + Duration::from_secs(30);
    let ready = dir.path().join("spaces/local/kready");
    while !ready.exists() {
        assert!(Instant::now() < until, "the child is not ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    let open = LocalWorld::open(dir.path()).map(drop);
    c.kill().unwrap();
    c.wait().unwrap();
    fails(open, ErrorKind::Io);
    let h = LocalWorld::open(dir.path()).unwrap();
    assert_eq!(blob(&*h, "a"), b"1");
    let r: &dyn RefSpace = &*h;
    assert_eq!(r.get("r").unwrap().unwrap().0, b"1");
    assert_eq!(records(&*h, 0).unwrap(), [(0, b"1".to_vec())]);
}
