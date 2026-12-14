//! The lease of a process that died, on the same machine as the collector.
//!
//! A hold, a writer of tags and the collector itself keep a lease record that
//! has no branch journal. A process that is killed leaves the record. Before
//! the lock files of `Store::lease_home`, a collector ended such a record only
//! when it did not change for `expire` (15 min by default): an offline
//! `slicefs gc` after a crash waited that long (the nightly crash test, round
//! 49 of run 47735520841). With a lease home, the owner holds the flock of the
//! lock file of its lease while it lives; a free lock with the same digest
//! proves it dead, and the round goes on at once.
//!
//! A test makes a dead owner with no kill: a dropped reader or writer keeps
//! its record and lets its flock go, as a killed process does. `expire` is
//! 60 s here, and the store runs on a virtual clock: a round that waits for
//! `expire` shows that wait as time on the clock and fails the check.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use storage::mem_shared::MemShared;
use storage::{ErrorKind, Space, StoreError, Values, Version};
use storage_engine::conformance::{TestRefs, VirtualClock, blob, node};
use storage_engine::liveness::LeaseHome;
use storage_engine::{Clock, CollectOptions, HostIds, Reader, Refs, Store, Writer, collect};
use tempfile::TempDir;

const EXPIRE: Duration = Duration::from_secs(60);
/// The `expire` of a default `Tuning`.
const EXPIRE_DEFAULT: Duration = Duration::from_secs(15 * 60);

/// A store in memory with short polls and a long `expire`, with a tag `t`.
/// With `home`, its leases get a lock file in `dir/leases`.
fn store_with(values: Arc<dyn Values>, packs: Arc<MemShared>, dir: &Path, home: bool) -> Store {
    let mut s = Store::new(packs, values, dir.join("scratch"));
    s.t.poll = Duration::from_millis(10);
    s.t.renew = Duration::from_millis(200);
    s.t.expire = EXPIRE;
    if home {
        let ids = HostIds::new(None, Some([0x22; 16]));
        s.lease_home = Some(Arc::new(LeaseHome::new(&dir.join("leases"), ids, [0x33; 16])));
    }
    s
}

fn store(dir: &Path, home: bool) -> Store {
    let m = Arc::new(MemShared::new());
    let s = store_with(m.clone(), m, dir, home);
    tag(&s, "t", 1);
    s
}

/// Publishes the tag `name`: a node of kind 1 over one blob.
fn tag(s: &Store, name: &str, n: u64) {
    let w = Writer::open(s).unwrap();
    let leaf = w.put(&blob(n)).unwrap();
    let root = w.put(&node(&[leaf])).unwrap();
    w.publish(name, root, 1, b"").unwrap();
    w.close().unwrap();
}

/// The keys of the lease records.
fn leases(s: &Store) -> Vec<String> {
    s.values.list(Space::Lease, "", None, 1000).unwrap().into_iter().map(|(k, _)| k).collect()
}

/// The lock files that are left.
fn locks(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("leases")).map(|d| d.count()).unwrap_or(0)
}

/// Puts a virtual clock in `s`: only a sleep moves it, so a round that waits
/// shows as time on the clock, and no test waits.
fn virtual_time(s: &mut Store) -> Arc<VirtualClock> {
    let clock = Arc::new(VirtualClock::default());
    s.clock = clock.clone();
    clock
}

/// One round with no grace.
fn round(s: &Store) -> storage_engine::Collected {
    collect(s, &TestRefs, &CollectOptions::default()).unwrap()
}

/// #356: a round never waits for a hold. The first round that sees a hold
/// counts it live (its record may change later); the same collector (the same
/// `Store` value in one process) ends it when it saw the record unchanged for
/// `expire` on its clock, over several rounds.
/// Here a hold that renews every 5 minutes (a reader of a mount) is seen for
/// 20 minutes, longer than `expire` (15 minutes): no round waits for it or ends
/// it, and the pack of its commit stays after the tag is gone.
#[test]
fn a_round_does_not_wait_for_a_live_hold() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), false);
    let clock = virtual_time(&mut s);
    s.t.expire = EXPIRE_DEFAULT;
    let hold = Reader::open_tag(&s, "t", true).unwrap();
    s.delete_tag("t").unwrap();
    for n in 0..5 {
        if n > 0 {
            clock.sleep(Duration::from_secs(5 * 60));
            hold.renew().unwrap();
        }
        let before = clock.now();
        let c = round(&s);
        assert_eq!(clock.now(), before, "round {n} waited for the hold");
        assert_eq!((c.expired, c.packs), (0, 0), "round {n}: {c:?}");
        assert_eq!(leases(&s).len(), 1, "round {n}: the hold stays");
    }
    hold.close().unwrap();
    assert!(leases(&s).is_empty(), "a clean close removes the hold");
    let c = round(&s);
    assert_eq!(c.packs, 1, "the commit of the closed hold is free now: {c:?}");
}

/// #356: a hold of a dead reader of another host (no proof) is ended by the
/// collector that saw its record unchanged for `expire`, across rounds. A
/// round does not wait for it.
#[test]
fn a_dead_hold_with_no_proof_ends_after_expire_across_rounds() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), false);
    let clock = virtual_time(&mut s);
    drop(Reader::open_tag(&s, "t", true).unwrap());
    s.delete_tag("t").unwrap();
    let expire = s.t.expire;

    let c = round(&s);
    assert_eq!(clock.now(), Duration::ZERO, "the first round waited");
    assert_eq!((c.expired, c.packs), (0, 0), "the first sight does not end a hold: {c:?}");
    clock.sleep(expire - Duration::from_secs(1));
    let c = round(&s);
    assert_eq!((c.expired, c.packs), (0, 0), "just before `expire`: {c:?}");
    assert_eq!(leases(&s).len(), 1);
    clock.sleep(Duration::from_secs(2));
    let before = clock.now();
    let c = round(&s);
    assert_eq!(clock.now(), before, "the round waited");
    assert_eq!(c.expired, 1, "{c:?}");
    assert!(leases(&s).is_empty(), "{:?}", leases(&s));
    assert_eq!(c.packs, 1, "the pack of the dead hold is free in the same round: {c:?}");
}

/// A hold of a reader whose process died (a `root log` or a clone that was
/// killed) ends at once: the round does not wait `expire`.
#[test]
fn the_hold_of_a_dead_reader_ends_at_once() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    let clock = virtual_time(&mut s);
    drop(Reader::open_tag(&s, "t", true).unwrap());
    assert_eq!(leases(&s).len(), 1, "the dead hold stays");
    assert_eq!(locks(dir.path()), 1, "its lock file stays");

    let before = clock.now();
    let c = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let waited = clock.now() - before;
    assert!(waited < EXPIRE, "the round waited {waited:?} on the clock");
    assert_eq!(c.expired, 1, "{c:?}");
    assert!(leases(&s).is_empty(), "{:?}", leases(&s));
    assert_eq!(locks(dir.path()), 0, "the lock file goes with the lease");
}

/// The bare writer of a tag whose process died (a snapshot in a killed mount)
/// ends at once, also in step 7 of a round that condemns a pack.
#[test]
fn the_lease_of_a_dead_tag_writer_ends_at_once() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    let clock = virtual_time(&mut s);
    s.delete_tag("t").unwrap();
    drop(Writer::open_bare(&s).unwrap());
    drop(Writer::open(&s).unwrap());
    assert_eq!(leases(&s).len(), 2);

    let before = clock.now();
    let c = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let waited = clock.now() - before;
    assert!(waited < EXPIRE, "the round waited {waited:?} on the clock");
    assert_eq!((c.expired, c.packs), (2, 1), "both leases end, and the pack of the deleted tag goes: {c:?}");
    assert!(leases(&s).is_empty(), "{:?}", leases(&s));
    assert_eq!(locks(dir.path()), 0);
}

/// Values where the creation of a tag fails while `fail` is set, so a publish
/// leaves its lease in `Committing`.
struct NoTags {
    inner: Arc<MemShared>,
    fail: AtomicBool,
}

impl Values for NoTags {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.inner.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        if space == Space::Name && self.fail.load(Ordering::SeqCst) {
            return Err(StoreError::new(ErrorKind::Io, "swap"));
        }
        self.inner.swap(space, key, expected, new)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.inner.remove(space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.inner.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.inner.list(space, prefix, after, limit)
    }
}

/// A writer that died while it published a tag: the collector makes the tag
/// (as after `expire`), at once.
#[test]
fn a_dead_writer_in_the_middle_of_a_tag_gets_its_tag_at_once() {
    let dir = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let values = Arc::new(NoTags { inner: m.clone(), fail: AtomicBool::new(false) });
    let mut s = store_with(values.clone(), m, dir.path(), true);
    let clock = virtual_time(&mut s);
    let w = Writer::open(&s).unwrap();
    let root = w.put(&blob(7)).unwrap();
    values.fail.store(true, Ordering::SeqCst);
    assert!(w.publish("late", root, 0, b"").is_err(), "the tag call fails");
    values.fail.store(false, Ordering::SeqCst);
    drop(w);
    assert!(s.tag("late").is_err(), "no tag yet");

    let before = clock.now();
    let c = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let waited = clock.now() - before;
    assert!(waited < EXPIRE, "the round waited {waited:?} on the clock");
    assert_eq!(c.expired, 1, "{c:?}");
    assert_eq!(s.tag("late").unwrap().root, root, "the collector made the tag of the dead writer");
    assert_eq!(locks(dir.path()), 0);
}

/// Refs that stop the round with a panic: the collector dies in the middle.
struct Dies;

impl Refs for Dies {
    fn refs(&self, _: u8, _: &[u8]) -> storage_engine::Result<Vec<(storage_engine::ObjectId, u8)>> {
        panic!("the collector dies here");
    }
}

/// A collector that died in its round (`slicefs gc` killed) leaves the state
/// with its id and its lease. The next collector takes over at once and ends
/// that lease, with no wait for `expire`.
#[test]
fn the_next_collector_takes_over_a_dead_one_at_once() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    let clock = virtual_time(&mut s);
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| collect(&s, &Dies, &CollectOptions::default())));
    assert!(died.is_err(), "the first collector dies");
    assert!(s.values.get(Space::Gc, "state").unwrap().is_some(), "the dead collector left its state");
    assert_eq!(leases(&s).len(), 1, "its lease stays");

    let before = clock.now();
    let c = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    let waited = clock.now() - before;
    assert!(waited < EXPIRE, "the round waited {waited:?} on the clock");
    assert_eq!(c.expired, 1, "the lease of the dead collector ends: {c:?}");
    assert!(leases(&s).is_empty(), "{:?}", leases(&s));
    assert_eq!(locks(dir.path()), 0);
}

/// A live owner holds its flock: its lease is not ended by the proof. A round
/// does not wait for it; the same collector ends it when the owner did not
/// renew for `expire` (here the owner does not renew).
#[test]
fn a_lease_whose_lock_is_held_is_not_ended_at_once() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    let clock = virtual_time(&mut s);
    s.t.expire = Duration::from_millis(500);
    let live = Reader::open_tag(&s, "t", true).unwrap();
    let c = round(&s);
    assert_eq!((c.expired, clock.now()), (0, Duration::ZERO), "the first round: {c:?}");
    clock.sleep(s.t.expire);
    let c = round(&s);
    assert_eq!(c.expired, 1, "{c:?}");
    assert_eq!(locks(dir.path()), 1, "the collector did not take the lock file of a live owner");
    live.close().unwrap();
    assert_eq!(locks(dir.path()), 0, "the close removes the lock file");
}

/// With no lease home the leases have no proof: a dead hold ends only after
/// `expire` (of rounds of one collector), and no round waits for it.
#[test]
fn with_no_lease_home_a_dead_hold_waits_for_expire() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), false);
    let clock = virtual_time(&mut s);
    s.t.expire = Duration::from_millis(500);
    drop(Reader::open_tag(&s, "t", true).unwrap());
    let c = round(&s);
    assert_eq!((c.expired, clock.now()), (0, Duration::ZERO), "a hold with no proof, first round: {c:?}");
    clock.sleep(s.t.expire);
    let c = round(&s);
    assert_eq!(c.expired, 1, "{c:?}");
    assert_eq!(locks(dir.path()), 0, "no lock file was made");
}

/// A proof from another lock file (a copy of the store, another machine) is
/// not a proof here: the lease waits for `expire`.
#[test]
fn a_proof_of_another_home_is_not_taken() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    let clock = virtual_time(&mut s);
    s.t.expire = Duration::from_millis(500);
    drop(Reader::open_tag(&s, "t", true).unwrap());
    // The collector looks in another folder, with other ids.
    let other = TempDir::new().unwrap();
    std::fs::create_dir_all(other.path().join("leases")).unwrap();
    for e in std::fs::read_dir(dir.path().join("leases")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), other.path().join("leases").join(e.file_name())).unwrap();
    }
    s.lease_home = Some(Arc::new(LeaseHome::new(&other.path().join("leases"), HostIds::new(None, Some([0x22; 16])), [0x33; 16])));
    let c = round(&s);
    assert_eq!((c.expired, clock.now()), (0, Duration::ZERO), "a copied lock file proved a lease dead at once: {c:?}");
    clock.sleep(s.t.expire);
    let c = round(&s);
    assert_eq!(c.expired, 1, "{c:?}");
}

/// Row 2 is no proof for the collector: a hold of the same machine id and
/// another boot (a restart, or a live clone of the machine that renews only
/// each `renew`) waits for `expire`, not for `renew + poll`. Then the round
/// ends it and removes its lock file.
#[test]
fn a_hold_of_another_boot_waits_for_expire() {
    let dir = TempDir::new().unwrap();
    let m = Arc::new(MemShared::new());
    let home = |boot: u8| Arc::new(LeaseHome::new(&dir.path().join("leases"), HostIds::new(Some([0x11; 16]), Some([boot; 16])), [0x33; 16]));
    let mut old = store_with(m.clone(), m.clone(), dir.path(), false);
    old.lease_home = Some(home(0x22));
    tag(&old, "t", 1);
    drop(Reader::open_tag(&old, "t", true).unwrap());
    assert_eq!((leases(&old).len(), locks(dir.path())), (1, 1));
    let mut s = store_with(m.clone(), m, dir.path(), false);
    let clock = virtual_time(&mut s);
    s.lease_home = Some(home(0x23));
    s.t.expire = Duration::from_millis(500);
    assert!(s.t.renew + s.t.poll < s.t.expire);
    // The first round sees the hold and does not wait for it. After `renew +
    // poll` it is still there (a live clone could renew only each `renew`).
    let c = round(&s);
    assert_eq!((c.expired, clock.now()), (0, Duration::ZERO), "a hold of another boot, first round: {c:?}");
    clock.sleep(s.t.renew + s.t.poll);
    assert_eq!(round(&s).expired, 0, "a hold of another boot was ended after one renew and one poll");
    clock.sleep(s.t.expire);
    let c = round(&s);
    assert_eq!(c.expired, 1, "{c:?}");
    assert!(leases(&s).is_empty(), "{:?}", leases(&s));
    assert_eq!(locks(dir.path()), 0, "the lock file goes with the lease");
}

/// A live writer whose lease a collector ended after `expire` (it did not
/// renew) gets `LeaseLost` at its close, and its lock file goes too.
#[test]
fn a_writer_that_lost_its_lease_leaves_no_lock_file() {
    let dir = TempDir::new().unwrap();
    let mut s = store(dir.path(), true);
    s.t.expire = Duration::from_millis(300);
    let w = Writer::open_bare(&s).unwrap();
    let c = collect(&s, &TestRefs, &CollectOptions::default()).unwrap();
    assert_eq!(c.expired, 1, "{c:?}");
    assert_eq!(locks(dir.path()), 1, "the lock file of a live owner stays");
    assert!(matches!(w.close(), Err(storage_engine::Error::LeaseLost)));
    assert_eq!(locks(dir.path()), 0, "the close removes it");
}
