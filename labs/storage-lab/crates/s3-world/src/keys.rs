//! The keys of the objects: `<prefix>/blob/<key>` and `<prefix>/ref/<key>`.

use lab_facade::{ErrorKind, Result, StoreError};

/// The S3 limit of a key.
const MAX_KEY: usize = 1024;

/// The keys of one world. A world with another prefix does not see them.
pub(crate) struct Keys {
    blobs: String,
    refs: String,
}

fn no(op: &'static str, why: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, why)
}

impl Keys {
    /// The prefix is one name of letters, digits, `.`, `_` and `-`.
    pub fn new(prefix: &str) -> Result<Keys> {
        let good = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        if prefix.is_empty() || prefix.starts_with('.') || !prefix.chars().all(good) {
            return Err(no("s3_world", "the prefix is not one plain name"));
        }
        Ok(Keys {
            blobs: format!("{prefix}/blob/"),
            refs: format!("{prefix}/ref/"),
        })
    }

    /// Takes only a key that both servers can store. A server that keeps
    /// objects as files cannot store an empty part or a part of dots.
    fn whole(space: &str, op: &'static str, key: &str) -> Result<String> {
        if key.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(no(op, "a part of the key is empty or only dots"));
        }
        Keys::start(space, op, key)
    }

    fn start(space: &str, op: &'static str, key: &str) -> Result<String> {
        if space.len() + key.len() > MAX_KEY || key.chars().any(char::is_control) {
            return Err(no(op, "the key is too long or has a control character"));
        }
        Ok(format!("{space}{key}"))
    }

    pub fn blob(&self, op: &'static str, key: &str) -> Result<String> {
        Keys::whole(&self.blobs, op, key)
    }

    pub fn reference(&self, op: &'static str, key: &str) -> Result<String> {
        Keys::whole(&self.refs, op, key)
    }

    /// How the keys of a list start. This need not be a whole key.
    pub fn blob_start(&self, op: &'static str, start: &str) -> Result<String> {
        Keys::start(&self.blobs, op, start)
    }

    /// The key of the caller.
    pub fn strip<'a>(&self, full: &'a str) -> Option<&'a str> {
        full.strip_prefix(&self.blobs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_mapping() {
        let k = Keys::new("run-1").unwrap();
        assert_eq!(k.blob("t", "o/ab").unwrap(), "run-1/blob/o/ab");
        assert_eq!(k.reference("t", "head").unwrap(), "run-1/ref/head");
        assert_eq!(k.blob_start("t", "o/").unwrap(), "run-1/blob/o/");
        assert_eq!(k.strip("run-1/blob/o/ab"), Some("o/ab"));
        assert_eq!(k.strip("run-1/ref/head"), None);
    }

    #[test]
    fn a_key_that_a_server_cannot_store_is_refused() {
        let k = Keys::new("p").unwrap();
        let long = "x".repeat(MAX_KEY);
        for key in ["", "/a", "a/", "a//b", "../a", "a/./b", "a\nb", &long] {
            let e = k.blob("t", key).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Unsupported, "{key}");
            assert!(k.reference("t", key).is_err(), "{key}");
        }
        assert!(k.blob("t", &long[..MAX_KEY - "p/blob/".len()]).is_ok());
        for prefix in ["", ".", "..", "a/b", "a b", "a\n"] {
            assert!(Keys::new(prefix).is_err(), "{prefix}");
        }
    }
}
