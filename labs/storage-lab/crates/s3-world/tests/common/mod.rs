//! What the tests share: how a world is made, and the checks that run on the
//! small server of the gate and on the emulators.
#![allow(dead_code)]

pub mod mini;

use lab_conformance::{Lab, Outcome, Scale};
use lab_facade::{
    BlobSpace, ErrorKind, Location, Lsn, PutCond, RefSpace, S3Target, UploadId, Version, World,
};
use lab_s3_world::{REGION, S3World};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const BUCKET: &str = "s3-lane";
const MIB: usize = 1 << 20;

/// A prefix that no earlier run used.
pub fn new_prefix(name: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{name}-{}-{}-{n}", now.as_nanos(), std::process::id())
}

pub fn target(endpoint: &str, prefix: &str) -> S3Target {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| "test".into());
    S3Target {
        endpoint: endpoint.into(),
        bucket: BUCKET.into(),
        prefix: prefix.into(),
        region: REGION.into(),
        access_key: var("S3_LANE_ACCESS_KEY"),
        secret_key: var("S3_LANE_SECRET_KEY"),
        latency: None,
    }
}

pub fn world(endpoint: &str, prefix: &str, local: &Path) -> Arc<S3World> {
    S3World::new(target(endpoint, prefix), local).unwrap()
}

/// All requests that the meter counted.
pub fn requests(w: &dyn World) -> u64 {
    let counts = w.meter().snapshot();
    counts
        .iter()
        .filter(|(name, _)| name.starts_with("req_"))
        .map(|(_, n)| n)
        .sum()
}

fn kind<T: std::fmt::Debug>(r: lab_facade::Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

/// The bytes of a blob.
fn read(b: &dyn BlobSpace, key: &str) -> Vec<u8> {
    let (len, _) = b.head(key).unwrap().expect("the blob is there");
    let mut buf = vec![0; len as usize + 10];
    let n = b.get_range(key, 0, &mut buf).unwrap();
    assert_eq!(n as u64, len);
    buf.truncate(n);
    buf
}

fn part(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i / 7) as u8 ^ seed).collect()
}

/// Every uploaded part that is not complete, in pages of one.
fn uploads(b: &dyn BlobSpace) -> Vec<(String, UploadId)> {
    let mut out = Vec::new();
    let mut after = None;
    for _ in 0..20 {
        let page = b.uploads(after.as_deref(), 1).unwrap();
        out.extend(page.items);
        match page.next {
            Some(t) => after = Some(t),
            None => return out,
        }
    }
    panic!("the list of uploads has no end");
}

/// Puts with conditions, and reads.
pub fn check_blobs(b: &dyn BlobSpace) {
    let first = b.put("a", b"one", PutCond::IfAbsent).unwrap();
    assert_eq!(
        kind(b.put("a", b"two", PutCond::IfAbsent)),
        ErrorKind::AlreadyExists
    );
    assert_eq!(b.head("a").unwrap(), Some((3, first.clone())));
    let second = b.put("a", b"two", PutCond::IfMatch(&first)).unwrap();
    assert_eq!(
        kind(b.put("a", b"three", PutCond::IfMatch(&first))),
        ErrorKind::CasConflict
    );
    assert_eq!(
        kind(b.put("none", b"x", PutCond::IfMatch(&second))),
        ErrorKind::CasConflict
    );
    assert_eq!(
        kind(b.put("a", b"x", PutCond::IfMatch(&Version(vec![0xff])))),
        ErrorKind::CasConflict
    );
    assert_eq!(read(b, "a"), b"two");
    b.put("a", b"0123456789", PutCond::Always).unwrap();

    let mut buf = [0; 4];
    assert_eq!(b.get_range("a", 3, &mut buf).unwrap(), 4);
    assert_eq!(&buf, b"3456");
    assert_eq!(b.get_range("a", 8, &mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"89");
    assert_eq!(b.get_range("a", 10, &mut buf).unwrap(), 0);
    assert_eq!(b.get_range("a", 99, &mut buf).unwrap(), 0);
    assert_eq!(b.get_range("a", 3, &mut []).unwrap(), 0);
    assert_eq!(kind(b.get_range("none", 0, &mut buf)), ErrorKind::NotFound);
    assert_eq!(kind(b.get_range("none", 0, &mut [])), ErrorKind::NotFound);
    assert_eq!(b.head("none").unwrap(), None);

    b.put("empty", b"", PutCond::IfAbsent).unwrap();
    assert_eq!(b.get_range("empty", 0, &mut buf).unwrap(), 0);
    assert_eq!(read(b, "empty"), b"");
}

/// Lists and deletes.
pub fn check_lists(b: &dyn BlobSpace) {
    // In the order of the bytes. `-` is before `/`, and `/` is before `0`.
    let names = ["l/a-b", "l/a/z", "l/a0", "l/b", "l/ü +%&<"];
    for n in names {
        b.put(n, n.as_bytes(), PutCond::IfAbsent).unwrap();
    }
    let all = |prefix: &str| {
        let mut out = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        for _ in 0..20 {
            let page = b.list(prefix, after.as_deref(), 2).unwrap();
            assert!(page.items.len() <= 2);
            out.extend(page.items);
            match page.next {
                Some(t) => after = Some(t),
                None => return out,
            }
        }
        panic!("the list has no end");
    };
    let want: Vec<_> = names
        .iter()
        .map(|n| (n.to_string(), n.len() as u64))
        .collect();
    assert_eq!(all("l/"), want);
    assert_eq!(all("l/a"), want[..3]);
    assert!(all("l/none").is_empty());

    // The token stays good when its name is removed.
    let page = b.list("l/", None, 2).unwrap();
    b.delete(&["l/a/z", "l/none"]).unwrap();
    let rest = b.list("l/", page.next.as_deref(), 10).unwrap();
    assert_eq!((rest.items, rest.next), (want[2..].to_vec(), None));
    b.delete(&names).unwrap();
    assert!(all("l/").is_empty());
}

/// Compare and swap.
pub fn check_refs(r: &dyn RefSpace) {
    assert_eq!(r.get("head").unwrap(), None);
    let a = r.cas("head", None, b"A").unwrap();
    assert_eq!(kind(r.cas("head", None, b"B")), ErrorKind::CasConflict);
    assert_eq!(r.get("head").unwrap(), Some((b"A".to_vec(), a.clone())));
    let b = r.cas("head", Some(&a), b"B").unwrap();
    let again = r.cas("head", Some(&b), b"A").unwrap();
    assert!(again != a, "the same value has the same version two times");
    assert_eq!(kind(r.cas("head", Some(&a), b"C")), ErrorKind::CasConflict);
    assert_eq!(r.get("head").unwrap(), Some((b"A".to_vec(), again.clone())));
    assert_eq!(kind(r.cas("none", Some(&a), b"C")), ErrorKind::CasConflict);
    r.cas("empty", None, b"").unwrap();
    assert_eq!(r.get("empty").unwrap().unwrap().0, b"");
}

type Parts = Vec<(u32, Version)>;

/// Starts an upload and sends its parts.
fn send(b: &dyn BlobSpace, key: &str, parts: &[Vec<u8>]) -> (UploadId, Parts) {
    let u = b.upload_begin(key).unwrap();
    let list = (1..)
        .zip(parts)
        .map(|(n, p)| (n, b.upload_part(&u, n, p).unwrap()))
        .collect();
    (u, list)
}

/// A whole upload, and one that loses the race for the name.
pub fn check_uploads(b: &dyn BlobSpace) {
    let parts = [part(1, 5 * MIB), part(2, 5 * MIB), part(3, 100)];
    let whole = parts.concat();
    let (u, list) = send(b, "u/x", &parts);
    assert_eq!(b.head("u/x").unwrap(), None, "a blob before its complete");
    assert_eq!(uploads(b), [("u/x".to_string(), u.clone())]);
    let v = b.upload_complete(&u, &list, PutCond::IfAbsent).unwrap();
    assert_eq!(b.head("u/x").unwrap(), Some((whole.len() as u64, v)));
    assert!(read(b, "u/x") == whole);
    assert!(uploads(b).is_empty());

    // The name is taken, so each of these loses.
    let old = Version(b"\"00000000000000000000000000000000\"".to_vec());
    for (cond, want) in [
        (PutCond::IfAbsent, ErrorKind::AlreadyExists),
        (PutCond::IfMatch(&old), ErrorKind::CasConflict),
    ] {
        let (u, list) = send(b, "u/x", &parts[2..]);
        assert_eq!(kind(b.upload_complete(&u, &list, cond)), want, "{cond:?}");
        assert!(read(b, "u/x") == whole, "{cond:?}");
        b.upload_abort(&u).unwrap();
    }
}

/// A copy of a range is a part.
pub fn check_copy(b: &dyn BlobSpace) {
    let (src, off) = (part(6, 5 * MIB + 200), 100);
    b.put("c/ src+%", &src, PutCond::Always).unwrap();
    let u = b.upload_begin("c/copy").unwrap();
    let copied = b
        .upload_copy_part(&u, 1, "c/ src+%", off as u64, 5 * MIB as u64)
        .unwrap();
    let tail = b.upload_part(&u, 2, b"tail").unwrap();
    let list = [(1, copied), (2, tail)];
    b.upload_complete(&u, &list, PutCond::Always).unwrap();
    assert!(read(b, "c/copy") == [&src[off..off + 5 * MIB], b"tail"].concat());
}

/// A part that is too small and not the last one, and an upload that is gone.
pub fn check_small_part(b: &dyn BlobSpace) {
    let (u, list) = send(b, "s/small", &[part(4, 100), part(5, 100)]);
    assert_eq!(
        kind(b.upload_complete(&u, &list, PutCond::Always)),
        ErrorKind::Unsupported
    );
    assert_eq!(b.head("s/small").unwrap(), None);
    b.upload_abort(&u).unwrap();
    assert_eq!(kind(b.upload_part(&u, 1, b"x")), ErrorKind::NotFound);
}

/// A process leaves two uploads. The next one finds them when it opens the
/// store, and drops them.
pub fn check_left_uploads(make: &dyn Fn() -> Arc<S3World>) {
    let w = make();
    let (one, _) = send(&*w, "left/1", &[part(1, 5 * MIB)]);
    let (two, _) = send(&*w, "left/2", &[]);
    drop(w);
    let w = make();
    let left = uploads(&*w);
    let want = [("left/1".to_string(), one), ("left/2".to_string(), two)];
    assert_eq!(left, want);
    for (_, u) in left {
        w.upload_abort(&u).unwrap();
    }
    assert!(uploads(&*w).is_empty());
    assert_eq!(w.head("left/1").unwrap(), None);
}

/// The log, and no look at another prefix.
pub fn check_rest(w: &S3World, endpoint: &str) {
    let log = w.log().unwrap();
    log.append(b"rec").unwrap();
    log.sync().unwrap();
    w.crash();
    let mut seen = Vec::new();
    log.read(Lsn(0), &mut |l, r| {
        seen.push((l, r.to_vec()));
        Ok(true)
    })
    .unwrap();
    assert_eq!(seen, [(Lsn(0), b"rec".to_vec())]);

    w.put("mine", b"x", PutCond::Always).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let other = world(endpoint, &new_prefix("other"), dir.path());
    assert!(other.list("", None, 10).unwrap().items.is_empty());
    assert!(uploads(&*other).is_empty());
}

/// Every call of the world. Each area has a prefix of its own, and a failed
/// area does not stop the others, so one run shows all of them.
pub fn check_world(endpoint: &str) {
    type Area<'a> = (&'a str, &'a dyn Fn(&S3World));
    let areas: [Area<'_>; 8] = [
        ("blobs", &|w| check_blobs(w)),
        ("lists", &|w| check_lists(w)),
        ("refs", &|w| check_refs(w)),
        ("uploads", &|w| check_uploads(w)),
        ("copy", &|w| check_copy(w)),
        ("small-part", &|w| check_small_part(w)),
        ("log", &|w| check_rest(w, endpoint)),
        ("left-uploads", &|w| {
            check_left_uploads(&|| {
                let Location::S3 { target, local } = w.location() else {
                    panic!("not a place on S3");
                };
                S3World::new(target, &local).unwrap()
            })
        }),
    ];
    let mut bad = Vec::new();
    for (name, check) in areas {
        let dir = tempfile::tempdir().unwrap();
        let w = world(endpoint, &new_prefix(name), dir.path());
        if catch_unwind(AssertUnwindSafe(|| check(&w))).is_err() {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "these areas failed: {bad:?}");
}

/// The property `root_after_objects`, with the stub, on this server.
pub fn check_stub(endpoint: &str) {
    let endpoint = endpoint.to_string();
    let dir = tempfile::tempdir().unwrap();
    let local = dir.path().to_path_buf();
    let lab = Lab {
        candidate: Box::new(lab_stub::Stub::default()),
        world: Box::new(move |_| {
            let prefix = new_prefix("stub");
            world(&endpoint, &prefix, &local.join(&prefix))
        }),
        scale: Scale::Small,
    };
    let all = lab_conformance::all();
    let p = all.iter().find(|p| p.name == "root_after_objects").unwrap();
    for model in lab.models(p) {
        assert_eq!((p.run)(&lab, model), Outcome::Pass);
    }
}
