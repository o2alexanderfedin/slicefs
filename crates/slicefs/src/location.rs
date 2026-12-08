//! Where a store is, and the name of its host-local folder in `--local-dir`.

use std::path::{Path, PathBuf};

/// The start of the path of an S3 store.
const S3_SCHEME: &str = "s3://";

/// Where a store is: a directory, or a URL of a backend (`s3://BUCKET/PREFIX`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Location {
    /// A directory of a local disk.
    Dir(PathBuf),
    /// A bucket and a prefix of a backend. The prefix has no `/` at its end and
    /// is empty when the store is the whole bucket.
    Url { scheme: String, bucket: String, prefix: String },
}

impl Location {
    /// The place that the path `path` names. `s3://BUCKET/PREFIX` is an S3
    /// store, and so is `s3://BUCKET` (the prefix is empty). `s3://` and
    /// `s3:///PREFIX` have no bucket, and a path with another scheme
    /// (`http://...`) is not a store: both are refused. Any other path is a
    /// directory.
    pub fn parse(path: &Path) -> Result<Location, String> {
        let Some(text) = path.to_str() else { return Ok(Location::Dir(path.to_path_buf())) };
        let Some(rest) = text.strip_prefix(S3_SCHEME) else {
            if has_other_scheme(text) {
                return Err("a store is a directory or s3://BUCKET/PREFIX".to_string());
            }
            return Ok(Location::Dir(path.to_path_buf()));
        };
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return Err("an S3 store is s3://BUCKET/PREFIX: the bucket name is missing".to_string());
        }
        let prefix = prefix.trim_end_matches('/');
        if !prefix.is_empty() && prefix.split('/').any(str::is_empty) {
            return Err("an S3 store is s3://BUCKET/PREFIX: the prefix has an empty part".to_string());
        }
        Ok(Location::Url { scheme: "s3".to_string(), bucket: bucket.to_string(), prefix: prefix.to_string() })
    }

    /// The URL scheme of the store: `""` for a directory.
    pub fn scheme(&self) -> &str {
        match self {
            Location::Dir(_) => "",
            Location::Url { scheme, .. } => scheme,
        }
    }

    /// The store as a path: the directory, or `scheme://BUCKET/PREFIX`.
    pub fn path(&self) -> PathBuf {
        match self {
            Location::Dir(dir) => dir.clone(),
            Location::Url { scheme, bucket, prefix } if prefix.is_empty() => PathBuf::from(format!("{scheme}://{bucket}")),
            Location::Url { scheme, bucket, prefix } => PathBuf::from(format!("{scheme}://{bucket}/{prefix}")),
        }
    }
}

/// True when `text` starts with `scheme://` of a scheme that is not `s3`.
fn has_other_scheme(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// The context of the keyed digest of [`digest_name`].
const HOME_CONTEXT: &str = "slicefs 2026-12 local-dir store folder v1";

/// The bytes of the place of the directory store `dir` ([`crate::Backend::home_key`]):
/// `dir\0` and its absolute path, with the symlinks of the part that is there
/// resolved ([`place_of`]), so `rel/store`, `/abs/store` and a path through a
/// symlink give the same folder, also before the store is made.
pub fn dir_key(dir: &Path) -> Vec<u8> {
    let mut id = b"dir\0".to_vec();
    id.extend_from_slice(place_of(dir).as_os_str().as_encoded_bytes());
    id
}

/// The bytes of the place of a store of a backend ([`crate::Backend::home_key`]):
/// the scheme, `\0`, and each part with its length before it. For an S3 store
/// the parts are the endpoint (empty for AWS), the bucket and the prefix: two
/// servers with the same bucket name are two stores.
pub fn url_key(scheme: &str, parts: &[&str]) -> Vec<u8> {
    let mut id = scheme.as_bytes().to_vec();
    id.push(0);
    for part in parts {
        id.extend_from_slice(&(part.len() as u64).to_le_bytes());
        id.extend_from_slice(part.as_bytes());
    }
    id
}

/// The name of the folder of a store in `--local-dir`: `store-` and 32 hex
/// digits of the keyed BLAKE3 digest of `key` (the place of the store). The
/// name has no raw path, URL or id in it.
pub fn digest_name(key: &[u8]) -> String {
    let mut h = blake3::Hasher::new_derive_key(HOME_CONTEXT);
    h.update(key);
    let hex = h.finalize().to_hex();
    format!("store-{}", &hex.as_str()[..32])
}

/// The folder of the store `at` in the folder `local` of this machine
/// (`--local-dir`): `local/<digest_name(key)>`, where `key` is the place of the
/// store. One `--local-dir` can serve many stores, and the host-local files of
/// one store must never meet those of another.
///
/// The folder `local` of a directory store is that store's own: there it is
/// the folder itself, so `--local-dir STORE/local` and no `--local-dir` name
/// one folder.
pub fn store_home_in(at: &Location, key: &[u8], local: &Path) -> PathBuf {
    match at {
        Location::Dir(dir) if place_of(local) == place_of(&dir.join("local")) => local.to_path_buf(),
        _ => local.join(digest_name(key)),
    }
}

/// The absolute place of the directory `path`: the longest start of it that
/// is there, with its symlinks resolved, and then the rest of the path, with
/// `.` dropped and `..` taken back. So the place is the same before the
/// directory is made and after.
pub fn place_of(path: &Path) -> PathBuf {
    use std::path::Component;
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let parts: Vec<Component<'_>> = abs.components().collect();
    for there in (1..=parts.len()).rev() {
        let Ok(mut out) = std::fs::canonicalize(parts[..there].iter().collect::<PathBuf>()) else { continue };
        for part in &parts[there..] {
            match part {
                Component::ParentDir => {
                    out.pop();
                }
                Component::CurDir => {}
                other => out.push(other),
            }
        }
        return out;
    }
    abs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3(bucket: &str, prefix: &str) -> Location {
        Location::Url { scheme: "s3".into(), bucket: bucket.into(), prefix: prefix.into() }
    }

    #[test]
    fn a_path_is_a_dir_and_an_s3_address_has_a_bucket_and_a_prefix() {
        assert_eq!(Location::parse(Path::new("/data/store")).unwrap(), Location::Dir("/data/store".into()));
        assert_eq!(Location::parse(Path::new("rel/store")).unwrap(), Location::Dir("rel/store".into()));
        assert_eq!(Location::parse(Path::new("s3://b/p/q")).unwrap(), s3("b", "p/q"));
        assert_eq!(Location::parse(Path::new("s3://b/p/q/")).unwrap(), s3("b", "p/q"));
        assert_eq!(Location::parse(Path::new("s3://b")).unwrap(), s3("b", ""));
        assert_eq!(Location::parse(Path::new("s3://b/")).unwrap(), s3("b", ""));
        assert_eq!(s3("b", "p/q").path(), Path::new("s3://b/p/q"));
        assert_eq!(s3("b", "").path(), Path::new("s3://b"));
        assert_eq!((s3("b", "").scheme(), Location::Dir("/d".into()).scheme()), ("s3", ""));
    }

    #[test]
    fn an_address_with_no_bucket_or_with_another_scheme_is_refused() {
        for bad in ["s3://", "s3:///p", "s3:///", "http://h/p", "ftp://x", "file:///tmp/x"] {
            assert!(Location::parse(Path::new(bad)).is_err(), "{bad}");
        }
        assert_eq!(Location::parse(Path::new("http://h/p")).unwrap_err(), "a store is a directory or s3://BUCKET/PREFIX");
        assert!(Location::parse(Path::new("s3:///p")).unwrap_err().contains("bucket name is missing"));
        assert!(Location::parse(Path::new("s3://b/p//q")).unwrap_err().contains("empty part"));
        // A path with `:` or `//` that is no scheme stays a directory.
        assert!(matches!(Location::parse(Path::new("/a://b")), Ok(Location::Dir(_))));
        assert!(Location::parse(Path::new("S3://b/p")).is_err(), "the scheme is lower case; another case is not a directory");
    }

    /// The folder names in `--local-dir` are the ones of the code before this
    /// crate (`slicefs_cli::store_spec::home_name` at `63398a07`): a machine
    /// finds its journals again after the update.
    #[test]
    fn the_folder_names_did_not_change() {
        let dir = digest_name(&dir_key(Path::new("/nonexistent-slicefs/store")));
        assert_eq!(dir, "store-19b8714912135dd354edb3755b49bc33");
        let s3_at = digest_name(&url_key("s3", &["http://127.0.0.1:9000", "bucket", "a/b"]));
        assert_eq!(s3_at, "store-e7d4da1e0652ef72ca5d0a89b2e248d3");
        let aws = digest_name(&url_key("s3", &["", "bucket", ""]));
        assert_eq!(aws, "store-ddc3fd5a67d226f81f6b7b311beab3cb");
    }

    #[test]
    fn the_local_folder_of_a_directory_store_is_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let store = Location::Dir(dir.path().join("store"));
        let key = dir_key(&dir.path().join("store"));
        let own = dir.path().join("store").join("local");
        assert_eq!(store_home_in(&store, &key, &own), own);
        let other = dir.path().join("other");
        assert_eq!(store_home_in(&store, &key, &other), other.join(digest_name(&key)));
        // A relative path and a path with `..` are one place.
        let twisted = dir.path().join("x").join("..").join("store");
        assert_eq!(dir_key(&twisted), key);
    }
}
