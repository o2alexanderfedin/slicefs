//! The backend on a small S3 server in this process. No Docker is needed.

mod common;
#[path = "common/stub.rs"]
mod stub_server;

use common::{config, handle};
use std::time::Duration;
use storage::conformance as c;
use storage::{ErrorKind, PackId, Packs, Result, RetireList, RootKey, Roots, Version};
use storage_s3::{S3Config, S3Store};
use stub_server::{error, ok, reply, Object, Reply, Store, Stub};

fn setup() -> (Stub, S3Store) {
    let stub = Stub::start();
    let s = S3Store::connect(config(&stub.url, "a", "b")).unwrap();
    (stub, s)
}

#[track_caller]
fn fails<T>(r: Result<T>, kind: ErrorKind) {
    match r {
        Ok(_) => panic!("{kind:?} is expected, but it worked"),
        Err(e) => assert_eq!(e.kind, kind, "{e}"),
    }
}

fn id(num: u64, len: u64) -> PackId {
    PackId { num, len }
}

fn read(s: &S3Store, id: PackId) -> Vec<u8> {
    let mut b = vec![0; 100];
    let n = s.read(id, 0, &mut b).unwrap();
    b.truncate(n);
    b
}

/// Another writer, which has its own mark.
fn other(s: &mut Store, key: &str) {
    let mut data = vec![7; 24];
    data.extend_from_slice(b"other");
    let mark = Some("other".to_string());
    s.objects.insert(key.to_string(), Object { data, mark });
}

#[test]
fn conformance() {
    let stub = Stub::start();
    let dir = tempfile::tempdir().unwrap();
    let cfg = config(&stub.url, "a", "b");
    handle(&cfg).0.barrier().unwrap();
    S3Store::connect(cfg.clone())
        .unwrap()
        .create_bucket()
        .unwrap();
    c::store(&|| handle(&cfg), dir.path(), 3);
    let mut cfg = cfg;
    cfg.prefix.push('x');
    c::root_create_race(&|| handle(&cfg));
}

#[test]
fn the_bucket() {
    let (stub, s) = setup();
    stub.fault("PUT ", |_, _| {
        Some(error("409 Conflict", "BucketAlreadyOwnedByYou"))
    });
    s.create_bucket().unwrap();
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(s.create_bucket(), ErrorKind::Io);
}

#[test]
fn wrong_settings() {
    let good = config("http://127.0.0.1:1", "a", "b");
    let bad = |f: fn(&mut S3Config)| {
        let mut c = good.clone();
        f(&mut c);
        fails(S3Store::connect(c), ErrorKind::Unsupported);
    };
    bad(|c| c.endpoint = "https://127.0.0.1:1".into());
    bad(|c| c.endpoint = "http://10.0.0.1:1".into());
    bad(|c| c.prefix = "a/b".into());
    bad(|c| c.prefix = "..".into());
    bad(|c| c.prefix = String::new());
    bad(|c| c.page = 0);
    bad(|c| c.page = 1001);
    S3Store::connect(good).unwrap();
}

/// The answers that a write can get after its work is done.
fn lost_answers() -> Vec<fn(&mut Store, &stub_server::Request) -> Option<Reply>> {
    vec![
        // No reply.
        |s, r| {
            s.answer(r);
            None
        },
        // A server error.
        |s, r| {
            s.answer(r);
            Some(error("500 Internal Server Error", "InternalError"))
        },
        // The error of a proxy.
        |s, r| {
            s.answer(r);
            Some(reply("503 Service Unavailable"))
        },
        // Something in between made the request twice, so the second one
        // met the object of the first one.
        |s, r| {
            s.answer(r);
            Some(error("412 Precondition Failed", "PreconditionFailed"))
        },
        |s, r| {
            s.answer(r);
            Some(error("409 Conflict", "ConditionalRequestConflict"))
        },
        // A good status that has no meaning.
        |s, r| {
            s.answer(r);
            Some(reply("200 OK"))
        },
    ]
}

#[test]
fn a_write_with_a_lost_answer_is_found_by_its_mark() {
    for (n, fault) in lost_answers().into_iter().enumerate() {
        let (stub, s) = setup();
        let a = id(1, 3);
        stub.fault("PUT ", fault);
        s.write(a, b"abc").unwrap();
        assert_eq!(read(&s, a), b"abc", "{n}");

        let b = id(2, 0);
        let mut w = s.begin(b).unwrap();
        stub.fault("PUT ", fault);
        // A part is only sent again.
        s.part(&mut w, b"part").ok();
        if w.tags.is_empty() {
            s.part(&mut w, b"part").unwrap();
        }
        stub.fault("POST ", fault);
        s.finish(&w).unwrap();
        assert_eq!(read(&s, b), b"part", "{n}");

        stub.fault("PUT ", fault);
        let v = s.swap(RootKey::Head, None, b"one").unwrap();
        stub.fault("PUT ", fault);
        let v2 = s.swap(RootKey::Head, Some(&v), b"two").unwrap();
        assert_ne!(v, v2);
        assert_eq!(s.get(RootKey::Head).unwrap(), Some((b"two".to_vec(), v2)));
        assert_eq!(stub.faults_left(), 0, "{n}");
    }
}

#[test]
fn a_write_that_was_lost_on_its_way_is_made_again() {
    let (stub, s) = setup();
    let never = |_: &mut Store, _: &stub_server::Request| None;
    stub.fault("PUT ", never);
    s.write(id(1, 3), b"abc").unwrap();
    let mut w = s.begin(id(2, 0)).unwrap();
    stub.fault("PUT ", never);
    s.part(&mut w, b"abc").unwrap();
    stub.fault("POST ", never);
    s.finish(&w).unwrap();
    stub.fault("PUT ", never);
    let v = s.swap(RootKey::Head, None, b"1").unwrap();
    stub.fault("PUT ", never);
    s.swap(RootKey::Head, Some(&v), b"2").unwrap();
    assert_eq!(stub.faults_left(), 0);
    assert_eq!(read(&s, id(2, 0)), b"abc");
}

/// The work of this call was done, and then another writer came. Nobody can
/// tell from the value, so this is no conflict.
#[test]
fn a_swap_that_can_have_worked_is_never_a_plain_conflict() {
    let (stub, s) = setup();
    let v = s.swap(RootKey::Head, None, b"1").unwrap();
    stub.fault("PUT ", |s, r| {
        s.answer(r);
        other(s, &r.key);
        None
    });
    fails(s.swap(RootKey::Head, Some(&v), b"2"), ErrorKind::Ambiguous);
    // The same with a clear answer is a conflict.
    fails(
        s.swap(RootKey::Head, Some(&v), b"3"),
        ErrorKind::CasConflict,
    );
    // No answer at all, and then a clear one.
    let (stub, s) = setup();
    let v = s.swap(RootKey::Head, None, b"1").unwrap();
    stub.fault("PUT ", |_, _| None);
    stub.fault("PUT ", |s, r| {
        other(s, &r.key);
        Some(error("412 Precondition Failed", "PreconditionFailed"))
    });
    fails(s.swap(RootKey::Head, Some(&v), b"2"), ErrorKind::Ambiguous);
    // The look after the write fails too.
    for answer in [
        |_: &mut Store, _: &stub_server::Request| None,
        |_: &mut Store, _: &stub_server::Request| {
            Some(error("412 Precondition Failed", "PreconditionFailed"))
        },
    ] {
        let (stub, s) = setup();
        stub.fault("PUT ", answer);
        stub.fault("GET ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
        fails(s.swap(RootKey::Head, None, b"1"), ErrorKind::Ambiguous);
    }
    // A first try with no answer, and then no right to write.
    let (stub, s) = setup();
    stub.fault("PUT ", |_, _| None);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(s.swap(RootKey::Head, None, b"1"), ErrorKind::Ambiguous);
}

#[test]
fn another_writer_of_a_pack_is_found_by_its_mark() {
    let (stub, s) = setup();
    stub.fault("PUT ", |s, r| {
        other(s, &r.key);
        None
    });
    fails(s.write(id(1, 3), b"abc"), ErrorKind::AlreadyExists);
    let mut w = s.begin(id(2, 0)).unwrap();
    s.part(&mut w, b"abc").unwrap();
    stub.fault("POST ", |s, r| {
        other(s, &r.key);
        None
    });
    fails(s.finish(&w), ErrorKind::AlreadyExists);
}

#[test]
fn a_busy_server_gets_more_tries_and_then_nothing_has_changed() {
    let busy = |stub: &Stub, what: &str, n| {
        for _ in 0..n {
            stub.fault(what, |_, _| {
                Some(error("503 Service Unavailable", "SlowDown"))
            });
        }
    };
    let (stub, s) = setup();
    busy(&stub, "PUT ", 2);
    s.write(id(1, 1), b"a").unwrap();
    busy(&stub, "PUT ", 4);
    fails(s.write(id(2, 1), b"a"), ErrorKind::Transient);
    busy(&stub, "PUT ", 4);
    fails(s.swap(RootKey::Head, None, b"1"), ErrorKind::Transient);
    assert_eq!(s.get(RootKey::Head).unwrap(), None);
    // A server that only says 409 did nothing.
    for _ in 0..4 {
        stub.fault("PUT ", |_, _| {
            Some(error("409 Conflict", "ConditionalRequestConflict"))
        });
    }
    fails(s.swap(RootKey::Head, None, b"1"), ErrorKind::Transient);
    // A server that never answers.
    for _ in 0..4 {
        stub.fault("PUT ", |_, _| None);
    }
    fails(s.swap(RootKey::Head, None, b"1"), ErrorKind::Ambiguous);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(s.write(id(3, 1), b"a"), ErrorKind::Io);
    assert_eq!(stub.faults_left(), 0);
}

#[test]
fn parts_that_are_gone() {
    let (stub, s) = setup();
    let mut w = s.begin(id(1, 0)).unwrap();
    s.part(&mut w, b"a").unwrap();
    s.abort(&w).unwrap();
    fails(s.finish(&w), ErrorKind::NotFound);
    // With a lost answer before that, the pack can have been there.
    let mut w = s.begin(id(2, 0)).unwrap();
    s.part(&mut w, b"a").unwrap();
    stub.fault("POST ", |s, r| {
        s.answer(r);
        s.objects.remove(&r.key);
        None
    });
    fails(s.finish(&w), ErrorKind::Ambiguous);
    // A begin, an abort and a removal can be made again.
    for what in ["POST ", "DELETE ", "POST "] {
        stub.fault(what, |s, r| {
            s.answer(r);
            None
        });
    }
    let w = s.begin(id(3, 0)).unwrap();
    s.abort(&w).unwrap();
    s.write(id(3, 1), b"a").unwrap();
    s.remove(&[id(3, 1)]).unwrap();
    assert_eq!(stub.faults_left(), 0);
}

#[test]
fn strange_answers() {
    let (stub, s) = setup();
    s.write(id(1, 4), b"abcd").unwrap();
    let four = |stub: &Stub, what: &str, f: fn() -> Reply| {
        for _ in 0..4 {
            stub.fault(what, move |_, _| Some(f()));
        }
    };
    let get = |s: &S3Store| s.read(id(1, 4), 0, &mut [0; 2]);
    // The range is ignored, is another one, or the body is cut.
    four(&stub, "GET ", || ok("abcd"));
    fails(get(&s), ErrorKind::Transient);
    four(&stub, "GET ", || Reply {
        headers: vec![("content-range", "bytes 2-3/4".into())],
        ..ok("cd")
    });
    fails(get(&s), ErrorKind::Transient);
    four(&stub, "GET ", || Reply {
        headers: vec![("content-range", "bytes 0-0/4".into())],
        ..ok("a")
    });
    fails(get(&s), ErrorKind::Transient);
    four(&stub, "GET ", || Reply {
        headers: vec![("content-length", "9".into())],
        ..ok("a")
    });
    fails(get(&s), ErrorKind::Transient);
    // One bad answer is not seen.
    stub.fault("GET ", |_, _| None);
    assert_eq!(get(&s).unwrap(), 2);

    let more = || {
        ok("<ListBucketResult><Contents></Contents><IsTruncated>true</IsTruncated></ListBucketResult>")
    };
    stub.fault("GET ", move |_, _| Some(more()));
    fails(s.each(&mut |_, _| Ok(())), ErrorKind::Transient);
    four(&stub, "POST ", || {
        ok("<DeleteResult><Error><Key>k</Key><Code>InternalError</Code></Error></DeleteResult>")
    });
    fails(s.remove(&[id(1, 4)]), ErrorKind::Ambiguous);
    stub.fault("POST ", |_, _| {
        Some(ok(
            "<DeleteResult><Error><Key>k</Key><Code>NoSuchKey</Code></Error></DeleteResult>",
        ))
    });
    s.remove(&[id(1, 4)]).unwrap();
    four(&stub, "POST ", || {
        ok("<InitiateMultipartUploadResult></InitiateMultipartUploadResult>")
    });
    fails(s.begin(id(5, 0)).map(drop), ErrorKind::Ambiguous);
    four(&stub, "GET ", || {
        ok("a value with no ETag, longer than a mark")
    });
    fails(s.get(RootKey::Head), ErrorKind::Transient);
    four(&stub, "GET ", || Reply {
        headers: vec![("etag", "\"x\"".into()), ("content-length", "99".into())],
        ..ok("cut")
    });
    fails(s.get(RootKey::Head), ErrorKind::Transient);
    stub.fault("GET ", |_, _| {
        Some(Reply {
            headers: vec![("etag", "\"x\"".into())],
            ..ok("short")
        })
    });
    fails(s.get(RootKey::Head), ErrorKind::Corrupt);
    stub.fault("HEAD ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(s.read(id(1, 4), 0, &mut []), ErrorKind::Io);
    stub.fault("DELETE ", |_, _| {
        Some(error("403 Forbidden", "AccessDenied"))
    });
    let w = s.begin(id(6, 0)).unwrap();
    fails(s.abort(&w), ErrorKind::Io);
    assert_eq!(stub.faults_left(), 0);
}

/// The lifecycle rule of the bucket removed the parts of a live writer. It
/// publishes nothing, and it can start the pack again.
#[test]
fn parts_that_the_bucket_removed() {
    let (stub, s) = setup();
    let gone = |stub: &Stub, what: &str| {
        stub.fault(what, |_, _| Some(error("404 Not Found", "NoSuchUpload")));
    };
    let mut w = s.begin(id(1, 0)).unwrap();
    gone(&stub, "PUT ");
    fails(s.part(&mut w, b"abc"), ErrorKind::NotFound);
    let mut w = s.begin(id(1, 0)).unwrap();
    s.part(&mut w, b"abc").unwrap();
    gone(&stub, "POST ");
    fails(s.finish(&w), ErrorKind::NotFound);
    fails(s.read(id(1, 0), 0, &mut [0]), ErrorKind::NotFound);
    let mut w = s.begin(id(1, 0)).unwrap();
    s.part(&mut w, b"abc").unwrap();
    s.finish(&w).unwrap();
    assert_eq!(read(&s, id(1, 0)), b"abc");
    assert_eq!(stub.faults_left(), 0);
}

/// The client itself never sends a request again, and a list or a removal of
/// more items than a page is more than one request.
#[test]
fn each_call_sends_what_it_should() {
    let (stub, s) = setup();
    for n in 0..4 {
        s.write(id(n, 1), b"x").unwrap();
    }
    assert_eq!(stub.seen().len(), 4);
    s.each(&mut |_, _| Ok(())).unwrap();
    assert_eq!(stub.seen().len(), 2);
    s.remove(&[0, 1, 2, 3].map(|n| id(n, 1))).unwrap();
    assert_eq!(stub.seen().len(), 2);
    s.remove(&[]).unwrap();
    s.barrier_both().unwrap();
    assert_eq!(stub.seen().len(), 0);
    let wrong = Version(b"\"x\"".to_vec());
    fails(
        s.swap(RootKey::Head, Some(&wrong), b"x"),
        ErrorKind::CasConflict,
    );
    assert_eq!(stub.seen().len(), 2, "the write and the look");
}

trait Both {
    fn barrier_both(&self) -> Result<()>;
}

impl Both for S3Store {
    fn barrier_both(&self) -> Result<()> {
        Packs::barrier(self)?;
        Roots::barrier(self)
    }
}

/// A lost answer in the middle of a purge leaves a list that the next one
/// ends.
#[test]
fn a_purge_with_a_lost_answer() {
    let (stub, s) = setup();
    s.write(id(1, 1), b"x").unwrap();
    let l = RetireList::claim(&s, 1).unwrap();
    l.retire(&[id(1, 1)], 0).unwrap();
    for _ in 0..4 {
        stub.fault("POST ", |_, _| None);
    }
    let grace = Duration::from_millis(5);
    fails(l.purge(&s, 5, grace), ErrorKind::Ambiguous);
    assert_eq!(read(&s, id(1, 1)), b"x");
    assert_eq!(l.purge(&s, 5, grace).unwrap(), [id(1, 1)]);
    fails(s.read(id(1, 1), 0, &mut [0]), ErrorKind::NotFound);
}
