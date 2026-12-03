//! Offline tests of the client against a tiny HTTP server in this process.
//! They need no Docker and no emulator.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use s3_lane::race::{run_race, Pattern, RaceConfig};
use s3_lane::{Endpoint, LaneError, PutOutcome, S3Lane};

type Heads = Arc<Mutex<Vec<String>>>;

/// Answers every request with `status`. It keeps the request heads, in lower
/// case.
fn fake_server(status: &'static str) -> (S3Lane, Heads) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let heads = Heads::default();
    let log = heads.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let log = log.clone();
            std::thread::spawn(move || serve(conn.unwrap(), status, &log));
        }
    });
    let lane = S3Lane::connect(&Endpoint {
        url,
        access_key: "test".into(),
        secret_key: "test".into(),
        bucket: "b".into(),
    })
    .unwrap();
    (lane, heads)
}

fn serve(mut conn: TcpStream, status: &str, heads: &Heads) {
    let mut input = BufReader::new(conn.try_clone().unwrap());
    let mut head = String::new();
    while input.read_line(&mut head).unwrap_or(0) > 2 {}
    let head = head.to_lowercase();
    let len = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .map_or(0, |n| n.trim().parse().unwrap());
    heads.lock().unwrap().push(head);
    // A client that stops early closes the connection: no reply then.
    if std::io::copy(&mut input.take(len), &mut std::io::sink()).ok() != Some(len) {
        return;
    }
    let _ = write!(
        conn,
        "HTTP/1.1 {status}\r\netag: \"e1\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
    );
}

#[test]
fn conditional_puts_send_the_condition_and_the_whole_body() {
    let (lane, heads) = fake_server("200 OK");
    let len = 300_000;
    let stored = PutOutcome::Stored {
        etag: "\"e1\"".into(),
    };
    let put = lane.create("k", len, &mut Pattern::new(1)).unwrap();
    assert_eq!(put, stored);
    let put = lane
        .replace("k", "\"e0\"", len, &mut Pattern::new(1))
        .unwrap();
    assert_eq!(put, stored);
    let heads = heads.lock().unwrap();
    assert!(heads[0].contains("if-none-match: *\r\n"), "{}", heads[0]);
    assert!(heads[0].contains("content-length: 300000\r\n"));
    assert!(heads[1].contains("if-match: \"e0\"\r\n"), "{}", heads[1]);
}

#[test]
fn status_412_and_409_are_outcomes() {
    let (lane, _) = fake_server("412 Precondition Failed");
    let put = lane.create("k", 10, &mut Pattern::new(1)).unwrap();
    assert_eq!(put, PutOutcome::PreconditionFailed);
    let (lane, _) = fake_server("409 Conflict");
    let put = lane.create("k", 10, &mut Pattern::new(1)).unwrap();
    assert_eq!(put, PutOutcome::Conflict);
}

#[test]
fn other_statuses_are_errors_and_are_not_retried() {
    for (status, want) in [
        ("500 Internal Server Error", 500),
        ("503 Slow Down", 503),
        ("404 Not Found", 404),
    ] {
        let (lane, heads) = fake_server(status);
        match lane.create("k", 10, &mut Pattern::new(1)) {
            Err(LaneError::Status { code, .. }) => assert_eq!(code, want),
            other => panic!("{other:?}"),
        }
        assert_eq!(heads.lock().unwrap().len(), 1, "{status} was retried");
    }
}

#[test]
fn a_short_source_is_an_error() {
    let (lane, _) = fake_server("200 OK");
    let mut short = Pattern::new(1).take(100_000);
    match lane.create("k", 300_000, &mut short) {
        Err(LaneError::Body(e)) => assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof),
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_endpoint_that_is_not_local_is_refused() {
    for url in [
        "https://s3.amazonaws.com",
        "http://10.0.0.1:7070",
        "http://127.0.0.1.example.com:80",
    ] {
        let ep = Endpoint {
            url: url.into(),
            access_key: "a".into(),
            secret_key: "b".into(),
            bucket: "c".into(),
        };
        assert!(matches!(S3Lane::connect(&ep), Err(LaneError::Input(_))));
    }
}

/// The whole race, against servers that are wrong on purpose.
#[test]
fn the_race_rejects_wrong_servers() {
    let cfg = RaceConfig {
        rounds: 1,
        threads: 4,
        body_len: 4096,
    };
    for (status, want) in [
        ("200 OK", "ManyWinners([0, 1, 2, 3])"),
        ("412 Precondition Failed", "NoWinner"),
        ("500 Internal Server Error", "Unclear"),
    ] {
        let (lane, _) = fake_server(status);
        let fault = run_race(&lane, "r", cfg).unwrap_err();
        assert!(fault.what.contains(want), "{status}: {fault}");
    }
}

#[test]
fn an_empty_race_is_refused() {
    let (lane, heads) = fake_server("200 OK");
    let good = RaceConfig {
        rounds: 1,
        threads: 2,
        body_len: 8,
    };
    for cfg in [
        RaceConfig { rounds: 0, ..good },
        RaceConfig { threads: 1, ..good },
        RaceConfig {
            body_len: 0,
            ..good
        },
    ] {
        run_race(&lane, "r", cfg).unwrap_err();
    }
    assert!(heads.lock().unwrap().is_empty());
}
