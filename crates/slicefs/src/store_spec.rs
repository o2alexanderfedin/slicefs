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
//! store has a folder of its own in `--local-dir`
//! ([`slicefs::HostPlaces::journal_dir`]), so two stores that share one
//! `--local-dir` share no file.
//!
//! The S3 code is in the cargo feature `s3`, which is off by default: the
//! default daemon has no async runtime, no TLS, no HTTP and no S3 crate
//! (`scripts/storage-s3/check-daemon.sh`). In a default build an `s3://` store
//! is refused with [`NO_FEATURE`], and so is every `s3://` store that the build
//! cannot open. The login is the standard chain of AWS (never an option of this
//! program), and no key and no user info of a URL is in any message.

use std::io;
use std::path::{Path, PathBuf};

use slicefs::location::Location;
use slicefs::{OpenMode, StoreOpener};
use storage_engine::Store;

/// The refusal of an `s3://` store in a build that has no S3 code.
pub const NO_FEATURE: &str = "s3:// stores need the s3 feature: build slicefs with --features s3";

/// The refusal of an `s3://` store with no `--local-dir`.
pub const NEEDS_LOCAL: &str = "an s3:// store needs --local-dir DIR: the write log and the temporary files of this machine are kept there";

/// The start of the path of an S3 store.
const SCHEME: &str = "s3://";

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
        Ok(match Location::parse(path)? {
            Location::Dir(dir) => StoreSpec::Dir(dir),
            Location::Url { bucket, prefix, .. } => StoreSpec::S3 { bucket, prefix },
        })
    }

    /// The place as a [`Location`] of the library.
    pub fn location(&self) -> Location {
        match self {
            StoreSpec::Dir(dir) => Location::Dir(dir.clone()),
            StoreSpec::S3 { bucket, prefix } => Location::Url { scheme: "s3".to_string(), bucket: bucket.clone(), prefix: prefix.clone() },
        }
    }

    /// True when `path` names an S3 store (it starts with `s3://`).
    pub fn is_s3(path: &Path) -> bool {
        path.to_str().is_some_and(|t| t.starts_with(SCHEME))
    }
}

/// How to reach an S3 server (the global options `--s3-*`). The login is not
/// here: it is the standard chain of AWS.
pub type S3Options = slicefs::S3Config;

/// Refuses an endpoint with a user name or a password in its URL: the text of
/// an error can name the endpoint, and no secret may be in a message. The
/// refusal does not repeat the URL.
fn check_s3(s3: &S3Options) -> Result<(), String> {
    s3.endpoint.as_deref().map_or(Ok(()), slicefs::config::check_endpoint)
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
                check_s3(s3)?;
                if local.is_none() {
                    return Err(NEEDS_LOCAL.to_string());
                }
            }
        }
    }
    Ok(())
}

/// The engine store of `spec` from the factory of `app`, built as `mode` says
/// ([`slicefs::StoreOpener::open_store`]). A directory store is the one of
/// [`chunk_store::engine::dir_store`] (its temporary files in `local/scratch`
/// of the directory). An S3 store keeps its temporary files in `scratch` of its
/// own folder in the local folder of `app` (`--local-dir`, made by the open,
/// see [`slicefs::HostPlaces::journal_dir`]) and needs it. A bare open writes
/// nothing to the store.
pub fn open_store(app: &impl StoreOpener, spec: &StoreSpec, mode: &OpenMode) -> io::Result<Store> {
    refuse_without_feature(spec)?;
    app.open_store(&spec.location(), mode)
}

/// [`NO_FEATURE`] for an S3 store in a build with no S3 code.
fn refuse_without_feature(spec: &StoreSpec) -> io::Result<()> {
    if matches!(spec, StoreSpec::S3 { .. }) && !cfg!(feature = "s3") {
        return Err(io::Error::other(NO_FEATURE));
    }
    Ok(())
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

    /// The services of a test with `--local-dir` `local` and `--s3-endpoint`
    /// `endpoint`.
    fn app_of(local: Option<&Path>, endpoint: Option<&str>) -> slicefs::App {
        let mut c = slicefs::Config::builder();
        if let Some(l) = local {
            c = c.local_dir(l);
        }
        if let Some(e) = endpoint {
            c = c.s3_endpoint(e);
        }
        app(c.build().unwrap())
    }

    /// The `App` of `config`, with the S3 backend in a build with the feature
    /// `s3` (what `main` builds).
    fn app(config: slicefs::Config) -> slicefs::App {
        #[cfg(feature = "s3")]
        let s3 = config.s3.clone();
        let builder = slicefs::App::builder(config);
        #[cfg(feature = "s3")]
        let builder = builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3)));
        builder.build().unwrap()
    }

    /// The host folder of `store` with the services `app` (no `--local-dir`
    /// of the call).
    fn home_of(app: &slicefs::App, store: &str) -> PathBuf {
        slicefs::HostPlaces::journal_dir(app, &StoreSpec::parse(Path::new(store)).unwrap().location(), None)
    }

    /// The `ctl/` folder of `store` with the services `app`.
    fn ctl_of(app: &slicefs::App, store: &str) -> PathBuf {
        slicefs::HostPlaces::ctl_dir(app, &StoreSpec::parse(Path::new(store)).unwrap().location(), None)
    }

    #[test]
    fn the_host_files_of_an_s3_store_are_in_the_local_dir() {
        let home = Path::new("/home-of-this-machine");
        let app = app_of(Some(home), None);
        // A directory store keeps `ctl/` in the store; an S3 store has no
        // directory: its `ctl/` is in its folder in `--local-dir`.
        assert_eq!(ctl_of(&app, "/data/store"), Path::new("/data/store/ctl"));
        assert_eq!(ctl_of(&app, "s3://b/p"), home_of(&app, "s3://b/p").join(crate::ctl::CTL_DIR));
        assert_eq!(crate::content::rehash_tmp_dir_in(Path::new("/data/store"), home), Path::new("/data/store/rehash-tmp"));
        assert_eq!(crate::content::rehash_tmp_dir_in(Path::new("s3://b/p"), home), Path::new("/home-of-this-machine/rehash-tmp"));
        // `--local-dir` wins, with a folder for each store in it; with none a
        // directory store has `local`, and an S3 store a path that no command
        // uses (a command was refused before).
        assert_eq!(home_of(&app, "/data/store").parent(), Some(home));
        let none = app_of(None, None);
        assert_eq!(home_of(&none, "/data/store"), Path::new("/data/store/local"));
        assert!(home_of(&none, "s3://b/p").starts_with("/nonexistent"));
        assert_eq!(home_of(&app, "s3://b/p").parent(), Some(home));
    }

    /// CR-01: two S3 stores with one `--local-dir` share no host-local file:
    /// not `ctl/` (so `root commit` of one never goes to the mount of the
    /// other), not `rehash-tmp`, not `store.lock` and not the journals.
    #[test]
    fn two_stores_in_one_local_dir_share_no_host_file() {
        let local = Path::new("/home-of-this-machine");
        let app = app_of(Some(local), None);
        let (a, b) = (Path::new("s3://bucket/a"), Path::new("s3://bucket/b"));
        let (ha, hb) = (home_of(&app, "s3://bucket/a"), home_of(&app, "s3://bucket/b"));
        assert_ne!(ha, hb);
        assert_ne!(ctl_of(&app, "s3://bucket/a"), ctl_of(&app, "s3://bucket/b"));
        assert_ne!(crate::content::rehash_tmp_dir_in(a, &ha), crate::content::rehash_tmp_dir_in(b, &hb));
        // The same bucket and prefix on another server is another store (the
        // S3 backend names the endpoint); the same store is the same folder
        // each time.
        let other = app_of(Some(local), Some("http://127.0.0.1:9000"));
        if cfg!(feature = "s3") {
            assert_ne!(home_of(&other, "s3://bucket/a"), ha);
        }
        assert_eq!(home_of(&other, "s3://bucket/a"), home_of(&other, "s3://bucket/a"));
        // A trailing `/` names the same prefix.
        assert_eq!(home_of(&app, "s3://bucket/a/"), ha);
        // The store lock files of the two stores are two files.
        let dir = tempfile::tempdir().unwrap();
        let in_dir = app_of(Some(dir.path()), None);
        let (la, lb) = (home_of(&in_dir, "s3://bucket/a"), home_of(&in_dir, "s3://bucket/b"));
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
        let a = app_of(None, None);
        for e in [
            open_store(&app_of(Some(Path::new("/l")), None), &StoreSpec::parse(s3_store).unwrap(), &OpenMode::bare()).map(drop).unwrap_err(),

            crate::header::read(&a, s3_store).unwrap_err(),
            crate::header::has_data(&a, s3_store).unwrap_err(),
            crate::header::rehash_done(&a, s3_store).unwrap_err(),
            crate::open::open(&a, s3_store).map(drop).unwrap_err(),
            crate::gc::store_usage(&a, s3_store).map(drop).unwrap_err(),
        ] {
            assert!(e.to_string().contains(NO_FEATURE), "{e}");
        }
        assert!(crate::content::require_store(&a, s3_store).unwrap_err().contains(NO_FEATURE));
        assert!(crate::header::only_engine_leftovers(&a, s3_store).unwrap_err().to_string().contains(NO_FEATURE));
    }

    #[cfg(feature = "s3")]
    #[test]
    fn an_s3_store_needs_a_local_dir_before_any_network_call() {
        let spec = StoreSpec::parse(Path::new("s3://b/p")).unwrap();
        let e = open_store(&app_of(None, None), &spec, &OpenMode::bare()).map(drop).unwrap_err();
        assert_eq!(e.to_string(), NEEDS_LOCAL);
        // An endpoint with user info makes no `App`, so no open and no folder.
        let info = slicefs::Config::builder().s3_endpoint("http://u:p@h").local_dir("/nonexistent/never-made").build();
        assert!(info.unwrap_err().to_string().contains("user name"));
        assert!(!Path::new("/nonexistent/never-made").exists());
    }

    #[test]
    fn an_endpoint_with_user_info_is_refused_without_its_text() {
        for url in ["http://uname-x:pw-y@127.0.0.1:9000", "https://keyname-z@host/path", "http://a:b@h"] {
            let e = check_s3(&S3Options { endpoint: Some(url.into()), ..S3Options::default() }).unwrap_err();
            assert!(!e.contains("uname-x") && !e.contains("pw-y") && !e.contains("keyname-z") && !e.contains('@'), "{e}");
        }
        for url in ["http://127.0.0.1:9000", "https://host/a@b", "host:9000"] {
            assert!(check_s3(&S3Options { endpoint: Some(url.into()), ..S3Options::default() }).is_ok(), "{url}");
        }
    }
}
