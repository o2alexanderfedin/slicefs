//! Existing-file fragment overwrites on nonzero periodic input.
//!
//! This goes through the file handlers without mounting FUSE. The fixed
//! pattern and candidate lengths mirror chunk-store's long re-chunk fixture.

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_traits::metadata::MetadataStore;
use std::sync::{Arc, Mutex};

const LEN: usize = 8 << 20;
const OFFSET: usize = (1 << 20) + 100;
const IO: usize = 256 << 10;

fn bytes(state: &mut u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            let mut x = *state;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *state = x;
            x as u8
        })
        .collect()
}

fn create(fs: &SliceFsFilesystem, name: &str, data: &[u8]) -> u64 {
    let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    for (i, part) in data.chunks(IO).enumerate() {
        assert_eq!(
            fs.test_write(fh, (i * IO) as u64, part).unwrap(),
            part.len() as u32
        );
    }
    fs.test_release(ino, fh).unwrap();
    ino
}

#[test]
fn periodic_fragment_overwrite_preserves_bytes_and_canonical_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
    let meta = DictMetadataStore::new(io.clone());
    let fs = SliceFsFilesystem::new(meta, io, None);
    let mut rng = 0x5eed_1234_abcd_0006;
    let pattern = bytes(&mut rng, 4096);
    let base: Vec<u8> = pattern.iter().copied().cycle().take(LEN).collect();
    let untouched = create(&fs, "untouched", &base);
    let original_manifest = fs.meta().get_manifest(untouched).unwrap();

    for len in [4096, 5000, 8192, 10_000, 100_000, 262_144] {
        let ino = create(&fs, &format!("edited-{len}"), &base);
        assert_eq!(fs.meta().get_manifest(ino).unwrap(), original_manifest);
        let new = bytes(&mut rng, len);
        let mut expected = base.clone();
        expected[OFFSET..OFFSET + len].copy_from_slice(&new);

        let (fh, writable) = fs.test_open(ino, libc::O_RDWR).unwrap();
        assert!(writable);
        assert_eq!(
            fs.test_write(fh, OFFSET as u64, &new).unwrap(),
            len as u32
        );
        let window = OFFSET - 32..OFFSET + len + 32;
        assert_eq!(
            fs.test_read(ino, window.start as u64, window.len() as u32)
                .unwrap()
                .as_slice(),
            &expected[window.clone()],
            "dirty overlay, including both unchanged edges"
        );
        fs.test_release(ino, fh).unwrap();
        let rechunked = fs.test_last_rebase_bytes();
        eprintln!("periodic overwrite: patch {len} B; last rebase {rechunked} B");
        assert_eq!(fs.test_getattr(ino).unwrap().size, LEN as u64);

        for (i, part) in expected.chunks(IO).enumerate() {
            assert_eq!(
                fs.test_read(ino, (i * IO) as u64, part.len() as u32)
                    .unwrap()
                    .as_slice(),
                part,
                "committed bytes, patch length {len}, range {i}"
            );
        }
        assert!(fs.test_read(ino, LEN as u64, 1).unwrap().is_empty());
        let clean = create(&fs, &format!("clean-{len}"), &expected);
        assert_eq!(
            fs.meta().get_manifest(ino).unwrap(),
            fs.meta().get_manifest(clean).unwrap(),
            "splice must match a clean full write"
        );
        assert_eq!(fs.meta().get_manifest(untouched).unwrap(), original_manifest);
        assert_eq!(
            fs.test_read(untouched, window.start as u64, window.len() as u32)
                .unwrap()
                .as_slice(),
            &base[window],
            "a separate inode sharing the old content stays untouched"
        );
    }
}
