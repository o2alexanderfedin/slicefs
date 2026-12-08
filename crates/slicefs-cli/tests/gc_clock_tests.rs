//! `slicefs gc` on an `App` with a virtual clock (DI-07).
//!
//! A lease with no proof (no lock file) ends only when its record does not
//! change for `expire`: 15 min with the default `Tuning`. The clock of the
//! `App` goes into `Store::clock` of each store that gc opens, so the wait of
//! the collector runs on that clock. `VirtualClock` moves only when the
//! collector sleeps, so the 15 min wait ends in seconds of wall time. The test
//! gives no lease times and reads no environment variable: it changes only the
//! services of the `App`.
//!
//! The `Tuning` of the `App` has the default `expire` and `poll`. Its `renew`
//! is [`RENEW`]: while it waits, the collector writes its state and renews its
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

/// The default `Tuning`, with [`RENEW`].
fn tuning() -> Tuning {
    Tuning { renew: RENEW, ..Tuning::default() }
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
    let start = clock.now();
    let wall = Instant::now();
    let report = gc_report(&app, &store, &GcOptions::default()).unwrap();
    let took = wall.elapsed();

    assert!(took < FAST, "gc took {took:?} of wall time:\n{report}");
    assert!(report.contains("expired 1;"), "the lease with no proof ends:\n{report}");
    assert!(
        clock.now() - start >= Tuning::default().expire,
        "the collector waited {:?} on the clock of the App, less than the default expire:\n{report}",
        clock.now() - start
    );
    assert!(leases(&bare).is_empty(), "no lease record stays: {:?}", leases(&bare));
}
