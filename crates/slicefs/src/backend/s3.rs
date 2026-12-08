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

/// The S3 backend: how to reach the server ([`S3Config`]).
#[derive(Debug, Clone, Default)]
pub struct S3Backend {
    config: S3Config,
}

impl S3Backend {
    pub fn new(config: S3Config) -> S3Backend {
        S3Backend { config }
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
        let s3 = handles::connect(bucket, prefix, &self.config)?;
        Ok(Parts { packs: s3.clone(), values: s3, scratch: home.join("scratch") })
    }
}

mod handles {
    //! The S3 handle of a store, one for each place and set of options in a
    //! process: a handle has a private runtime, and a command opens the engine
    //! store of one S3 store many times. Plan 07 of Phase 42.1 moves this cache
    //! into [`super::S3Backend`].

    use super::*;

    type Key = (String, String, S3Config);

    static HANDLES: Mutex<Option<HashMap<Key, Arc<S3Store>>>> = Mutex::new(None);

    pub(super) fn connect(bucket: &str, prefix: &str, opts: &S3Config) -> io::Result<Arc<S3Store>> {
        let key = (bucket.to_string(), prefix.to_string(), opts.clone());
        let mut handles = HANDLES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = handles.get_or_insert_with(HashMap::new).get(&key) {
            return Ok(Arc::clone(h));
        }
        // The login is the standard chain of AWS; no key is passed here.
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
        handles.get_or_insert_with(HashMap::new).insert(key, Arc::clone(&s3));
        Ok(s3)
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
}
