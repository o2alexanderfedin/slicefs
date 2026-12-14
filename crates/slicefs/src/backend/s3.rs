//! The stores in an S3 bucket (`s3://BUCKET/PREFIX`).
//!
//! The login is the standard chain of AWS (never an option of this program),
//! and no key and no user info of a URL is in any message.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};

use storage_s3::{Login, S3Store};

use super::{Backend, Parts};
use crate::config::{check_endpoint, S3Config};
use crate::location::{self, Location};

/// The most items of one page of a list of the S3 server.
const PAGE: u16 = 1000;

/// The key of a handle in the cache: the bucket and the prefix.
type Key = (String, String);

/// The S3 backend: how to reach the server ([`S3Config`]), and the S3 handle
/// of each store that it connected.
///
/// A handle has a private runtime, and a command opens the engine store of one
/// S3 store many times, so the backend keeps one handle for each bucket and
/// prefix. The cache belongs to this object: the composition root builds one
/// backend for its `App`, and two `App`s (two machines of a test) have two
/// caches.
#[derive(Default)]
pub struct S3Backend {
    config: S3Config,
    handles: Mutex<HashMap<Key, Arc<S3Store>>>,
}

impl std::fmt::Debug for S3Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Backend").field("config", &self.config).finish_non_exhaustive()
    }
}

impl S3Backend {
    pub fn new(config: S3Config) -> S3Backend {
        S3Backend { config, handles: Mutex::new(HashMap::new()) }
    }

    /// The handle of the store at `bucket` and `prefix`: the one in the cache,
    /// else a new one, which goes into the cache. A connect that fails puts
    /// nothing into the cache.
    fn handle(&self, bucket: &str, prefix: &str) -> io::Result<Arc<S3Store>> {
        let key = (bucket.to_string(), prefix.to_string());
        let mut handles = self.handles.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = handles.get(&key) {
            return Ok(Arc::clone(h));
        }
        // The login is the standard chain of AWS; no key is passed here.
        let opts = &self.config;
        let config = storage_s3::S3Config {
            endpoint: opts.endpoint.clone(),
            region: opts.region.clone(),
            bucket: bucket.to_string(),
            prefix: prefix.to_string(),
            login: Login::Chain,
            path_style: opts.path_style,
            allow_http: opts.allow_http,
            ca_file: opts.ca_file.clone(),
            page: PAGE,
        };
        let s3 = Arc::new(S3Store::connect(config).map_err(|e| io::Error::other(format!("the S3 store s3://{bucket}/{prefix} cannot be opened: {e}")))?);
        handles.insert(key, Arc::clone(&s3));
        Ok(s3)
    }
}

impl Backend for S3Backend {
    fn scheme(&self) -> &str {
        "s3"
    }

    /// The endpoint (empty for AWS), the bucket and the prefix: two servers
    /// with the same bucket name are two stores.
    fn home_key(&self, at: &Location) -> Vec<u8> {
        match at {
            Location::Dir(dir) => location::dir_key(dir),
            Location::Url { bucket, prefix, .. } => location::url_key("s3", &[self.config.endpoint.as_deref().unwrap_or(""), bucket, prefix]),
        }
    }

    /// Checks the endpoint, makes the folder `home` (the temporary files are
    /// in `home/scratch`), then connects.
    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts> {
        let Location::Url { bucket, prefix, .. } = at else {
            return Err(io::Error::other(format!("{} is not an S3 store", at.path().display())));
        };
        if let Some(url) = &self.config.endpoint {
            check_endpoint(url).map_err(io::Error::other)?;
        }
        std::fs::create_dir_all(home)?;
        let s3 = self.handle(bucket, prefix)?;
        Ok(Parts { packs: s3.clone(), values: s3, scratch: home.join("scratch") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_endpoint_with_user_info_is_refused_before_the_home_is_made() {
        let b = S3Backend::new(S3Config { endpoint: Some("http://u:p@h".into()), ..S3Config::default() });
        let at = Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() };
        let home = Path::new("/nonexistent/never-made");
        let e = b.connect(&at, home).map(drop).unwrap_err().to_string();
        assert!(e.contains("user name") && !e.contains("u:p"), "{e}");
        assert!(!home.exists());
    }

    #[test]
    fn the_home_key_has_the_endpoint() {
        let at = Location::Url { scheme: "s3".into(), bucket: "bucket".into(), prefix: "a/b".into() };
        let b = S3Backend::new(S3Config { endpoint: Some("http://127.0.0.1:9000".into()), ..S3Config::default() });
        assert_eq!(location::digest_name(&b.home_key(&at)), "store-e7d4da1e0652ef72ca5d0a89b2e248d3");
        assert_ne!(b.home_key(&at), S3Backend::default().home_key(&at));
    }

    /// One backend connects a store once: the second connect gets the handle
    /// of the first. Another backend (the backend of another `App`) has a
    /// cache of its own. A connect makes no network call (the region and the
    /// endpoint are given), so no server is needed.
    #[test]
    fn one_backend_keeps_one_handle_for_each_store() {
        let config = S3Config { endpoint: Some("http://127.0.0.1:9".into()), region: Some("us-east-1".into()), allow_http: true, ..S3Config::default() };
        let b = S3Backend::new(config.clone());
        let first = b.handle("bucket", "a").unwrap();
        assert!(Arc::ptr_eq(&first, &b.handle("bucket", "a").unwrap()), "the same store gets the same handle");
        assert!(!Arc::ptr_eq(&first, &b.handle("bucket", "b").unwrap()), "another prefix is another store");
        let other = S3Backend::new(config);
        assert!(!Arc::ptr_eq(&first, &other.handle("bucket", "a").unwrap()), "each backend has its own cache");
        assert_eq!(b.handles.lock().unwrap().len(), 2);
    }
}
