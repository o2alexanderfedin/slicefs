//! Shared by the test files.

use std::sync::Arc;
use storage::conformance::Handle;
use storage_s3::{Login, S3Config, S3Store};

/// A config with a prefix that no other run uses, and small pages.
pub fn config(endpoint: &str, access_key: &str, secret_key: &str) -> S3Config {
    use std::io::Read;
    let mut b = [0; 8];
    let mut f = std::fs::File::open("/dev/urandom").unwrap();
    f.read_exact(&mut b).unwrap();
    S3Config {
        endpoint: Some(endpoint.to_string()),
        region: Some("us-east-1".to_string()),
        bucket: "storage-s3".to_string(),
        prefix: format!("t{:016x}", u64::from_le_bytes(b)),
        login: Login::Keys {
            access_key: access_key.to_string(),
            secret_key: secret_key.to_string(),
        },
        path_style: true,
        allow_http: false,
        ca_file: None,
        page: 3,
    }
}

/// A new handle.
#[allow(dead_code, reason = "not each test file uses it")]
pub fn handle(c: &S3Config) -> Handle {
    let s = Arc::new(S3Store::connect(c.clone()).unwrap());
    (s.clone(), s)
}

/// A new handle of a shared store.
#[allow(dead_code, reason = "not each test file uses it")]
pub fn shared(c: &S3Config) -> storage::conformance::Shared {
    let s = Arc::new(S3Store::connect(c.clone()).unwrap());
    (s.clone(), s)
}
