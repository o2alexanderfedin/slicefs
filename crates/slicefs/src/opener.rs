//! The one factory of engine stores: [`App::open_store`].

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chunk_store::ChunkStore;
use storage_engine::liveness::LeaseHome;
use storage_engine::{Store, Tuning};

use crate::app::{App, HostPlaces, StoreOpener};
use crate::location::Location;

/// How one open builds the store (the open matrix of ADR 0002).
#[derive(Clone, Debug, Default)]
pub struct OpenMode {
    /// `Some`: the front options (hash, chunk profile, zstd level, read
    /// only). The factory calls `ChunkStore::prepare` with them.
    pub front: Option<chunk_store::Options>,
    /// `Some(node)`: set `Store::lease_home` with the node id of the header.
    /// `None`: no lease home (a bare open, a reader that writes nothing).
    pub lease_proof: Option<[u8; 16]>,
    /// Another scratch folder (for example the scratch of a sorter).
    pub scratch: Option<PathBuf>,
    /// The `--local-dir` of this call, if the call has one. It wins over
    /// `local_dir` of the config.
    pub local: Option<PathBuf>,
}

impl OpenMode {
    /// No front, no lease home: what a header read needs.
    pub fn bare() -> OpenMode {
        OpenMode::default()
    }
}

impl StoreOpener for App {
    /// Builds the engine store of `at`:
    ///
    /// 1. Finds the backend for the scheme of `at`. An unknown scheme is an
    ///    error that names it. A store with no directory needs a local folder.
    /// 2. Connects (the backend makes the packs, the values and the scratch
    ///    folder).
    /// 3. Sets the clock, the `Tuning`, the codecs (the zstd contexts), the
    ///    read buffers, the busy-source counters, the stop flag (the process
    ///    part of the `App` and an own part) and the sibling set of the location (one for each
    ///    location, see [`crate::AppBuilder::share_dedup`]) of this `App`.
    ///    The stall limit of the slot wait (`Tuning::slot_stall`) is
    ///    `mount.stall_limit` ([`HostPlaces::stall_limit`]), unless the
    ///    `Tuning` of the program has a value other than the engine default:
    ///    that value stays. With `front`, calls
    ///    `ChunkStore::prepare` (hash, sizes of the profile, zstd level).
    /// 4. With `lease_proof`, sets the lease home in
    ///    [`HostPlaces::journal_dir`]. When the host ids do not read, the
    ///    leases have no proof, as with no lease home; the open of a branch
    ///    reads the ids itself and fails then.
    fn open_store(&self, at: &Location, mode: &OpenMode) -> io::Result<Store> {
        let scheme = at.scheme();
        let backend = self.backend(scheme).ok_or_else(|| io::Error::other(format!("no backend of this program serves the scheme {scheme:?} of the store {}", at.path().display())))?;
        if matches!(at, Location::Url { .. }) && self.local(mode.local.as_deref()).is_none() {
            return Err(io::Error::other(format!("an {scheme}:// store needs --local-dir DIR: the write log and the temporary files of this machine are kept there")));
        }
        let local = mode.local.as_deref();
        let parts = backend.connect(at, &self.journal_dir(at, local))?;
        let mut store = Store::new(parts.packs, parts.values, mode.scratch.clone().unwrap_or(parts.scratch));
        store.clock = self.clock();
        store.t = self.tuning().clone();
        store.t.slot_stall = StoreOpener::slot_stall(self);
        store.codecs = self.codecs();
        store.buffers = self.buffers();
        store.busy = self.busy_counters();
        store.stop = self.stop_flag().for_store();
        store.siblings = self.siblings(at);
        if let Some(front) = &mode.front {
            store = ChunkStore::prepare(store, front).map_err(io::Error::other)?;
        }
        if let Some(node) = mode.lease_proof
            && let Ok(ids) = self.host_ids(at, local)
        {
            store.lease_home = Some(Arc::new(LeaseHome::new(&self.journal_dir(at, local), ids, node)));
        }
        Ok(store)
    }

    fn knows_flag(&self, name: &str) -> bool {
        self.known_flags().iter().any(|f| f == name)
    }

    /// The rule of `ChunkStore::prepare`: a value that the program changed
    /// in its `Tuning` stays; else the store takes `mount.stall_limit`. A
    /// mount checks the result at its start; a seed and the other commands
    /// do not (they have no request pool).
    fn slot_stall(&self) -> Duration {
        match self.tuning().slot_stall {
            t if t == Tuning::default().slot_stall => self.stall_limit(),
            t => t,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use storage_engine::HostIds;

    fn app(local: &std::path::Path) -> App {
        let config = Config::builder().branch("b").local_dir(local).build().unwrap();
        App::builder(config).host_ids(HostIds::new(None, Some([7; 16]))).build().unwrap()
    }

    #[test]
    fn the_lease_home_is_set_only_with_a_lease_proof() {
        let dir = tempfile::tempdir().unwrap();
        let (local, at) = (dir.path().join("local-dir"), Location::Dir(dir.path().join("store")));
        let a = app(&local);
        assert!(a.open_store(&at, &OpenMode::bare()).unwrap().lease_home.is_none());
        let store = a.open_store(&at, &OpenMode { lease_proof: Some([1; 16]), ..OpenMode::bare() }).unwrap();
        let home = store.lease_home.expect("a lease home");
        // Its lock files are in the journal folder of the store.
        let (lock, _alive) = home.take(storage_engine::WriterId(9)).expect("a proof");
        let journal = a.journal_dir(&at, None);
        assert!(journal.starts_with(&local));
        assert_eq!(std::fs::read_dir(&journal).unwrap().count(), 1);
        lock.remove();
    }

    /// All roots of one store process open through one `App`: each store has
    /// the counters of that `App`.
    #[test]
    fn every_store_of_an_app_shares_its_busy_counters() {
        let dir = tempfile::tempdir().unwrap();
        let a = App::builder(Config::default()).build().unwrap();
        let one = a.open_store(&Location::Dir(dir.path().join("one")), &OpenMode::bare()).unwrap();
        let two = a.open_store(&Location::Dir(dir.path().join("two")), &OpenMode::bare()).unwrap();
        assert!(Arc::ptr_eq(&one.busy, &a.busy_counters()));
        assert!(Arc::ptr_eq(&two.busy, &a.busy_counters()));
        let other = App::builder(Config::default()).build().unwrap();
        assert!(!Arc::ptr_eq(&one.busy, &other.busy_counters()));
    }

    /// One upload end moves the count of that store only; a `Stall` sees it.
    /// A stop of one store leaves the other stores of the `App`; the stop of
    /// the process reaches all of them, with no advance of the clock.
    #[test]
    fn a_finished_upload_and_a_stop_reach_each_store_of_an_app() {
        use storage_engine::{Clock, ManualClock, Stall, StallVerdict};
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let clock = ManualClock::new();
        let a = App::builder(Config::default()).clock(clock.clone()).build().unwrap();
        let front = chunk_store::Options::default();
        let open = |name: &str| {
            let at = Location::Dir(dir.path().join(name));
            let store = a.open_store(&at, &OpenMode { front: Some(front.clone()), ..OpenMode::bare() }).unwrap();
            ChunkStore::new(store, front.clone()).unwrap()
        };
        let (one, two) = (open("one"), open("two"));
        let (p1, p2) = (one.progress(), two.progress());
        let mut stall = Stall::new(p1, clock.now(), Duration::from_secs(60));
        let data: Vec<u8> = (0..8 << 10).map(|i| b"abcd"[i % 7 % 4]).collect();
        one.put(&data).unwrap();
        one.sync().unwrap();
        assert_eq!(one.progress(), p1 + 1);
        assert_eq!(two.progress(), p2);
        assert_eq!(stall.check(one.progress(), clock.now(), &one.stop_flag()), StallVerdict::Wait);
        // A thread that did not upload reads the same count.
        std::thread::scope(|s| {
            assert_eq!(s.spawn(|| one.progress()).join().unwrap(), p1 + 1);
        });
        one.stop_flag().stop_own();
        assert!(one.stop_flag().is_set());
        assert!(!two.stop_flag().is_set());
        assert!(!a.stop_flag().is_set());
        let before = clock.now();
        a.stop_flag().stop_process();
        assert!(two.stop_flag().is_set());
        assert_eq!(stall.check(one.progress(), clock.now(), &two.stop_flag()), StallVerdict::Stopped);
        assert_eq!(clock.now(), before);
        // A store of another `App` is not reached.
        let other = App::builder(Config::default()).build().unwrap();
        let third = other.open_store(&Location::Dir(dir.path().join("three")), &OpenMode::bare()).unwrap();
        assert!(!third.stop.is_set());
    }

    #[test]
    fn the_store_takes_the_tuning_the_scratch_and_the_front() {
        let dir = tempfile::tempdir().unwrap();
        let t = storage_engine::Tuning { expire: std::time::Duration::from_secs(3), ..Default::default() };
        let a = App::builder(Config::default()).tuning(t).build().unwrap();
        let at = Location::Dir(dir.path().join("store"));
        let scratch = dir.path().join("sorter");
        let front = chunk_store::Options { hasher: object_core::hash::DEFAULT_HASHER, ..chunk_store::Options::default() };
        let store = a.open_store(&at, &OpenMode { front: Some(front), scratch: Some(scratch.clone()), ..OpenMode::bare() }).unwrap();
        assert_eq!(store.t.expire, std::time::Duration::from_secs(3));
        assert_eq!(store.scratch, scratch);
        assert!(scratch.is_dir(), "prepare made the scratch folder");
    }

    /// The codecs of the builder are those of each store that the `App`
    /// opens: a put and a read take their zstd contexts from them.
    #[test]
    fn the_store_uses_the_codecs_of_the_builder() {
        let dir = tempfile::tempdir().unwrap();
        let codecs = Arc::new(storage_engine::Codecs::pooled(2));
        let a = App::builder(Config::default()).codecs(Arc::clone(&codecs)).build().unwrap();
        assert!(Arc::ptr_eq(&a.codecs(), &codecs));
        let at = Location::Dir(dir.path().join("store"));
        let front = chunk_store::Options::default();
        let store = a.open_store(&at, &OpenMode { front: Some(front.clone()), ..OpenMode::bare() }).unwrap();
        assert!(Arc::ptr_eq(&store.codecs, &codecs));
        let cs = ChunkStore::new(store, front).unwrap();
        assert_eq!(codecs.stats(), storage_engine::CodecStats::default());
        let data: Vec<u8> = (0..8 << 10).map(|i| b"abcd"[i % 7 % 4]).collect();
        let id = cs.put(&data).unwrap();
        cs.sync().unwrap();
        assert_eq!(cs.get(&id), Some(data));
        let s = codecs.stats();
        assert_eq!(s.compress.hits + s.compress.misses, 1, "{s}");
        assert!(s.decompress.hits + s.decompress.misses >= 1, "{s}");
        assert!(Arc::ptr_eq(&cs.codecs(), &codecs));
    }

    /// The key `pools`: on (the default) keeps the contexts, off keeps none.
    #[test]
    fn the_key_pools_off_gives_codecs_with_no_pool() {
        let data = vec![b'a'; 8 << 10];
        let on = App::new(Config::default()).unwrap().codecs();
        on.compress(&data, 3).unwrap();
        assert_eq!(on.stats().compress.held, 1);
        let off = App::new(Config::builder().pools(false).build().unwrap()).unwrap().codecs();
        off.compress(&data, 3).unwrap();
        let s = off.stats().compress;
        assert_eq!((s.held, s.misses, s.dropped_at_cap), (0, 1, 1));
    }

    /// The buffers of the builder are those of each store that the `App`
    /// opens, and of the front over it.
    #[test]
    fn the_store_uses_the_buffers_of_the_builder() {
        let dir = tempfile::tempdir().unwrap();
        let buffers = Arc::new(storage_engine::Buffers::pooled());
        let a = App::builder(Config::default()).buffers(Arc::clone(&buffers)).build().unwrap();
        assert!(Arc::ptr_eq(&a.buffers(), &buffers));
        let at = Location::Dir(dir.path().join("store"));
        let front = chunk_store::Options::default();
        let store = a.open_store(&at, &OpenMode { front: Some(front.clone()), ..OpenMode::bare() }).unwrap();
        assert!(Arc::ptr_eq(&store.buffers, &buffers));
        let cs = ChunkStore::new(store, front).unwrap();
        assert!(Arc::ptr_eq(&cs.buffers(), &buffers));
    }

    /// The key `pools`: on (the default) reuses the read buffers, off makes
    /// a new one for each take.
    #[test]
    fn the_key_pools_off_gives_buffers_with_no_pool() {
        let take_twice = |b: Arc<storage_engine::Buffers>| {
            let mut buf = b.take(4096);
            buf.extend_from_slice(b"abc");
            drop(buf);
            drop(b.take(4096));
            b.stats().pool.hits
        };
        assert_eq!(take_twice(App::new(Config::default()).unwrap().buffers()), 1);
        let off = App::new(Config::builder().pools(false).build().unwrap()).unwrap().buffers();
        assert_eq!(take_twice(Arc::clone(&off)), 0);
        assert_eq!(off.stats().pool.misses, 2);
        assert_eq!(off.slots().cap_bytes(), storage_engine::DEFAULT_SLOT_BYTES, "the key keeps the decoded-chunk slots");
    }

    /// MULTI-01: each open of one location gets the same sibling set, two
    /// locations get two sets, and `share_dedup(false)` gives none.
    #[test]
    fn one_sibling_set_for_each_location() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (Location::Dir(dir.path().join("one")), Location::Dir(dir.path().join("two")));
        let a = App::new(Config::default()).unwrap();
        let set = |at: &Location| a.open_store(at, &OpenMode::bare()).unwrap().siblings.expect("a sibling set");
        assert!(Arc::ptr_eq(&set(&one), &set(&one)), "two opens of one location share one set");
        assert!(!Arc::ptr_eq(&set(&one), &set(&two)), "two locations have two sets");
        let off = App::builder(Config::default()).share_dedup(false).build().unwrap();
        assert!(off.open_store(&one, &OpenMode::bare()).unwrap().siblings.is_none(), "off: no set");
    }

    #[test]
    fn an_unknown_scheme_and_a_url_with_no_local_folder_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let a = app(dir.path());
        let at = Location::Url { scheme: "nvme".into(), bucket: "b".into(), prefix: "p".into() };
        let e = a.open_store(&at, &OpenMode::bare()).map(drop).unwrap_err().to_string();
        assert!(e.contains("\"nvme\""), "{e}");
        // The S3 backend is there only when the composition root gives it.
        let s3 = Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() };
        let e = App::new(Config::default()).unwrap().open_store(&s3, &OpenMode::bare()).map(drop).unwrap_err().to_string();
        assert!(e.contains("\"s3\""), "{e}");
        #[cfg(feature = "s3")]
        {
            let with_s3 = App::builder(Config::default()).backend(Arc::new(crate::backend::S3Backend::default())).build().unwrap();
            let e = with_s3.open_store(&s3, &OpenMode::bare()).map(drop).unwrap_err().to_string();
            assert!(e.contains("needs --local-dir"), "{e}");
        }
    }

    /// D-02: `mount.stall_limit` of the config is the stall limit of the
    /// slot wait of each store that the `App` opens.
    #[test]
    fn the_stall_limit_of_the_config_reaches_each_store_of_an_app() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::builder().mount_stall_limit(30u64).build().unwrap();
        let a = App::builder(config).build().unwrap();
        let one = a.open_store(&Location::Dir(dir.path().join("one")), &OpenMode::bare()).unwrap();
        let two = a.open_store(&Location::Dir(dir.path().join("two")), &OpenMode::bare()).unwrap();
        assert_eq!(one.t.slot_stall, std::time::Duration::from_secs(30));
        assert_eq!(two.t.slot_stall, std::time::Duration::from_secs(30));
        let default = App::builder(Config::default()).build().unwrap();
        let three = default.open_store(&Location::Dir(dir.path().join("three")), &OpenMode::bare()).unwrap();
        assert_eq!(three.t.slot_stall, std::time::Duration::from_secs(60));
    }

    /// D-02: the rule of `ChunkStore::prepare`: a stall limit that the program
    /// set in its `Tuning` stays, whatever the config says.
    #[test]
    fn a_stall_limit_that_the_program_set_in_its_tuning_stays() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::builder().mount_stall_limit(30u64).build().unwrap();
        let t = Tuning { slot_stall: std::time::Duration::from_secs(7), ..Tuning::default() };
        let a = App::builder(config).tuning(t).build().unwrap();
        let store = a.open_store(&Location::Dir(dir.path().join("store")), &OpenMode::bare()).unwrap();
        assert_eq!(store.t.slot_stall, std::time::Duration::from_secs(7));
    }

    /// WR-01 of the Phase 70 review: `open_store` does not check the bound
    /// of a mount. A seed and the other commands have no request pool, so a
    /// program value above 66 s stays (`seed_existing_tests` uses 7 h).
    #[test]
    fn a_large_stall_limit_of_the_program_stays_outside_a_mount() {
        let dir = tempfile::tempdir().unwrap();
        let long = std::time::Duration::from_secs(7 * 3600);
        let a = App::builder(Config::default()).tuning(Tuning { slot_stall: long, ..Tuning::default() }).build().unwrap();
        assert_eq!(StoreOpener::slot_stall(&a), long);
        let store = a.open_store(&Location::Dir(dir.path().join("store")), &OpenMode::bare()).unwrap();
        assert_eq!(store.t.slot_stall, long, "the open of a store keeps the large value");
        assert!(crate::config::check_slot_stall(long).is_err(), "a mount refuses it");
    }

    /// The engine default of the stall limit of the slot wait is the default
    /// of `mount.stall_limit`.
    #[test]
    fn the_engine_default_of_the_stall_limit_is_the_config_default() {
        assert_eq!(Tuning::default().slot_stall, crate::config::STALL_LIMIT_DEFAULT);
    }
}
