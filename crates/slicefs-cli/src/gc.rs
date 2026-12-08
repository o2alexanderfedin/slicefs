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
//!    when a reader that holds nothing runs ([`crate::header::refuse_beside_readers_in`]).
//! 2. Run the expiry pass (PIN-02): delete each pin and each temporary branch
//!    whose `expires` time has passed (by name; the engine leaves a
//!    tombstone). End the lease of each branch whose writer is dead on this
//!    machine, so that a round does not wait for it.
//! 3. Run collector rounds until one does nothing, and then for `--for`
//!    seconds more. `--grace` is the time between condemn and doom (default
//!    0). `--name-grace` is the time that a deleted name stays taken (default
//!    24 h). A round says one line ([`crate::collector::round_line`]).
//! 4. Print the disk usage of the store before and after.
//!
//! Exit status 1 when a round shows a pack that does not read (`damaged`) or a
//! live object that no pack has (`missing`); the other collector of a busy
//! round is no error.

use std::path::Path;
use std::time::Duration;

use metadata::names::RefKind;
use slicefs::{Hashers, HostPlaces, OpenMode, StoreOpener};

/// The options of `slicefs gc`.
#[derive(Debug, Clone)]
pub struct GcOptions {
    /// The time between condemn and doom of a round (`--grace`).
    pub grace: Duration,
    /// The time that a deleted name stays taken (`--name-grace`).
    pub name_grace: Duration,
    /// Go on with rounds for so long (`--for`).
    pub stay: Duration,
    /// The lease times of the store (a test gives short ones).
    pub lease: crate::lease::LeaseSetup,
}

impl Default for GcOptions {
    fn default() -> Self {
        GcOptions { grace: Duration::ZERO, name_grace: Duration::from_secs(24 * 60 * 60), stay: Duration::ZERO, lease: crate::lease::LeaseSetup::default() }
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
pub fn store_usage(path: &Path) -> std::io::Result<StoreSize> {
    store_usage_in(&crate::compose::current()?, path)
}

/// [`store_usage`] on a bare open of the factory of `app`.
///
/// # Errors
///
/// The open of the store, or the list of the packs, fails.
pub fn store_usage_in(app: &impl StoreOpener, path: &Path) -> std::io::Result<StoreSize> {
    let spec = crate::store_spec::StoreSpec::parse(path).map_err(std::io::Error::other)?;
    sum_packs(&crate::store_spec::open_store_in(app, &spec, &OpenMode::bare())?)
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

/// Run `slicefs gc` on the store at `store_path` and print the report, a line
/// at a time. Bridge of Phase 42.1 (plan 08 deletes it): [`run_gc_in`] on the
/// `App` of the default `Config` and of `opts.lease`.
///
/// # Errors
///
/// See [`run_gc_in`].
pub fn run_gc(store_path: &Path, opts: &GcOptions) -> Result<(), Box<dyn std::error::Error>> {
    run_gc_in(&crate::compose::current_with(&opts.lease)?, store_path, opts)
}

/// Run `slicefs gc` on the store at `store_path` with the services of `app`
/// and print the report, a line at a time.
///
/// # Errors
///
/// Returns an error if:
/// - The store is missing, or its header refuses a write.
/// - A reader that holds nothing runs on the store.
/// - A round fails, or shows a damaged pack or a missing live object.
pub fn run_gc_in(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, opts: &GcOptions) -> Result<(), Box<dyn std::error::Error>> {
    gc_with(app, store_path, opts, &mut |line| println!("{line}"))
}

/// Run the command and return the lines that it prints. Bridge of Phase 42.1
/// (plan 08 deletes it): [`gc_report_in`] on the `App` of the default `Config` and
/// of `opts.lease`.
///
/// # Errors
///
/// See [`run_gc_in`].
pub fn gc_report(store_path: &Path, opts: &GcOptions) -> Result<String, Box<dyn std::error::Error>> {
    gc_report_in(&crate::compose::current_with(&opts.lease)?, store_path, opts)
}

/// [`run_gc_in`], and return the lines that it prints.
///
/// # Errors
///
/// See [`run_gc_in`].
pub fn gc_report_in(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, opts: &GcOptions) -> Result<String, Box<dyn std::error::Error>> {
    let mut lines = Vec::new();
    gc_with(app, store_path, opts, &mut |line| lines.push(line.to_owned()))?;
    Ok(lines.join("\n"))
}

fn gc_with(app: &(impl StoreOpener + HostPlaces + Hashers), store_path: &Path, opts: &GcOptions, say: &mut dyn FnMut(&str)) -> Result<(), Box<dyn std::error::Error>> {
    // An existing store only, then the store header, before anything writes.
    crate::content::require_store_in(app, store_path)?;
    crate::header::check_in(app, store_path, crate::header::Want::Write)?;
    crate::header::refuse_beside_readers_in(app, store_path)?;

    let before = store_usage_in(app, store_path)?;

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

    let store = crate::open::collector_store(app, store_path, &opts.lease)?;
    let total = crate::collector::run_rounds(&store, &opts.collect_options(), opts.stay, say).map_err(|e| format!("gc: {e}"))?;
    say(&usage_line(before, store_usage_in(app, store_path)?));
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
