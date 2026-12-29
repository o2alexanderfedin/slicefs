use chunk_store::{ChunkStore, ObjectId, Options, ID_LEN};
use metadata::{kinds::*, refs::SliceRefs};
use slicefs_traits::key::ObjectKey;
use storage_engine::{CollectOptions, Refs, Store};
use storage::mem_shared::MemShared;
use std::{hint::black_box, sync::Arc};
#[path = "issue876_measure.rs"]
mod measure;

fn stream(kind: u8, bytes: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> storage_engine::Result<()>) -> storage_engine::Result<()> {
    // The A/B script selects the baseline's existing owned interface.
    SliceRefs.visit_refs(kind, bytes, visit)
}

fn sfm(ids: &[ObjectId]) -> Vec<u8> {
    let mut bytes = b"SFM1".to_vec();
    bytes.push(0);
    bytes.extend_from_slice(&(ids.len() as u32).to_le_bytes());
    for id in ids {
        bytes.extend_from_slice(&id.0);
        bytes.extend_from_slice(&64u64.to_le_bytes());
    }
    bytes
}

fn id(n: usize) -> ObjectId {
    let mut b = [0; ID_LEN];
    b[0] = 0x12;
    b[1..9].copy_from_slice(&(n as u64).to_le_bytes());
    ObjectId(b)
}

fn leaf(n: usize, xattr: bool) -> Vec<u8> {
    let mut bytes = prolly::NODE_MAGIC.to_vec();
    bytes.extend_from_slice(&[prolly::RULE_VERSION, 0]);
    bytes.extend_from_slice(&(n as u32).to_le_bytes());
    for i in 0..n {
        let mut key = (i as u64).to_be_bytes().to_vec();
        if xattr { key.push(b'x'); }
        let mut value = id(i).0.to_vec();
        if xattr { value.insert(0, metadata::xattr::TAG_SPILLED); }
        bytes.extend_from_slice(&(key.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&(value.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&key);
        bytes.extend_from_slice(&value);
    }
    bytes
}

#[test]
fn issue876_refs() {
    for n in [16usize, 512, 4096] {
        let ids: Vec<_> = (0..n).map(id).collect();
        let mut cases = vec![(K_SFM, sfm(&ids), n, "sfm")];
        if n <= metadata::manifest_pages::MAX_PAGE_KEYS {
            let keys: Vec<_> = ids.iter().map(|id| ObjectKey(id.0)).collect();
            cases.push((K_MANIFEST_PAGE, metadata::manifest_pages::encode_page(0, &keys), n, "page"));
        }
        if n <= 512 {
            cases.push((K_MAP_MANIFEST, leaf(n, false), n, "prolly_manifest"));
            cases.push((K_MAP_XATTR, leaf(n, true), n, "prolly_xattr"));
        }
        for (kind, bytes, expected, name) in cases {
            let ops = 32;
            let label = format!("refs_{name}_{n}");
            measure::measure(&label, 50, ops, |_| (), |_, _| {
                for _ in 0..ops {
                    let mut seen = 0;
                    stream(kind, black_box(&bytes), &mut |id, k| {
                        black_box((id, k));
                        seen += 1;
                        Ok(())
                    }).unwrap();
                    assert_eq!(seen, expected);
                }
            }, |_| ());
            // This is the compatibility (owned links) path currently used
            // by put_kind; compare it independently from the GC visitor.
            let label = format!("owned_refs_{name}_{n}");
            measure::measure(&label, 50, ops, |_| (), |_, _| {
                for _ in 0..ops {
                    let links = SliceRefs.refs(kind, black_box(&bytes)).unwrap();
                    assert_eq!(black_box(links).len(), expected);
                }
            }, |_| ());
        }
    }
}

#[test]
fn issue876_gc() {
    let samples = std::env::var("ISSUE876_GC_SAMPLES").map_or(100, |s| s.parse::<usize>().unwrap());
    assert!(samples >= 5);
    // Local in-memory storage with a shared DAG: every node has 64 links
    // chosen from 256 chunks. Many different nodes point at the same chunk.
    // This measures a full GC round, including sorting/compaction work.
    measure::measure_warmed("gc_shared_dag_1024_nodes", samples, 1, 5, |_| {
        let dir = tempfile::TempDir::new().unwrap();
        let mem = Arc::new(MemShared::new());
        let store = Store::new(mem.clone(), mem, dir.path().to_path_buf());
        let opts = Options { refs: Some(Arc::new(SliceRefs)), zstd_level: 0, ..Options::default() };
        let front = ChunkStore::new(store.clone(), opts.clone()).unwrap();
        let chunks: Vec<_> = (0..256u64).map(|i| front.put(&i.to_le_bytes().repeat(8)).unwrap()).collect();
        let mut roots = Vec::new();
        for i in 0..1024usize {
            let mut b = sfm(&(0..64).map(|j| chunks[(i + 7*j) % 256]).collect::<Vec<_>>());
            b[9+ID_LEN..9+ID_LEN+8].copy_from_slice(&(i as u64 + 1).to_le_bytes());
            roots.push(ObjectKey(front.put_kind(K_SFM, &b).unwrap().0));
        }
        let root = front.put_kind(K_MANIFEST_PAGE, &metadata::manifest_pages::encode_page(0, &roots)).unwrap();
        front.publish_tag("876", root, K_MANIFEST_PAGE).unwrap();
        for i in 0..1024u64 { front.put(&[b"dead".as_slice(), &i.to_le_bytes()].concat()).unwrap(); }
        front.sync().unwrap();
        front.close().unwrap();
        (dir, store, opts, root, roots, chunks)
    }, |(_, store, _, _, _, _), _| {
        let opts = CollectOptions { grace: std::time::Duration::ZERO, ..CollectOptions::default() };
        let result = storage_engine::collect(store, &SliceRefs, &opts).unwrap();
        assert_eq!(result.missing, 0);
        assert_eq!(result.damaged, 0);
        assert_eq!(result.skipped, 0);
    }, |(_, store, opts, root, roots, chunks)| {
        let reader = ChunkStore::new(store.clone(), Options { read_only: true, ..opts.clone() }).unwrap();
        assert!(reader.contains(root));
        for root in roots { assert!(reader.contains(&ObjectId(root.0))); }
        for id in chunks { assert!(reader.contains(id)); }
    });
}
