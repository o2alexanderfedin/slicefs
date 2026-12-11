//! `slicefs gc` on an `App` with a virtual clock (DI-07).
//!
//! A hold with no proof (no lock file) ends only when the collector saw its
//! record unchanged for `expire`: 15 min with the default `Tuning`. A round
//! never waits for a hold, so one round does not end it; `--for` keeps the
//! rounds of one gc going. The clock of the `App` goes into `Store::clock` of
//! each store that gc opens, so that time runs on that clock. `VirtualClock`
//! moves only when the collector sleeps, so the 15 min ends in seconds of wall
//! time. The test
//! gives no lease times and reads no environment variable: it changes only the
//! services of the `App`.
//!
//! The `Tuning` of the `App` has the default `expire`, a `poll` of 1 min and a
//! `renew` of [`RENEW`]: while it waits, the collector writes its state and renews its
//! own lease once each `renew`, and each of these writes is durable (a sync of
//! the file). With the default `renew` (30 s), a wait of 15 min is 30 such
//! pairs, which take 6 s to 10 s on a busy machine (measured). The other polls
//! of the wait take microseconds.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slicefs::{App, Config, Location, OpenMode, StoreOpener};
use slicefs_cli::gc::{gc_report, GcOptions};
use storage::Space;
use storage_engine::conformance::VirtualClock;
use storage_engine::{Clock, Reader, Store, Tuning};
use tempfile::TempDir;

/// Far less than `expire`; a gc that waits on the wall clock fails this.
const FAST: Duration = Duration::from_secs(20);

/// The `renew` of the `App`: `expire` is five times as long (see the module
/// text).
const RENEW: Duration = Duration::from_secs(3 * 60);

/// The default `Tuning`, with [`RENEW`] and a `poll` of 1 min: `--for` runs one
/// round for each `poll` (each round writes the state of the collector and
/// renews its lease, durably), so the 15 min are 16 rounds and not 450.
fn tuning() -> Tuning {
    Tuning { renew: RENEW, poll: Duration::from_secs(60), ..Tuning::default() }
}

/// The keys of the lease records of the store.
fn leases(store: &Store) -> Vec<String> {
    store.values.list(Space::Lease, "", None, 1000).unwrap().into_iter().map(|(k, _)| k).collect()
}

/// A store at `dir/store`, seeded through `app` with one file.
fn seeded(app: &App, dir: &Path) -> std::path::PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::seed::run_seed_full(app, &store, &src, None, None, None, &[]).unwrap();
    store
}

/// A hold of the branch head through a store with no lease home: its record
/// has no lock file, so nothing proves its owner dead. The reader is leaked,
/// so nothing renews or ends the hold, as after a crash on another machine.
#[test]
fn gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app() {
    let dir = TempDir::new().unwrap();
    let clock = Arc::new(VirtualClock::default());
    let config = Config::builder().branch("clock").build().unwrap();
    let app = App::builder(config).clock(clock.clone()).tuning(tuning()).build().unwrap();
    let store = seeded(&app, dir.path());

    let bare = app.open_store(&Location::Dir(store.clone()), &OpenMode::bare()).unwrap();
    assert!(bare.lease_home.is_none(), "a bare open has no lease home");
    std::mem::forget(Reader::open_branch(&bare, "clock", true).unwrap());
    assert_eq!(leases(&bare).len(), 1, "the hold leaves one lease record");

    assert_eq!(bare.t.expire, Duration::from_secs(15 * 60), "the default expire");

    // One gc sees the hold for the first time: it does not wait for it and does
    // not end it (a round never waits for a hold).
    let start = clock.now();
    let report = gc_report(&app, &store, &GcOptions::default()).unwrap();
    assert!(report.contains("expired 0;"), "the first sight of a hold ends nothing:\n{report}");
    assert_eq!(clock.now() - start, Duration::ZERO, "gc waited for a hold:\n{report}");
    assert_eq!(leases(&bare).len(), 1, "the hold stays");

    // `--for` keeps the rounds of one gc going on the clock of the App: after
    // `expire` with no change, a later round of the same gc ends the hold.
    let start = clock.now();
    let wall = Instant::now();
    let options = GcOptions { stay: Tuning::default().expire + Duration::from_secs(10), ..GcOptions::default() };
    let report = gc_report(&app, &store, &options).unwrap();
    let took = wall.elapsed();

    assert!(took < FAST, "gc took {took:?} of wall time:\n{report}");
    assert!(report.contains("expired 1;"), "the lease with no proof ends:\n{report}");
    assert!(
        clock.now() - start >= Tuning::default().expire,
        "the collector stayed {:?} on the clock of the App, less than the default expire:\n{report}",
        clock.now() - start
    );
    assert!(leases(&bare).is_empty(), "no lease record stays: {:?}", leases(&bare));
}
