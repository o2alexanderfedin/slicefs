use super::*;
use std::sync::mpsc;
use std::sync::OnceLock;

type C = WeakCache<u32, Vec<u8>>;

fn charge(bytes: usize) -> Charge {
    Charge { bytes, group: None }
}

fn load(c: &C, k: u32, bytes: usize) -> Handle<u32, Vec<u8>> {
    c.get_or_load(&k, || Ok((vec![k as u8; bytes], charge(bytes)))).unwrap()
}

/// Spins until `f` holds, at most about 2^32 turns (a bound, not a sleep).
fn until(what: &str, f: impl Fn() -> bool) {
    let mut n = 0u64;
    while !f() {
        n += 1;
        assert!(n < 1 << 32, "never: {what}");
        std::thread::yield_now();
    }
}

#[test]
fn a_hit_finds_the_same_object_and_counts() {
    let c = C::new("t", 4, 1 << 20);
    let a = load(&c, 1, 100);
    let b = c.get(&1).expect("a hit");
    assert!(Handle::ptr_eq(&a, &b));
    assert_eq!(&b[..], &[1u8; 100][..]);
    assert!(c.get(&2).is_none());
    let s = c.stats();
    assert_eq!((s.hits, s.misses, s.tail_len, s.tail_bytes, s.index_len, s.dead), (1, 1, 1, 100, 1, 0), "{s}");
}

#[test]
fn the_index_is_empty_after_all_holders_and_the_tail_are_gone() {
    let c = C::new("t", 4, 1 << 20);
    let held: Vec<_> = (0..50).map(|k| load(&c, k, 1000)).collect();
    assert_eq!(c.stats().index_len, 50);
    drop(held);
    let s = c.stats();
    assert_eq!((s.index_len, s.tail_len, s.dead), (50, 50, 0), "the tail keeps them: {s}");
    c.relieve(Pressure::Critical);
    let s = c.stats();
    assert_eq!((s.index_len, s.tail_len, s.tail_bytes, s.dead), (0, 0, 0, 0), "{s}");
}

#[test]
fn a_cache_with_no_tail_keeps_only_held_objects() {
    let c = C::new("t", 4, 0);
    let a = load(&c, 7, 10);
    assert_eq!(c.stats().index_len, 1);
    assert!(c.get(&7).is_some(), "a live holder keeps it findable");
    drop(a);
    let s = c.stats();
    assert_eq!((s.index_len, s.tail_len, s.dead), (0, 0, 0), "{s}");
}

/// The old entry starts to drop (strong count 0), a new entry for the same
/// key goes in, then the old drop runs: it must not remove the new entry.
#[test]
fn a_dying_entry_does_not_remove_a_new_entry_of_its_key() {
    let c = C::new("t", 1, 0);
    let old = load(&c, 5, 10);
    let (dying_tx, dying_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (dying_tx, go_rx) = (Mutex::new(dying_tx), Mutex::new(go_rx));
    *c.core.index.drop_hook.lock().unwrap() = Some(Arc::new(move || {
        dying_tx.lock().unwrap().send(()).unwrap();
        go_rx.lock().unwrap().recv().unwrap();
    }));
    std::thread::scope(|s| {
        let t = s.spawn(move || drop(old));
        dying_rx.recv().unwrap();
        // The old entry has no strong reference now, but its key is still in
        // the index: a dead entry, and a lookup is a miss.
        assert_eq!(c.stats().dead, 1);
        assert!(c.get(&5).is_none());
        *c.core.index.drop_hook.lock().unwrap() = None;
        let new = c.get_or_load(&5, || Ok((vec![9; 3], charge(3)))).unwrap();
        go_tx.send(()).unwrap();
        t.join().unwrap();
        let s = c.stats();
        assert_eq!((s.index_len, s.dead), (1, 0), "{s}");
        let again = c.get(&5).expect("the new entry stays");
        assert!(Handle::ptr_eq(&again, &new));
        assert_eq!(&again[..], &[9, 9, 9]);
    });
    let s = c.stats();
    assert_eq!((s.index_len, s.dead), (0, 0), "{s}");
}

#[test]
fn many_threads_drop_and_insert_the_same_keys() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 20_000;
    let c = C::new("t", 4, 4096);
    std::thread::scope(|s| {
        for t in 0..THREADS {
            let c = &c;
            s.spawn(move || {
                let mut x = 0x9E37_79B9_7F4A_7C15u64 ^ t as u64;
                let mut keep: Vec<Handle<u32, Vec<u8>>> = Vec::new();
                for _ in 0..ROUNDS {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let k = (x % 8) as u32;
                    let h = c.get_or_load(&k, || Ok((vec![k as u8; 64], charge(64 + (x % 512) as usize)))).unwrap();
                    assert_eq!(h[0], k as u8, "a key never gives the object of another");
                    if x.is_multiple_of(3) {
                        keep.push(h);
                    }
                    if keep.len() > 2 {
                        keep.remove(0);
                    }
                    if x.is_multiple_of(1000) {
                        c.relieve(Pressure::Critical);
                        c.relieve(Pressure::Normal);
                    }
                }
            });
        }
    });
    let s = c.stats();
    assert_eq!(s.dead, 0, "{s}");
    assert_eq!(s.index_len, s.tail_len, "no holder is left, so only the tail keeps entries: {s}");
    assert!(s.tail_bytes <= 4096, "{s}");
    c.relieve(Pressure::Critical);
    let s = c.stats();
    assert_eq!((s.index_len, s.dead, s.waiting), (0, 0, 0), "{s}");
}

#[test]
fn concurrent_misses_share_one_load() {
    const N: usize = 8;
    let c = C::new("t", 4, 1 << 20);
    let loads = AtomicU64::new(0);
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let got: Vec<Handle<u32, Vec<u8>>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..N)
            .map(|_| {
                let (c, loads, go_rx) = (&c, &loads, &go_rx);
                s.spawn(move || {
                    c.get_or_load(&1, || {
                        loads.fetch_add(1, Ordering::Relaxed);
                        go_rx.lock().unwrap().recv().unwrap();
                        Ok((vec![1; 10], charge(10)))
                    })
                    .unwrap()
                })
            })
            .collect();
        // The load ends only when the N - 1 others wait for it.
        until("N - 1 waiters", || c.stats().waiting == (N - 1) as u64);
        go_tx.send(()).unwrap();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(loads.load(Ordering::Relaxed), 1);
    assert!(got.iter().all(|h| Handle::ptr_eq(h, &got[0])));
    let s = c.stats();
    assert_eq!((s.misses, s.joins, s.hits, s.waiting), (1, (N - 1) as u64, 0, 0), "{s}");
}

#[derive(Debug)]
struct Boom;
impl fmt::Display for Boom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("boom")
    }
}
impl std::error::Error for Boom {}

#[test]
fn a_load_error_reaches_every_waiter_and_is_not_kept() {
    const N: usize = 6;
    let c = C::new("t", 4, 1 << 20);
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let go_rx = Mutex::new(go_rx);
    let loads = AtomicU64::new(0);
    let errs: Vec<LoadError> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..N)
            .map(|_| {
                let (c, go_rx, loads) = (&c, &go_rx, &loads);
                s.spawn(move || {
                    c.get_or_load(&3, || {
                        loads.fetch_add(1, Ordering::Relaxed);
                        go_rx.lock().unwrap().recv().unwrap();
                        Err(LoadError::Failed(Arc::new(Boom)))
                    })
                    .unwrap_err()
                })
            })
            .collect();
        until("N - 1 waiters", || c.stats().waiting == (N - 1) as u64);
        go_tx.send(()).unwrap();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(loads.load(Ordering::Relaxed), 1, "the waiters do not look up again");
    assert!(errs.iter().all(|e| e.to_string() == "the load failed: boom"), "{errs:?}");
    let s = c.stats();
    assert_eq!((s.index_len, s.load_errors), (0, 1), "a failed load leaves no key: {s}");
    // The next lookup loads again.
    assert_eq!(load(&c, 3, 4)[0], 3);
}

#[test]
fn a_loader_that_drops_unfilled_frees_its_waiters() {
    let c = C::new("t", 4, 1 << 20);
    let Claim::Load(l) = c.claim(&4) else { panic!("a miss") };
    let Claim::Wait(w) = c.claim(&4) else { panic!("a join") };
    drop(l);
    assert!(matches!(w.wait(), Err(LoadError::Abandoned)));
    assert_eq!(c.stats().index_len, 0);
    // A caller with a loader and a wait on its own key fills first, then the
    // wait ends at once.
    let Claim::Load(l) = c.claim(&4) else { panic!("a miss") };
    let Claim::Wait(w) = c.claim(&4) else { panic!("a join") };
    let a = l.fill(Ok((vec![4], charge(1)))).unwrap();
    assert!(Handle::ptr_eq(&a, &w.wait().unwrap()));
}

#[test]
fn the_byte_cap_holds_and_a_group_counts_once() {
    let cap = 10_000;
    let c = C::new("t", 4, cap);
    for k in 0..200u32 {
        let _ = c.get_or_load(&k, || Ok((vec![0; 8], charge(1000 + (k as usize % 7) * 100)))).unwrap();
        let s = c.stats();
        assert!(s.tail_bytes <= cap as u64, "{s}");
    }
    assert!(c.stats().evicted > 0);
    assert!(c.get_or_load(&999, || Ok((vec![], charge(cap + 1)))).is_ok(), "too big for the tail, but returned");
    assert!(c.stats().tail_bytes <= cap as u64);
    drop(c.get(&999));
    assert!(c.get(&999).is_none(), "an object larger than the cap is not kept");

    // Ten objects of one 4000-byte group count 4000 bytes, not 40000.
    let g = C::new("t", 4, cap);
    let held: Vec<_> = (0..10u32).map(|k| g.get_or_load(&k, || Ok((vec![], Charge { bytes: 4000, group: Some(77) }))).unwrap()).collect();
    let s = g.stats();
    assert_eq!((s.tail_len, s.tail_bytes), (10, 4000), "{s}");
    drop(held);
    g.relieve_to(0);
    let s = g.stats();
    assert_eq!((s.tail_len, s.tail_bytes, s.index_len), (0, 0, 0), "{s}");
}

#[test]
fn clock_gives_a_referenced_entry_a_second_chance() {
    let c = C::new("t", 4, 300);
    drop(load(&c, 1, 100));
    drop(load(&c, 2, 100));
    drop(load(&c, 3, 100));
    drop(c.get(&1)); // sets the bit of 1
    drop(load(&c, 4, 100)); // evicts 2, not 1
    assert!(c.get(&1).is_some());
    assert!(c.get(&2).is_none());
    assert!(c.get(&3).is_some());
}

/// A value whose drop locks every shard and the tail (through `stats`): a
/// drop under a lock of the cache would deadlock or panic here.
struct Probe(u32);
static PROBE_CACHE: OnceLock<WeakCache<u32, Probe>> = OnceLock::new();
static PROBE_DROPS: AtomicU64 = AtomicU64::new(0);
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = PROBE_CACHE.get().unwrap().stats();
        PROBE_DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn no_value_drops_under_a_lock_of_the_cache() {
    let c = PROBE_CACHE.get_or_init(|| WeakCache::new("probe", 2, 300));
    for k in 0..20u32 {
        drop(c.get_or_load(&k, || Ok((Probe(k), charge(100)))).unwrap());
    }
    // Eviction by the cap dropped 17 of them; one more load evicts one more,
    // and pressure drops the rest but the held one.
    assert_eq!(PROBE_DROPS.load(Ordering::Relaxed), 17);
    let h = c.get_or_load(&100, || Ok((Probe(100), charge(100)))).unwrap();
    c.relieve(Pressure::Critical);
    assert_eq!(PROBE_DROPS.load(Ordering::Relaxed), 20, "all but the held one");
    assert_eq!((*h).0, 100);
    drop(h);
    assert_eq!(PROBE_DROPS.load(Ordering::Relaxed), 21);
    assert_eq!(c.stats().index_len, 0);
}

#[test]
fn pressure_empties_the_tail_and_keeps_live_holders() {
    let c = C::new("t", 8, 1 << 20);
    let mut held = Vec::new();
    for k in 0..4000u32 {
        let h = load(&c, k, 256);
        if k % 10 == 0 {
            held.push(h);
        }
    }
    let s = c.stats();
    assert_eq!((s.index_len, s.tail_len), (4000, 4000), "{s}");
    let cap_before = s.index_capacity;

    // Warning: half the cap.
    let r = c.relieve(Pressure::Warning);
    let s = c.stats();
    assert!(s.tail_bytes <= (1 << 19), "{s}");
    assert_eq!(s.cap_bytes, 1 << 19);
    assert_eq!(r.bytes, 4000 * 256 - s.tail_bytes, "{r}");
    assert!(r.items > 0 && s.index_len < 4000, "{r} {s}");

    // Critical: the tail is empty, and the index has exactly the held ones.
    let (r, took) = timed_relieve(&c, Pressure::Critical);
    let s = c.stats();
    assert_eq!((s.tail_len, s.tail_bytes, s.cap_bytes, s.dead), (0, 0, 0, 0), "{s}");
    assert_eq!(s.index_len, held.len() as u64, "only live holders stay: {s}");
    assert!(s.index_capacity < cap_before, "the shard tables gave back capacity: {} -> {}", cap_before, s.index_capacity);
    println!("PRESSURE critical: {r} in {took:?}");

    // The held objects stay valid and findable (no second copy).
    for h in &held {
        assert_eq!(h[0], *h.key() as u8);
        assert!(Handle::ptr_eq(&c.get(h.key()).unwrap(), h));
    }

    // A later read of a dropped object is a miss and loads again; with the
    // cap at 0 it is not kept.
    let misses = c.stats().misses;
    let a = load(&c, 1, 256);
    assert_eq!(c.stats().misses, misses + 1);
    assert_eq!(a[0], 1);
    assert_eq!(c.stats().tail_len, 0, "critical: no tail");

    // Normal again: the cap comes back and the tail keeps objects again.
    c.relieve(Pressure::Normal);
    drop(load(&c, 3, 256));
    assert_eq!(c.stats().tail_len, 1);
}
