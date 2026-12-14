//! The memory of a long manifest list is bounded (INT-07, plan 41-15).
//!
//! This test is the only one of its file: on Linux it reads the peak of
//! the memory of the process (`VmHWM`), so another test in the same process
//! would raise the peak before the measure. Run it on Linux (Docker): on other
//! systems it checks the count and the order only.

use std::sync::Arc;

use chunk_store::{ChunkStore, ObjectId, Options};
use metadata::kinds::K_MANIFEST_PAGE;
use metadata::manifest_pages::{for_each_page_key, PageWriter};
use metadata::refs::SliceRefs;
use slicefs_traits::key::ObjectKey;
use storage_engine::Refs;
use tempfile::TempDir;

/// The resident memory of this process in bytes: on Linux its peak, else its
/// size now.
fn resident() -> u64 {
    let kib = if cfg!(target_os = "linux") {
        let text = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"));
        line.unwrap().trim().trim_end_matches(" kB").to_string()
    } else {
        let pid = std::process::id().to_string();
        let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    kib.trim().parse::<u64>().unwrap() * 1024
}

/// `SliceRefs`, but a page has no links: the keys of this test name no
/// object, and the engine would pin (look up) each one. A million lookups of
/// real objects would test the index, not the pages.
struct NoPageLinks;

impl Refs for NoPageLinks {
    fn refs(&self, kind: u8, data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
        if kind == K_MANIFEST_PAGE {
            // The page must still parse.
            SliceRefs.refs(kind, data)?;
            return Ok(Vec::new());
        }
        SliceRefs.refs(kind, data)
    }
}

/// The key number `i`: distinct, and not in order.
fn key(tag: u8, i: u64) -> ObjectKey {
    let mut digest = [0u8; 32];
    let mut x = i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for chunk in digest.chunks_mut(8) {
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        chunk.copy_from_slice(&x.to_le_bytes());
    }
    digest[..8].copy_from_slice(&i.to_le_bytes());
    ObjectKey::new(tag, digest)
}

#[test]
fn a_manifest_of_a_million_keys_streams_in_bounded_memory() {
    const KEYS: u64 = 1_000_000;
    // The list (33 MB) is over four times the bound, so a whole copy shows.
    const MOST: u64 = 8 << 20;
    let dir = TempDir::new().unwrap();
    let opts = Options { refs: Some(Arc::new(NoPageLinks)), ..Options::default() };
    // A small pack: the open pack of the engine is RAM that is held for the
    // time of the writes, and the default of 32 MiB is the size of the list.
    let cs = ChunkStore::open_tuned(dir.path(), opts, |t| t.pack_bytes = 2 << 20).unwrap();
    let tag = cs.hasher().tag();

    // The first small list makes the buffers that stay.
    let mut warm = PageWriter::new(&cs);
    for i in 0..20_000 {
        warm.push(key(tag, i)).unwrap();
    }
    warm.finish().unwrap();
    let before = resident();

    let mut peak = before;
    let mut w = PageWriter::new(&cs);
    for i in 0..KEYS {
        w.push(key(tag, i)).unwrap();
        if i % 20_000 == 0 {
            peak = peak.max(resident());
        }
    }
    let root = w.finish().unwrap();
    cs.sync().unwrap();

    let mut next = 0u64;
    for_each_page_key(&cs, &root, &mut |k| {
        assert_eq!(k, key(tag, next), "key {next} is in its place");
        next += 1;
        if next.is_multiple_of(20_000) {
            peak = peak.max(resident());
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(next, KEYS, "every key is read back");

    let grew = peak.saturating_sub(before);
    println!("MANIFESTPAGES keys={KEYS} grew_bytes={grew}");
    if cfg!(target_os = "linux") {
        assert!(grew < MOST, "the memory grew by {grew} bytes for a list of {} bytes of keys", KEYS * 33);
    }
}
