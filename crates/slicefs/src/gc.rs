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
//! round is no error.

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
}

impl Default for GcOptions {
    fn default() -> Self {
        GcOptions { grace: Duration::ZERO, name_grace: Duration::from_secs(24 * 60 * 60), stay: Duration::ZERO }
    }
}

impl GcOptions {
    /// The options of the collector.
    pub fn collect_options(&self) -> storage_engine::CollectOptions {
        storage_engine::CollectOptions { grace: self.grace, tombstone_grace: self.name_grace, ..storage_engine::CollectOptions::default() }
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

/// Run `slicefs gc` on the store at `store_path` with the services of `app`
/// and print the report, a line at a time.
///
/// # Errors
///
/// Returns an error if:
/// - The store is missing, or its header refuses a write.
/// - A reader of this machine that holds the store lock runs on the store.
/// - A round fails, or shows a damaged pack or a missing live object.
pub fn run_gc(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService), store_path: &Path, opts: &GcOptions) -> Result<(), Box<dyn std::error::Error>> {
    gc_with(app, store_path, opts, &mut |line| println!("{line}"))
}

/// [`run_gc`], and return the lines that it prints.
///
/// # Errors
///
/// See [`run_gc`].
pub fn gc_report(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService), store_path: &Path, opts: &GcOptions) -> Result<String, Box<dyn std::error::Error>> {
    let mut lines = Vec::new();
    gc_with(app, store_path, opts, &mut |line| lines.push(line.to_owned()))?;
    Ok(lines.join("\n"))
}

fn gc_with(app: &(impl StoreOpener + HostPlaces + Hashers + CollectorService), store_path: &Path, opts: &GcOptions, say: &mut dyn FnMut(&str)) -> Result<(), Box<dyn std::error::Error>> {
    // An existing store only, then the store header, before anything writes.
    crate::content::require_store(app, store_path)?;
    crate::header::check(app, store_path, crate::header::Want::Write)?;
    crate::header::refuse_beside_readers(app, store_path)?;
    // The interim guard of Phase 60 (PD-20): no GC while more than one root
    // of the store is mounted on this machine (`ctl::roots_here`); checked
    // again before each round, because a mount of a second root can start
    // while this runs.
    crate::ctl::refuse_more_roots(app, store_path)?;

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
    // The guard of each round, also while it runs (WR-01): from the `ctl/`
    // folder, so the check can run on the watcher thread of the round.
    let ctl = crate::ctl::ctl_dir_of(app, store_path)?;
    let check = || crate::ctl::refuse_more_roots_in(&ctl, store_path);
    let total = crate::collector::run_rounds_checked(&*app.collector(), &store, &opts.collect_options(), opts.stay, say, &check).map_err(|e| format!("gc: {e}"))?;
    say(&index_line(&total));
    say(&usage_line(before, store_usage(app, store_path)?));
    if total.damaged > 0 || total.missing > 0 {
        return Err(format!("gc: {} packs do not read and {} live objects have no pack: run slicefs scrub", total.damaged, total.missing).into());
    }
    Ok(())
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
    use super::index_line;
    use storage_engine::{Collected, IndexBuild};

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
}
