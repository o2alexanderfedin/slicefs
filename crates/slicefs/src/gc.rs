//! `gc` subcommand: the ref expiry pass and the engine collector.
//!
//! ## Usage
//!
//! ```text
//! slicefs gc [--grace SECS] [--name-grace SECS] [--for SECS] <store>
//! ```
//!
//! The command takes no store lock, so it runs beside live mounts of this and
//! of other machines. Only the engine deletes objects, by its own protocol
//! (see [`crate::collector`]). The steps:
//!
//! 1. Check that the store exists and that its header allows a write. Refuse
//!    when a reader of this machine that holds the store lock runs
//!    ([`crate::header::refuse_beside_readers`]). A read-only mount of an
//!    `ro_compat` store has a hold lease too (lease records only, never data),
//!    so a collector of another machine does not delete what it reads.
//! 2. Run the expiry pass (PIN-02): delete each pin and each temporary branch
//!    whose `expires` time has passed (by name; the engine leaves a
//!    tombstone). End the lease of each branch whose writer is dead on this
//!    machine, so that a round does not wait for it.
//! 3. Run rounds of the collector of `App` ([`crate::CollectorService`],
//!    [`crate::collector::run_rounds`]) until one does nothing, and then for
//!    `--for` seconds more. With [`crate::collector::NoCollector`] the command
//!    ends after its first idle round; steps 2, 4 and 5 still run. `--grace` is
//!    the time between condemn and doom (default 0). `--name-grace` is the
//!    time that a deleted name stays taken (default 24 h). A round says one line ([`crate::collector::round_line`]).
//! 4. Print one line about the store index ([`index_line`]): what the rounds
//!    built, or why they built nothing.
//! 5. Print the disk usage of the store before and after.
//!
//! Exit status 1 when a round shows a pack that does not read (`damaged`) or a
//! live object that no pack has (`missing`); the other collector of a busy
//! round is no error. Exit status 3 ([`IndexStepFailed`]) when the index step
//! failed in any round of the run (`index_errors > 0`), also when another
//! round built the index: a later round can delete packs after its rebuild
//! failed, so an earlier build is no proof of a good index. The lines of steps
//! 2 to 5 come first. Damage wins: with damage and a failed index step, the
//! status is 1.

use std::path::Path;
use std::time::Duration;

use metadata::names::RefKind;
use crate::{CollectorService, Hashers, HostPlaces, OpenMode, StoreOpener};

/// The options of `slicefs gc`.
#[derive(Debug, Clone)]
pub struct GcOptions {
    /// The time between condemn and doom of a round (`--grace`).
    pub grace: Duration,
    /// The time that a deleted name stays taken (`--name-grace`).
    pub name_grace: Duration,
    /// Go on with rounds for so long (`--for`).
    pub stay: Duration,
    /// Force a new index base even if normal coverage passes.
    pub rebuild_index: bool,
}

impl Default for GcOptions {
    fn default() -> Self {
        GcOptions { grace: Duration::ZERO, name_grace: Duration::from_secs(24 * 60 * 60), stay: Duration::ZERO, rebuild_index: false }
    }
}

impl GcOptions {
    /// The options of the collector.
    pub fn collect_options(&self) -> storage_engine::CollectOptions {
        let mut opts = storage_engine::CollectOptions { grace: self.grace, tombstone_grace: self.name_grace, ..storage_engine::CollectOptions::default() };
        if self.rebuild_index {
            opts.index_rebuild_keys = 0;
        }
        opts
    }
}

/// The size of a store as its pack list gives it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StoreSize {
    /// The bytes of all packs.
    pub bytes: u64,
    /// The number of packs.
    pub packs: u64,
}

/// The size of the store at `path`: the sum of the lengths in the pack list of
/// the engine (`SharedPacks::each`, one page in memory at a time). A file in
/// the folder that is no pack is not counted, and a store on S3 has the same
/// answer from the same call.
///
/// # Errors
///
/// The list of the packs fails.
///
/// The store is a bare open of the factory of `app`.
///
/// # Errors
///
/// The open of the store, or the list of the packs, fails.
pub fn store_usage(app: &impl StoreOpener, path: &Path) -> std::io::Result<StoreSize> {
    let spec = crate::store_spec::StoreSpec::parse(path).map_err(std::io::Error::other)?;
    sum_packs(&crate::store_spec::open_store(app, &spec, &OpenMode::bare())?)
}

/// The sum of the lengths in the pack list of `store`.
fn sum_packs(store: &storage_engine::Store) -> std::io::Result<StoreSize> {
    let mut size = StoreSize::default();
    store
        .packs
        .each(&mut |l| {
            size.bytes += l.len;
            size.packs += 1;
            Ok(())
        })
        .map_err(|e| std::io::Error::other(format!("the list of the packs: {e}")))?;
    Ok(size)
}

/// "store disk usage: before A bytes (N packs), after C bytes (M packs)".
pub fn usage_line(before: StoreSize, after: StoreSize) -> String {
    format!(
        "store disk usage: before {} bytes ({} packs), after {} bytes ({} packs)",
        before.bytes, before.packs, after.bytes, after.packs
    )
}

/// The one line about the store index (#709, D8): what the rounds of a run
/// did with it, or why they built nothing. It has no path and no host name.
pub fn index_line(c: &storage_engine::Collected) -> String {
    use storage_engine::IndexBuild;
    let text = match c.index {
        IndexBuild::Built => format!(
            "built {} shards, merged {} deltas, deleted {} old index objects",
            c.index_shards, c.index_merged, c.index_deleted
        ),
        IndexBuild::Current => "no build, the index is up to date".to_owned(),
        IndexBuild::BelowLimit => format!("no build, {} new deltas are below the rebuild limit", c.index_deltas),
        IndexBuild::Foreign => "no build, a newer SliceFS version wrote the index".to_owned(),
        IndexBuild::NoNumber => "no build, no build number is free".to_owned(),
        IndexBuild::Off => "no build, the index build is off".to_owned(),
        IndexBuild::NotRun => "no build, no round of the collector ran".to_owned(),
        IndexBuild::Failed => "no build".to_owned(),
    };
    let mut line = format!("store index: {text}");
    if c.index != IndexBuild::Built && c.index_deleted > 0 {
        line.push_str(&format!("; deleted {} old index objects", c.index_deleted));
    }
    if c.index_damaged > 0 {
        line.push_str(&format!("; {} damaged index objects kept", c.index_damaged));
    }
    if c.index_errors > 0 {
        let rounds = if c.index_errors == 1 { "1 round".to_owned() } else { format!("{} rounds", c.index_errors) };
        line.push_str(&format!("; the index step failed in {rounds}, the next round tries again"));
    }
    line
}

/// The error of [`run_gc`] and [`gc_report`] when the store-index step failed
/// in any round of the run. The rounds still deleted the packs that they
/// chose. `slicefs gc` exits with status 3
/// for it, with status 75 for a busy store, and with status 1 for every
/// other error.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexStepFailed {
    /// The report lines of the run, joined with `\n`, as [`gc_report`] gives
    /// them on success (review WR-01). Empty from [`run_gc`], which printed
    /// them on stdout. The text of the error does not have them.
    pub report: String,
}

impl std::fmt::Display for IndexStepFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("gc: the store-index step failed; the report on stdout says what gc freed, and the next gc tries the index step again")
    }
}

impl std::error::Error for IndexStepFailed {}

/// The end of a run from its sums: damaged packs or missing live objects
/// first (exit status 1, `slicefs scrub`), then a failed index step
/// in any round ([`IndexStepFailed`]). Only a run with no failed index step
/// is Ok.
fn outcome(total: &storage_engine::Collected) -> Result<(), Box<dyn std::error::Error>> {
    if total.damaged > 0 || total.missing > 0 {
        return Err(format!("gc: {} packs do not read and {} live objects have no pack: run slicefs scrub", total.damaged, total.missing).into());
    }
    if total.index_errors > 0 {
        return Err(Box::new(IndexStepFailed::default()));
    }
    Ok(())
}

/// Run `slicefs gc` on the store at `store_path` with the services of `app`
/// and print the report, a line at a time.
///
/// # Errors
///
/// Returns an error if:
/// - The store is missing, or its header refuses a write.
/// - A reader of this machine that holds the store lock runs on the store.
/// - A round fails, or shows a damaged pack or a missing live object
///   (`slicefs gc` exits with status 1; this wins over the next cases).
/// - The store-index step failed in any round of the run:
///   [`IndexStepFailed`] (`slicefs gc` exits with status 3). This is also
///   the error when a later round gave up on a busy store: the report then
///   has the line of that round.
/// - A round gave up on a busy store (`storage_engine::Error::Busy`, the
///   source of the error) and no round failed the index step: `slicefs gc`
///   exits with status 75.
pub fn run_gc(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService + Sync), store_path: &Path, opts: &GcOptions) -> Result<(), Box<dyn std::error::Error>> {
    gc_with(app, store_path, opts, &mut |line| println!("{line}"))
}

/// Run delta-only index maintenance using the same checked store open as
/// GC. Deliberately do not run expiry, pack listing, or a collector round.
pub fn compact_index(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path) -> Result<storage_engine::store_index::IndexCompaction, Box<dyn std::error::Error>> {
    crate::content::require_store(app, store_path)?;
    crate::header::check(app, store_path, crate::header::Want::Write)?;
    crate::header::refuse_beside_readers(app, store_path)?;
    let store = crate::open::collector_store(app, store_path)?;
    Ok(storage_engine::compact_index(&store)?)
}

/// [`run_gc`], and return the lines that it prints.
///
/// # Errors
///
/// See [`run_gc`]. An [`IndexStepFailed`] has the lines in its `report`.
pub fn gc_report(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService + Sync), store_path: &Path, opts: &GcOptions) -> Result<String, Box<dyn std::error::Error>> {
    let mut lines = Vec::new();
    match gc_with(app, store_path, opts, &mut |line| lines.push(line.to_owned())) {
        Ok(()) => Ok(lines.join("\n")),
        Err(e) => match e.downcast::<IndexStepFailed>() {
            Ok(mut failed) => {
                failed.report = lines.join("\n");
                Err(failed)
            }
            Err(e) => Err(e),
        },
    }
}

fn gc_with(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService + Sync), store_path: &Path, opts: &GcOptions, say: &mut dyn FnMut(&str)) -> Result<(), Box<dyn std::error::Error>> {
    // An existing store only, then the store header, before anything writes.
    crate::content::require_store(app, store_path)?;
    crate::header::check(app, store_path, crate::header::Want::Write)?;
    crate::header::refuse_beside_readers(app, store_path)?;

    let before = store_usage(app, store_path)?;

    // The expiry pass (PIN-02). A failure of the pass (for example a full
    // disk) is a note on stderr, not an error of the command.
    let now = crate::roots::Now::read().secs;
    let expiry = match crate::open::ref_map_for_write(app, store_path).map_err(|e| e.to_string()).and_then(|refs| {
        let report = crate::expiry::sweep(&refs, now).map_err(|e| e.to_string())?;
        end_dead_leases(&refs);
        Ok(report)
    }) {
        Ok(report) => {
            for note in crate::expiry::notes(&report) {
                eprintln!("{note}");
            }
            if report.removed.is_empty() { "expiry: no ended ref".to_owned() } else { format!("expiry: removed {} ended ref(s)", report.removed.len()) }
        }
        Err(e) => {
            eprintln!("note: expiry skipped: {e}");
            "expiry: skipped".to_owned()
        }
    };
    say(&expiry);

    let store = crate::open::collector_store(app, store_path)?;
    // The readers check before each round and while it runs (WR-01): a reader
    // of this machine that takes the store lock after the start stops the
    // run. The mounted roots need no check: the engine round is the cut over
    // all writers (leases, holds, heads), of this and of other machines.
    let check = || crate::header::refuse_beside_readers(app, store_path);
    let mut total = storage_engine::Collected::default();
    if let Err(e) = crate::collector::run_rounds_into(&*app.collector(), &store, &opts.collect_options(), opts.stay, say, &check, &mut total) {
        let failed = RoundFailed(e);
        // The gc decision of Plan 71-12: 3 wins over 75. A round that gave up
        // on a busy store after a round that failed the index step ends the
        // run as that failed index step. Every other round error ends it.
        if total.index_errors == 0 || !crate::is_busy_error(&failed) {
            return Err(Box::new(failed));
        }
        say(&failed.to_string());
    }
    say(&index_line(&total));
    say(&usage_line(before, store_usage(app, store_path)?));
    outcome(&total)?;
    if opts.rebuild_index && total.index != storage_engine::IndexBuild::Built {
        return Err("requested store-index rebuild did not run; check the report and retry".into());
    }
    Ok(())
}

/// The error of a gc round: the text "gc: " and the engine error, which is
/// the source. The source keeps the type, so a busy round
/// (`storage_engine::Error::Busy`) is busy for [`crate::is_busy_error`] and
/// `slicefs gc` exits 75 (owner answer Q2 of Phase 71).
#[derive(Debug)]
struct RoundFailed(storage_engine::Error);

impl std::fmt::Display for RoundFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gc: {}", self.0)
    }
}

impl std::error::Error for RoundFailed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Ends the lease of each branch whose writer is proven dead on this machine
/// (row 1 only, the rule of the collector), so a round does not wait `expire`
/// for it. A lease of another boot waits `expire`: a live clone with the same
/// machine id can have a writer that does not renew in a watch. A failure is
/// a note: the round then waits as it would.
fn end_dead_leases(refs: &metadata::names::RefMap) {
    let listed = match refs.list(&[RefKind::Branch, RefKind::Temp]) {
        Ok(listed) => listed,
        Err(e) => return eprintln!("note: the leases of the branches were not checked: {e}"),
    };
    let leased: Vec<&metadata::names::RefInfo> = listed.iter().filter(|r| r.damaged.is_none()).collect();
    if let Err(e) = refs.end_dead_now(&leased) {
        eprintln!("note: the leases of the branches could not be checked: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::{GcOptions, IndexStepFailed, gc_report, gc_with, index_line, outcome};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use storage_engine::{Collected, IndexBuild};

    /// Directory packs whose `snap_write` fails while `fault` is on (the
    /// objects of the index build); every other call goes to `inner`.
    struct FaultPacks {
        inner: Arc<dyn storage::SharedPacks>,
        fault: Arc<AtomicBool>,
    }

    impl storage::SharedPacks for FaultPacks {
        fn max_pack(&self) -> u64 {
            self.inner.max_pack()
        }
        fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
            self.inner.write(name, data)
        }
        fn write_shared(&self, name: storage::PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
            self.inner.write_shared(name, data)
        }
        fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.inner.read(name, off, buf)
        }
        fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
            self.inner.remove(names)
        }
        fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.each(f)
        }
        fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
            if self.fault.load(Ordering::SeqCst) {
                return Err(storage::StoreError::new(storage::ErrorKind::Io, "a fault of the test"));
            }
            self.inner.snap_write(name, from)
        }
        fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.inner.snap_read(name, off, buf)
        }
        fn snap_copy(&self, name: storage::SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.snap_copy(name, to)
        }
        fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
            self.inner.snap_each(f)
        }
        fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
            self.inner.snap_remove(names)
        }
    }

    /// The directory backend with [`FaultPacks`].
    struct FaultBackend(Arc<AtomicBool>);

    impl crate::Backend for FaultBackend {
        fn scheme(&self) -> &str {
            crate::DirBackend.scheme()
        }

        fn home_key(&self, at: &crate::Location) -> Vec<u8> {
            crate::DirBackend.home_key(at)
        }

        fn connect(&self, at: &crate::Location, home: &Path) -> std::io::Result<crate::Parts> {
            let inner = crate::DirBackend.connect_with(at, home, storage::FileSync::Skip)?;
            Ok(crate::Parts { packs: Arc::new(FaultPacks { inner: inner.packs, fault: Arc::clone(&self.0) }), values: inner.values, scratch: inner.scratch })
        }
    }

    /// GCX-01 (D-01, D-04, D-05, D-10): the first gc after a seed builds the
    /// index base. With each `snap_write` failing, the run prints its lines
    /// (expiry, rounds, the `store index:` line with the failed step, the disk
    /// usage) and then ends with [`IndexStepFailed`]. With the fault gone, the
    /// next gc builds the index. On a manual clock.
    #[test]
    fn a_failed_index_step_ends_gc_with_its_own_error_after_the_report() {
        let fault = Arc::new(AtomicBool::new(false));
        let clock = storage_engine::ManualClock::new();
        let app = crate::App::builder(crate::Config::default()).clock(clock.clone()).backend(Arc::new(FaultBackend(Arc::clone(&fault)))).build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        let store = dir.path().join("store");
        // The fault is off here: a commit writes its pack list with `snap_write`.
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let poll = storage_engine::Tuning::default().poll;
        let limit = Duration::from_secs(600);

        fault.store(true, Ordering::SeqCst);
        let mut lines = Vec::new();
        let err = clock.drive(poll, limit, || gc_with(&app, &store, &GcOptions::default(), &mut |l| lines.push(l.to_owned()))).unwrap_err();
        assert_eq!(err.downcast_ref::<IndexStepFailed>(), Some(&IndexStepFailed::default()), "{err}");
        let text = err.to_string();
        assert!(text.contains("store-index step") && text.contains("report on stdout") && text.contains("next gc") && !text.contains('/'), "{text}");
        let report = lines.join("\n");
        assert!(lines[0].starts_with("expiry:"), "{report}");
        assert!(lines.iter().any(|l| l.starts_with("gc: freed ")), "{report}");
        let index: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("store index: no build; the index step failed in ")).collect();
        assert_eq!(index.len(), 1, "{report}");
        let last = lines.len() - 1;
        assert!(lines[last].starts_with("store disk usage: before ") && index[0] < last, "{report}");

        // The public entry point has the same typed error, and the error has
        // the report lines (review WR-01); its text does not.
        let err = clock.drive(poll, limit, || gc_report(&app, &store, &GcOptions::default())).unwrap_err();
        assert_eq!(err.to_string(), text);
        let failed = err.downcast_ref::<IndexStepFailed>().unwrap_or_else(|| panic!("{err}"));
        let got: Vec<&str> = failed.report.lines().collect();
        assert!(got[0].starts_with("expiry:"), "{}", failed.report);
        assert_eq!(got.iter().filter(|l| l.starts_with("store index: no build; the index step failed in ")).count(), 1, "{}", failed.report);
        assert!(got[got.len() - 1].starts_with("store disk usage: before "), "{}", failed.report);

        // The next gc tries the index step again, and builds.
        fault.store(false, Ordering::SeqCst);
        let report = clock.drive(poll, limit, || gc_report(&app, &store, &GcOptions::default())).unwrap();
        assert!(report.lines().any(|l| l.starts_with("store index: built ")), "{report}");
    }

    /// One plain line for each outcome of the store index, with no path.
    #[test]
    fn the_store_index_line_says_what_the_rounds_did() {
        let c = |index| Collected { index, ..Collected::default() };
        let built = Collected { index_shards: 8, index_merged: 3, index_deleted: 19, ..c(IndexBuild::Built) };
        assert_eq!(index_line(&built), "store index: built 8 shards, merged 3 deltas, deleted 19 old index objects");
        let damaged = Collected { index_damaged: 2, ..built };
        assert_eq!(index_line(&damaged), "store index: built 8 shards, merged 3 deltas, deleted 19 old index objects; 2 damaged index objects kept");
        assert_eq!(index_line(&c(IndexBuild::Current)), "store index: no build, the index is up to date");
        let below = Collected { index_deltas: 5, ..c(IndexBuild::BelowLimit) };
        assert_eq!(index_line(&below), "store index: no build, 5 new deltas are below the rebuild limit");
        assert_eq!(index_line(&c(IndexBuild::Foreign)), "store index: no build, a newer SliceFS version wrote the index");
        assert_eq!(index_line(&c(IndexBuild::NoNumber)), "store index: no build, no build number is free");
        assert_eq!(index_line(&c(IndexBuild::Off)), "store index: no build, the index build is off");
        assert_eq!(index_line(&Collected::default()), "store index: no build, no round of the collector ran");
        let failed = Collected { index_errors: 1, ..c(IndexBuild::Failed) };
        assert_eq!(index_line(&failed), "store index: no build; the index step failed in 1 round, the next round tries again");
        let late = Collected { index_errors: 2, ..built };
        assert_eq!(
            index_line(&late),
            "store index: built 8 shards, merged 3 deltas, deleted 19 old index objects; the index step failed in 2 rounds, the next round tries again"
        );
        let cleaned = Collected { index_deleted: 4, ..c(IndexBuild::Current) };
        assert_eq!(index_line(&cleaned), "store index: no build, the index is up to date; deleted 4 old index objects");
    }

    /// D-09, D-07, D-01 (review WR-02/WR-03): the end of a run from its sums.
    /// Each run with a failed index step in any round ends with
    /// [`IndexStepFailed`], whatever the index state is; damage wins with its
    /// own message (exit status 1), also when the index step failed too.
    #[test]
    fn the_outcome_of_a_run_names_the_failed_index_step_and_lets_damage_win() {
        let c = |index, index_errors| Collected { index, index_errors, ..Collected::default() };
        for failed in [
            c(IndexBuild::Failed, 1),
            c(IndexBuild::Failed, 3),
            c(IndexBuild::Built, 2),
            c(IndexBuild::Current, 1),
            c(IndexBuild::BelowLimit, 1),
        ] {
            let err = outcome(&failed).unwrap_err();
            assert_eq!(err.downcast_ref::<IndexStepFailed>(), Some(&IndexStepFailed::default()));
            assert_eq!(err.to_string(), "gc: the store-index step failed; the report on stdout says what gc freed, and the next gc tries the index step again");
        }
        for ok in [
            c(IndexBuild::Built, 0),
            c(IndexBuild::Current, 0),
            c(IndexBuild::BelowLimit, 0),
            c(IndexBuild::NotRun, 0),
            c(IndexBuild::Off, 0),
            c(IndexBuild::Foreign, 0),
            c(IndexBuild::NoNumber, 0),
        ] {
            assert!(outcome(&ok).is_ok(), "{ok:?}");
        }
        let damaged = Collected { damaged: 1, ..c(IndexBuild::Failed, 1) };
        let err = outcome(&damaged).unwrap_err();
        assert!(err.downcast_ref::<IndexStepFailed>().is_none());
        assert_eq!(err.to_string(), "gc: 1 packs do not read and 0 live objects have no pack: run slicefs scrub");
        let missing = Collected { missing: 2, ..c(IndexBuild::Failed, 1) };
        let err = outcome(&missing).unwrap_err();
        assert!(err.downcast_ref::<IndexStepFailed>().is_none());
        assert_eq!(err.to_string(), "gc: 0 packs do not read and 2 live objects have no pack: run slicefs scrub");
    }

    /// A collector that ignores its step and gives the next scripted round,
    /// then empty rounds.
    struct Scripted(std::sync::Mutex<std::collections::VecDeque<Collected>>);

    impl crate::collector::Collector for Scripted {
        fn collect(&self, _step: &crate::collector::CollectStep<'_>, _opts: &storage_engine::CollectOptions) -> storage_engine::Result<Collected> {
            Ok(self.0.lock().unwrap().pop_front().unwrap_or_default())
        }
    }

    /// D-01, D-02 (review WR-02/WR-03): the rounds of one run. A run in which
    /// any round failed the index step ends with [`IndexStepFailed`], also
    /// when a later round found the index up to date or an earlier round
    /// built it; only a run with no failed index step ends Ok. The
    /// `store index:` line names the rounds that failed. A round that
    /// freed a pack worked, so the run goes on; the last round of each list
    /// did nothing, so the run ends there. On a manual clock.
    #[test]
    fn a_run_with_a_failed_index_step_in_any_round_ends_with_the_index_error() {
        let worked = |index, index_errors| Collected { packs: 1, index, index_errors, ..Collected::default() };
        let idle = |index, index_errors| Collected { index, index_errors, ..Collected::default() };
        let once = "; the index step failed in 1 round, the next round tries again";
        let cases = [
            ([worked(IndexBuild::Failed, 1), idle(IndexBuild::Current, 0)], true, "store index: no build, the index is up to date", once),
            ([worked(IndexBuild::Built, 0), idle(IndexBuild::Failed, 1)], true, "store index: built ", once),
            ([worked(IndexBuild::Built, 0), idle(IndexBuild::Current, 0)], false, "store index: built ", ""),
            ([worked(IndexBuild::Failed, 1), idle(IndexBuild::Failed, 1)], true, "store index: no build", "; the index step failed in 2 rounds, the next round tries again"),
        ];
        for (rounds, fails, want, tail) in cases {
            let clock = storage_engine::ManualClock::new();
            let scripted = Scripted(std::sync::Mutex::new(rounds.into_iter().collect()));
            let app = crate::App::builder(crate::Config::default()).clock(clock.clone()).collector(Arc::new(scripted)).build().unwrap();
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("src");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("a.txt"), b"a").unwrap();
            let store = dir.path().join("store");
            crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
            let mut lines = Vec::new();
            let poll = storage_engine::Tuning::default().poll;
            let done = clock.drive(poll, Duration::from_secs(600), || gc_with(&app, &store, &GcOptions::default(), &mut |l| lines.push(l.to_owned())));
            let report = lines.join("\n");
            assert_eq!(lines.iter().filter(|l| l.starts_with("gc: freed ")).count(), 2, "{report}");
            let index = lines.iter().find(|l| l.starts_with("store index: ")).unwrap_or_else(|| panic!("{report}"));
            assert!(index.starts_with(want) && index.ends_with(tail), "{index}");
            assert!(!tail.is_empty() || !index.contains("failed"), "{index}");
            if !want.ends_with(' ') {
                assert_eq!(index.len(), want.len() + tail.len(), "{index}");
            }
            match done {
                Ok(()) => assert!(!fails, "{report}"),
                Err(e) => assert!(fails && e.downcast_ref::<IndexStepFailed>().is_some(), "{e}\n{report}"),
            }
        }
    }

    /// A collector that ignores its step and gives the next scripted result
    /// (a round or an error), then empty rounds.
    struct Results(std::sync::Mutex<std::collections::VecDeque<storage_engine::Result<Collected>>>);

    impl crate::collector::Collector for Results {
        fn collect(&self, _step: &crate::collector::CollectStep<'_>, _opts: &storage_engine::CollectOptions) -> storage_engine::Result<Collected> {
            self.0.lock().unwrap().pop_front().unwrap_or_else(|| Ok(Collected::default()))
        }
    }

    /// `gc_with` on a new seeded store whose collector gives `rounds`; the
    /// result and the report lines. On a manual clock.
    fn gc_of(rounds: Vec<storage_engine::Result<Collected>>) -> (Result<(), Box<dyn std::error::Error>>, Vec<String>) {
        let clock = storage_engine::ManualClock::new();
        let app = crate::App::builder(crate::Config::default()).clock(clock.clone()).collector(Arc::new(Results(std::sync::Mutex::new(rounds.into_iter().collect())))).build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"a").unwrap();
        let store = dir.path().join("store");
        crate::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
        let mut lines = Vec::new();
        let poll = storage_engine::Tuning::default().poll;
        let done = clock.drive(poll, Duration::from_secs(600), || gc_with(&app, &store, &GcOptions::default(), &mut |l| lines.push(l.to_owned())));
        (done, lines)
    }

    /// A gc round that gives up on a busy store (`storage_engine::Error::Busy`:
    /// the flush of the copied objects saw no upload end for the stall limit)
    /// ends gc with an error that keeps the engine error as its source, so
    /// `crate::is_busy_error` sees it and `slicefs gc` exits 75 (owner answer
    /// Q2). The text is the same as before: "gc: " and the engine text.
    #[test]
    fn a_gc_round_that_gives_up_on_a_busy_store_keeps_the_busy_type() {
        let (done, lines) = gc_of(vec![Ok(Collected { packs: 1, ..Collected::default() }), Err(storage_engine::Error::Busy(Duration::from_secs(60)))]);
        let err = done.unwrap_err();
        assert_eq!(err.to_string(), "gc: all upload slots stayed busy for 60000 ms", "{lines:?}");
        assert!(crate::is_busy_error(&*err), "a busy gc round lost its busy type: {err:?}");
        let source = err.source().unwrap_or_else(|| panic!("no source: {err:?}"));
        assert!(matches!(source.downcast_ref::<storage_engine::Error>(), Some(storage_engine::Error::Busy(d)) if *d == Duration::from_secs(60)), "{source:?}");
        assert!(err.downcast_ref::<IndexStepFailed>().is_none(), "{err:?}");
    }

    /// The gc decision of Plan 71-12 (reversible): 3 wins over 75. A run in
    /// which a round failed the store-index step, and a later round then gave
    /// up on a busy store, ends with [`IndexStepFailed`] (exit status 3), not
    /// with the busy error. The report still says the busy round, the
    /// `store index:` line of the rounds before it, and the disk usage.
    #[test]
    fn a_busy_round_after_a_failed_index_step_ends_with_the_index_error() {
        let failed = Collected { packs: 1, index: IndexBuild::Failed, index_errors: 1, ..Collected::default() };
        let (done, lines) = gc_of(vec![Ok(failed), Err(storage_engine::Error::Busy(Duration::from_secs(60)))]);
        let report = lines.join("\n");
        let err = done.unwrap_err();
        assert_eq!(err.downcast_ref::<IndexStepFailed>(), Some(&IndexStepFailed::default()), "{err}\n{report}");
        assert!(lines.iter().any(|l| l == "gc: all upload slots stayed busy for 60000 ms"), "the busy round is in the report:\n{report}");
        let index = lines.iter().find(|l| l.starts_with("store index: ")).unwrap_or_else(|| panic!("{report}"));
        assert!(index.ends_with("; the index step failed in 1 round, the next round tries again"), "{index}");
        assert!(lines[lines.len() - 1].starts_with("store disk usage: before "), "{report}");
    }

    /// A round error that is not busy keeps its exit status 1, also after a
    /// failed index step in an earlier round: a failure wins over the index
    /// step (the order 1, 3, 75). The text is "gc: " and the engine text.
    #[test]
    fn a_failed_round_after_a_failed_index_step_keeps_the_round_error() {
        let failed = Collected { packs: 1, index: IndexBuild::Failed, index_errors: 1, ..Collected::default() };
        let (done, lines) = gc_of(vec![Ok(failed), Err(storage_engine::Error::Corrupt("a test pack".to_owned()))]);
        let err = done.unwrap_err();
        assert_eq!(err.to_string(), "gc: damaged data: a test pack", "{lines:?}");
        assert!(err.downcast_ref::<IndexStepFailed>().is_none() && !crate::is_busy_error(&*err), "{err:?}");
    }
}
