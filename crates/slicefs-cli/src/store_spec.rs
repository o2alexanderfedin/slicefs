//! The store of a command: a directory, or an S3 bucket.
//!
//! A store is named by a path argument. A path that starts with `s3://` is an
//! S3 store (`s3://BUCKET/PREFIX`); any other path is a directory. Both have
//! the same engine layout: the S3 store holds the same objects and the same
//! tags that the directory holds (one engine format for the local disk and for
//! S3). Only the backend of the engine store differs.
//!
//! An S3 store has no directory on this machine. The journal of the branch (the
//! write log), the temporary files and the host-local `ctl/` folder of a mount
//! go to the directory of `--local-dir`, which an `s3://` store needs. Each
//! store has a folder of its own in `--local-dir` ([`store_home_in`]), so two
//! stores that share one `--local-dir` share no file.
//!
//! The S3 code is in the cargo feature `s3`, which is off by default: the
//! default daemon has no async runtime, no TLS, no HTTP and no S3 crate
//! (`scripts/storage-s3/check-daemon.sh`). In a default build an `s3://` store
//! is refused with [`NO_FEATURE`], and so is every `s3://` store that the build
//! cannot open. The login is the standard chain of AWS (never an option of this
//! program), and no key and no user info of a URL is in any message.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use storage_engine::Store;

/// The refusal of an `s3://` store in a build that has no S3 code.
pub const NO_FEATURE: &str = "s3:// stores need the s3 feature: build slicefs with --features s3";

/// The refusal of an `s3://` store with no `--local-dir`.
pub const NEEDS_LOCAL: &str = "an s3:// store needs --local-dir DIR: the write log and the temporary files of this machine are kept there";

/// The start of the path of an S3 store.
const SCHEME: &str = "s3://";

/// The most items of one page of a list of the S3 server.
#[cfg(feature = "s3")]
const PAGE: u16 = 1000;

/// The place of a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreSpec {
    /// A directory of a local disk.
    Dir(PathBuf),
    /// A bucket and a prefix of an S3 server. The prefix has no `/` at its end
    /// and is empty when the store is the whole bucket.
    S3 { bucket: String, prefix: String },
}

impl StoreSpec {
    /// The place that the path `path` names. `s3://BUCKET/PREFIX` is an S3
    /// store, and so is `s3://BUCKET` (the prefix is empty). `s3://` and
    /// `s3:///PREFIX` have no bucket, and a path with another scheme
    /// (`http://...`) is not a store: both are refused. Any other path is a
    /// directory.
    pub fn parse(path: &Path) -> Result<StoreSpec, String> {
        let Some(text) = path.to_str() else { return Ok(StoreSpec::Dir(path.to_path_buf())) };
        let Some(rest) = text.strip_prefix(SCHEME) else {
            if has_other_scheme(text) {
                return Err("a store is a directory or s3://BUCKET/PREFIX".to_string());
            }
            return Ok(StoreSpec::Dir(path.to_path_buf()));
        };
        let (bucket, prefix) = rest.split_once('/').unwrap_or((rest, ""));
        if bucket.is_empty() {
            return Err("an S3 store is s3://BUCKET/PREFIX: the bucket name is missing".to_string());
        }
        let prefix = prefix.trim_end_matches('/');
        if !prefix.is_empty() && prefix.split('/').any(str::is_empty) {
            return Err("an S3 store is s3://BUCKET/PREFIX: the prefix has an empty part".to_string());
        }
        Ok(StoreSpec::S3 { bucket: bucket.to_string(), prefix: prefix.to_string() })
    }

    /// True when `path` names an S3 store (it starts with `s3://`).
    pub fn is_s3(path: &Path) -> bool {
        path.to_str().is_some_and(|t| t.starts_with(SCHEME))
    }
}

/// True when `text` starts with `scheme://` of a scheme that is not `s3`.
fn has_other_scheme(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else { return false };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// How to reach an S3 server (the global options `--s3-*`). The login is not
/// here: it is the standard chain of AWS.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct S3Options {
    /// `--s3-endpoint`: the URL of a server that is not Amazon.
    pub endpoint: Option<String>,
    /// `--s3-region`.
    pub region: Option<String>,
    /// `--s3-path-style`: the bucket is in the path of the URL.
    pub path_style: bool,
    /// `--s3-allow-http`: plain HTTP also to another host.
    pub allow_http: bool,
    /// `--s3-ca-file`: more certificates to trust.
    pub ca_file: Option<PathBuf>,
}

impl S3Options {
    /// Refuses an endpoint with a user name or a password in its URL: the text
    /// of an error can name the endpoint, and no secret may be in a message.
    /// The refusal does not repeat the URL.
    pub fn check(&self) -> Result<(), String> {
        let Some(url) = self.endpoint.as_deref() else { return Ok(()) };
        let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
        let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return Err("--s3-endpoint must not have a user name or a password in the URL".to_string());
        }
        Ok(())
    }
}

/// What the command line chose (set by `main`, once).
static SELECTED: RwLock<Option<S3Options>> = RwLock::new(None);

/// Sets the S3 options of every command of this process. `main` calls it once;
/// a second call replaces the choice (a test that plays two machines in one
/// process, see [`crate::host::select`]). A test that does not call it gets the
/// default options (no endpoint: the standard chain of AWS).
pub fn select(s3: S3Options) {
    *SELECTED.write().unwrap_or_else(|e| e.into_inner()) = Some(s3);
}

/// The S3 options that the command line chose.
pub fn selected_s3() -> S3Options {
    SELECTED.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Checks the stores of a command before the command makes anything: no file,
/// no folder and no network call has happened yet. An S3 store is refused with
/// [`NO_FEATURE`] in a build that has no S3 code, and with [`NEEDS_LOCAL`] when
/// `local` (`--local-dir`) is missing. A store that does not parse and an
/// endpoint with user info are refused too.
pub fn check_stores(stores: &[&Path], local: Option<&Path>, s3: &S3Options) -> Result<(), String> {
    for store in stores {
        match StoreSpec::parse(store)? {
            StoreSpec::Dir(_) => {}
            StoreSpec::S3 { .. } => {
                if !cfg!(feature = "s3") {
                    return Err(NO_FEATURE.to_string());
                }
                s3.check()?;
                if local.is_none() {
                    return Err(NEEDS_LOCAL.to_string());
                }
            }
        }
    }
    Ok(())
}

/// The engine store of `spec`. A directory store is the one of
/// [`chunk_store::engine::dir_store`] (its temporary files in `local/scratch`
/// of the directory). An S3 store keeps its temporary files in `scratch` of
/// its own folder in `local` (`--local-dir`, made here, see
/// [`store_home_in`]) and needs it; the store has the default hasher and
/// tuning, as `dir_store` gives. Nothing is written to the store.
pub fn open_store(spec: &StoreSpec, s3: &S3Options, local: Option<&Path>) -> io::Result<Store> {
    match spec {
        StoreSpec::Dir(path) => chunk_store::engine::dir_store(path).map_err(io::Error::other),
        StoreSpec::S3 { bucket, prefix } => {
            if !cfg!(feature = "s3") {
                return Err(io::Error::other(NO_FEATURE));
            }
            s3.check().map_err(io::Error::other)?;
            let local = local.ok_or_else(|| io::Error::other(NEEDS_LOCAL))?;
            let home = local.join(home_name(spec, s3));
            std::fs::create_dir_all(&home)?;
            open_s3(bucket, prefix, s3, &home)
        }
    }
}

#[cfg(feature = "s3")]
fn open_s3(bucket: &str, prefix: &str, opts: &S3Options, home: &Path) -> io::Result<Store> {
    let s3 = s3_backend::connect(bucket, prefix, opts)?;
    Ok(Store::new(s3.clone(), s3, home.join("scratch")))
}

#[cfg(not(feature = "s3"))]
fn open_s3(_bucket: &str, _prefix: &str, _opts: &S3Options, _home: &Path) -> io::Result<Store> {
    Err(io::Error::other(NO_FEATURE))
}

/// The engine store of the path `store`, with the options of the command line
/// (`--s3-*`, `--local-dir`). Every command that needs the engine of a store
/// opens it here.
pub fn engine_store(store: &Path) -> io::Result<Store> {
    let spec = StoreSpec::parse(store).map_err(io::Error::other)?;
    open_store(&spec, &selected_s3(), crate::host::selected_local().as_deref())
}

/// The directory of this machine that holds the host-local files of a store:
/// the write log, and for a mount the `ctl/` folder. For a store in a
/// directory it is `local` of that directory, unless `--local-dir` says
/// another one. With `--local-dir` it is the folder of this store in it
/// ([`store_home_in`]). An S3 store needs `--local-dir`; the command was
/// refused before this call when the option was missing ([`check_stores`]),
/// and the path that is returned then is one that no command uses.
pub fn local_home(store: &Path) -> PathBuf {
    home_of(store, crate::host::selected_local())
}

/// [`local_home`] with the choice of `--local-dir` given.
pub(crate) fn home_of(store: &Path, selected: Option<PathBuf>) -> PathBuf {
    match selected {
        Some(local) => store_home_in(store, &local),
        None if StoreSpec::is_s3(store) => PathBuf::from("/nonexistent/slicefs-local-dir-is-required"),
        None => store.join("local"),
    }
}

/// The folder of the store `store` in the folder `local` of this machine
/// (`--local-dir`): `local/store-<digest>`. One `--local-dir` can serve many
/// stores, and the journals, the locks, `ctl/`, `rehash-tmp`, `store.lock` and
/// the scratch files of one store must never meet those of another: a journal
/// of one store that the open of another store reads is set aside, and its
/// acknowledged records are not replayed. The digest is a keyed BLAKE3 digest
/// of the place of the store ([`home_name`]), so the name has no raw path, URL
/// or id in it. A store that `path` does not parse as gets the digest of the
/// path text (the command refuses such a store before it uses the folder).
///
/// The folder `local` of a directory store is that store's own: there it is
/// the folder itself, so `--local-dir STORE/local` and no `--local-dir` name
/// one folder.
pub fn store_home_in(store: &Path, local: &Path) -> PathBuf {
    match StoreSpec::parse(store) {
        Ok(StoreSpec::Dir(dir)) if place_of(local) == place_of(&dir.join("local")) => local.to_path_buf(),
        Ok(spec) => local.join(home_name(&spec, &selected_s3())),
        Err(_) => local.join(digest_name(store.as_os_str().as_encoded_bytes())),
    }
}

/// The context of the keyed digest of [`home_name`].
const HOME_CONTEXT: &str = "slicefs 2026-12 local-dir store folder v1";

/// The name of the folder of a store in `--local-dir`: a keyed digest of its
/// place. For a directory that is its absolute path, with the symlinks of the
/// part that is there resolved ([`place_of`]), so `rel/store`, `/abs/store`
/// and a path through a symlink give the same folder, also before the store is
/// made. For an S3 store it is the endpoint (`--s3-endpoint`, none for AWS),
/// the bucket and the prefix: two servers with the same bucket name are two
/// stores. A copy of a store (`slicefs rehash SRC DST`) is at another place,
/// so it gets a folder of its own, although it keeps the node id of its source.
pub(crate) fn home_name(spec: &StoreSpec, s3: &S3Options) -> String {
    let mut id: Vec<u8> = Vec::new();
    match spec {
        StoreSpec::Dir(path) => {
            id.extend_from_slice(b"dir\0");
            id.extend_from_slice(place_of(path).as_os_str().as_encoded_bytes());
        }
        StoreSpec::S3 { bucket, prefix } => {
            id.extend_from_slice(b"s3\0");
            for part in [s3.endpoint.as_deref().unwrap_or(""), bucket, prefix] {
                id.extend_from_slice(&(part.len() as u64).to_le_bytes());
                id.extend_from_slice(part.as_bytes());
            }
        }
    }
    digest_name(&id)
}

/// `store-` and 32 hex digits of the keyed digest of `id`.
fn digest_name(id: &[u8]) -> String {
    let mut h = blake3::Hasher::new_derive_key(HOME_CONTEXT);
    h.update(id);
    let hex = h.finalize().to_hex();
    format!("store-{}", &hex.as_str()[..32])
}

/// The absolute place of the directory `path`: the longest start of it that
/// is there, with its symlinks resolved, and then the rest of the path, with
/// `.` dropped and `..` taken back. So the place is the same before the
/// directory is made and after.
fn place_of(path: &Path) -> PathBuf {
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

/// The folder of the control files of a mount of `store` (`ctl/`): in the store
/// directory for a directory store, and in `--local-dir` for an S3 store
/// (an S3 store has no directory). The folder is a host-local one in both cases.
pub fn ctl_dir(store: &Path) -> PathBuf {
    ctl_dir_in(store, &local_home(store))
}

/// [`ctl_dir`] with the home of this machine given.
pub(crate) fn ctl_dir_in(store: &Path, home: &Path) -> PathBuf {
    if StoreSpec::is_s3(store) {
        home.join(crate::ctl::CTL_DIR)
    } else {
        store.join(crate::ctl::CTL_DIR)
    }
}

/// The front of the store `store` (see [`chunk_store::ChunkStore::open`]): the
/// engine store of [`engine_store`], the scratch folder of `opts` when it has
/// one, and the writer (or the reader of every pack, with `opts.read_only`).
pub fn open_chunk_store(store: &Path, opts: chunk_store::Options) -> chunk_store::Result<chunk_store::ChunkStore> {
    open_chunk_store_on(engine_store(store).map_err(chunk_store::Error::Io)?, opts)
}

/// [`open_chunk_store`] on the engine store `es` of the store.
pub fn open_chunk_store_on(mut es: Store, opts: chunk_store::Options) -> chunk_store::Result<chunk_store::ChunkStore> {
    if let Some(scratch) = &opts.scratch {
        es.scratch = scratch.clone();
    }
    chunk_store::ChunkStore::new(es, opts)
}

#[cfg(feature = "s3")]
mod s3_backend {
    //! The S3 handle of a store, one for each place and set of options in a
    //! process: a handle has a private runtime, and a command opens the engine
    //! store of one S3 store many times.

    use std::collections::HashMap;
    use std::io;
    use std::sync::{Arc, Mutex};

    use storage_s3::{Login, S3Config, S3Store};

    use super::{S3Options, PAGE};

    type Key = (String, String, S3Options);

    static HANDLES: Mutex<Option<HashMap<Key, Arc<S3Store>>>> = Mutex::new(None);

    pub(super) fn connect(bucket: &str, prefix: &str, opts: &S3Options) -> io::Result<Arc<S3Store>> {
        let key = (bucket.to_string(), prefix.to_string(), opts.clone());
        let mut handles = HANDLES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = handles.get_or_insert_with(HashMap::new).get(&key) {
            return Ok(Arc::clone(h));
        }
        // The login is the standard chain of AWS; no key is passed here.
        let config = S3Config {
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

    fn s3(bucket: &str, prefix: &str) -> StoreSpec {
        StoreSpec::S3 { bucket: bucket.into(), prefix: prefix.into() }
    }

    #[test]
    fn a_path_is_a_dir_and_an_s3_address_has_a_bucket_and_a_prefix() {
        assert_eq!(StoreSpec::parse(Path::new("/data/store")).unwrap(), StoreSpec::Dir("/data/store".into()));
        assert_eq!(StoreSpec::parse(Path::new("rel/store")).unwrap(), StoreSpec::Dir("rel/store".into()));
        assert_eq!(StoreSpec::parse(Path::new("s3://b/p/q")).unwrap(), s3("b", "p/q"));
        assert_eq!(StoreSpec::parse(Path::new("s3://b/p/q/")).unwrap(), s3("b", "p/q"));
        assert_eq!(StoreSpec::parse(Path::new("s3://b")).unwrap(), s3("b", ""));
        assert_eq!(StoreSpec::parse(Path::new("s3://b/")).unwrap(), s3("b", ""));
    }

    #[test]
    fn an_address_with_no_bucket_or_with_another_scheme_is_refused() {
        for bad in ["s3://", "s3:///p", "s3:///", "http://h/p", "ftp://x", "file:///tmp/x"] {
            assert!(StoreSpec::parse(Path::new(bad)).is_err(), "{bad}");
        }
        assert!(StoreSpec::parse(Path::new("s3://b/p//q")).is_err());
        // A path with `:` or `//` that is no scheme stays a directory.
        assert!(matches!(StoreSpec::parse(Path::new("/a://b")), Ok(StoreSpec::Dir(_))));
        assert!(StoreSpec::parse(Path::new("S3://b/p")).is_err(), "the scheme is lower case; another case is not a directory");
    }

    #[test]
    fn is_s3_looks_at_the_start_only() {
        assert!(StoreSpec::is_s3(Path::new("s3://b/p")));
        assert!(!StoreSpec::is_s3(Path::new("/s3://b/p")));
        assert!(!StoreSpec::is_s3(Path::new("s3:/b/p")));
    }

    #[test]
    fn the_host_files_of_an_s3_store_are_in_the_local_dir() {
        let home = Path::new("/home-of-this-machine");
        // A directory store keeps `ctl/` in the store; an S3 store has no directory.
        assert_eq!(ctl_dir_in(Path::new("/data/store"), home), Path::new("/data/store/ctl"));
        assert_eq!(ctl_dir_in(Path::new("s3://b/p"), home), Path::new("/home-of-this-machine/ctl"));
        assert_eq!(crate::content::rehash_tmp_dir_in(Path::new("/data/store"), home), Path::new("/data/store/rehash-tmp"));
        assert_eq!(crate::content::rehash_tmp_dir_in(Path::new("s3://b/p"), home), Path::new("/home-of-this-machine/rehash-tmp"));
        // `--local-dir` wins, with a folder for each store in it; with none a
        // directory store has `local`, and an S3 store a path that no command
        // uses (a command was refused before).
        assert_eq!(home_of(Path::new("/data/store"), Some(home.into())), store_home_in(Path::new("/data/store"), home));
        assert_eq!(home_of(Path::new("/data/store"), None), Path::new("/data/store/local"));
        assert!(home_of(Path::new("s3://b/p"), None).starts_with("/nonexistent"));
        assert_eq!(home_of(Path::new("s3://b/p"), Some(home.into())), store_home_in(Path::new("s3://b/p"), home));
        assert_eq!(store_home_in(Path::new("s3://b/p"), home).parent(), Some(home));
    }

    /// CR-01: two S3 stores with one `--local-dir` share no host-local file:
    /// not `ctl/` (so `root commit` of one never goes to the mount of the
    /// other), not `rehash-tmp`, not `store.lock` and not the journals.
    #[test]
    fn two_stores_in_one_local_dir_share_no_host_file() {
        let local = Path::new("/home-of-this-machine");
        let (a, b) = (Path::new("s3://bucket/a"), Path::new("s3://bucket/b"));
        let (ha, hb) = (home_of(a, Some(local.into())), home_of(b, Some(local.into())));
        assert_ne!(ha, hb);
        assert_ne!(ctl_dir_in(a, &ha), ctl_dir_in(b, &hb));
        assert_ne!(crate::content::rehash_tmp_dir_in(a, &ha), crate::content::rehash_tmp_dir_in(b, &hb));
        // The same bucket and prefix on another server is another store; the
        // same store is the same folder each time.
        let other = S3Options { endpoint: Some("http://127.0.0.1:9000".into()), ..S3Options::default() };
        let spec = StoreSpec::parse(a).unwrap();
        assert_ne!(home_name(&spec, &S3Options::default()), home_name(&spec, &other));
        assert_eq!(home_name(&spec, &other), home_name(&spec, &other));
        // A trailing `/` names the same prefix.
        assert_eq!(home_of(Path::new("s3://bucket/a/"), Some(local.into())), ha);
        // The store lock files of the two stores are two files.
        let dir = tempfile::tempdir().unwrap();
        let (la, lb) = (home_of(a, Some(dir.path().into())), home_of(b, Some(dir.path().into())));
        drop(crate::header::lock_file_in_for_test(a, &la).unwrap());
        drop(crate::header::lock_file_in_for_test(b, &lb).unwrap());
        assert!(la.join("store.lock").is_file() && lb.join("store.lock").is_file());
    }

    #[test]
    fn check_stores_looks_at_every_store_before_any_work() {
        let (dir, s3_store) = (Path::new("/data/store"), Path::new("s3://b/p"));
        let opts = S3Options::default();
        assert!(check_stores(&[dir], None, &opts).is_ok(), "a directory needs nothing");
        assert!(check_stores(&[], None, &opts).is_ok());
        assert!(check_stores(&[dir, Path::new("s3://")], None, &opts).unwrap_err().contains("bucket name"));
        assert!(check_stores(&[Path::new("http://h/p")], None, &opts).is_err());
        let with_info = S3Options { endpoint: Some("http://u:p@h".into()), ..S3Options::default() };
        let local = Some(Path::new("/l"));
        if cfg!(feature = "s3") {
            assert_eq!(check_stores(&[s3_store], None, &opts).unwrap_err(), NEEDS_LOCAL);
            assert!(check_stores(&[s3_store], local, &opts).is_ok());
            assert!(check_stores(&[dir, s3_store], local, &with_info).unwrap_err().contains("user name"));
        } else {
            assert_eq!(check_stores(&[s3_store], local, &opts).unwrap_err(), NO_FEATURE);
            assert_eq!(check_stores(&[dir, s3_store], None, &opts).unwrap_err(), NO_FEATURE);
        }
    }

    #[test]
    fn the_store_lock_of_an_s3_store_is_a_file_in_the_home() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().join("made-by-the-lock");
        let f = crate::header::lock_file_in_for_test(Path::new("s3://b/p"), &home).unwrap();
        assert!(home.join("store.lock").is_file());
        drop(f);
        // A directory store is locked in place: its directory is the file.
        let dir = tempfile::tempdir().unwrap();
        assert!(crate::header::lock_file_in_for_test(dir.path(), &home).unwrap().metadata().unwrap().is_dir());
    }

    #[cfg(not(feature = "s3"))]
    #[test]
    fn a_default_build_cannot_open_an_s3_store() {
        let s3_store = Path::new("s3://b/p");
        for e in [
            open_store(&StoreSpec::parse(s3_store).unwrap(), &S3Options::default(), Some(Path::new("/l"))).map(drop).unwrap_err(),
            engine_store(s3_store).map(drop).unwrap_err(),
            crate::header::read(s3_store).unwrap_err(),
            crate::header::has_data(s3_store).unwrap_err(),
            crate::header::rehash_done(s3_store).unwrap_err(),
            crate::content::open(s3_store).map(drop).unwrap_err(),
            crate::gc::store_usage(s3_store).map(drop).unwrap_err(),
        ] {
            assert!(e.to_string().contains(NO_FEATURE), "{e}");
        }
        assert!(crate::content::require_store(s3_store).unwrap_err().contains(NO_FEATURE));
        assert!(crate::header::only_engine_leftovers(s3_store).unwrap_err().to_string().contains(NO_FEATURE));
    }

    #[cfg(feature = "s3")]
    #[test]
    fn an_s3_store_needs_a_local_dir_before_any_network_call() {
        let spec = StoreSpec::parse(Path::new("s3://b/p")).unwrap();
        let e = open_store(&spec, &S3Options::default(), None).map(drop).unwrap_err();
        assert_eq!(e.to_string(), NEEDS_LOCAL);
        let info = S3Options { endpoint: Some("http://u:p@h".into()), ..S3Options::default() };
        assert!(open_store(&spec, &info, Some(Path::new("/nonexistent/never-made"))).map(drop).unwrap_err().to_string().contains("user name"));
        assert!(!Path::new("/nonexistent/never-made").exists());
    }

    #[test]
    fn an_endpoint_with_user_info_is_refused_without_its_text() {
        for url in ["http://uname-x:pw-y@127.0.0.1:9000", "https://keyname-z@host/path", "http://a:b@h"] {
            let e = S3Options { endpoint: Some(url.into()), ..S3Options::default() }.check().unwrap_err();
            assert!(!e.contains("uname-x") && !e.contains("pw-y") && !e.contains("keyname-z") && !e.contains('@'), "{e}");
        }
        for url in ["http://127.0.0.1:9000", "https://host/a@b", "host:9000"] {
            assert!(S3Options { endpoint: Some(url.into()), ..S3Options::default() }.check().is_ok(), "{url}");
        }
    }
}
