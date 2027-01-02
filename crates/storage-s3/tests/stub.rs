//! The backend on a small S3 server in this process. No Docker is needed.
//!
//! The waits between tries run on a runtime with `start_paused`: they cost no
//! real time.

mod common;
#[path = "common/stub.rs"]
mod stub_server;

use common::{config, paused_shared, paused_store, tokio_now};
use std::time::Duration;
use storage::conformance as c;
use std::io::{Read, Write};
use storage::{ErrorKind, PackName, Result, SharedPacks, SnapName, Space, Values, Version};
use storage_s3::{S3Config, S3Store};
use stub_server::{error, ok, reply, Object, Reply, Store, Stub};

fn setup() -> (Stub, S3Store) {
    let stub = Stub::start();
    let (s, _) = paused_store(config(&stub.url, "a", "b"));
    (stub, s)
}

#[track_caller]
fn fails<T>(r: Result<T>, kind: ErrorKind) {
    match r {
        Ok(_) => panic!("{kind:?} is expected, but it worked"),
        Err(e) => assert_eq!(e.kind, kind, "{e}"),
    }
}

fn name(num: u64, len: u64) -> PackName {
    PackName {
        key: c::test_key(num, &[]),
        len,
    }
}

/// Another writer, which has its own mark.
fn other(s: &mut Store, key: &str) {
    let mut data = vec![7; 24];
    data.extend_from_slice(b"other");
    let mark = Some("other".to_string());
    s.objects.insert(key.to_string(), Object { data, mark });
}

#[test]
fn shared_conformance() {
    let stub = Stub::start();
    let cfg = config(&stub.url, "a", "b");
    c::shared(&|| paused_shared(&cfg), true);
    // D-08, D-16: each PUT of a pack is create-once, at `PREFIX/pack/<h2>/<hex>`,
    // and no pack key got two PUTs that stored.
    let packs: Vec<_> = stub.puts().into_iter().filter(|p| p.key.contains("/pack/")).collect();
    assert!(packs.len() > 5, "{packs:?}");
    let mut stored = std::collections::BTreeSet::new();
    for p in &packs {
        assert_eq!(p.if_none_match.as_deref(), Some("*"), "{p:?}");
        assert_eq!(p.if_match, None, "{p:?}");
        let path = p.key.strip_prefix(&format!("{}/pack/", cfg.prefix)).unwrap();
        assert!(storage::PackKey::of_path(path).is_some(), "{p:?}");
        assert!(!p.stored || stored.insert(p.key.clone()), "a second PUT stored {p:?}");
    }
    assert!(packs.iter().any(|p| !p.stored), "the conformance writes a key twice");
}

/// The S3 backend skips keys of another form under `PREFIX/snap/`.
#[test]
fn snapshot_object_conformance() {
    let stub = Stub::start();
    let cfg = config(&stub.url, "a", "b");
    let (s, _) = paused_store(cfg.clone());
    let spools = tempfile::tempdir().unwrap();
    let stray = || {
        let key = c::test_key(7, b"stray").to_string();
        let wrong = if &key[2..4] == "00" { "01" } else { "00" };
        for bad in [
            "x".to_string(),
            "ab/x".to_string(),
            format!("{wrong}/{key}"),
            format!("{}/{}", &key[2..4], key.to_uppercase()),
            format!("{}/{key}/x", &key[2..4]),
        ] {
            let at = format!("{}/snap/{bad}", cfg.prefix);
            let status = raw_put(&stub.url, &cfg.bucket, &at, b"x");
            assert!(status.contains(" 200 "), "{status}");
        }
    };
    c::snap_objects(&s, spools.path(), &stray);
}

/// Sends a PUT of `body` to `key` with `If-None-Match: *`, past the client,
/// and gives the status line of the answer.
fn raw_put(url: &str, bucket: &str, key: &str, body: &[u8]) -> String {
    let addr = url.strip_prefix("http://").unwrap();
    let mut conn = std::net::TcpStream::connect(addr).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let head = format!(
        "PUT /{bucket}/{key} HTTP/1.1\r\nhost: {addr}\r\nif-none-match: *\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    conn.write_all(head.as_bytes()).unwrap();
    conn.write_all(body).unwrap();
    let mut answer = String::new();
    conn.read_to_string(&mut answer).unwrap();
    answer.lines().next().unwrap_or_default().to_string()
}

/// D-08, D-16: a pack key is written once. A second PUT of the key with other
/// bytes gets 412, and the first bytes stay. A second write through the
/// backend gives an error, not Ok: its read-back finds no mark of its own.
#[test]
fn a_second_put_of_a_pack_key_is_refused() {
    let stub = Stub::start();
    let cfg = config(&stub.url, "a", "b");
    let (s, _) = paused_store(cfg.clone());
    let p = name(1, 3);
    SharedPacks::write(&s, p, b"abc").unwrap();
    let key = format!("{}/pack/{}", cfg.prefix, p.key.path());
    assert!(stub.objects_have(&key), "the key is PREFIX/pack/<h2>/<hex>");
    let status = raw_put(&stub.url, &cfg.bucket, &key, b"xyz");
    assert!(status.contains(" 412 "), "{status}");
    let mut b = [0; 3];
    assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 3);
    assert_eq!(&b, b"abc");
    fails(SharedPacks::write(&s, p, b"xyz"), ErrorKind::AlreadyExists);
    assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 3);
    assert_eq!(&b, b"abc");
    let stored: Vec<bool> = stub.puts().iter().filter(|q| q.key == key).map(|q| q.stored).collect();
    assert_eq!(stored, [true, false, false]);
}

/// D-16: the answer of a pack PUT is lost after the store took it. The
/// read-back finds the mark of this write, so the write gives Ok.
#[test]
fn a_lost_answer_on_a_pack_is_found_by_its_mark() {
    let (stub, s) = setup();
    let p = name(2, 3);
    stub.fault("PUT ", |s, r| {
        s.answer(r);
        None
    });
    SharedPacks::write(&s, p, b"abc").unwrap();
    assert_eq!(stub.faults_left(), 0);
    let mut b = [0; 3];
    assert_eq!(SharedPacks::read(&s, p, 0, &mut b).unwrap(), 3);
    assert_eq!(&b, b"abc");
    let puts = stub.puts();
    assert_eq!(puts.len(), 1, "the request is sent one time: {puts:?}");
    assert!(puts[0].stored && puts[0].if_none_match.as_deref() == Some("*"));
}

/// A pack name is sent one time, whatever the answer is.
#[test]
fn a_shared_pack_is_sent_one_time() {
    let (stub, s) = setup();
    let name = |num| name(num, 3);
    let puts = |stub: &Stub| stub.seen().iter().filter(|r| r.starts_with("PUT")).count();
    for (n, fault) in lost_answers().into_iter().enumerate() {
        stub.fault("PUT ", fault);
        SharedPacks::write(&s, name(n as u64), b"abc").unwrap();
        assert_eq!(puts(&stub), 1, "{n}");
    }
    stub.fault("PUT ", |_, _| None);
    fails(
        SharedPacks::write(&s, name(90), b"abc"),
        ErrorKind::Ambiguous,
    );
    assert_eq!(puts(&stub), 1);
    stub.fault("PUT ", |_, _| {
        Some(error("503 Service Unavailable", "SlowDown"))
    });
    fails(
        SharedPacks::write(&s, name(91), b"abc"),
        ErrorKind::Transient,
    );
    assert_eq!(puts(&stub), 1);
    stub.fault("PUT ", |s, r| {
        other(s, &r.key);
        None
    });
    fails(
        SharedPacks::write(&s, name(92), b"abc"),
        ErrorKind::AlreadyExists,
    );
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(SharedPacks::write(&s, name(93), b"abc"), ErrorKind::Io);
    assert_eq!(stub.faults_left(), 0);
}

/// No error text has the keys.
#[test]
fn the_keys_are_in_no_error() {
    let stub = Stub::start();
    let s = S3Store::connect(config(&stub.url, "ACCESSKEYTEXT", "SECRETKEYTEXT")).unwrap();
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    let a = SharedPacks::write(&s, name(1, 1), b"a").unwrap_err();
    drop(stub);
    for text in [a.to_string(), format!("{a:?}")] {
        assert!(!text.contains("KEYTEXT"), "{text}");
    }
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
    bad(|c| c.endpoint = Some("ftp://127.0.0.1:1".into()));
    for other in [
        "10.0.0.1:1",
        "127.0.0.1.example.com",
        "localhost.example.com:1",
    ] {
        let mut c = good.clone();
        c.endpoint = Some(format!("http://{other}"));
        fails(S3Store::connect(c.clone()), ErrorKind::Unsupported);
        c.allow_http = true;
        S3Store::connect(c.clone()).unwrap();
        c.allow_http = false;
        c.endpoint = Some(format!("https://{other}"));
        S3Store::connect(c).unwrap();
    }
    let mut c = good.clone();
    c.ca_file = Some("Cargo.toml/x".into());
    fails(S3Store::connect(c.clone()), ErrorKind::Io);
    // A file with no certificate, and one with a wrong one.
    for text in [
        "",
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ca = dir.path().join("ca");
        std::fs::write(&ca, text).unwrap();
        c.ca_file = Some(ca);
        fails(S3Store::connect(c.clone()), ErrorKind::Unsupported);
    }
    let mut c = good.clone();
    c.prefix = "a/b.c/d-e".into();
    S3Store::connect(c).unwrap();
    bad(|c| c.prefix = "/a".into());
    bad(|c| c.prefix = "a//b".into());
    bad(|c| c.prefix = "a/..".into());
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
        stub.fault("PUT ", fault);
        let v = Values::swap(&s, Space::Name, "k", None, b"one").unwrap();
        stub.fault("PUT ", fault);
        let v2 = Values::swap(&s, Space::Name, "k", Some(&v), b"two").unwrap();
        assert_ne!(v, v2);
        let got = Values::get(&s, Space::Name, "k").unwrap();
        assert_eq!(got, Some((b"two".to_vec(), v2)), "{n}");
        assert_eq!(stub.faults_left(), 0, "{n}");
    }
}

#[test]
fn a_write_that_was_lost_on_its_way_is_made_again() {
    let (stub, s) = setup();
    let never = |_: &mut Store, _: &stub_server::Request| None;
    stub.fault("PUT ", never);
    let v = Values::swap(&s, Space::Name, "k", None, b"1").unwrap();
    stub.fault("PUT ", never);
    Values::swap(&s, Space::Name, "k", Some(&v), b"2").unwrap();
    assert_eq!(stub.faults_left(), 0);
    let got = Values::get(&s, Space::Name, "k").unwrap();
    assert_eq!(got.map(|(v, _)| v), Some(b"2".to_vec()));
}

/// The work of this call was done, and then another writer came. Nobody can
/// tell from the value, so this is no conflict.
#[test]
fn a_swap_that_can_have_worked_is_never_a_plain_conflict() {
    let (stub, s) = setup();
    let v = Values::swap(&s, Space::Name, "k", None, b"1").unwrap();
    stub.fault("PUT ", |s, r| {
        s.answer(r);
        other(s, &r.key);
        None
    });
    fails(Values::swap(&s, Space::Name, "k", Some(&v), b"2"), ErrorKind::Ambiguous);
    // The same with a clear answer is a conflict.
    fails(
        Values::swap(&s, Space::Name, "k", Some(&v), b"3"),
        ErrorKind::CasConflict,
    );
    // No answer at all, and then a clear one.
    let (stub, s) = setup();
    let v = Values::swap(&s, Space::Name, "k", None, b"1").unwrap();
    stub.fault("PUT ", |_, _| None);
    stub.fault("PUT ", |s, r| {
        other(s, &r.key);
        Some(error("412 Precondition Failed", "PreconditionFailed"))
    });
    fails(Values::swap(&s, Space::Name, "k", Some(&v), b"2"), ErrorKind::Ambiguous);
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
        fails(Values::swap(&s, Space::Name, "k", None, b"1"), ErrorKind::Ambiguous);
    }
    // A first try with no answer, and then no right to write.
    let (stub, s) = setup();
    stub.fault("PUT ", |_, _| None);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(Values::swap(&s, Space::Name, "k", None, b"1"), ErrorKind::Ambiguous);
}

/// The steps of a busy, conflicting and silent server.
fn busy_server(stub: &Stub, s: &S3Store) {
    let busy = |what: &str, n| {
        for _ in 0..n {
            stub.fault(what, |_, _| {
                Some(error("503 Service Unavailable", "SlowDown"))
            });
        }
    };
    busy("PUT ", 2);
    Values::swap(s, Space::Name, "a", None, b"1").unwrap();
    busy("PUT ", 4);
    fails(Values::swap(s, Space::Name, "k", None, b"1"), ErrorKind::Transient);
    assert_eq!(Values::get(s, Space::Name, "k").unwrap(), None);
    // A server that only says 409 did nothing.
    for _ in 0..4 {
        stub.fault("PUT ", |_, _| {
            Some(error("409 Conflict", "ConditionalRequestConflict"))
        });
    }
    fails(Values::swap(s, Space::Name, "k", None, b"1"), ErrorKind::Transient);
    // A server that never answers.
    for _ in 0..4 {
        stub.fault("PUT ", |_, _| None);
    }
    fails(Values::swap(s, Space::Name, "k", None, b"1"), ErrorKind::Ambiguous);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(Values::swap(s, Space::Name, "k", None, b"1"), ErrorKind::Io);
    assert_eq!(stub.faults_left(), 0);
}

#[test]
fn a_busy_server_gets_more_tries_and_then_nothing_has_changed() {
    let (stub, s) = setup();
    busy_server(&stub, &s);
}

#[test]
fn a_busy_server_waits_on_paused_time() {
    let stub = Stub::start();
    let (s, rt) = paused_store(config(&stub.url, "a", "b"));
    let before = tokio_now(&rt);
    busy_server(&stub, &s);
    // Two waits of the first swap: 20 ms and 80 ms. Three calls end with no
    // more tries: 20 + 80 + 320 + 1280 ms each.
    let least = Duration::from_millis(100 + 3 * 1700);
    let waited = tokio_now(&rt) - before;
    assert!(
        waited >= least,
        "the backoff did not wait on tokio time: {waited:?} is less than {least:?}"
    );
}

#[test]
fn a_busy_swap_waits_on_paused_time() {
    let stub = Stub::start();
    let (s, rt) = paused_store(config(&stub.url, "a", "b"));
    let busy = |n| {
        for _ in 0..n {
            stub.fault("DELETE ", |_, _| {
                Some(error("503 Service Unavailable", "SlowDown"))
            });
        }
    };
    let v = Values::swap(&s, Space::Name, "k", None, b"1").unwrap();
    // Two busy answers: waits of 20 ms and 80 ms, then the delete works.
    let before = tokio_now(&rt);
    busy(2);
    Values::remove_if(&s, Space::Name, "k", &v).unwrap();
    let waited = tokio_now(&rt) - before;
    let least = Duration::from_millis(100);
    assert!(waited >= least, "{waited:?} is less than {least:?}");
    // Four busy answers: all four waits (20 + 80 + 320 + 1280 ms), no more
    // tries, and the value is still there.
    let v = Values::swap(&s, Space::Name, "k", None, b"2").unwrap();
    let before = tokio_now(&rt);
    busy(4);
    fails(Values::remove_if(&s, Space::Name, "k", &v), ErrorKind::Ambiguous);
    let waited = tokio_now(&rt) - before;
    let least = Duration::from_millis(1700);
    assert!(waited >= least, "{waited:?} is less than {least:?}");
    assert_eq!(Values::get(&s, Space::Name, "k").unwrap().unwrap().0, b"2");
    assert_eq!(stub.faults_left(), 0);
}

/// A removal with a lost answer is made again.
#[test]
fn a_removal_can_be_made_again() {
    let (stub, s) = setup();
    stub.fault("POST ", |s, r| {
        s.answer(r);
        None
    });
    SharedPacks::write(&s, name(3, 1), b"a").unwrap();
    SharedPacks::remove(&s, &[name(3, 1)]).unwrap();
    assert_eq!(stub.faults_left(), 0);
    fails(
        SharedPacks::read(&s, name(3, 1), 0, &mut [0]),
        ErrorKind::NotFound,
    );
}

#[test]
fn strange_answers() {
    let (stub, s) = setup();
    SharedPacks::write(&s, name(1, 4), b"abcd").unwrap();
    let four = |stub: &Stub, what: &str, f: fn() -> Reply| {
        for _ in 0..4 {
            stub.fault(what, move |_, _| Some(f()));
        }
    };
    let get = |s: &S3Store| SharedPacks::read(s, name(1, 4), 0, &mut [0; 2]);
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
    fails(SharedPacks::each(&s, &mut |_| Ok(())), ErrorKind::Transient);
    four(&stub, "POST ", || {
        ok("<DeleteResult><Error><Key>k</Key><Code>InternalError</Code></Error></DeleteResult>")
    });
    fails(SharedPacks::remove(&s, &[name(1, 4)]), ErrorKind::Ambiguous);
    stub.fault("POST ", |_, _| {
        Some(ok(
            "<DeleteResult><Error><Key>k</Key><Code>NoSuchKey</Code></Error></DeleteResult>",
        ))
    });
    SharedPacks::remove(&s, &[name(1, 4)]).unwrap();
    four(&stub, "GET ", || {
        ok("a value with no ETag, longer than a mark")
    });
    fails(Values::get(&s, Space::Name, "k"), ErrorKind::Transient);
    four(&stub, "GET ", || Reply {
        headers: vec![("etag", "\"x\"".into()), ("content-length", "99".into())],
        ..ok("cut")
    });
    fails(Values::get(&s, Space::Name, "k"), ErrorKind::Transient);
    stub.fault("GET ", |_, _| {
        Some(Reply {
            headers: vec![("etag", "\"x\"".into())],
            ..ok("short")
        })
    });
    fails(Values::get(&s, Space::Name, "k"), ErrorKind::Corrupt);
    stub.fault("HEAD ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(SharedPacks::read(&s, name(1, 4), 0, &mut []), ErrorKind::Io);
    assert_eq!(stub.faults_left(), 0);
}

/// The client itself never sends a request again, and a list or a removal of
/// more items than a page is more than one request.
#[test]
fn each_call_sends_what_it_should() {
    let (stub, s) = setup();
    for n in 0..4 {
        SharedPacks::write(&s, name(n, 1), b"x").unwrap();
    }
    assert_eq!(stub.seen().len(), 4);
    SharedPacks::each(&s, &mut |_| Ok(())).unwrap();
    assert_eq!(stub.seen().len(), 2);
    SharedPacks::remove(&s, &[0, 1, 2, 3].map(|n| name(n, 1))).unwrap();
    assert_eq!(stub.seen().len(), 2);
    SharedPacks::remove(&s, &[]).unwrap();
    assert_eq!(stub.seen().len(), 0);
    let wrong = Version(b"\"x\"".to_vec());
    fails(
        Values::swap(&s, Space::Name, "k", Some(&wrong), b"x"),
        ErrorKind::CasConflict,
    );
    assert_eq!(stub.seen().len(), 2, "the write and the look");
}

const MIB: usize = 1 << 20;

/// A spool file of `len` bytes that depend on `seed`, its name and its bytes.
fn spool(seed: u64, len: usize) -> (std::fs::File, SnapName, Vec<u8>) {
    let data: Vec<u8> = (0..len).map(|i| ((i as u64 / 7) ^ seed).wrapping_mul(31) as u8).collect();
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(&data).unwrap();
    let name = SnapName {
        key: c::test_key(seed, &[]),
        len: len as u64,
    };
    (f, name, data)
}

/// Reads `len` bytes at `off` of a snapshot object.
fn snap_bytes(s: &S3Store, name: SnapName, off: usize, len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    let n = SharedPacks::snap_read(s, name, off as u64, &mut b).unwrap();
    b.truncate(n);
    b
}

/// D-09, D-18: an object above one part goes up as a multipart upload from
/// its spool file: parts of 16 MiB and the rest, one complete with
/// `If-None-Match: *`, no upload left open.
#[test]
fn a_big_snapshot_object_goes_up_in_parts() {
    let stub = Stub::start();
    let cfg = config(&stub.url, "a", "b");
    let (s, _) = paused_store(cfg.clone());
    let (f, name, data) = spool(1, 40 * MIB);
    SharedPacks::snap_write(&s, name, &f).unwrap();
    let mut sizes = stub.parts();
    sizes.sort_unstable();
    assert_eq!(sizes, [8 * MIB, 16 * MIB, 16 * MIB]);
    assert_eq!(stub.completes(), [Some("*".to_string())]);
    assert_eq!(stub.open_uploads(), 0);
    let key = format!("{}/snap/{}", cfg.prefix, name.key.path());
    assert!(stub.objects_have(&key), "the key is PREFIX/snap/<h2>/<hex>");
    for (off, len) in [(0, 1000), (16 * MIB - 500, 1000), (40 * MIB - 700, 1000)] {
        let got = snap_bytes(&s, name, off, len);
        assert_eq!(got, data[off..(off + len).min(data.len())], "at {off}");
    }
    let mut all = Vec::new();
    SharedPacks::snap_each(&s, &mut |n| {
        all.push(n);
        Ok(())
    })
    .unwrap();
    assert_eq!(all, [name]);
    // A small object goes up with one PUT with the condition.
    let (f, small, _) = spool(2, 1000);
    SharedPacks::snap_write(&s, small, &f).unwrap();
    let puts = stub.puts();
    assert_eq!(puts.len(), 1, "{puts:?}");
    assert!(puts[0].stored && puts[0].if_none_match.as_deref() == Some("*"));
    assert_eq!(stub.parts().len(), 3, "no part for a small object");
}

/// D-08, D-16: a second write of a snapshot key with other bytes is refused
/// on the complete, its upload is aborted, and the first bytes stay.
#[test]
fn a_snapshot_key_is_created_once() {
    let (stub, s) = setup();
    let (f, name, data) = spool(3, 17 * MIB);
    SharedPacks::snap_write(&s, name, &f).unwrap();
    let (other, _, _) = spool(4, 17 * MIB);
    fails(SharedPacks::snap_write(&s, name, &other), ErrorKind::AlreadyExists);
    assert_eq!(stub.completes().len(), 2);
    assert_eq!(stub.open_uploads(), 0, "the refused upload is aborted");
    assert_eq!(snap_bytes(&s, name, 17 * MIB - 100, 100), data[17 * MIB - 100..]);
    assert_eq!(snap_bytes(&s, name, 0, 100), data[..100]);
    // The small path is create-once too.
    let (f, small, first) = spool(5, 100);
    SharedPacks::snap_write(&s, small, &f).unwrap();
    let (other, _, _) = spool(6, 100);
    fails(SharedPacks::snap_write(&s, small, &other), ErrorKind::AlreadyExists);
    assert_eq!(snap_bytes(&s, small, 0, 100), first);
}

/// D-16: the answer of the complete is lost after the store took it. The
/// writer finds its own mark and gives Ok.
#[test]
fn a_lost_complete_is_found_by_its_mark() {
    let (stub, s) = setup();
    let (f, name, data) = spool(7, 20 * MIB);
    // The first POST makes the upload; the second one is the complete.
    stub.fault("POST ", |s, r| Some(s.answer(r)));
    stub.fault("POST ", |s, r| {
        s.answer(r);
        None
    });
    SharedPacks::snap_write(&s, name, &f).unwrap();
    assert_eq!(stub.faults_left(), 0);
    assert_eq!(stub.completes().len(), 1, "the complete is sent one time");
    assert_eq!(stub.open_uploads(), 0);
    assert_eq!(snap_bytes(&s, name, 20 * MIB - 10, 10), data[20 * MIB - 10..]);
}

/// T-48-15: a failed part aborts the upload, and nothing is at the key. An
/// object above 5 TiB is refused before a request.
#[test]
fn a_failed_part_aborts_the_upload() {
    let (stub, s) = setup();
    let (f, name, _) = spool(8, 20 * MIB);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(SharedPacks::snap_write(&s, name, &f), ErrorKind::Io);
    assert_eq!(stub.open_uploads(), 0, "the upload is aborted");
    assert!(stub.completes().is_empty());
    fails(SharedPacks::snap_read(&s, name, 0, &mut [0; 4]), ErrorKind::NotFound);
    stub.seen();
    let big = tempfile::tempfile().unwrap();
    big.set_len(storage::MAX_SNAP + 1).unwrap();
    let name = SnapName {
        key: c::test_key(9, &[]),
        len: storage::MAX_SNAP + 1,
    };
    fails(SharedPacks::snap_write(&s, name, &big), ErrorKind::Unsupported);
    assert_eq!(stub.seen(), Vec::<String>::new(), "no request");
}

// The normal regression checks exactly the same request, byte and cleanup
// invariants as the dedicated real-time A/B spike, without synthetic latency.
fn multipart_roundtrip(stub: &Stub, mib: usize) -> (Duration, usize, usize) {
    assert!((17..=128).contains(&mib));
    let cfg = config(&stub.url, "a", "b");
    let store = S3Store::connect(cfg.clone()).unwrap();
    let (f, name, data) = spool(41, mib * MIB);
    let start = std::time::Instant::now();
    store.snap_write(name, &f).unwrap();
    let elapsed = start.elapsed();
    let requests = stub.seen();
    let puts = requests.iter().filter(|r| r.starts_with("PUT ")).count();
    assert_eq!(puts, data.len().div_ceil(16 * MIB));
    assert_eq!(stub.completes(), [Some("*".to_string())]);
    assert_eq!(stub.open_uploads(), 0);
    assert_eq!(stub.object(&format!("{}/snap/{}", cfg.prefix, name.key.path())).unwrap(), data);
    (elapsed, requests.len(), puts)
}

#[test]
fn s3_multipart_roundtrip() {
    let stub = Stub::start();
    multipart_roundtrip(&stub, 40);
}

// Explicit real-time benchmark. The synthetic latency is outside the store
// mutex, so requests can overlap it. Ordinary correctness tests never sleep.
#[cfg(feature = "extended-tests")]
#[test]
fn s3_multipart_backend_ab() {
    let delay = std::env::var("SLICEFS_S3_AB_DELAY_MS")
        .ok().map(|v| v.parse::<u64>().unwrap()).unwrap_or(40);
    let mib = std::env::var("SLICEFS_S3_AB_MIB")
        .ok().map(|v| v.parse::<usize>().unwrap()).unwrap_or(40);
    let (stub, peak, _) = Stub::start_with_part_hook(move || {
        std::thread::sleep(Duration::from_millis(delay));
    });
    let (elapsed, requests, puts) = multipart_roundtrip(&stub, mib);
    println!("BACKEND_AB s3 server=stub delay_ms={delay} mib={mib} ns={} requests={requests} parts={puts} peak={}",
        elapsed.as_nanos(), peak.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn a_failed_concurrent_part_drains_before_abort() {
    use std::sync::{Arc, Condvar, Mutex};
    use std::sync::atomic::{AtomicBool, Ordering};
    // Forty MiB makes three parts. Respect the documented serial/limited
    // worker override while requiring every member of the first batch to
    // arrive before answering any of them.
    let expected = std::env::var("SLICEFS_S3_MULTIPART_WORKERS")
        .ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(4).clamp(1, 3);
    let arrivals = Arc::new((Mutex::new(0usize), Condvar::new()));
    let timed_out = Arc::new(AtomicBool::new(false));
    let timeout = timed_out.clone();
    let (stub, peak, abort_while_active) = Stub::start_with_part_hook(move || {
        let (count, ready) = &*arrivals;
        let mut count = count.lock().unwrap();
        *count += 1;
        ready.notify_all();
        // A state-based wait with a failing guard; never a scheduling sleep.
        let (_guard, wait) = ready.wait_timeout_while(count, Duration::from_secs(10), |n| *n < expected).unwrap();
        if wait.timed_out() {
            timeout.store(true, Ordering::SeqCst);
        }
    });
    let cfg = config(&stub.url, "a", "b");
    let store = S3Store::connect(cfg.clone()).unwrap();
    let (f, name, _) = spool(42, 40 * MIB);
    stub.fault("PUT ", |_, _| Some(error("403 Forbidden", "AccessDenied")));
    fails(store.snap_write(name, &f), ErrorKind::Io);
    assert!(!timed_out.load(Ordering::SeqCst), "first multipart batch did not arrive");
    assert_eq!(peak.load(Ordering::SeqCst), expected);
    assert!(!abort_while_active.load(Ordering::SeqCst), "abort raced an active part");
    assert_eq!(stub.open_uploads(), 0);
    assert!(stub.completes().is_empty());
    assert!(!stub.objects_have(&format!("{}/snap/{}", cfg.prefix, name.key.path())));
    let requests = stub.seen();
    assert_eq!(requests.iter().filter(|r| r.starts_with("PUT ")).count(), expected, "{requests:?}");
    assert!(requests.last().unwrap().starts_with("DELETE "), "{requests:?}");
}
