//! `slicefs store create`: make a new store, one time (#622).
//!
//! The command makes the header of a new store (the create-once tag
//! `sys/format`, [`crate::header`]) and nothing more: no branch and no tag.
//! A later `seed`, `import` or `mount` writes into the store. The header is
//! the same header that the first `seed` makes, with the same three settings
//! that last for the life of the store: the hash, the chunk profile and the
//! boundary salt.
//!
//! A repeat is safe:
//! - no store at the path: the command makes the header ([`Outcome::Created`]);
//! - a store with the same settings: nothing is written ([`Outcome::Exists`]);
//! - a store with other settings: refused, and each setting that differs is
//!   named ([`msg_settings_differ`]); nothing is written;
//! - a path that holds something that is not a store: refused, and nothing
//!   is written.
//!
//! An omitted option asks for the default of a new store (blake3-256,
//! 4/8/32 KiB, no salt), not for "any value". `--boundary-salt random` asks
//! for a salt that the command picks, so a store that has a salt has the same
//! setting.
//!
//! Two commands at once: the tag is create-once, so one create wins. The
//! other gets `AlreadyExists`, reads the header of the winner and gives
//! `Exists` or the refusal. The loser can leave one header object that no
//! tag names; `slicefs gc` frees it.

use std::path::Path;

use chunk_store::{ChunkProfile, ObjectHasher, DEFAULT_HASHER};

use crate::content::SaltOpt;
use crate::header::{self, Header, Want};
use crate::{Hashers, StoreOpener};

/// The settings that `store create` asks for. `None` asks for the default of
/// a new store.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request<'a> {
    /// `--hash` (`None`: blake3-256).
    pub hash: Option<&'a str>,
    /// `--chunk-profile` (`None`: 4/8/32 KiB).
    pub profile: Option<ChunkProfile>,
    /// `--boundary-salt` (`None`: no salt).
    pub salt: Option<SaltOpt>,
    /// The hidden `--format-line` options: header lines that a new store
    /// gets after its own lines (a test hook: the scripts make a store with
    /// an unknown feature flag). The whole header is parsed before any
    /// write, so a bad line makes nothing. An existing store does not
    /// compare them: they are no setting.
    pub lines: &'a [String],
}

/// The settings of a store that last for its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The name of the hash of the object IDs.
    pub hash: &'static str,
    /// The FastCDC chunk profile.
    pub profile: ChunkProfile,
    /// The boundary salt of the metadata trees (`None`: no salt).
    pub salt: Option<[u8; 32]>,
}

impl Settings {
    /// The settings of the parsed header `h`.
    fn of(app: &impl Hashers, h: &Header) -> std::io::Result<Settings> {
        let name = h.hash().unwrap_or(DEFAULT_HASHER.name());
        let hasher = app.hasher_by_name(name).ok_or_else(|| std::io::Error::other(format!("the store header names the hash {name:?}, which this SliceFS does not know")))?;
        Ok(Settings { hash: hasher.name(), profile: crate::content::profile_of(Some(h)), salt: h.boundary_salt() })
    }

    /// The settings as words: `hash NAME  chunk-profile MIN/AVG/MAX
    /// boundary-salt HEX|none`. The values have the form of the options.
    pub fn words(&self) -> String {
        format!("hash {}  chunk-profile {}  boundary-salt {}", self.hash, profile_words(self.profile), salt_words(self.salt))
    }
}

/// What `store create` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// This command made the store.
    Created(Settings),
    /// The store was there with the same settings; nothing was written.
    Exists(Settings),
}

impl Outcome {
    /// The one result line on stdout: `created  store  <settings>` or
    /// `exists   store  <settings>`. The first word tells a script the result.
    pub fn line(&self) -> String {
        match self {
            Outcome::Created(s) => format!("created  store  {}", s.words()),
            Outcome::Exists(s) => format!("exists   store  {}", s.words()),
        }
    }
}

/// A chunk profile in the form of `--chunk-profile`: `MIN/AVG/MAX` in KiB.
fn profile_words(p: ChunkProfile) -> String {
    format!("{}/{}/{}", p.min() / 1024, p.avg() / 1024, p.max() / 1024)
}

/// A boundary salt in the form of `--boundary-salt`, or `none`.
fn salt_words(salt: Option<[u8; 32]>) -> String {
    salt.as_ref().map_or_else(|| "none".to_owned(), header::salt_hex)
}

/// The text of a `--boundary-salt` request (`None`: no option).
fn salt_request_words(salt: Option<SaltOpt>) -> String {
    salt.map_or_else(|| "none".to_owned(), |s| s.to_string())
}

/// The refusal of a store whose settings are not the settings of the
/// command. `diffs` names each setting that differs.
pub fn msg_settings_differ(store: &Path, diffs: &[String]) -> String {
    let store = store.display();
    let diffs = diffs.join("; ");
    format!("{store}: the store exists with other settings: {diffs}. Nothing was written. These settings are fixed when the store is made.")
}

/// The refusal of a path that holds something that is not a store.
fn msg_not_a_store(store: &Path, what: &str) -> String {
    let store = store.display();
    format!("{store} is not a store: {what}. Nothing was written. Give a new path or an empty directory.")
}

/// Each setting of `have` that is not the setting of `want` (empty: the
/// same settings).
fn differences(have: &Settings, want: &Request<'_>, hash: &dyn ObjectHasher) -> Vec<String> {
    let mut out = Vec::new();
    if have.hash != hash.name() {
        out.push(format!("hash: the store has {}, the command asks for {}", have.hash, hash.name()));
    }
    let profile = want.profile.unwrap_or(ChunkProfile::DEFAULT);
    if have.profile != profile {
        out.push(format!("chunk profile: the store has {}, the command asks for {}", profile_words(have.profile), profile_words(profile)));
    }
    let same_salt = match want.salt {
        None => have.salt.is_none(),
        Some(SaltOpt::Random) => have.salt.is_some(),
        Some(SaltOpt::Value(v)) => have.salt == Some(v),
    };
    if !same_salt {
        out.push(format!("boundary salt: the store has {}, the command asks for {}", salt_words(have.salt), salt_request_words(want.salt)));
    }
    out
}

/// What is at a store path ([`probe`]).
pub(crate) enum Probe {
    /// No store: a missing path, an empty directory, or the engine
    /// directories with no header and no ref (a create that a crash
    /// stopped).
    New,
    /// A store with this header.
    Store(Header),
}

/// What is at the path `store`, for `store create` (and for `seed` and
/// `import`, which refuse a path with no store). It writes nothing: in a
/// directory that is not a store, the entries are listed before the first
/// open, because an open makes the engine directories. `Err`: a path that
/// holds something that is not a store (a directory of other files, the
/// text of [`msg_not_a_store`]; a store of an older format with a FORMAT
/// file; data with no header), or a header that does not read.
pub(crate) fn probe(app: &impl StoreOpener, store: &Path) -> std::io::Result<Probe> {
    let refuse = |what: &str| std::io::Error::other(msg_not_a_store(store, what));
    // An S3 store has no folder to list: its header and its data tell.
    if !crate::store_spec::StoreSpec::is_s3(store) {
        let dir = crate::backend::dir::missing_or_empty(store).and_then(|empty| Ok((empty, empty || crate::backend::dir::only_engine_entries(store)?)));
        match dir {
            Ok((true, _)) => return Ok(Probe::New),
            Ok((false, false)) => {
                // An older store (a FORMAT file) is refused with its own
                // message; the read refuses it before any open.
                if crate::backend::dir::old_format_line(store)?.is_some() {
                    header::read(app, store)?;
                }
                // A store with more entries of its user: each space is there,
                // so the open of the read makes no directory.
                if crate::backend::dir::has_engine_spaces(store)
                    && let Some(text) = header::read(app, store)?
                {
                    return header::parse(store, &text).map(Probe::Store);
                }
                return Err(refuse("the directory holds other files"));
            }
            Ok((false, true)) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => return Err(refuse("it is not a directory")),
            Err(e) => return Err(refuse(&e.to_string())),
        }
    }
    // The engine entries only (or an S3 store): a store, a create that runs
    // now or that a crash stopped, or data with no header. A bad header is
    // refused here with its own message.
    if let Some(text) = header::read(app, store)? {
        return header::parse(store, &text).map(Probe::Store);
    }
    if header::has_data(app, store)? {
        return Err(refuse("it has a tag or a branch but no store header (the tag sys/format)"));
    }
    Ok(Probe::New)
}

/// The result for the existing store with the header `h`: [`Outcome::Exists`]
/// when its settings are the settings of `want`, else the refusal that names
/// each difference. A store that this build may not write is refused too.
fn existing(app: &(impl StoreOpener + Hashers), store: &Path, h: &Header, want: &Request<'_>, hash: &dyn ObjectHasher) -> std::io::Result<Outcome> {
    let have = Settings::of(app, h)?;
    let diffs = differences(&have, want, hash);
    if !diffs.is_empty() {
        return Err(std::io::Error::other(msg_settings_differ(store, &diffs)));
    }
    header::decide(app, store, h, Want::Write)?;
    Ok(Outcome::Exists(have))
}

/// `slicefs store create`: make the store `store` with the settings of
/// `want`, one time. See the module text for the results. The opens and the
/// hashers come from `app`.
pub fn create(app: &(impl StoreOpener + Hashers), store: &Path, want: &Request<'_>) -> std::io::Result<Outcome> {
    let name = want.hash.unwrap_or(DEFAULT_HASHER.name());
    let hash = app.hasher_by_name(name).ok_or_else(|| std::io::Error::other(format!("unknown hash {name:?}; known: {}", chunk_store::hasher_names())))?;
    if let Probe::Store(h) = probe(app, store)? {
        return existing(app, store, &h, want, hash);
    }
    let profile = want.profile.unwrap_or(ChunkProfile::DEFAULT);
    // A failed read of the random source makes nothing.
    let salt = match want.salt {
        None => None,
        Some(SaltOpt::Random) => Some(crate::content::random_salt()?),
        Some(SaltOpt::Value(v)) => Some(v),
    };
    match header::create_with(app, store, hash, profile, salt, want.lines) {
        Ok(()) => Ok(Outcome::Created(Settings { hash: hash.name(), profile, salt })),
        // A parallel create won: its header decides.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let text = header::read(app, store)?.ok_or(e)?;
            existing(app, store, &header::parse(store, &text)?, want, hash)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chunk_store::engine::dir_store;
    use metadata::kinds::K_CHUNK;
    use storage_engine::Writer;

    /// One `App` for all the tests: a build of it reads the host ids.
    fn app() -> &'static crate::App {
        static APP: std::sync::OnceLock<crate::App> = std::sync::OnceLock::new();
        APP.get_or_init(|| crate::App::new(crate::Config::default()).unwrap())
    }

    fn profile(min: u32, avg: u32, max: u32) -> ChunkProfile {
        ChunkProfile::new(min << 10, avg << 10, max << 10).unwrap()
    }

    /// The names of the entries of `dir`, sorted, with the names of each
    /// engine directory below it: what a refused create must not change.
    fn tree(dir: &Path) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(dir) else { return out };
        for e in rd {
            let e = e.unwrap();
            out.push(e.file_name().to_string_lossy().into_owned());
            if e.file_type().unwrap().is_dir() {
                out.extend(tree(&e.path()).into_iter().map(|n| format!("{}/{n}", e.file_name().to_string_lossy())));
            }
        }
        out.sort();
        out
    }

    /// The header text of `store`.
    fn header_text(store: &Path) -> String {
        header::read(app(), store).unwrap().expect("a header")
    }

    /// A new path gets the header of the defaults; a repeat finds it and
    /// writes nothing. The store has no branch and no tag.
    #[test]
    fn a_new_store_is_made_once() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("a/b/store");
        let defaults = Settings { hash: DEFAULT_HASHER.name(), profile: ChunkProfile::DEFAULT, salt: None };
        assert_eq!(create(app(), &store, &Request::default()).unwrap(), Outcome::Created(defaults));
        assert!(only_the_header(&store), "no branch and no tag");
        let (text, before) = (header_text(&store), tree(&store));
        assert_eq!(create(app(), &store, &Request::default()).unwrap(), Outcome::Exists(defaults));
        assert_eq!((header_text(&store), tree(&store)), (text, before), "a repeat writes nothing");
        assert_eq!(Outcome::Created(defaults).line(), "created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none");
        assert_eq!(Outcome::Exists(defaults).line(), "exists   store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none");
    }

    /// True when the only tag of `store` is the header and it has no branch.
    fn only_the_header(store: &Path) -> bool {
        let es = dir_store(store).unwrap();
        es.list_branches("", None, 8).unwrap().is_empty() && es.list_tags("", None, 8).unwrap() == vec![header::FORMAT_TAG.to_owned()]
    }

    /// Each setting of the options goes into the header, and the header of
    /// `store create` is the header of the first `seed` with the same
    /// options (the same lines; only the node ID differs).
    #[test]
    fn the_settings_go_into_the_header_as_seed_writes_it() {
        let salt = [7u8; 32];
        let want = Request { hash: Some("sha256"), profile: Some(profile(16, 64, 256)), salt: Some(SaltOpt::Value(salt)), lines: &[] };
        let d = tempfile::tempdir().unwrap();
        let (made, seeded) = (d.path().join("made"), d.path().join("seeded"));
        let got = create(app(), &made, &want).unwrap();
        let s = Settings { hash: "sha256", profile: profile(16, 64, 256), salt: Some(salt) };
        assert_eq!(got, Outcome::Created(s));
        assert_eq!(got.line(), format!("created  store  hash sha256  chunk-profile 16/64/256  boundary-salt {}", header::salt_hex(&salt)));
        assert!(only_the_header(&made));
        crate::content::check_write_full(app(), &seeded, want.hash, want.profile, want.salt, &[]).unwrap();
        let no_node = |t: String| t.lines().filter(|l| !l.starts_with("node ")).collect::<Vec<_>>().join("\n");
        assert_eq!(no_node(header_text(&made)), no_node(header_text(&seeded)));
        assert_eq!(create(app(), &made, &want).unwrap(), Outcome::Exists(s));
        assert_eq!(create(app(), &seeded, &want).unwrap(), Outcome::Exists(s), "a store that seed made");
    }

    /// `--boundary-salt random` makes a salt; a repeat with `random` matches
    /// any salt, and the recorded value matches too.
    #[test]
    fn a_random_salt_is_made_and_matches_a_repeat() {
        let d = tempfile::tempdir().unwrap();
        let want = Request { salt: Some(SaltOpt::Random), ..Request::default() };
        let Outcome::Created(s) = create(app(), d.path(), &want).unwrap() else { panic!("expected Created") };
        let salt = s.salt.expect("a salt");
        assert_eq!(create(app(), d.path(), &want).unwrap(), Outcome::Exists(s));
        let by_value = Request { salt: Some(SaltOpt::Value(salt)), ..Request::default() };
        assert_eq!(create(app(), d.path(), &by_value).unwrap(), Outcome::Exists(s));
    }

    /// Each setting that differs is named, all of them in one message, and
    /// nothing is written.
    #[test]
    fn other_settings_are_refused_and_each_is_named() {
        let (d, e) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let salted = e.path().join("salted");
        create(app(), d.path(), &Request::default()).unwrap();
        create(app(), &salted, &Request { salt: Some(SaltOpt::Value([1; 32])), ..Request::default() }).unwrap();
        let cases: Vec<(&Path, Request<'_>, Vec<&str>)> = vec![
            (d.path(), Request { hash: Some("sha256"), ..Request::default() }, vec!["hash: the store has blake3-256, the command asks for sha256"]),
            (d.path(), Request { profile: Some(profile(16, 64, 256)), ..Request::default() }, vec!["chunk profile: the store has 4/8/32, the command asks for 16/64/256"]),
            (d.path(), Request { salt: Some(SaltOpt::Random), ..Request::default() }, vec!["boundary salt: the store has none, the command asks for random"]),
            (&salted, Request::default(), vec!["boundary salt: the store has 0101", "the command asks for none"]),
            (&salted, Request { salt: Some(SaltOpt::Value([2; 32])), ..Request::default() }, vec!["the command asks for 0202"]),
            (d.path(), Request { hash: Some("sha256"), profile: Some(profile(16, 64, 256)), salt: Some(SaltOpt::Random), lines: &[] }, vec!["hash: ", "; chunk profile: ", "; boundary salt: "]),
        ];
        for (store, want, parts) in cases {
            let (text, before) = (header_text(store), tree(store));
            let err = create(app(), store, &want).expect_err("refused").to_string();
            assert!(err.contains("the store exists with other settings") && err.contains("Nothing was written"), "{err}");
            for p in parts {
                assert!(err.contains(p), "{p:?} not in {err}");
            }
            assert_eq!((header_text(store), tree(store)), (text, before), "nothing is written: {want:?}");
        }
    }

    /// A path that holds something that is not a store is refused, and
    /// nothing is made in it.
    #[test]
    fn a_path_that_is_not_a_store_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        let err = create(app(), &file, &Request::default()).expect_err("a file").to_string();
        assert!(err.contains("is not a store: it is not a directory"), "{err}");

        let mine = d.path().join("mine");
        std::fs::create_dir(&mine).unwrap();
        std::fs::write(mine.join("notes.txt"), b"mine").unwrap();
        let err = create(app(), &mine, &Request::default()).expect_err("other files").to_string();
        assert!(err.contains("is not a store: the directory holds other files"), "{err}");
        assert_eq!(tree(&mine), ["notes.txt"]);

        let old = d.path().join("old");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join(header::FORMAT_FILE), b"slicefs-store 9\n").unwrap();
        let err = create(app(), &old, &Request::default()).expect_err("an older store").to_string();
        assert!(err.contains("store format 9 in a FORMAT file is not supported"), "{err}");
        assert_eq!(tree(&old), [header::FORMAT_FILE]);

        let data = d.path().join("data");
        let engine = dir_store(&data).unwrap();
        let w = Writer::open(&engine).unwrap();
        let id = w.put(b"x").unwrap();
        w.publish("user/x", id, K_CHUNK, &[]).unwrap();
        w.close().unwrap();
        let before = tree(&data);
        let err = create(app(), &data, &Request::default()).expect_err("data with no header").to_string();
        assert!(err.contains("it has a tag or a branch but no store header"), "{err}");
        assert_eq!(tree(&data), before);
        assert!(header::read(app(), &data).unwrap().is_none());
    }

    /// An empty directory and the engine directories that a stopped create
    /// left are new stores.
    #[test]
    fn an_empty_directory_and_engine_leftovers_are_new() {
        for leftovers in [false, true] {
            let d = tempfile::tempdir().unwrap();
            if leftovers {
                drop(dir_store(d.path()).unwrap());
            }
            assert!(matches!(create(app(), d.path(), &Request::default()).unwrap(), Outcome::Created(_)), "leftovers {leftovers}");
            assert!(only_the_header(d.path()));
        }
    }

    /// The state of a create that runs now or that a crash stopped: the
    /// engine directories, its lock files and an object with no tag. That is
    /// a new store, not "other files".
    #[test]
    fn an_unpublished_header_object_is_new() {
        let d = tempfile::tempdir().unwrap();
        let engine = dir_store(d.path()).unwrap();
        let w = Writer::open(&engine).unwrap();
        w.put(b"x").unwrap();
        drop(w);
        drop(engine);
        let before = tree(d.path());
        let got = create(app(), d.path(), &Request::default());
        assert!(matches!(got, Ok(Outcome::Created(_))), "{got:?} in {before:?}");
    }

    /// A directory with `name/` and other files is refused, and the refusal
    /// makes nothing in it.
    #[test]
    fn a_directory_with_a_name_folder_and_other_files_is_unchanged() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("name")).unwrap();
        std::fs::write(d.path().join("notes.txt"), b"mine").unwrap();
        let before = tree(d.path());
        let err = create(app(), d.path(), &Request::default()).expect_err("other files").to_string();
        assert!(err.contains("is not a store"), "{err}");
        assert_eq!(tree(d.path()), before);
    }

    /// A store with one more file of its user (`.DS_Store` of macOS) is
    /// still the store.
    #[test]
    fn a_store_with_a_file_of_its_user_exists() {
        let d = tempfile::tempdir().unwrap();
        create(app(), d.path(), &Request::default()).unwrap();
        std::fs::write(d.path().join(".DS_Store"), b"x").unwrap();
        let before = tree(d.path());
        assert!(matches!(create(app(), d.path(), &Request::default()).unwrap(), Outcome::Exists(_)));
        assert_eq!(tree(d.path()), before);
    }

    /// A store that this build may not write is refused, also when its
    /// settings are the same.
    #[test]
    fn a_store_with_an_unknown_incompat_flag_is_refused() {
        let d = tempfile::tempdir().unwrap();
        crate::content::check_write_full(app(), d.path(), None, None, None, &["incompat test-new-feature r-test".to_owned()]).unwrap();
        let err = create(app(), d.path(), &Request::default()).expect_err("refused").to_string();
        assert!(err.contains("test-new-feature"), "{err}");
    }

    /// The lines of `--format-line` go into the header of a new store, in
    /// order; a bad line makes nothing; an existing store does not compare
    /// them.
    #[test]
    fn format_lines_go_into_a_new_header_only() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("s");
        let lines = ["compat test-b r-test".to_owned(), "compat test-a r-test".to_owned()];
        assert!(matches!(create(app(), &store, &Request { lines: &lines, ..Request::default() }).unwrap(), Outcome::Created(_)));
        assert!(header_text(&store).ends_with("compat test-b r-test\ncompat test-a r-test\n"), "{}", header_text(&store));
        assert!(matches!(create(app(), &store, &Request::default()).unwrap(), Outcome::Exists(_)), "the lines are no setting");

        let bad = d.path().join("bad");
        let err = create(app(), &bad, &Request { lines: &["incompat Bad_Name r-test".to_owned()], ..Request::default() }).expect_err("refused").to_string();
        assert!(err.contains("bad feature flag line"), "{err}");
        assert!(!bad.exists(), "a bad line makes nothing");
    }

    /// An unknown hash name is refused before anything is made.
    #[test]
    fn an_unknown_hash_makes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("s");
        let err = create(app(), &store, &Request { hash: Some("md5"), ..Request::default() }).expect_err("refused").to_string();
        assert!(err.contains("unknown hash \"md5\""), "{err}");
        assert!(!store.exists());
    }

    /// Creates at the same time: the tag is create-once, so exactly one
    /// makes the store, the others find it. With other settings, the losers
    /// are refused. The header has one node ID.
    #[test]
    fn parallel_creates_make_one_header() {
        const N: usize = 4;
        for mixed in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let store = d.path().join("s");
            let barrier = std::sync::Barrier::new(N);
            let results: Vec<std::io::Result<Outcome>> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..N)
                    .map(|i| {
                        let (store, barrier) = (&store, &barrier);
                        s.spawn(move || {
                            let want = Request { hash: (mixed && i % 2 == 1).then_some("sha256"), ..Request::default() };
                            barrier.wait();
                            create(app(), store, &want)
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            let created = results.iter().filter(|r| matches!(r, Ok(Outcome::Created(_)))).count();
            assert_eq!(created, 1, "{results:?}");
            let refused = results.iter().filter(|r| r.is_err()).count();
            if mixed {
                assert_eq!(refused, N / 2, "the losers with the other hash: {results:?}");
            } else {
                assert_eq!(refused, 0, "{results:?}");
            }
            let es = dir_store(&store).unwrap();
            assert_eq!(es.list_tags("", None, 8).unwrap(), vec![header::FORMAT_TAG.to_owned()]);
            assert!(header_text(&store).lines().filter(|l| l.starts_with("node ")).count() == 1);
        }
    }
}
