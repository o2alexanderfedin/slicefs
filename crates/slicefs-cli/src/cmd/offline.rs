//! The commands that work on a store with no mount: `seed`, `import`, `gc`,
//! `rehash`, `stats`, `scrub` and `report`.

use std::time::Duration;

use slicefs::{App, Config};
use crate::cli::Cmd;
use crate::{gc, import, rehash, scrub, seed, stats};

use super::{exit_code, fail};

/// The read buffer of the input of `import`: the scanner reads 512-byte
/// blocks.
const IMPORT_READ_BUF: usize = 64 << 10;

/// Runs `seed`, `import`, `gc`, `rehash`, `stats`, `scrub` or `report`. `gc` takes the keys of
/// `config.gc` for the flags that the user did not give.
pub fn run(app: &App, config: &Config, command: Cmd, json: bool) {
    match command {
        Cmd::Seed { store, source_dir, name, dedup_from, jobs, tar_view } => {
            let jobs = jobs.map(usize::from);
            let opts = seed::SeedOptions { name, dedup_from, jobs, tar_view, ..seed::SeedOptions::default() };
            if let Err(e) = seed::run_seed_opts(app, &store, &source_dir, &opts) {
                fail(json, "seed", &e, exit_code(&*e, 1));
            }
        }
        Cmd::Import { store, input, name, tar_view, dedup_from } => {
            // The input opens first: a bad path writes nothing.
            let reader: Box<dyn std::io::Read> = if input.as_os_str() == "-" {
                Box::new(std::io::stdin().lock())
            } else {
                match std::fs::File::open(&input) {
                    Ok(f) => Box::new(f),
                    Err(e) => fail(json, "import", &format!("{}: {e}", input.display()), exit_code(&e, 1)),
                }
            };
            let opts = import::ImportOptions { name, tar_view, dedup_from, ..import::ImportOptions::default() };
            let input = std::io::BufReader::with_capacity(IMPORT_READ_BUF, reader);
            if let Err(e) = import::run_import(app, &store, input, &opts) {
                fail(json, "import", &e, exit_code(&*e, 1));
            }
        }
        Cmd::Gc { store, grace, name_grace, stay, .. } => {
            // `config.gc` holds a flag that the user gave (config_file::load).
            let grace = config.gc.grace.unwrap_or(grace);
            let name_grace = config.gc.name_grace.unwrap_or(name_grace);
            let opts = gc::GcOptions { grace: Duration::from_secs(grace), name_grace: Duration::from_secs(name_grace), stay: Duration::from_secs(stay) };
            if let Err(e) = gc::run_gc(app, &store, &opts) {
                // 3: the store-index step failed, the next gc tries again;
                // 75: the store is busy; 1: every other error, also damaged
                // packs or missing live objects.
                fail(json, "gc", &e, gc_exit_code(&*e));
            }
        }
        Cmd::Rehash { to, chunk_profile, dry_run, src, dst } => {
            if let Err(e) = rehash::run_rehash(app, &src, dst.as_deref(), to.as_deref(), chunk_profile, dry_run) {
                fail(json, "rehash", &e, exit_code(&*e, 1));
            }
        }
        Cmd::Stats { store } => {
            if let Err(e) = stats::run_stats(app, &store, json) {
                fail(json, "stats", &e, exit_code(&*e, 1));
            }
        }
        Cmd::Scrub { store } => {
            if let Err(e) = scrub::run_scrub(app, &store, json) {
                // 1: damage found; 2: scrub could not run (no store, a
                // refused store or header, segments that do not load, a
                // temp file error of a sorter).
                let code = if e.downcast_ref::<scrub::DamageFound>().is_some() { 1 } else { 2 };
                fail(json, "scrub", &e, code);
            }
        }
        Cmd::Report { store } => report(app, config, &store, json, crate::config_file::ConfigStatus::Ok),
        other => unreachable!("not an offline command: {other:?}"),
    }
}

/// The exit status of a failed `slicefs gc`: 3 for [`gc::IndexStepFailed`],
/// else [`exit_code`] (75 for a busy store, 1 for every other error). The
/// decision of Plan 71-12 (reversible): 3 wins over 75, because the
/// store-index step has its own contract (the next gc tries it again).
fn gc_exit_code(e: &(dyn std::error::Error + 'static)) -> i32 {
    if e.downcast_ref::<gc::IndexStepFailed>().is_some() { 3 } else { exit_code(e, 1) }
}

/// `slicefs report <store>`; `config_status` is the state of the config load.
pub fn report(app: &App, config: &Config, store: &std::path::Path, json: bool, config_status: crate::config_file::ConfigStatus) {
    let build = slicefs::report::BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        commit: env!("SLICEFS_GIT_COMMIT"),
        target: env!("SLICEFS_BUILD_TARGET"),
        profile: env!("SLICEFS_BUILD_PROFILE"),
        // The features that change what the binary does (review IN-04).
        features: [("s3", cfg!(feature = "s3")), ("lock-stats", cfg!(feature = "lock-stats")), ("deadlock-detect", cfg!(feature = "deadlock-detect"))].into_iter().filter_map(|(f, on)| on.then_some(f)).collect(),
    };
    // Names only: the report never reads the value of a variable.
    let env = slicefs::report::env_names(&crate::config_file::env_names(), std::env::vars_os().map(|(name, _)| name));
    let probe = slicefs::report::HostProbe::new(std::env::var_os("FUSERMOUNT_PATH").is_some(), app.clock());
    // Only the fact that a branch was given, never its name.
    let inputs = slicefs::report::Inputs { build: &build, probe: &probe, env: &env, branch_given: config.host.branch.is_some(), config_status: config_status.word(), clock: app.clock(), stats_limit: slicefs::report::STATS_LIMIT };
    if let Err(e) = slicefs::report::run_report(app, store, &inputs, json) {
        fail(json, "report", &e, exit_code(&e, 1));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::gc_exit_code;

    /// A failed store-index step gives 3; damage and every other error give 1.
    #[test]
    fn gc_exit_code_tells_the_index_step_from_other_errors() {
        let index: Box<dyn std::error::Error> = Box::new(crate::gc::IndexStepFailed::default());
        assert_eq!(gc_exit_code(&*index), 3);
        // gc_report fills the report of the error; the downcast still finds it.
        let reported: Box<dyn std::error::Error> = Box::new(crate::gc::IndexStepFailed { report: "expiry: no ended ref".to_owned() });
        assert_eq!(gc_exit_code(&*reported), 3);
        let damage: Box<dyn std::error::Error> = "gc: 1 packs do not read and 0 live objects have no pack: run slicefs scrub".into();
        assert_eq!(gc_exit_code(&*damage), 1);
        let io: Box<dyn std::error::Error> = Box::new(std::io::Error::other("x"));
        assert_eq!(gc_exit_code(&*io), 1);
    }

    /// Owner answer Q2 and the gc decision of Plan 71-12 (reversible): a
    /// failed store-index step gives 3 also when the store is busy, and a
    /// busy gc with no index-step failure gives 75 (a `MetaError::Busy` and
    /// a busy error of the chunk store). The other errors keep 1. Note: an
    /// `IndexStepFailed` has no source today, so no error is both; the order
    /// of the checks in `gc_exit_code` holds the decision for a later cause.
    #[test]
    fn gc_exit_code_index_step_wins_over_busy() {
        use slicefs_traits::metadata::MetaError;
        let index: Box<dyn std::error::Error> = Box::new(crate::gc::IndexStepFailed::default());
        assert_eq!(gc_exit_code(&*index), 3);
        let busy: Box<dyn std::error::Error> = Box::new(MetaError::busy(Some(Duration::from_secs(60)), None));
        assert_eq!(gc_exit_code(&*busy), 75, "a busy gc with no index-step failure");
        let store_busy: Box<dyn std::error::Error> = Box::new(chunk_store::test_busy_error(Duration::from_secs(60), true));
        assert_eq!(gc_exit_code(&*store_busy), 75, "a busy error of the chunk store");
        let text: Box<dyn std::error::Error> = "gc: the store is gone".into();
        assert_eq!(gc_exit_code(&*text), 1);
    }

    /// Owner answer Q2: the error that `seed` gets from a busy close of its
    /// chunk store (`finish`: `closed?` of `cs.close()`, a
    /// `chunk_store::Error::Io` with the busy wait error) exits 75 through
    /// `exit_code`. A guard of the error type of the seed close: it passes
    /// at the start of Plan 71-12 (Plan 71-11 made `exit_code` know it).
    #[test]
    fn exit_code_of_a_busy_seed_close_is_75() {
        let closed: Result<(), chunk_store::Error> = Err(chunk_store::test_busy_error(Duration::from_secs(60), true));
        let seed = || -> Result<(), Box<dyn std::error::Error>> {
            closed?;
            Ok(())
        };
        let e = seed().unwrap_err();
        assert_eq!(super::super::exit_code(&*e, 1), 75, "{e}");
    }

    /// A collector that ignores its step and gives the next scripted result
    /// (a round or an error), then empty rounds.
    struct Results(std::sync::Mutex<std::collections::VecDeque<storage_engine::Result<storage_engine::Collected>>>);

    impl crate::collector::Collector for Results {
        fn collect(&self, _step: &crate::collector::CollectStep<'_>, _opts: &storage_engine::CollectOptions) -> storage_engine::Result<storage_engine::Collected> {
            self.0.lock().unwrap().pop_front().unwrap_or_else(|| Ok(storage_engine::Collected::default()))
        }
    }

    /// The exit status of `slicefs gc` for the error that `gc_report` gives
    /// on a new seeded store whose collector gives `rounds`. On a manual clock.
    fn gc_exit_of(rounds: Vec<storage_engine::Result<storage_engine::Collected>>) -> i32 {
        let clock = storage_engine::ManualClock::new();
        let collector = std::sync::Arc::new(Results(std::sync::Mutex::new(rounds.into_iter().collect())));
        let app = crate::App::builder(crate::Config::default()).clock(clock.clone()).collector(collector).build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        let store = dir.path().join("store");
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let poll = storage_engine::Tuning::default().poll;
        let e = clock.drive(poll, Duration::from_secs(600), || crate::gc::gc_report(&app, &store, &crate::gc::GcOptions::default())).unwrap_err();
        gc_exit_code(&*e)
    }

    /// Owner answer Q2 and the gc decision of Plan 71-12, through the real
    /// gc run: a round that gives up on a busy store (the engine error
    /// `Busy`) gives 75; the same busy round after a round that failed the
    /// store-index step gives 3 (3 wins over 75); a round error that is not
    /// busy gives 1.
    #[test]
    fn gc_exit_code_of_a_busy_gc_round_is_75_and_3_after_a_failed_index_step() {
        use storage_engine::{Collected, Error, IndexBuild};
        let worked = Collected { packs: 1, ..Collected::default() };
        let index_failed = Collected { packs: 1, index: IndexBuild::Failed, index_errors: 1, ..Collected::default() };
        let busy = || Error::Busy(Duration::from_secs(60));
        assert_eq!(gc_exit_of(vec![Ok(worked), Err(busy())]), 75, "a busy gc round");
        assert_eq!(gc_exit_of(vec![Ok(index_failed), Err(busy())]), 3, "a busy gc round after a failed index step");
        assert_eq!(gc_exit_of(vec![Ok(worked), Err(Error::Corrupt("a test pack".to_owned()))]), 1, "a failed gc round");
    }
}
