//! Syncs that fail.

use super::*;
use lab_facade::{Lsn, PutCond};
use std::cell::Cell;
use tempfile::TempDir;

thread_local! {
    /// The syncs that fail in the next open of this thread.
    pub static FAIL_OPEN: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

fn world() -> (Arc<LocalWorld>, TempDir) {
    let dir = TempDir::new().unwrap();
    // The real syncs do not matter here.
    (LocalWorld::open_unsynced(dir.path()).unwrap(), dir)
}

impl LocalWorld {
    /// Lets `skip` syncs work and fails the next one.
    fn fail_after(&self, skip: u32) {
        *self.shared.disk.fail.lock().unwrap() = (skip, 1);
    }

    /// True when the sync that was to fail did.
    fn failed(&self) -> bool {
        *self.shared.disk.fail.lock().unwrap() == (0, 0)
    }
}

#[track_caller]
fn fails<T: std::fmt::Debug>(r: Result<T>) {
    assert_eq!(r.unwrap_err().kind, ErrorKind::Io);
}

#[test]
fn a_put_whose_sync_fails_is_not_there() {
    let (w, _dir) = world();
    let v = w.put("a", b"old", PutCond::Always).unwrap();
    w.fail_after(0);
    fails(w.put("a", b"new", PutCond::Always));
    assert_eq!(w.head("a").unwrap(), Some((3, v)));
    w.fail_after(0);
    fails(w.cas("r", None, b"1"));
    let r: &dyn RefSpace = &*w;
    assert_eq!(r.get("r").unwrap(), None);
    // Nothing visible was lost, so the space goes on.
    BlobSpace::sync(&*w).unwrap();
    w.put("a", b"new", PutCond::Always).unwrap();
    assert!(!w.shared.disk.poisoned.load(Ordering::SeqCst));
}

#[test]
fn a_failed_sync_of_a_space_is_never_ok_again() {
    let (w, dir) = world();
    w.put("a", b"1", PutCond::Always).unwrap();
    w.cas("r", None, b"1").unwrap();
    w.append(b"1").unwrap();
    type Sync = fn(&LocalWorld) -> Result<()>;
    let syncs: [Sync; 4] = [
        |w| BlobSpace::sync(w),
        |w| RefSpace::sync(w),
        |w| w.sync_dir(),
        |w| LogSpace::sync(w),
    ];
    for sync in syncs {
        w.fail_after(0);
        fails(sync(&w));
        assert!(w.failed());
        fails(sync(&w));
    }
    // Also for another handle, and when all handles were gone.
    drop(w);
    let w = LocalWorld::open_unsynced(dir.path()).unwrap();
    for sync in syncs {
        fails(sync(&w));
    }
    assert_eq!(w.head("a").unwrap().unwrap().0, 1);
}

#[test]
fn a_failed_sync_of_a_file_stays_with_the_file() {
    let (w, _dir) = world();
    let l: &dyn LocalSpace = &*w;
    l.create("a").unwrap();
    l.write_at("a", 0, b"1").unwrap();
    w.fail_after(0);
    fails(l.sync("a"));
    fails(l.sync("a"));
    l.write_at("a", 0, b"2").unwrap();
    fails(l.sync("a"));
    l.rename("a", "b").unwrap();
    // Many other files do not push it out.
    for i in 0..200 {
        let name = format!("f{i}");
        l.create(&name).unwrap();
        l.write_at(&name, 0, b"1").unwrap();
    }
    fails(l.sync("b"));
    l.create("a").unwrap();
    l.sync("a").unwrap();
    l.remove("b").unwrap();
    l.create("b").unwrap();
    l.sync("b").unwrap();
}

/// The bytes of the parts are saved, and only then a sync fails.
#[test]
fn a_saved_upload_whose_sync_fails_stays_failed() {
    let (w, _dir) = world();
    let u = w.upload_begin("a").unwrap();
    let v = w.upload_part(&u, 1, b"1").unwrap();
    BlobSpace::sync(&*w).unwrap();
    let parts = [(1, v)];
    w.fail_after(0);
    fails(w.upload_complete(&u, &parts, PutCond::Always));
    for _ in 0..80 {
        w.upload_begin("b").unwrap();
    }
    fails(w.upload_complete(&u, &parts, PutCond::Always));
}

/// A directory with more names than a list keeps.
#[test]
fn a_list_goes_on_over_its_window() {
    let (w, _dir) = world();
    let b: &dyn BlobSpace = &*w;
    let mut want: Vec<String> = (0..60).map(|i| format!("k{i:02}")).collect();
    for k in &want {
        b.put(k, b"", PutCond::Always).unwrap();
    }
    let all = |prefix: &str, limit| {
        let (mut got, mut after) = (Vec::new(), None);
        loop {
            let p = b.list(prefix, after.as_deref(), limit).unwrap();
            assert!(p.items.len() <= limit);
            got.extend(p.items.into_iter().map(|(k, _)| k));
            after = p.next;
            if after.is_none() {
                return got;
            }
        }
    };
    for limit in [1, 3, 8, 9, 1000] {
        assert_eq!(all("", limit), want);
        assert_eq!(all("k3", limit), want[30..40]);
    }
    // The window is now in the middle. The next list starts before it.
    let token = |k: &str| Some(k.as_bytes().to_vec());
    let page = |after: Option<Vec<u8>>| {
        let p = b.list("", after.as_deref(), 3).unwrap();
        p.items.into_iter().map(|(k, _)| k).collect::<Vec<_>>()
    };
    assert_eq!(page(token("k50")), want[51..54]);
    assert_eq!(page(token("k49")), want[50..53]);
    assert_eq!(page(None), want[..3]);
    // Changes in, before and after the window.
    for k in ["k00x", "k05x", "k40x"] {
        b.put(k, b"", PutCond::Always).unwrap();
        want.push(k.to_string());
    }
    b.delete(&["k01", "k07", "k50"]).unwrap();
    want.retain(|k| !["k01", "k07", "k50"].contains(&k.as_str()));
    want.sort();
    assert_eq!(all("", 3), want);
    // Many new names in one window.
    page(None);
    for i in 0..40 {
        let k = format!("k00y{i:02}");
        b.put(&k, b"", PutCond::Always).unwrap();
        want.push(k);
    }
    want.sort();
    assert_eq!(all("", 5), want);
}

/// A file that is closed to make room is synced first. When that fails, the
/// failure is seen later.
#[test]
fn a_failure_while_a_file_is_closed_is_not_lost() {
    let (w, _dir) = world();
    let l: &dyn LocalSpace = &*w;
    w.fail_after(0);
    let names: Vec<String> = (0..100).map(|i| format!("f{i}")).collect();
    for n in &names {
        l.create(n).unwrap();
        l.write_at(n, 0, b"1").unwrap();
    }
    assert!(w.failed());
    assert_eq!(names.iter().filter(|n| l.sync(n).is_err()).count(), 1);
}

#[test]
fn a_log_that_failed_takes_no_record() {
    let (w, _dir) = world();
    let l: &dyn LogSpace = &*w;
    l.append(b"0").unwrap();
    l.sync().unwrap();
    l.append(b"1").unwrap();
    w.fail_after(0);
    fails(l.sync());
    fails(l.append(b"2"));
    fails(l.sync());
    let mut n = 0;
    l.read(Lsn(0), &mut |_, _| {
        n += 1;
        Ok(true)
    })
    .unwrap();
    assert_eq!(n, 2);
}

#[test]
fn a_failure_at_the_end_of_a_segment_stops_the_log() {
    let (w, _dir) = world();
    let l: &dyn LogSpace = &*w;
    let big = vec![1; 9 << 20];
    l.append(&big).unwrap();
    w.fail_after(0);
    fails(l.append(b"1"));
    fails(l.append(b"1"));
    fails(l.sync());
}

/// The bytes of a tail that the open could not save stay lost.
#[test]
fn an_open_whose_sync_fails_is_not_ok_later() {
    let (w, dir) = world();
    w.append(b"1").unwrap();
    drop(w);
    FAIL_OPEN.set((0, 1));
    let open = || LocalWorld::open_unsynced(dir.path()).map(drop);
    fails(open());
    FAIL_OPEN.set((0, 0));
    fails(open());
}

#[test]
fn a_drop_whose_sync_fails_drops_nothing() {
    // The sync of the file, and of its name.
    for skip in [0, 1] {
        let (w, _dir) = world();
        let l: &dyn LogSpace = &*w;
        l.append(b"0").unwrap();
        l.append(b"1").unwrap();
        w.fail_after(skip);
        fails(l.drop_before(Lsn(1)));
        assert!(w.failed());
        let mut first = None;
        l.read(Lsn(0), &mut |at, _| {
            first = Some(at);
            Ok(false)
        })
        .unwrap();
        assert_eq!(first, Some(Lsn(0)));
    }
}

#[test]
fn an_upload_whose_sync_fails_gets_no_blob() {
    let (w, _dir) = world();
    // The sync of the parts fails, and the upload stays failed.
    let u = w.upload_begin("a").unwrap();
    let v = w.upload_part(&u, 1, b"1").unwrap();
    w.fail_after(0);
    let parts = [(1, v)];
    fails(w.upload_complete(&u, &parts, PutCond::Always));
    // Many other uploads do not push it out.
    for _ in 0..40 {
        w.upload_begin("b").unwrap();
    }
    fails(w.upload_complete(&u, &parts, PutCond::Always));
    fails(BlobSpace::sync(&*w));
    assert_eq!(w.head("a").unwrap(), None);
    // An abort takes the failed bytes away.
    w.upload_abort(&u).unwrap();
    BlobSpace::sync(&*w).unwrap();
    // The blob is visible, but its name is perhaps not durable.
    let u = w.upload_begin("a").unwrap();
    let v = w.upload_part(&u, 1, b"1").unwrap();
    w.fail_after(1);
    let e = w.upload_complete(&u, &[(1, v)], PutCond::Always);
    assert_eq!(e.unwrap_err().kind, ErrorKind::Ambiguous);
    assert!(w.head("a").unwrap().is_some());
    assert_eq!(
        w.upload_part(&u, 1, b"").unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[test]
fn a_list_of_parts_that_is_not_saved_is_seen() {
    // The directory of the blobs, the bytes of the parts, then their list.
    for skip in [1, 2] {
        let (w, _dir) = world();
        let u = w.upload_begin("a").unwrap();
        w.upload_part(&u, 1, b"1").unwrap();
        w.fail_after(skip);
        fails(BlobSpace::sync(&*w));
        assert!(w.failed());
        fails(BlobSpace::sync(&*w));
    }
}

#[test]
fn a_delete_whose_sync_fails_says_so() {
    let (w, _dir) = world();
    w.put("a", b"1", PutCond::Always).unwrap();
    w.fail_after(0);
    fails(w.delete(&["a"]));
    fails(BlobSpace::sync(&*w));
}
