//! The tests that every backend must pass. Each one panics on a wrong result.
//!
//! The tests use pack numbers of their own, so one store can run all of them.

use crate::{
    encode, ErrorKind, Journal, Lsn, PackId, PackName, Packs, Result, RetireList, RootKey, Roots,
    Scratch, SharedPacks, Space, Values, Version, WriterId,
};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Barrier};
use std::time::Duration;

/// A handle of a store: its packs and its roots.
pub type Handle = (Arc<dyn Packs>, Arc<dyn Roots>);

/// The threads and the rounds of a race.
const THREADS: usize = 8;
const ROUNDS: u64 = 10;

/// All tests of packs and roots. `handle` gives a new handle of one and the
/// same store, which must be empty. A backend that has only one handle gives
/// it again. `page` is the number of items of one page of a list.
pub fn store(handle: &dyn Fn() -> Handle, local: &Path, page: u64) {
    let (packs, roots) = handle();
    packs_in_one_call(&*packs);
    packs_in_parts(&*packs);
    pack_limits(&*packs);
    pages(&*packs, &[page, page + 1, 2 * page]);
    pack_race(handle);
    one_winner_takes_parts(handle);
    root_values(&*roots);
    root_race(handle);
    crate::open_writer(packs.clone(), roots.clone(), local).unwrap();
    retire_then_purge(&*packs, &*roots);
}

#[track_caller]
fn fails<T>(r: Result<T>, kind: ErrorKind) {
    match r {
        Ok(_) => panic!("{kind:?} is expected, but it worked"),
        Err(e) => assert_eq!(e.kind, kind, "{e}"),
    }
}

fn id(epoch: u64, n: u64, len: usize) -> PackId {
    PackId {
        num: (epoch << 32) | n,
        len: len as u64,
    }
}

/// Fills the buffer with bytes that depend on the seed and on the place.
fn fill(seed: u64, off: u64, buf: &mut [u8]) {
    let mut at = off;
    let mut rest = buf;
    while !rest.is_empty() {
        let mut z = ((seed << 40) ^ (at / 8)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 29)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let word = (z ^ (z >> 32)).to_le_bytes();
        let word = &word[(at % 8) as usize..];
        let n = word.len().min(rest.len());
        rest[..n].copy_from_slice(&word[..n]);
        rest = &mut rest[n..];
        at += n as u64;
    }
}

fn pattern(seed: u64, off: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    fill(seed, off, &mut out);
    out
}

#[track_caller]
fn read(p: &dyn Packs, id: PackId, off: u64, len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    let n = p.read(id, off, &mut b).unwrap();
    b.truncate(n);
    b
}

fn list(p: &dyn Packs) -> BTreeMap<PackId, u64> {
    let mut out = BTreeMap::new();
    p.each(&mut |id, len| {
        out.insert(id, len);
        Ok(())
    })
    .unwrap();
    out
}

/// The packs of one epoch.
fn of_epoch(p: &dyn Packs, epoch: u64) -> Vec<PackId> {
    let all = list(p);
    all.into_keys().filter(|id| id.epoch() == epoch).collect()
}

fn packs_in_one_call(p: &dyn Packs) {
    let data = pattern(1, 0, 10_000);
    let a = id(1, 1, data.len());
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    p.write(a, &data).unwrap();
    p.barrier().unwrap();
    assert_eq!(read(p, a, 0, 20_000), data);
    assert_eq!(read(p, a, 77, 1000), &data[77..1077]);
    assert_eq!(read(p, a, 9_990, 100), &data[9_990..]);
    assert_eq!(read(p, a, 10_000, 8), b"");
    assert_eq!(read(p, a, 1 << 40, 8), b"");
    assert_eq!(read(p, a, 5, 0), b"");
    assert_eq!(list(p).get(&a), Some(&10_000));
    // A pack never changes.
    fails(p.write(a, &pattern(2, 0, 10_000)), ErrorKind::AlreadyExists);
    assert_eq!(read(p, a, 0, 20_000), data);
    p.remove(&[a, id(1, 999, 5)]).unwrap();
    p.remove(&[a]).unwrap();
    p.remove(&[]).unwrap();
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    fails(p.read(a, 0, &mut []), ErrorKind::NotFound);
}

/// The bytes of a part that can have another one after it.
fn part_len(p: &dyn Packs) -> usize {
    p.limits().min_part.max(1000) as usize
}

fn packs_in_parts(p: &dyn Packs) {
    let n = part_len(p);
    let a = id(2, 1, 0);
    let mut w = p.begin(a).unwrap();
    let data = pattern(3, 0, 2 * n + 10);
    for part in data.chunks(n) {
        p.part(&mut w, part).unwrap();
    }
    assert_eq!((w.id, w.bytes), (a, data.len() as u64));
    // Nothing is visible.
    assert_eq!(of_epoch(p, 2), []);
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    p.finish(&w).unwrap();
    assert_eq!(list(p).get(&a), Some(&(data.len() as u64)));
    assert_eq!(read(p, a, 0, data.len() + 5), data);
    // Over a part boundary.
    assert_eq!(read(p, a, n as u64 - 5, 10), &data[n - 5..n + 5]);

    // A second writer of the same pack loses.
    let mut w = p.begin(a).unwrap();
    p.part(&mut w, b"other").unwrap();
    fails(p.finish(&w), ErrorKind::AlreadyExists);
    p.abort(&w).unwrap();
    p.abort(&w).unwrap();
    assert_eq!(read(p, a, 0, 8), &data[..8]);
    let mut w = p.begin(a).unwrap();
    p.abort(&w).unwrap();
    fails(p.part(&mut w, b"x"), ErrorKind::NotFound);

    let mut w = p.begin(id(2, 2, 0)).unwrap();
    p.part(&mut w, b"gone").unwrap();
    p.abort(&w).unwrap();
    fails(p.finish(&w), ErrorKind::NotFound);
    assert_eq!(of_epoch(p, 2), [a]);
}

fn pack_limits(p: &dyn Packs) {
    let l = p.limits();
    assert!(l.min_part >= 1 && l.max_write >= l.min_part && l.max_parts >= 1);
    fails(p.write(id(3, 1, 0), b""), ErrorKind::Unsupported);
    fails(p.write(id(3, 1, 5), b"four"), ErrorKind::Unsupported);
    fails(p.begin(id(3, 1, 5)).map(drop), ErrorKind::Unsupported);
    let mut w = p.begin(id(3, 1, 0)).unwrap();
    fails(p.finish(&w), ErrorKind::Unsupported);
    fails(p.part(&mut w, b""), ErrorKind::Unsupported);
    if l.min_part > 1 {
        p.part(&mut w, b"short").unwrap();
        fails(p.part(&mut w, b"more"), ErrorKind::Unsupported);
    }
    p.abort(&w).unwrap();
    assert_eq!(of_epoch(p, 3), []);
}

/// A list and a removal of so many packs.
pub fn pages(p: &dyn Packs, sizes: &[u64]) {
    for &n in sizes {
        let ids: Vec<PackId> = (0..n).map(|i| id(4, i, 1)).collect();
        for id in &ids {
            p.write(*id, b"x").unwrap();
        }
        assert_eq!(of_epoch(p, 4), ids, "{n} packs");
        p.remove(&ids).unwrap();
        assert_eq!(of_epoch(p, 4), [], "{n} packs");
    }
}

/// Runs `f` in threads that start together, each with its own handle.
fn race<T: Send>(
    handle: &dyn Fn() -> Handle,
    f: impl Fn(usize, &Handle) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    let handles: Vec<Handle> = (0..THREADS).map(|_| handle()).collect();
    let start = Barrier::new(THREADS);
    std::thread::scope(|s| {
        let threads: Vec<_> = handles
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let (start, f) = (&start, &f);
                s.spawn(move || {
                    start.wait();
                    f(i, h)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    })
}

/// The number and the result of the one winner. All others got `lost`.
#[track_caller]
fn one_winner<T>(results: Vec<Result<T>>, lost: ErrorKind) -> (usize, T) {
    let mut winners = Vec::new();
    for (i, r) in results.into_iter().enumerate() {
        match r {
            Ok(v) => winners.push((i, v)),
            Err(e) => assert_eq!(e.kind, lost, "thread {i}: {e}"),
        }
    }
    assert_eq!(winners.len(), 1, "exactly one winner");
    winners.pop().unwrap()
}

fn pack_race(handle: &dyn Fn() -> Handle) {
    let (p, _) = handle();
    for round in 0..ROUNDS {
        let a = id(5, round, 4096);
        let body = |i: usize| pattern(100 + i as u64, 0, 4096);
        let results = race(handle, |i, h| h.0.write(a, &body(i)));
        let (winner, ()) = one_winner(results, ErrorKind::AlreadyExists);
        assert_eq!(read(&*p, a, 0, 5000), body(winner), "round {round}");
    }
}

fn one_winner_takes_parts(handle: &dyn Fn() -> Handle) {
    let (p, _) = handle();
    let a = id(6, 1, 0);
    let body = |i: usize| pattern(200 + i as u64, 0, 5000);
    let results = race(handle, |i, h| {
        let mut w = h.0.begin(a)?;
        h.0.part(&mut w, &body(i))?;
        let done = h.0.finish(&w);
        if done.is_err() {
            h.0.abort(&w)?;
        }
        done
    });
    let (winner, ()) = one_winner(results, ErrorKind::AlreadyExists);
    assert_eq!(read(&*p, a, 0, 6000), body(winner));
}

fn root_values(r: &dyn Roots) {
    // The list of retired packs has a test of its own.
    for key in [RootKey::Head, RootKey::Lost] {
        let name = key.name();
        assert_eq!(r.get(key).unwrap(), None, "{name}");
        let wrong = Version(b"\"wrong\"".to_vec());
        fails(r.swap(key, Some(&wrong), b"x"), ErrorKind::CasConflict);
        let odd = Version(vec![0xff, 0]);
        fails(r.swap(key, Some(&odd), b"x"), ErrorKind::CasConflict);
        assert_eq!(r.get(key).unwrap(), None, "{name}");
        let v1 = r.swap(key, None, b"one").unwrap();
        assert_eq!(r.get(key).unwrap(), Some((b"one".to_vec(), v1.clone())));
        fails(r.swap(key, None, b"x"), ErrorKind::CasConflict);
        fails(r.swap(key, Some(&odd), b"x"), ErrorKind::CasConflict);
        let v2 = r.swap(key, Some(&v1), b"").unwrap();
        // The same bytes again are another version.
        let v3 = r.swap(key, Some(&v2), b"one").unwrap();
        let v4 = r.swap(key, Some(&v3), b"one").unwrap();
        let all = [&v1, &v2, &v3, &v4];
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| b != a), "{name}");
        }
        fails(r.swap(key, Some(&v1), b"x"), ErrorKind::CasConflict);
        fails(r.swap(key, Some(&v3), b"x"), ErrorKind::CasConflict);
        assert_eq!(r.get(key).unwrap(), Some((b"one".to_vec(), v4.clone())));
        let large = pattern(4, 0, 300_000);
        r.swap(key, Some(&v4), &large).unwrap();
        assert_eq!(r.get(key).unwrap().unwrap().0, large);
        let v = r.get(key).unwrap().unwrap().1;
        let over = vec![0; crate::MAX_ROOT + 1];
        fails(r.swap(key, Some(&v), &over), ErrorKind::Unsupported);
    }
    r.barrier().unwrap();
}

/// Each swap of the value has one winner, and a winner is what is there.
fn root_race(handle: &dyn Fn() -> Handle) {
    let (_, r) = handle();
    for round in 0..ROUNDS {
        let before = r.get(RootKey::Head).unwrap().unwrap().1;
        // The bytes are the same for all, so only the versions differ.
        let results = race(handle, |_, h| {
            h.1.swap(RootKey::Head, Some(&before), &round.to_le_bytes())
        });
        let (_, v) = one_winner(results, ErrorKind::CasConflict);
        let now = r.get(RootKey::Head).unwrap().unwrap();
        assert_eq!(now, (round.to_le_bytes().to_vec(), v), "round {round}");
    }
}

/// The create of a root that is not there, with one winner. `handle` gives a
/// new handle of one empty store.
pub fn root_create_race(handle: &dyn Fn() -> Handle) {
    let results = race(handle, |i, h| h.1.swap(RootKey::Head, None, &[i as u8]));
    let (winner, v) = one_winner(results, ErrorKind::CasConflict);
    let now = handle().1.get(RootKey::Head).unwrap().unwrap();
    assert_eq!(now, (vec![winner as u8], v));
}

fn retire_then_purge(p: &dyn Packs, r: &dyn Roots) {
    let (a, b) = (id(20, 1, 1), id(20, 2, 1));
    p.write(a, b"a").unwrap();
    p.write(b, b"b").unwrap();
    let l = RetireList::claim(r, 20).unwrap();
    l.retire(&[a, b], 1000).unwrap();
    let grace = Duration::from_millis(500);
    assert_eq!(l.purge(p, 1499, grace).unwrap(), []);
    assert_eq!(of_epoch(p, 20), [a, b]);
    assert_eq!(l.rescue(&[b]).unwrap(), []);
    assert_eq!(l.purge(p, 1500, grace).unwrap(), [a]);
    assert_eq!(of_epoch(p, 20), [b]);
    let newer = RetireList::claim(r, 21).unwrap();
    fails(l.retire(&[b], 1500), ErrorKind::CasConflict);
    assert_eq!(newer.purge(p, 9999, grace).unwrap(), []);
}

/// Writes a pack of `total` bytes in parts and reads it back in windows.
/// `each` is called after each step.
pub fn stream(p: &dyn Packs, total: u64, part: usize, mut each: impl FnMut()) {
    let a = id(30, 1, 0);
    let mut w = p.begin(a).unwrap();
    let steps = |len: usize| {
        (0..total.div_ceil(len as u64)).map(move |i| {
            let off = i * len as u64;
            (off, (total - off).min(len as u64) as usize)
        })
    };
    // No buffer of the test itself grows.
    let mut buf = vec![0; part];
    for (off, len) in steps(part) {
        fill(5, off, &mut buf[..len]);
        p.part(&mut w, &buf[..len]).unwrap();
        each();
    }
    p.finish(&w).unwrap();
    each();
    let (mut buf, mut want) = (vec![0; 1 << 20], vec![0; 1 << 20]);
    for (off, len) in steps(buf.len()) {
        assert_eq!(p.read(a, off, &mut buf[..len]).unwrap(), len);
        fill(5, off, &mut want[..len]);
        assert!(buf[..len] == want[..len], "bytes at {off}");
        each();
    }
    p.remove(&[a]).unwrap();
}

/// A handle of a shared store.
pub type Shared = (Arc<dyn SharedPacks>, Arc<dyn Values>);

/// All tests of a shared store, which must be empty. `handle` gives a new
/// handle of one and the same store.
/// `conditional_delete`: the backend can remove a value of one version.
pub fn shared(handle: &(dyn Fn() -> Shared + Sync), conditional_delete: bool) {
    let (p, v) = handle();
    shared_packs(&*p);
    values(&*v, conditional_delete);
    value_race(handle);
}

fn shared_packs(p: &dyn SharedPacks) {
    let name = |w: u128, num, len: usize| PackName {
        writer: WriterId(w),
        num,
        len: len as u64,
    };
    let all = || {
        let mut out = Vec::new();
        p.each(&mut |l| {
            assert!(l.sure && l.len == l.name.len);
            out.push(l.name);
            Ok(())
        })
        .unwrap();
        out.sort();
        out
    };
    let data = pattern(41, 0, 10_000);
    let a = name(1, 1, data.len());
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    p.write(a, &data).unwrap();
    let mut b = vec![0; 20_000];
    assert_eq!(p.read(a, 0, &mut b).unwrap(), data.len());
    assert_eq!(b[..data.len()], data);
    assert_eq!(p.read(a, 9_990, &mut b).unwrap(), 10);
    assert_eq!(b[..10], data[9_990..]);
    assert_eq!(p.read(a, 10_000, &mut b).unwrap(), 0);
    fails(p.write(name(1, 2, 5), b"four"), ErrorKind::Unsupported);
    fails(p.write(name(1, 2, 0), b""), ErrorKind::Unsupported);
    // More than a page, of more than one writer.
    let mut names: Vec<PackName> = (2..9).map(|n| name(1 + n as u128 % 2, n, 1)).collect();
    for n in &names {
        p.write(*n, b"x").unwrap();
    }
    names.push(a);
    names.sort();
    assert_eq!(all(), names);
    names.push(name(9, 9, 9));
    p.remove(&names).unwrap();
    p.remove(&names).unwrap();
    p.remove(&[]).unwrap();
    assert_eq!(all(), []);
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
}

fn values(v: &dyn Values, conditional_delete: bool) {
    for space in [
        Space::Name,
        Space::Lease,
        Space::Gc,
        Space::Branch,
        Space::Moved,
    ] {
        assert_eq!(v.get(space, "a").unwrap(), None);
        let wrong = Version(b"\"wrong\"".to_vec());
        fails(
            v.swap(space, "a", Some(&wrong), b"x"),
            ErrorKind::CasConflict,
        );
        let v1 = v.swap(space, "a", None, b"one").unwrap();
        assert_eq!(
            v.get(space, "a").unwrap(),
            Some((b"one".to_vec(), v1.clone()))
        );
        fails(v.swap(space, "a", None, b"x"), ErrorKind::CasConflict);
        // The same bytes again are another version.
        let v2 = v.swap(space, "a", Some(&v1), b"one").unwrap();
        assert_ne!(v1, v2);
        fails(v.swap(space, "a", Some(&v1), b"x"), ErrorKind::CasConflict);
        v.swap(space, "a", Some(&v2), b"").unwrap();
        assert_eq!(v.get(space, "a").unwrap().unwrap().0, b"");
        // A removal of an old version changes nothing.
        let now = v.get(space, "a").unwrap().unwrap().1;
        fails(v.remove_if(space, "a", &v1), ErrorKind::CasConflict);
        assert!(v.get(space, "a").unwrap().is_some());
        if !conditional_delete {
            // It says so, and it changes nothing.
            fails(v.remove_if(space, "a", &now), ErrorKind::Unsupported);
            assert!(v.get(space, "a").unwrap().is_some());
            v.remove(space, "a").unwrap();
        } else {
            v.remove_if(space, "a", &now).unwrap();
        }
        assert_eq!(v.get(space, "a").unwrap(), None);
        v.remove_if(space, "a", &now).unwrap();
        v.swap(space, "a", None, b"again").unwrap();
        v.remove(space, "a").unwrap();
        v.remove(space, "a").unwrap();
        assert_eq!(v.get(space, "a").unwrap(), None);
        fails(v.swap(space, "a", Some(&v2), b"x"), ErrorKind::CasConflict);
        let long = vec![0; crate::MAX_ROOT + 1];
        fails(v.swap(space, "a", None, &long), ErrorKind::Unsupported);
        for bad in ["", "A", "a/b", ".."] {
            fails(v.get(space, bad), ErrorKind::Unsupported);
            fails(v.swap(space, bad, None, b""), ErrorKind::Unsupported);
            fails(v.remove(space, bad), ErrorKind::Unsupported);
        }
        // Pages and prefixes.
        let mut keys: Vec<String> = ["a/1", "a/2", "a", "b", "A", "a.x", "\u{fc}"]
            .map(encode)
            .into();
        keys.sort();
        for (n, k) in keys.iter().enumerate() {
            v.swap(space, k, None, &vec![7; n]).unwrap();
        }
        let want: Vec<(String, u64)> = keys.iter().cloned().zip(0..).collect();
        for limit in [1, 2, 3, 7, 100] {
            let mut got: Vec<(String, u64)> = Vec::new();
            loop {
                let after = got.last().map(|l| l.0.clone());
                let page = v.list(space, "", after.as_deref(), limit).unwrap();
                assert!(page.len() <= limit);
                let end = page.len() < limit;
                got.extend(page);
                if end {
                    break;
                }
            }
            assert_eq!(got, want, "{limit}");
        }
        let some = v.list(space, &encode("a/"), None, 9).unwrap();
        assert_eq!(
            some.iter().map(|k| &k.0).collect::<Vec<_>>(),
            ["a%2f1", "a%2f2"]
        );
        for k in &keys {
            v.remove(space, k).unwrap();
        }
        assert!(v.list(space, "", None, 9).unwrap().is_empty());
    }
}

/// Each create and each swap has one winner.
fn value_race(handle: &(dyn Fn() -> Shared + Sync)) {
    let (_, v) = handle();
    for round in 0..ROUNDS {
        let key = format!("race{round}");
        let mut version = None;
        for _ in 0..2 {
            let start = Barrier::new(THREADS);
            let wins: Vec<Result<Version>> = std::thread::scope(|s| {
                let run = |i: usize| {
                    let (start, key, version) = (&start, &key, &version);
                    s.spawn(move || {
                        let (_, v) = handle();
                        start.wait();
                        v.swap(
                            Space::Name,
                            key,
                            Option::<Version>::as_ref(version),
                            &[i as u8],
                        )
                    })
                };
                let threads: Vec<_> = (0..THREADS).map(run).collect();
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            let (winner, now) = one_winner(wins, ErrorKind::CasConflict);
            let got = v.get(Space::Name, &key).unwrap();
            assert_eq!(got, Some((vec![winner as u8], now.clone())));
            version = Some(now);
        }
        v.remove(Space::Name, &key).unwrap();
    }
}

/// All tests of a journal, which must be empty.
pub fn journal(j: &dyn Journal) {
    let all = |from| {
        let mut out = Vec::new();
        j.read(Lsn(from), &mut |l, d| {
            out.push((l, d.to_vec()));
            Ok(true)
        })
        .unwrap();
        out
    };
    assert_eq!(all(0), []);
    let recs: Vec<Vec<u8>> = (0..5).map(|i| pattern(i, 0, i as usize * 50_000)).collect();
    let at: Vec<Lsn> = recs.iter().map(|r| j.append(r).unwrap()).collect();
    assert!(at.is_sorted_by(|a, b| a < b));
    j.sync().unwrap();
    let want: Vec<_> = at.iter().copied().zip(recs).collect();
    assert_eq!(all(0), want);
    assert_eq!(all(at[2].0), want[2..]);
    // The reader can end the read, and it can call the journal.
    let mut n = 0;
    j.read(Lsn(0), &mut |_, _| {
        n += 1;
        j.append(b"during")?;
        Ok(n < 2)
    })
    .unwrap();
    assert_eq!((n, all(0).len()), (2, 7));
    // An error of the reader comes out.
    fails(
        j.read(Lsn(0), &mut |_, _| {
            Err(crate::StoreError::new(ErrorKind::Corrupt, "test"))
        }),
        ErrorKind::Corrupt,
    );
    j.drop_before(at[3]).unwrap();
    j.drop_before(at[1]).unwrap();
    assert_eq!(all(0)[..2], want[3..]);
    // Over the end: no position below it comes again.
    j.drop_before(Lsn(1000)).unwrap();
    assert_eq!(all(0), []);
    assert_eq!(j.append(b"x").unwrap(), Lsn(1000));
}

/// All tests of scratch files.
pub fn scratch(s: &dyn Scratch) {
    let mut b = [0; 4];
    fails(s.read("a", 0, &mut b), ErrorKind::NotFound);
    fails(s.write("a", 0, b"x"), ErrorKind::NotFound);
    s.create("a").unwrap();
    fails(s.create("a"), ErrorKind::AlreadyExists);
    s.write("a", 2, b"cd").unwrap();
    s.write("a", 0, b"ab").unwrap();
    s.read("a", 0, &mut b).unwrap();
    assert_eq!(&b, b"abcd");
    fails(s.read("a", 1, &mut b), ErrorKind::Corrupt);
    s.remove("a").unwrap();
    s.remove("a").unwrap();
    fails(s.read("a", 0, &mut b), ErrorKind::NotFound);
    s.create("a").unwrap();
    fails(s.read("a", 0, &mut b), ErrorKind::Corrupt);
}

/// The resident memory of this process, or its peak on Linux, in bytes.
pub fn resident() -> u64 {
    let kib = if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"));
        line.unwrap().trim().trim_end_matches(" kB").to_string()
    } else {
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    kib.trim().parse::<u64>().unwrap() * 1024
}

/// Streams a pack of `total` bytes and checks that the memory of the process
/// grows by less than `most`. Run it in a process with no other test.
pub fn bounded_memory(p: &dyn Packs, total: u64, part: usize, most: u64) {
    // The first small stream makes the buffers that stay.
    stream(p, 2 * part as u64, part, || ());
    let before = resident();
    let (mut peak, mut n) = (0, 0);
    stream(p, total, part, || {
        n += 1;
        if n % 4 == 0 {
            peak = peak.max(resident());
        }
    });
    let grew = peak.saturating_sub(before);
    println!("bounded memory: {total} bytes in parts of {part}: grew by {grew}");
    assert!(
        grew < most,
        "{grew} bytes of memory for a pack of {total} bytes"
    );
    assert!(
        total > 2 * most,
        "the pack is too small to show a whole copy"
    );
}
