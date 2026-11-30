//! RefPut / RefDel records and the strict replay of `scan_store` (REG-02).
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::segment::{
    frame_record, scan_store, SegmentEntry, SegmentError, SegmentReader, SegmentWriter, RootState,
    SEGMENT_MAGIC, SEGMENT_VERSION,
};
use slicefs_traits::key::ObjectKey;
use tempfile::TempDir;

fn id(n: u8) -> RefId {
    RefId::new_v7(1_000 + n as u64, [n; 10])
}

fn entry(n: u8) -> RefEntry {
    let mut props = BTreeMap::new();
    props.insert("name".to_owned(), format!("ref-{n}"));
    RefEntry {
        id: id(n),
        kind: RefKind::Branch,
        target: ObjectKey::example(n as u32),
        created_at: n as u64,
        parent: None,
        props,
    }
}

fn registry(ns: &[u8]) -> Registry {
    let mut r = Registry::new();
    for &n in ns {
        r.apply_put(entry(n));
    }
    r
}

fn root(ns: &[u8]) -> SegmentEntry {
    let state = RootState {
        owner: RefId::NIL,
        commit: ObjectKey::example(100),
        root: ObjectKey::example(101),
        registry: registry(ns).encode_checkpoint(),
    };
    SegmentEntry::RootUpdate(state)
}

fn put(n: u8) -> SegmentEntry {
    SegmentEntry::RefPut(entry(n).encode())
}

fn del(n: u8) -> SegmentEntry {
    SegmentEntry::RefDel(id(n))
}

fn op(b: u8) -> SegmentEntry {
    SegmentEntry::Op { bytes: vec![b; 5] }
}

fn seg_path(dir: &Path, n: u64) -> std::path::PathBuf {
    dir.join(format!("segment-{n:06}.seg"))
}

fn write_seg(dir: &Path, n: u64, entries: &[SegmentEntry]) {
    let mut w = SegmentWriter::new(&seg_path(dir, n), n).unwrap();
    for e in entries {
        w.write_entry(e).unwrap();
    }
    w.sync().unwrap();
}

/// A segment of raw frames (type, payload), so a test can write what a
/// writer never would.
fn write_raw(dir: &Path, n: u64, frames: &[(u8, Vec<u8>)]) {
    let mut f = std::fs::File::create(seg_path(dir, n)).unwrap();
    f.write_all(&SEGMENT_MAGIC).unwrap();
    f.write_all(&SEGMENT_VERSION.to_le_bytes()).unwrap();
    f.write_all(&n.to_le_bytes()).unwrap();
    for (seq, (t, payload)) in frames.iter().enumerate() {
        f.write_all(&frame_record(*t, seq as u64, payload)).unwrap();
    }
}

fn root_bytes(ns: &[u8]) -> Vec<u8> {
    root(ns).payload_bytes()
}

#[test]
fn ref_records_replay_in_file_order() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), put(2), del(1)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[2]));
    assert!(st.head.is_some());
}

#[test]
fn the_last_record_for_an_id_wins() {
    let d = TempDir::new().unwrap();
    let mut second = entry(2);
    second.created_at = 99;
    write_seg(
        d.path(),
        1,
        &[root(&[]), put(2), SegmentEntry::RefPut(second.encode())],
    );
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry.get(&id(2)).unwrap().created_at, 99);
    assert_eq!(st.registry.len(), 1);
}

#[test]
fn a_later_checkpoint_replaces_the_registry() {
    // Segment 1 deletes A after its checkpoint; segment 3 checkpoints {A}.
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), del(1)]);
    write_seg(d.path(), 3, &[root(&[1])]);
    assert_eq!(scan_store(d.path()).unwrap().registry, registry(&[1]));
}

#[test]
fn a_ref_put_after_a_broken_cut_still_applies() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), op(1)]);
    // The cut says segment 1 had 99 records: the link is broken.
    write_seg(d.path(), 2, &[SegmentEntry::Cut { prev_id: 1, records: 99 }, op(2), put(2)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[1, 2]));
    assert_eq!(st.log.len(), 1, "only the op of segment 1 is replayed, not the one after the broken link");
}

#[test]
fn ref_records_are_not_operation_records() {
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[]), op(1), put(1), op(2), del(1), put(3)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.log.len(), 2);
    let ops: Vec<Vec<u8>> = st.log.records().collect::<Result<_, _>>().unwrap();
    assert_eq!(ops, vec![vec![1u8; 5], vec![2u8; 5]]);
    assert_eq!(st.registry, registry(&[3]));
}

#[test]
fn a_record_that_does_not_decode_is_a_hard_error() {
    let mut bad_kind = entry(1).encode();
    bad_kind[16] = 9; // the kind byte follows the 16-byte id
    let cases: Vec<(&str, u8, Vec<u8>)> = vec![
        ("unknown type", 0x07, vec![1, 2, 3]),
        ("legacy type 0x01", 0x01, vec![1, 2, 3]),
        ("RefPut with a bad kind", 0x05, bad_kind),
        ("RefPut that is empty", 0x05, vec![]),
        ("RefDel of 15 bytes", 0x06, vec![7; 15]),
        ("RefDel of 17 bytes", 0x06, vec![7; 17]),
        ("RootUpdate of 10 bytes", 0x02, vec![0; 10]),
        ("Cut of 15 bytes", 0x04, vec![0; 15]),
    ];
    for (what, t, payload) in cases {
        let d = TempDir::new().unwrap();
        // The bad record is record number 1, after a good root.
        write_raw(d.path(), 4, &[(0x02, root_bytes(&[])), (t, payload)]);
        let err = scan_store(d.path()).expect_err(what);
        let SegmentError::Corrupt(msg) = &err else { panic!("{what}: {err:?}") };
        assert!(msg.contains("segment-000004.seg"), "{what}: {msg}");
        assert!(msg.contains("record 1"), "{what}: {msg}");
    }
}

#[test]
fn the_reader_yields_bad_and_goes_on() {
    let d = TempDir::new().unwrap();
    write_raw(d.path(), 1, &[(0xFE, vec![1]), (0x02, root_bytes(&[]))]);
    let got: Vec<SegmentEntry> = SegmentReader::open(&seg_path(d.path(), 1)).unwrap().collect();
    assert_eq!(got.len(), 2);
    assert!(matches!(&got[0], SegmentEntry::Bad { record_type: 0xFE, .. }));
    assert!(matches!(&got[1], SegmentEntry::RootUpdate(_)));
}

#[test]
fn a_writer_refuses_a_bad_entry() {
    let d = TempDir::new().unwrap();
    let mut w = SegmentWriter::new(&seg_path(d.path(), 1), 1).unwrap();
    let e = w.write_entry(&SegmentEntry::Bad { record_type: 7, reason: "x".into() }).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(w.records(), 0);
}

#[test]
fn a_torn_last_record_gives_the_previous_state() {
    // [root {1}, put 2] then a last record at every cut length. The state is
    // that before the last record, whatever the cut, never an error.
    let last_kinds: Vec<(&str, SegmentEntry, Registry, Registry)> = vec![
        ("RefPut", put(3), registry(&[1, 2]), registry(&[1, 2, 3])),
        ("RefDel", del(1), registry(&[1, 2]), registry(&[2])),
        ("RootUpdate", root(&[5]), registry(&[1, 2]), registry(&[5])),
    ];
    for (what, last, before, after) in last_kinds {
        let d = TempDir::new().unwrap();
        write_seg(d.path(), 1, &[root(&[1]), put(2)]);
        let path = seg_path(d.path(), 1);
        let whole = std::fs::metadata(&path).unwrap().len();
        let first_head = scan_store(d.path()).unwrap().head;
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(&frame_record(last.record_type() as u8, 2, &last.payload_bytes())).unwrap();
        }
        let full = std::fs::metadata(&path).unwrap().len();
        let bytes = std::fs::read(&path).unwrap();
        for len in whole..full {
            std::fs::write(&path, &bytes[..len as usize]).unwrap();
            let st = scan_store(d.path()).unwrap_or_else(|e| panic!("{what} cut at {len}: {e}"));
            assert_eq!(st.registry, before, "{what} cut at {len}");
            assert_eq!(st.head, first_head, "{what} cut at {len}");
        }
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(scan_store(d.path()).unwrap().registry, after, "{what} whole");
    }
}

#[test]
fn a_crash_window_gives_the_later_checkpoint_and_its_ref_records() {
    // A commit synced its root segment (2), but segment 1 was not removed.
    let d = TempDir::new().unwrap();
    write_seg(d.path(), 1, &[root(&[1]), put(9)]);
    write_seg(d.path(), 2, &[root(&[2]), put(3)]);
    let st = scan_store(d.path()).unwrap();
    assert_eq!(st.registry, registry(&[2, 3]));
}
