//! The tests that every backend must pass. Each one panics on a wrong result.
//!
//! The tests use pack numbers of their own, so one store can run all of them.

use crate::{
    encode, ErrorKind, Journal, Lsn, PackKey, PackName, Result, Scratch, SharedPacks, SnapName,
    Space, Values, Version, PACK_KEY,
};
use std::sync::{Arc, Barrier};

/// The threads and the rounds of a race.
const THREADS: usize = 8;
const ROUNDS: u64 = 10;

#[track_caller]
fn fails<T>(r: Result<T>, kind: ErrorKind) {
    match r {
        Ok(_) => panic!("{kind:?} is expected, but it worked"),
        Err(e) => assert_eq!(e.kind, kind, "{e}"),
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

/// A key of a test pack: a tag byte, then 32 bytes that depend on `n` and on
/// the bytes. The engine makes the real key (the store hash of the pack); a
/// backend does not look into a key.
pub fn test_key(n: u64, data: &[u8]) -> PackKey {
    let mut key = [0; PACK_KEY];
    key[0] = 1;
    let seed = n.wrapping_mul(0x1_0000_0001) ^ u64::from(crc32c::crc32c(data));
    fill(seed, 0, &mut key[1..]);
    PackKey(key)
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
    let name = |n: u64, data: &[u8]| PackName {
        key: test_key(n, data),
        len: data.len() as u64,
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
    let a = name(1, &data);
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    p.write(a, &data).unwrap();
    let mut b = vec![0; 20_000];
    assert_eq!(p.read(a, 0, &mut b).unwrap(), data.len());
    assert_eq!(b[..data.len()], data);
    assert_eq!(p.read(a, 9_990, &mut b).unwrap(), 10);
    assert_eq!(b[..10], data[9_990..]);
    assert_eq!(p.read(a, 10_000, &mut b).unwrap(), 0);
    // A key is written once: a second write is refused and changes nothing.
    fails(p.write(a, &data), ErrorKind::AlreadyExists);
    fails(p.write(a, &pattern(42, 0, 10_000)), ErrorKind::AlreadyExists);
    assert_eq!(p.read(a, 0, &mut b).unwrap(), data.len());
    assert_eq!(b[..data.len()], data);
    let wrong = |len| PackName {
        key: test_key(2, b"four"),
        len,
    };
    fails(p.write(wrong(5), b"four"), ErrorKind::Unsupported);
    fails(p.write(wrong(0), b""), ErrorKind::Unsupported);
    // More than a page, in more than one `<h2>`.
    let mut names: Vec<PackName> = (2..9).map(|n| name(n, b"x")).collect();
    let mut subs: Vec<String> = names.iter().map(|n| n.key.path()[..2].to_string()).collect();
    subs.dedup();
    assert!(subs.len() > 1);
    for n in &names {
        p.write(*n, b"x").unwrap();
    }
    names.push(a);
    names.sort();
    assert_eq!(all(), names);
    names.push(name(9, b"nine"));
    p.remove(&names).unwrap();
    p.remove(&names).unwrap();
    p.remove(&[]).unwrap();
    assert_eq!(all(), []);
    fails(p.read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
}

/// The snapshot objects of a store that has none (D-02, D-08, D-09): write
/// once from a file, list, read by ranges, remove. `dir` is a folder for the
/// spool files. `stray` puts names of another form in the area of the
/// snapshot objects of this store (a backend that cannot have such names does
/// nothing); the list must skip them.
pub fn snap_objects(p: &dyn SharedPacks, dir: &std::path::Path, stray: &dyn Fn()) {
    let spool = |n: u64, data: &[u8]| {
        let path = dir.join(format!("spool-{n}"));
        std::fs::write(&path, data).unwrap();
        std::fs::File::open(path).unwrap()
    };
    let all = || {
        let mut out = Vec::new();
        p.snap_each(&mut |n| {
            out.push(n);
            Ok(())
        })
        .unwrap();
        out.sort();
        out
    };
    let data = pattern(51, 0, 50_000);
    let a = SnapName {
        key: test_key(100, &data),
        len: data.len() as u64,
    };
    assert_eq!(all(), []);
    fails(p.snap_read(a, 0, &mut [0; 4]), ErrorKind::NotFound);
    p.snap_write(a, &spool(1, &data)).unwrap();
    assert_eq!(all(), [a]);
    // Ranges: the start, the middle, the end, past the end.
    let mut b = vec![0; 1000];
    assert_eq!(p.snap_read(a, 0, &mut b).unwrap(), 1000);
    assert_eq!(b, data[..1000]);
    assert_eq!(p.snap_read(a, 24_500, &mut b).unwrap(), 1000);
    assert_eq!(b, data[24_500..25_500]);
    assert_eq!(p.snap_read(a, 49_990, &mut b).unwrap(), 10);
    assert_eq!(b[..10], data[49_990..]);
    assert_eq!(p.snap_read(a, 50_000, &mut b).unwrap(), 0);
    // A key is written once: a second write is refused and changes nothing.
    fails(p.snap_write(a, &spool(2, &data)), ErrorKind::AlreadyExists);
    let other = pattern(52, 0, 50_000);
    fails(p.snap_write(a, &spool(3, &other)), ErrorKind::AlreadyExists);
    assert_eq!(p.snap_read(a, 0, &mut b).unwrap(), 1000);
    assert_eq!(b, data[..1000]);
    // A length that is not the one of the file, and an empty object.
    let c = SnapName {
        key: test_key(101, b"four"),
        len: 5,
    };
    fails(p.snap_write(c, &spool(4, b"four")), ErrorKind::Unsupported);
    let empty = SnapName { len: 0, ..c };
    fails(p.snap_write(empty, &spool(5, b"")), ErrorKind::Unsupported);
    // Snapshot objects and packs do not share names: a pack of the same key
    // is another thing.
    let pack = PackName {
        key: a.key,
        len: 4,
    };
    p.write(pack, b"pack").unwrap();
    let mut four = [0; 4];
    assert_eq!(p.snap_read(a, 0, &mut four).unwrap(), 4);
    assert_eq!(four, data[..4]);
    let mut packs = Vec::new();
    p.each(&mut |l| {
        packs.push(l.name);
        Ok(())
    })
    .unwrap();
    assert_eq!(packs, [pack]);
    // Names of another form are skipped; more than one `<h2>`.
    stray();
    let mut names = vec![a];
    for n in 102..106 {
        let d = pattern(n, 0, 100 + n as usize);
        let name = SnapName {
            key: test_key(n, &d),
            len: d.len() as u64,
        };
        p.snap_write(name, &spool(n, &d)).unwrap();
        names.push(name);
    }
    let mut subs: Vec<String> = names.iter().map(|n| n.key.path()[..2].to_string()).collect();
    subs.sort();
    subs.dedup();
    assert!(subs.len() > 1);
    names.sort();
    assert_eq!(all(), names);
    names.push(c);
    p.snap_remove(&names).unwrap();
    p.snap_remove(&names).unwrap();
    p.snap_remove(&[]).unwrap();
    assert_eq!(all(), []);
    fails(p.snap_read(a, 0, &mut four), ErrorKind::NotFound);
    assert_eq!(p.read(pack, 0, &mut four).unwrap(), 4);
    assert_eq!(&four, b"pack");
    p.remove(&[pack]).unwrap();
}

fn values(v: &dyn Values, conditional_delete: bool) {
    // The space of the store index is empty on a fresh backend, and a list
    // or a get of it is no error (a directory store has no folder for it
    // until the first key).
    assert_eq!(v.list(Space::Index, "", None, 100).unwrap(), []);
    assert_eq!(v.list(Space::Index, "m-", None, 1).unwrap(), []);
    assert_eq!(v.get(Space::Index, "m-0").unwrap(), None);
    v.remove(Space::Index, "m-0").unwrap();
    // The space of the records of bad copies (#719) is empty on a fresh
    // backend, and a list or a get of it is no error (a directory store has
    // no folder for it until the first key).
    assert_eq!(v.list(Space::BadCopy, "", None, 100).unwrap(), []);
    assert_eq!(v.get(Space::BadCopy, "a").unwrap(), None);
    v.remove(Space::BadCopy, "a").unwrap();
    for space in [
        Space::Name,
        Space::Lease,
        Space::Gc,
        Space::Branch,
        Space::Moved,
        Space::Index,
        Space::BadCopy,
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
