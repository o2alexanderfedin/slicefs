//! Pooled read buffers under the file system (Phase 54, CONTEXT [Safety]):
//! the store of the file system takes its read buffers from a Poison pool,
//! which fills each buffer with `POISON` when it goes back. Reads through the
//! handlers, interleaved over several files, must give exactly the bytes of
//! each file: a reply that shows a byte of an older read, or a poison byte,
//! fails.

pub mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, OpenResult, WriteResult};
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Buffers, ByteClasses, Poison, BUFFER_CLASSES, DEFAULT_BUFFER_BYTES, POISON};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;
const KIB: usize = 1 << 10;
const MIB: usize = 1 << 20;
/// The largest READ of the tests (the Linux FUSE `max_read` of the mount).
const READ: u64 = 128 << 10;

/// A file system as `common::new_fs_with_options` builds it, on a directory
/// store whose read buffers come from `buffers`.
fn new_fs_with_buffers(store: &Path, buffers: Arc<Buffers>) -> SliceFsFilesystem {
    let opts = metadata::refs::options();
    let mut es = chunk_store::engine::dir_store(store).unwrap();
    es.buffers = buffers;
    let es = chunk_store::ChunkStore::prepare(es, &opts).unwrap();
    let (writer, log) = common::open_log(&es, &common::branch(), &store.join("local"));
    let cs = Arc::new(chunk_store::ChunkStore::on_branch(es, writer, opts).unwrap());
    let wal = create_wal(WalConfig::PerOp, Arc::new(log)).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new(store, cs)));
    let mut meta = DictMetadataStore::new(io.clone());
    meta.set_wal(wal);
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    fs.meta().commit().unwrap();
    fs
}

fn poison_buffers() -> Arc<Buffers> {
    Arc::new(Buffers::new(Arc::new(Poison::new(ByteClasses::new("test", &BUFFER_CLASSES, DEFAULT_BUFFER_BYTES), POISON))))
}

/// A xorshift64 step.
fn next(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// Bytes that do not compress (the extent buffer serves them).
fn noise(n: usize, mut seed: u64) -> Vec<u8> {
    (0..n).map(|_| next(&mut seed) as u8).collect()
}

/// Text that compresses (the decode buffer serves it).
fn text(n: usize, mut seed: u64) -> Vec<u8> {
    let words = ["slice ", "chunk ", "pack ", "read ", "buffer ", "pool ", "node ", "tree "];
    let mut out = Vec::with_capacity(n + 16);
    while out.len() < n {
        out.extend_from_slice(words[(next(&mut seed) % words.len() as u64) as usize].as_bytes());
        if next(&mut seed).is_multiple_of(7) {
            out.extend_from_slice(format!("{}\n", next(&mut seed) % 10_000).as_bytes());
        }
    }
    out.truncate(n);
    out
}

fn create(fs: &SliceFsFilesystem, name: &str) -> (u64, u64) {
    match h::handle_create(fs, 1, name, S_IFREG | 0o644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    }
}

fn open(fs: &SliceFsFilesystem, ino: u64) -> u64 {
    match h::handle_open(fs, ino, libc::O_RDWR) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("open {ino}: errno {e}"),
    }
}

fn write(fs: &SliceFsFilesystem, fh: u64, off: u64, bytes: &[u8]) {
    for (i, piece) in bytes.chunks(READ as usize).enumerate() {
        let at = off + (i as u64) * READ;
        assert!(matches!(h::handle_write(fs, fh, at, piece), WriteResult::Ok(_)), "write fh {fh} at {at}");
    }
}

fn release(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "release fh {fh}");
}

/// The bytes of `src` from `offset`, at most `size` of them.
fn want(src: &[u8], offset: u64, size: u64) -> &[u8] {
    let from = (offset as usize).min(src.len());
    let to = (offset.saturating_add(size) as usize).min(src.len());
    &src[from..to]
}

/// `rounds` READs through `handle_read`, in turn on each file of `files`, at
/// unaligned offsets with sizes up to `READ`; every third READ of a file ends
/// at or past its end. Each reply must equal the bytes of its file. Each
/// round also reads through `handle_read_reply` (the pooled reply of the
/// FUSE callback) and keeps that reply over the next round, as a reply that
/// is still being sent: its bytes must not change under the later reads.
fn interleaved_reads(fs: &SliceFsFilesystem, files: &[(u64, &[u8])], rounds: usize) {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut held: Option<(chunk_store::ReadOut, Vec<u8>)> = None;
    for i in 0..rounds {
        let (ino, src) = files[i % files.len()];
        let len = src.len() as u64;
        let size = 1 + next(&mut x) % READ;
        let offset = match (i / files.len()) % 3 {
            // Ends at the end of the file, or a few bytes past it.
            2 => len.saturating_sub(size) + next(&mut x) % 3,
            _ => next(&mut x) % len,
        };
        let got = match h::handle_read(fs, ino, offset, size as u32) {
            DataResult::Ok(d) => d,
            DataResult::Error(e) => panic!("READ {i} of {ino}: errno {e}"),
        };
        assert!(got == want(src, offset, size), "READ {i} of inode {ino}: {offset}+{size} of {len}");
        let out = match h::handle_read_reply(fs, ino, 0, offset, size as u32) {
            DataResult::Ok(out) => out,
            DataResult::Error(e) => panic!("pooled READ {i} of {ino}: errno {e}"),
        };
        assert!(out.to_vec() == got, "pooled READ {i} of inode {ino}: {offset}+{size} of {len}");
        if let Some((prev, bytes)) = held.take() {
            assert!(prev.to_vec() == bytes, "the reply before READ {i} changed while it was held");
        }
        held = Some((out, got));
    }
}

/// Committed files A (noise) and B (text): 200 interleaved READs through the
/// handlers give exactly their bytes, and the Poison pool was used again.
#[test]
fn poison_buffers_give_no_stale_bytes_in_replies() {
    let dir = TempDir::new().unwrap();
    let buffers = poison_buffers();
    let fs = new_fs_with_buffers(dir.path(), Arc::clone(&buffers));
    let a = noise(MIB + 17, 3);
    let b = text(300 * KIB + 5, 5);
    let (ia, fa) = create(&fs, "a");
    write(&fs, fa, 0, &a);
    release(&fs, ia, fa);
    let (ib, fb) = create(&fs, "b");
    write(&fs, fb, 0, &b);
    release(&fs, ib, fb);
    fs.meta().commit().unwrap();
    let before = buffers.stats().pool.hits;
    interleaved_reads(&fs, &[(ia, &a), (ib, &b)], 200);
    let s = buffers.stats();
    assert!(s.pool.hits > before, "the reads used the buffers again: {s:?}");
}

/// Files with an open write handle: C is written in order and stays open
/// (the streaming branch of the read), D is a committed file opened again
/// with a write in its middle (the overlay branch). READs through the
/// handlers, interleaved with a committed file, give the written bytes.
#[test]
fn poison_buffers_give_no_stale_bytes_with_open_writes() {
    let dir = TempDir::new().unwrap();
    let buffers = poison_buffers();
    let fs = new_fs_with_buffers(dir.path(), Arc::clone(&buffers));
    let a = noise(MIB + 17, 7);
    let (ia, fa) = create(&fs, "a");
    write(&fs, fa, 0, &a);
    release(&fs, ia, fa);
    let c = noise(700 * KIB + 3, 9);
    let (ic, fc) = create(&fs, "c");
    write(&fs, fc, 0, &c);
    let mut d = text(600 * KIB + 11, 13);
    let (id, fd) = create(&fs, "d");
    write(&fs, fd, 0, &d);
    release(&fs, id, fd);
    fs.meta().commit().unwrap();
    let fd = open(&fs, id);
    let patch = noise(40 * KIB + 1, 17);
    write(&fs, fd, 200 * KIB as u64 + 3, &patch);
    d[200 * KIB + 3..200 * KIB + 3 + patch.len()].copy_from_slice(&patch);
    assert!(fs.test_is_streaming(fc), "C is read through the streaming branch");
    assert!(!fs.test_is_streaming(fd), "D is read through the overlay branch");
    let before = buffers.stats().pool.hits;
    interleaved_reads(&fs, &[(ia, &a), (ic, &c), (id, &d)], 240);
    let s = buffers.stats();
    assert!(s.pool.hits > before, "the reads used the buffers again: {s:?}");
    release(&fs, ic, fc);
    release(&fs, id, fd);
    interleaved_reads(&fs, &[(ic, &c), (id, &d)], 60);
}

/// With the key `pools` off (`Buffers::none`, a new buffer for each take),
/// the pooled reply path gives the same bytes. A committed READ gives at
/// most `content::READ_INTO_MAX` bytes; `test_read` of a larger range reads
/// on past that cut and gives all of it.
#[test]
fn replies_with_pools_off_and_reads_past_the_reply_cut() {
    let dir = TempDir::new().unwrap();
    let buffers = Arc::new(Buffers::none());
    let fs = new_fs_with_buffers(dir.path(), Arc::clone(&buffers));
    let a = noise(300 * KIB + 7, 19);
    let b = text(200 * KIB + 3, 23);
    let mut big = vec![0u8; slicefs_cli::content::READ_INTO_MAX];
    big.extend(noise(5000, 29));
    let mut files = Vec::new();
    for (name, bytes) in [("a", &a), ("b", &b), ("big", &big)] {
        let (ino, fh) = create(&fs, name);
        write(&fs, fh, 0, bytes);
        release(&fs, ino, fh);
        files.push(ino);
    }
    fs.meta().commit().unwrap();
    interleaved_reads(&fs, &[(files[0], &a), (files[1], &b)], 60);
    assert_eq!(buffers.stats().pool.hits, 0, "no buffer is used again with the pools off");

    let ib = files[2];
    let len = big.len() as u32;
    let out = match h::handle_read_reply(&fs, ib, 0, 0, len) {
        DataResult::Ok(out) => out,
        DataResult::Error(e) => panic!("pooled READ of big: errno {e}"),
    };
    assert_eq!(out.len(), slicefs_cli::content::READ_INTO_MAX, "one reply is cut");
    drop(out);
    assert!(fs.test_read(ib, 0, len).unwrap() == big, "test_read reads on past the cut");
    assert!(fs.test_read(ib, 4096, len).unwrap() == big[4096..], "from an offset too");
}
