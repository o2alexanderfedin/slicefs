/// Tests for the segment file format: writer, reader, crash-tolerance.
use metadata::registry::RefId;
use metadata::segment::RootState;
use metadata::segment::{
    SegmentEntry, SegmentReader, SegmentWriter, SEGMENT_MAGIC, SEGMENT_VERSION,
};
use slicefs_traits::key::ObjectKey;
use tempfile::TempDir;

fn make_key(v: u32) -> ObjectKey {
    ObjectKey::example(v)
}

/// Write 3 RootUpdate records and read them back — all 3 must match.
#[test]
fn test_round_trip_root_update_entries() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg0.seg");

    let entries = vec![
        SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(108), make_key(1))),
        SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(109), make_key(2))),
        SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(110), make_key(3))),
    ];

    {
        let mut writer = SegmentWriter::new(&path, 0).unwrap();
        for e in &entries {
            writer.write_entry(e).unwrap();
        }
        writer.close().unwrap();
    }

    let reader = SegmentReader::open(&path).unwrap();
    let read_back: Vec<SegmentEntry> = reader.collect();

    assert_eq!(read_back.len(), 3);
    for (expected, actual) in entries.iter().zip(read_back.iter()) {
        match (expected, actual) {
            (
                SegmentEntry::RootUpdate(RootState { root: r1, .. }),
                SegmentEntry::RootUpdate(RootState { root: r2, .. }),
            ) => {
                assert_eq!(r1, r2);
            }
            _ => panic!("entry type mismatch"),
        }
    }
}

/// Write a RootUpdate record and read it back — digest must match.
#[test]
fn test_round_trip_root_update() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg1.seg");
    let root = make_key(99);

    {
        let mut writer = SegmentWriter::new(&path, 1).unwrap();
        writer.write_entry(&SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(113), root))).unwrap();
        writer.close().unwrap();
    }

    let reader = SegmentReader::open(&path).unwrap();
    let entries: Vec<SegmentEntry> = reader.collect();

    assert_eq!(entries.len(), 1);
    match &entries[0] {
        SegmentEntry::RootUpdate(RootState { root: r, .. }) => assert_eq!(r, &root),
        _ => panic!("expected RootUpdate"),
    }
}

/// Truncate the segment file mid-record — reader returns only complete records (no error).
#[test]
fn test_truncated_record_is_skipped() {
    use std::io::Write;

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg2.seg");

    {
        let mut writer = SegmentWriter::new(&path, 2).unwrap();
        writer.write_entry(&SegmentEntry::RootUpdate(RootState::empty_registry(RefId::NIL, ObjectKey::example(114), make_key(1)))).unwrap();
        // Intentionally do NOT call close() — just drop; no EOF marker
    }

    // Append partial record header to simulate truncation
    {
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        // Write partial record: type=RootUpdate(0x02), partial len bytes
        file.write_all(&[0x02, 0x1C, 0x00, 0x00]).unwrap(); // type + partial len
    }

    let reader = SegmentReader::open(&path).unwrap();
    let entries: Vec<SegmentEntry> = reader.collect();

    // Only the complete first entry should be returned
    assert_eq!(entries.len(), 1);
}

/// A record with an unknown type (good CRC and sequence) is returned as
/// `Bad`, not skipped; the records after it are still read.
#[test]
fn test_unknown_record_type_is_bad() {
    use std::io::Write;
    use metadata::segment::frame_record;

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg3.seg");
    {
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(&SEGMENT_MAGIC).unwrap();
        file.write_all(&SEGMENT_VERSION.to_le_bytes()).unwrap();
        file.write_all(&42u64.to_le_bytes()).unwrap();
        file.write_all(&frame_record(0xFE, 0, &[0xAA, 0xBB, 0xCC, 0xDD])).unwrap();
        let root = make_key(7);
        let payload = RootState::empty_registry(RefId::NIL, ObjectKey::example(1), root).encode();
        file.write_all(&frame_record(0x02, 1, &payload)).unwrap();
    }

    let entries: Vec<SegmentEntry> = SegmentReader::open(&path).unwrap().collect();
    assert_eq!(entries.len(), 2, "the unknown type is a Bad entry, then the valid entry");
    assert!(matches!(&entries[0], SegmentEntry::Bad { record_type: 0xFE, .. }));
    match &entries[1] {
        SegmentEntry::RootUpdate(RootState { root, .. }) => assert_eq!(root, &make_key(7)),
        _ => panic!("expected RootUpdate"),
    }
}

/// Empty segment (header only) returns zero entries.
#[test]
fn test_empty_segment_returns_zero_entries() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg4.seg");

    {
        let writer = SegmentWriter::new(&path, 4).unwrap();
        writer.close().unwrap();
    }

    let reader = SegmentReader::open(&path).unwrap();
    let entries: Vec<SegmentEntry> = reader.collect();
    assert_eq!(entries.len(), 0);
}

/// Segment header has correct magic bytes [0x53, 0x4C, 0x53, 0x47] and version 1.
#[test]
fn test_segment_header_magic_and_version() {
    use std::io::Read;

    let dir = TempDir::new().unwrap();
    let path = dir.path().join("seg5.seg");

    {
        let writer = SegmentWriter::new(&path, 5).unwrap();
        writer.close().unwrap();
    }

    let mut file = std::fs::File::open(&path).unwrap();
    let mut magic = [0u8; 4];
    let mut version_bytes = [0u8; 4];
    file.read_exact(&mut magic).unwrap();
    file.read_exact(&mut version_bytes).unwrap();

    assert_eq!(&magic, &[0x53, 0x4C, 0x53, 0x47], "magic bytes must be SLSG");
    assert_eq!(
        u32::from_le_bytes(version_bytes),
        3,
        "version must be 3 (tagged 33-byte keys)"
    );
    assert_eq!(&magic, &SEGMENT_MAGIC);
    assert_eq!(u32::from_le_bytes(version_bytes), SEGMENT_VERSION);
}
