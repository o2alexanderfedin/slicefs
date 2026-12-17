//! TLS: a proxy with a certificate of its own, in front of the small server.

mod common;
#[allow(dead_code, reason = "not each part of the server is used here")]
#[path = "common/stub.rs"]
mod stub_server;

use common::{config, paused_store, tokio_now};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;
use storage::{ErrorKind, Space, Values};
use stub_server::Stub;

/// Serves TLS and passes one request and its answer on. Gives the URL and the
/// certificate.
fn proxy(to: String) -> (String, String) {
    let made = rcgen::generate_simple_self_signed(["localhost".to_string()]).unwrap();
    let pem = made.cert.pem();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(made.key_pair.serialize_der()));
    #[allow(deprecated, reason = "the same provider as the client of the SDK")]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "https://localhost:{}",
        listener.local_addr().unwrap().port()
    );
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let (config, to) = (config.clone(), to.clone());
            std::thread::spawn(move || pass(conn.unwrap(), config, &to));
        }
    });
    (url, pem)
}

fn pass(conn: TcpStream, config: Arc<rustls::ServerConfig>, to: &str) {
    let session = rustls::ServerConnection::new(config).unwrap();
    let mut tls = rustls::StreamOwned::new(session, conn);
    let mut request = Vec::new();
    let mut byte = [0; 1];
    // A client that does not trust the certificate ends here.
    while !request.ends_with(b"\r\n\r\n") {
        match tls.read(&mut byte) {
            Ok(1) => request.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8(request.clone()).unwrap().to_lowercase();
    let len = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "));
    let mut body = vec![0; len.map_or(0, |n| n.trim().parse().unwrap())];
    tls.read_exact(&mut body).unwrap();
    let mut server = TcpStream::connect(to.trim_start_matches("http://")).unwrap();
    server.write_all(&request).unwrap();
    server.write_all(&body).unwrap();
    let mut answer = Vec::new();
    server.read_to_end(&mut answer).unwrap();
    let _ = tls.write_all(&answer);
    tls.conn.send_close_notify();
    let _ = tls.flush();
}

#[test]
fn a_server_with_tls() {
    let stub = Stub::start();
    let (url, pem) = proxy(stub.url.clone());
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("ca.pem");
    std::fs::write(&ca, pem).unwrap();
    let mut c = config(&url, "a", "b");
    c.ca_file = Some(ca);
    let (s, _) = paused_store(c.clone());
    let v = s.swap(Space::Name, "a", None, b"one").unwrap();
    assert_eq!(
        Values::get(&s, Space::Name, "a").unwrap(),
        Some((b"one".to_vec(), v))
    );
    assert_eq!(stub.seen().len(), 2);
    // A certificate that nobody trusts: no request comes to the server.
    c.ca_file = None;
    let (s, rt) = paused_store(c);
    let before = tokio_now(&rt);
    let e = Values::get(&s, Space::Name, "a").unwrap_err();
    assert_eq!(e.kind, ErrorKind::Transient);
    // Three waits between the four tries: 20 + 80 + 320 ms.
    let least = Duration::from_millis(20 + 80 + 320);
    let waited = tokio_now(&rt) - before;
    assert!(
        waited >= least,
        "the backoff did not wait on tokio time: {waited:?} is less than {least:?}"
    );
    assert_eq!(stub.seen().len(), 0);
}
