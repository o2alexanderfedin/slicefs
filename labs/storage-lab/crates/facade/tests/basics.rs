//! The small parts of the facade.

use lab_facade::*;

#[test]
fn an_id_is_the_tag_and_the_blake3_digest() {
    let id = ObjId::of(b"");
    assert_eq!(id.0[0], 0x1e);
    assert_eq!(
        id.to_string(),
        "1eaf1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
}

#[test]
fn an_op_set_has_one_bit_per_op() {
    let mut s = OpSet::default();
    for op in Op::ALL {
        assert!(!s.has(op));
        s = s.with(op);
        assert!(s.has(op));
    }
    assert!(s.iter().eq(Op::ALL));
    let one = OpSet::default().with(Op::Exists);
    assert!(one.iter().eq([Op::Exists]));
}

#[test]
fn a_seeded_source_gives_the_same_bytes_in_any_cut() {
    let mut src = SeededSource::new(7, 1000);
    let mut whole = vec![0; 1000];
    src.read_at(0, &mut whole).unwrap();
    for (off, len) in [(0, 1), (3, 17), (7, 993), (999, 1), (1000, 0)] {
        let mut part = vec![0; len];
        src.read_at(off as u64, &mut part).unwrap();
        assert_eq!(part, whole[off..off + len]);
    }
    let e = src.read_at(999, &mut [0; 2]).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Io);
    let mut other = vec![0; 1000];
    SeededSource::new(8, 1000).read_at(0, &mut other).unwrap();
    assert_ne!(whole, other);
}

#[test]
fn the_generator_repeats_and_stays_below_its_bound() {
    let (mut a, mut b) = (Rng::new(0), Rng::new(0));
    for _ in 0..1000 {
        assert_eq!(a.next_u64(), b.next_u64());
        assert!(a.below(7) < 7 && b.below(7) < 7);
    }
    assert_eq!(a.below(0), 0);
    let mut buf = [0; 13];
    a.fill(&mut buf);
    assert_ne!(buf, [0; 13]);
}

#[test]
fn debug_output_of_a_target_hides_the_keys() {
    let t = S3Target {
        endpoint: "http://host".into(),
        bucket: "b".into(),
        prefix: "p".into(),
        region: "r".into(),
        access_key: "hidden-a".into(),
        secret_key: "hidden-s".into(),
        latency: None,
    };
    assert!(!format!("{t:?}").contains("hidden"));
}

#[test]
fn the_meter_adds_and_keeps_the_highest() {
    let m = Meter::default();
    m.add(names::SYNCS, 2);
    m.add(names::SYNCS, 3);
    m.max(names::MAX_CALL_BYTES, 9);
    m.max(names::MAX_CALL_BYTES, 4);
    let s = m.snapshot();
    assert_eq!((s[names::SYNCS], s[names::MAX_CALL_BYTES]), (5, 9));
}
