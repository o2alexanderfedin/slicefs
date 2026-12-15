//! `ChunkStore::put_kind` and `publish_tag` (plan 41-14): the kind of an
//! object gives its links, the front checks them with the engine, and the
//! checks of a plain `put` hold for a kind too.

use std::sync::Arc;

use chunk_store::file::{FileWriter, SfmRefs, K_CHUNK, K_SFM};
use chunk_store::{ChunkStore, Error, ObjectId, Options};
use storage::mem_shared::MemShared;
use storage_engine::Refs;

fn front(opts: Options) -> ChunkStore {
    ChunkStore::on_mem(Arc::new(MemShared::new()), opts).unwrap()
}

/// An SFM1 node of level 0 with one entry: the bytes that `sfm_refs` reads.
fn node(chunk: &ObjectId, len: u64) -> Vec<u8> {
    let mut b = b"SFM1".to_vec();
    b.push(0);
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&chunk.0);
    b.extend_from_slice(&len.to_le_bytes());
    b
}

#[test]
fn kind_0_is_a_plain_put_and_needs_no_refs() {
    let none = front(Options { refs: None, ..Options::default() });
    let plain = front(Options::default());
    let a = none.put_kind(K_CHUNK, b"some bytes").unwrap();
    assert_eq!(a, plain.put(b"some bytes").unwrap());
    assert_eq!(none.read(&a).unwrap(), b"some bytes");
    assert_eq!(none.put_counts().puts, 1);
}

#[test]
fn a_kind_other_than_0_needs_the_refs_of_the_front() {
    let none = front(Options { refs: None, ..Options::default() });
    let chunk = none.put(&[1u8; 64]).unwrap();
    let e = none.put_kind(K_SFM, &node(&chunk, 64)).unwrap_err();
    assert!(matches!(&e, Error::Io(io) if io.kind() == std::io::ErrorKind::InvalidInput), "{e:?}");
    // And a file cannot be written: its nodes are of kind 1.
    let mut w = FileWriter::new();
    w.write(&none, &[3u8; 100]).unwrap();
    assert!(w.finish(&none).is_err());
}

#[test]
fn a_link_that_is_not_in_the_store_is_an_error_not_a_dangling_node() {
    let s = front(Options::default());
    let other = front(Options::default()).put(&[2u8; 64]).unwrap();
    // The chunk is in another store only.
    let e = s.put_kind(K_SFM, &node(&other, 64)).unwrap_err();
    assert!(matches!(e, Error::Missing(id) if id == other), "{e:?}");
    // With the chunk there, it works, and the node is counted as a put.
    let chunk = s.put(&[2u8; 64]).unwrap();
    assert_eq!(chunk, other);
    let id = s.put_kind(K_SFM, &node(&chunk, 64)).unwrap();
    assert_eq!(s.put_counts().puts, 2);
    assert!(s.contains(&id));
}

#[test]
fn a_kind_the_refs_do_not_know_is_corrupt_and_stores_nothing() {
    let s = front(Options::default());
    let e = s.put_kind(77, b"x").unwrap_err();
    assert!(matches!(e, Error::Corrupt(_)), "{e:?}");
    assert_eq!(s.put_counts().puts, 0);
    assert!(matches!(SfmRefs.refs(77, b"x"), Err(storage_engine::Error::Corrupt(_))));
}

#[test]
fn bytes_that_are_no_node_are_corrupt_under_kind_1() {
    let s = front(Options::default());
    for bytes in [&b""[..], b"SFM1", b"SFM1\x00\xff\xff\xff\xff", &[0u8; 40]] {
        assert!(matches!(s.put_kind(K_SFM, bytes), Err(Error::Corrupt(_))), "{bytes:?}");
        assert!(chunk_store::file::sfm_refs(bytes).is_err());
    }
}

#[test]
fn put_kind_has_the_checks_of_put() {
    let s = front(Options::default());
    let too_long = vec![0u8; s.tuning().max_object + 1];
    assert!(matches!(s.put_kind(K_SFM, &too_long), Err(Error::TooLarge(_))));
    let chunk = s.put(&[4u8; 64]).unwrap();
    let ro = ChunkStore::new(
        {
            // A read-only front over a store that has the chunk.
            let mem = Arc::new(MemShared::new());
            let w = ChunkStore::on_mem(mem.clone(), Options::default()).unwrap();
            w.put(&[4u8; 64]).unwrap();
            w.close().unwrap();
            let scratch = std::env::temp_dir().join(format!("put-kind-ro-{}", std::process::id()));
            storage_engine::Store::new(mem.clone(), mem, scratch)
        },
        Options { read_only: true, ..Options::default() },
    )
    .unwrap();
    assert!(ro.put_kind(K_SFM, &node(&chunk, 64)).is_err(), "a read-only front writes no node");
    assert!(ro.publish_tag("t", chunk, K_CHUNK).is_err(), "a read-only front publishes no tag");
    s.close().unwrap();
    assert!(s.put_kind(K_SFM, &node(&chunk, 64)).is_err(), "a closed front writes no node");
    assert!(s.publish_tag("t", chunk, K_CHUNK).is_err(), "a closed front publishes no tag");
}

#[test]
fn a_tag_is_made_one_time() {
    let s = front(Options::default());
    let chunk = s.put(&[9u8; 64]).unwrap();
    s.publish_tag("t", chunk, K_CHUNK).unwrap();
    assert!(s.publish_tag("t", chunk, K_CHUNK).is_err(), "the name is taken, also by the same root");
    let other = s.put(&[8u8; 64]).unwrap();
    assert!(s.publish_tag("t", other, K_CHUNK).is_err(), "the name is taken by another root too");
}

/// The cost of a typed node write over a plain `put` of the same bytes: one
/// parse of the node and one lookup per link. Run by hand in Docker, release:
/// `cargo test --release -p chunk-store --test put_kind_tests -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement: run by hand in release"]
fn the_cost_of_a_node_write_over_a_plain_put() {
    use std::time::Instant;
    for entries in [64usize, 512, 4096] {
        let s = front(Options { compression: chunk_store::Compression::Zstd(0), ..Options::default() });
        let chunks: Vec<ObjectId> = (0..entries).map(|i| s.put(&(i as u64).to_le_bytes().repeat(8)).unwrap()).collect();
        let mut bytes = b"SFM1".to_vec();
        bytes.push(0);
        bytes.extend_from_slice(&(entries as u32).to_le_bytes());
        for c in &chunks {
            bytes.extend_from_slice(&c.0);
            bytes.extend_from_slice(&64u64.to_le_bytes());
        }
        let rounds = 2_000usize;
        let (mut plain, mut typed) = (0u128, 0u128);
        for r in 0..rounds {
            // A different node each time, so no put is a hit: the last byte of
            // the first length changes the bytes, not the links.
            let mut b = bytes.clone();
            b[9 + 33..9 + 41].copy_from_slice(&(r as u64 + 1).to_le_bytes());
            let t = Instant::now();
            s.put(&b).unwrap();
            plain += t.elapsed().as_nanos();
            b[9 + 33..9 + 41].copy_from_slice(&(r as u64 + 1_000_000).to_le_bytes());
            let t = Instant::now();
            s.put_kind(K_SFM, &b).unwrap();
            typed += t.elapsed().as_nanos();
        }
        eprintln!(
            "COST entries={entries} plain={}ns typed={}ns extra={}ns per node, {}ns per entry",
            plain / rounds as u128,
            typed / rounds as u128,
            (typed.saturating_sub(plain)) / rounds as u128,
            (typed.saturating_sub(plain)) / (rounds * entries) as u128
        );
    }
}
