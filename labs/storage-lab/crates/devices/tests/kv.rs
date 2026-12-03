//! The limits of the stock key-value store.

use lab_devices::{KV_INFO, KvLowerMock};
use lab_facade::*;
use std::collections::BTreeSet;

fn kv() -> KvLowerMock {
    KvLowerMock::new(KV_INFO, 1)
}

fn kind<T>(r: Result<T>) -> ErrorKind {
    r.err().expect("an error").kind
}

fn value(kv: &KvLowerMock, key: &[u8]) -> Option<Vec<u8>> {
    let mut buf = [0; 64];
    match kv.retrieve(key, &mut buf) {
        Ok(n) => Some(buf[..n as usize].to_vec()),
        Err(e) if e.kind == ErrorKind::NotFound => None,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_key_over_16_bytes_is_unsupported() {
    let kv = kv();
    assert_eq!(kv.info().max_key_bytes, 16);
    kv.store(&[1; 16], b"v", KvCond::Always).unwrap();
    for bad in [&[1; 17][..], &ObjId::of(b"v").0, &[]] {
        let unsupported = |k| assert_eq!(k, ErrorKind::Unsupported);
        unsupported(kind(kv.store(bad, b"v", KvCond::Always)));
        unsupported(kind(kv.retrieve(bad, &mut [])));
        unsupported(kind(kv.exist(bad)));
        unsupported(kind(kv.delete(bad)));
        unsupported(kind(kv.list(Some(bad), 1)));
    }
    assert_eq!(kv.list(None, 10).unwrap(), [vec![1; 16]]);
}

#[test]
fn a_value_over_the_limit_is_unsupported_and_changes_nothing() {
    let kv = kv();
    let big = vec![7; (2 << 20) + 1];
    kv.store(b"k", &big[1..], KvCond::Always).unwrap();
    let e = kv.store(b"k", &big, KvCond::Always);
    assert_eq!(kind(e), ErrorKind::Unsupported);
    assert_eq!(kv.retrieve(b"k", &mut []).unwrap(), 2 << 20);
    assert_eq!(
        kind(kv.store(b"new", &big, KvCond::Always)),
        ErrorKind::Unsupported
    );
    assert!(!kv.exist(b"new").unwrap());
}

#[test]
fn the_conditions_hold_or_change_nothing() {
    let kv = kv();
    let e = kv.store(b"k", b"1", KvCond::IfExists);
    assert_eq!(kind(e), ErrorKind::NotFound);
    assert!(!kv.exist(b"k").unwrap());
    kv.store(b"k", b"1", KvCond::IfAbsent).unwrap();
    let e = kv.store(b"k", b"2", KvCond::IfAbsent);
    assert_eq!(kind(e), ErrorKind::AlreadyExists);
    assert_eq!(value(&kv, b"k").unwrap(), b"1");
    kv.store(b"k", b"3", KvCond::IfExists).unwrap();
    assert_eq!(value(&kv, b"k").unwrap(), b"3");
    kv.delete(b"k").unwrap();
    assert_eq!(kind(kv.delete(b"k")), ErrorKind::NotFound);
    assert_eq!(kind(kv.retrieve(b"k", &mut [])), ErrorKind::NotFound);
    kv.store(b"k", b"4", KvCond::IfAbsent).unwrap();
}

#[test]
fn retrieve_fills_a_prefix_and_gives_the_full_length() {
    let kv = kv();
    kv.store(b"k", b"abcdef", KvCond::Always).unwrap();
    let mut buf = [b'-'; 4];
    assert_eq!(kv.retrieve(b"k", &mut buf).unwrap(), 6);
    assert_eq!(&buf, b"abcd");
    let mut buf = [b'-'; 8];
    assert_eq!(kv.retrieve(b"k", &mut buf).unwrap(), 6);
    assert_eq!(&buf, b"abcdef--");
    kv.store(b"empty", b"", KvCond::Always).unwrap();
    assert_eq!(kv.retrieve(b"empty", &mut buf).unwrap(), 0);
}

#[test]
fn a_new_key_over_the_most_keys_gives_no_space() {
    let mut info = KV_INFO;
    info.max_keys = 2;
    let kv = KvLowerMock::new(info, 1);
    kv.store(b"a", b"1", KvCond::Always).unwrap();
    kv.store(b"b", b"1", KvCond::Always).unwrap();
    let e = kv.store(b"c", b"1", KvCond::Always);
    assert_eq!(kind(e), ErrorKind::NoSpace);
    kv.store(b"b", b"2", KvCond::Always).unwrap();
    kv.delete(b"a").unwrap();
    kv.store(b"c", b"1", KvCond::Always).unwrap();
}

fn filled() -> KvLowerMock {
    let kv = kv();
    for i in 0..20u8 {
        kv.store(&[i], b"v", KvCond::Always).unwrap();
    }
    kv
}

#[test]
fn the_list_order_changes_after_each_change_and_only_then() {
    let kv = filled();
    let list = || kv.list(None, usize::MAX).unwrap();
    let before = list();
    let keys: BTreeSet<_> = before.iter().collect();
    assert_eq!(keys.len(), 20);
    assert!(!before.is_sorted(), "it is not the order of the keys");
    // No change: reads, and stores that do not hold.
    kv.retrieve(&[1], &mut []).unwrap();
    let _ = kv.store(&[1], b"w", KvCond::IfAbsent);
    let _ = kv.delete(&[99]);
    kv.flush().unwrap();
    assert_eq!(list(), before);
    // The same key again.
    kv.store(&[1], b"v", KvCond::Always).unwrap();
    let after_store = list();
    assert_ne!(after_store, before);
    kv.delete(&[19]).unwrap();
    let after_delete = list();
    let mut rest = after_store.clone();
    rest.retain(|k| *k != [19]);
    assert_eq!(after_delete.len(), 19);
    assert_ne!(after_delete, rest);
}

#[test]
fn pages_give_each_key_when_nothing_changes() {
    let kv = filled();
    let all = kv.list(None, usize::MAX).unwrap();
    assert!(kv.list(None, 0).unwrap().is_empty());
    let mut got = kv.list(None, 6).unwrap();
    loop {
        // The start key comes again.
        let start = got.pop().unwrap();
        let page = kv.list(Some(&start), 6).unwrap();
        assert_eq!(page[0], start);
        let end = page.len() < 6;
        got.extend(page);
        if end {
            break;
        }
    }
    assert_eq!(got, all);
    // A start key that does not exist gives some end part of the order.
    let part = kv.list(Some(b"not there"), usize::MAX).unwrap();
    assert!(all.ends_with(&part));
}

#[test]
fn pages_can_skip_or_repeat_keys_when_something_changes() {
    let (mut skips, mut repeats) = (0, 0);
    for seed in 0..20 {
        let kv = KvLowerMock::new(KV_INFO, seed);
        for i in 0..20u8 {
            kv.store(&[i], b"v", KvCond::Always).unwrap();
        }
        let first = kv.list(None, 10).unwrap();
        kv.store(&[0], b"w", KvCond::Always).unwrap();
        let second = kv.list(first.last().map(|k| &k[..]), usize::MAX).unwrap();
        let keys: BTreeSet<_> = first.iter().chain(&second).collect();
        skips += usize::from(keys.len() < 20);
        repeats += usize::from(second[1..].iter().any(|k| first.contains(k)));
    }
    assert!(skips > 0 && repeats > 0, "{skips} and {repeats}");
}

#[test]
fn a_change_with_no_flush_is_gone_after_power_loss() {
    let kv = kv();
    kv.store(b"kept", b"1", KvCond::Always).unwrap();
    kv.store(b"removed", b"1", KvCond::Always).unwrap();
    kv.flush().unwrap();
    kv.store(b"kept", b"2", KvCond::Always).unwrap();
    kv.store(b"kept", b"3", KvCond::Always).unwrap();
    kv.delete(b"removed").unwrap();
    kv.store(b"new", b"1", KvCond::Always).unwrap();
    kv.power_loss();
    assert_eq!(value(&kv, b"kept").unwrap(), b"1");
    assert_eq!(value(&kv, b"removed").unwrap(), b"1");
    assert_eq!(value(&kv, b"new"), None);
    // The next flush and power loss start from there.
    kv.store(b"new", b"2", KvCond::IfAbsent).unwrap();
    kv.flush().unwrap();
    kv.power_loss();
    assert_eq!(value(&kv, b"new").unwrap(), b"2");
}
