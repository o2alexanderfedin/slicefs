//! Several handles on one inode (POSIX.1 2.9.7, ROADMAP Phase 19 criterion
//! 6): the handle table, writes seen through every handle, fsync through any
//! write handle, one finalize at the last release. Requests go through the
//! handlers, as the FUSE callbacks call them.

pub mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use metadata::wal::WalConfig;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers::{self as h, CreateResult, DataResult, EmptyResult, OpenResult, WriteResult};
use slicefs_cli::oplog::{Op, Record};
use slicefs_traits::metadata::{MetaError, MetadataStore};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;

fn new_fs(store: &Path) -> SliceFsFilesystem {
    common::new_fs_with(store, WalConfig::PerOp)
}

fn create(fs: &SliceFsFilesystem, parent: u64, name: &str) -> (u64, u64) {
    match h::handle_create(fs, parent, name, S_IFREG | 0o644, 0o022, (501, 20), libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    }
}

fn open(fs: &SliceFsFilesystem, ino: u64, flags: i32) -> u64 {
    match h::handle_open(fs, ino, flags) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("open {ino}: errno {e}"),
    }
}

fn write(fs: &SliceFsFilesystem, fh: u64, off: u64, bytes: &[u8]) {
    assert!(matches!(h::handle_write(fs, fh, off, bytes), WriteResult::Ok(_)), "write fh {fh}");
}

fn read(fs: &SliceFsFilesystem, ino: u64, off: u64, size: u32) -> Vec<u8> {
    match h::handle_read(fs, ino, off, size) {
        DataResult::Ok(d) => d,
        DataResult::Error(e) => panic!("read {ino}: errno {e}"),
    }
}

fn release(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "release fh {fh}");
}

/// The `Release` records of the write log so far.
fn release_records(fs: &SliceFsFilesystem, _store: &Path) -> usize {
    fs.meta().flush_wal().unwrap();
    let mut n = 0;
    metadata::wal::replay(&fs.meta().branch_log().expect("a write log"), &mut |r| {
        let metadata::wal::Record::Op(bytes) = r;
        if matches!(Record::decode(bytes), Some(Record { op: Op::Release { .. }, .. })) {
            n += 1;
        }
        Ok(())
    })
    .unwrap();
    n
}

#[test]
fn open_count_tracks_handles_and_orphans() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    write(&fs, fh, 0, b"hello");
    release(&fs, ino, fh);

    let a = open(&fs, ino, libc::O_RDONLY);
    let b = open(&fs, ino, libc::O_RDWR);
    assert!(matches!(h::handle_unlink(&fs, 1, "f"), EmptyResult::Ok));
    release(&fs, ino, a);
    let meta = fs.test_getattr(ino).expect("an orphan stays while a handle is open");
    assert_eq!(meta.nlinks, 0);
    release(&fs, ino, b);
    assert!(matches!(fs.test_getattr(ino), Err(MetaError::NotFound(_))), "the last close reclaims the orphan");
}

#[test]
fn a_read_only_release_logs_no_release_record() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    write(&fs, fh, 0, b"hello");
    release(&fs, ino, fh);
    let before = release_records(&fs, dir.path());
    assert_eq!(before, 1, "the write handle's release is logged");

    let ro = open(&fs, ino, libc::O_RDONLY);
    assert_eq!(read(&fs, ino, 0, 16), b"hello");
    release(&fs, ino, ro);
    assert_eq!(release_records(&fs, dir.path()), before, "a read-only release is not logged");
}

fn fsync(fs: &SliceFsFilesystem, ino: u64, fh: u64) {
    assert!(matches!(h::handle_fsync(fs, ino, fh), EmptyResult::Ok), "fsync fh {fh}");
}

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

/// The committed content of `ino` (its manifest root), or empty.
fn committed(fs: &SliceFsFilesystem, ino: u64) -> Vec<u8> {
    match fs.meta().get_manifest(ino).unwrap_or_default().first() {
        Some(k) => fs.read_content(k).expect("manifest root readable"),
        None => Vec::new(),
    }
}

/// What a mount does: load the last root and replay the log.
fn reload(store: &Path) -> SliceFsFilesystem {
    common::reload_and_replay(store)
}

const BLOCK: usize = 64 << 10;

#[test]
fn visibility_across_handles() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, a) = create(&fs, 1, "f");
    let b = open(&fs, ino, libc::O_RDONLY);
    let bytes = data(1, BLOCK);
    write(&fs, a, 0, &bytes);
    assert!(read(&fs, ino, 0, BLOCK as u32) == bytes, "read-only handle opened before the write sees it before any fsync");
    let c = open(&fs, ino, libc::O_RDWR);
    assert!(read(&fs, ino, 0, BLOCK as u32) == bytes, "handle opened after the write sees it");
    for fh in [a, b, c] {
        release(&fs, ino, fh);
    }
    assert!(read(&fs, ino, 0, BLOCK as u32) == bytes, "after the last release");
}

#[test]
fn fsync_through_any_write_handle_commits() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, a) = create(&fs, 1, "f");
    let b = open(&fs, ino, libc::O_RDWR);
    let bytes = data(2, BLOCK);
    write(&fs, a, 0, &bytes);
    fsync(&fs, ino, b);
    assert!(committed(&fs, ino) == bytes, "fsync through B writes A's bytes into the manifest");
    release(&fs, ino, a);
    release(&fs, ino, b);
    fs.meta().commit().unwrap();
    drop(fs);
    let fs = reload(dir.path());
    assert!(read(&fs, ino, 0, BLOCK as u32 + 1) == bytes, "after a reload of the store");
}

#[test]
fn last_release_finalizes_once() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, a) = create(&fs, 1, "f");
    let b = open(&fs, ino, libc::O_RDWR);
    let (b0, b1) = (data(3, BLOCK), data(4, BLOCK));
    write(&fs, a, 0, &b0);
    write(&fs, b, BLOCK as u64, &b1);
    release(&fs, ino, a);
    assert!(committed(&fs, ino).is_empty(), "the first release does not finalize");
    release(&fs, ino, b);
    let both = [b0, b1].concat();
    assert!(committed(&fs, ino) == both, "the last release finalizes both blocks");
    assert_eq!(fs.test_getattr(ino).unwrap().size, both.len() as u64);
}

#[test]
fn open_after_last_release_gets_a_new_cell() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, a) = create(&fs, 1, "f");
    let first = data(5, BLOCK);
    write(&fs, a, 0, &first);
    release(&fs, ino, a);
    let c = open(&fs, ino, libc::O_RDWR);
    let patch = data(6, 4096);
    write(&fs, c, 100, &patch);
    release(&fs, ino, c);
    let mut model = first;
    model[100..100 + patch.len()].copy_from_slice(&patch);
    assert!(committed(&fs, ino) == model, "the write of the new open is kept after its release");
}

/// Thread A holds the per-inode reader of a committed file, parked inside
/// its read. Thread B reads the same file: it must not wait for A (it reads
/// through a fork of the seed of the per-inode reader), so it finishes within
/// 5 s, and it opens no cold reader.
#[test]
fn two_readers_of_one_file_do_not_share_a_reader_wait() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    let bytes = data(7, 4 * BLOCK);
    write(&fs, fh, 0, &bytes);
    release(&fs, ino, fh);
    assert!(read(&fs, ino, 0, BLOCK as u32) == bytes[..BLOCK], "warm read: the per-inode reader exists");
    let cold_after_warm = fs.test_cold_reader_opens();

    let (inside_tx, inside_rx) = channel::<()>();
    let (go_tx, go_rx) = channel::<()>();
    let (inside_tx, go_rx) = (Mutex::new(inside_tx), Mutex::new(go_rx));
    let parked = AtomicBool::new(false);
    fs.test_set_read_hook(Some(Arc::new(move || {
        if !parked.swap(true, Ordering::SeqCst) {
            let _ = inside_tx.lock().unwrap().send(());
            // real time: watchdog: the hook goes on by itself after 10 s, so a test that fails does not hang
            let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
    })));
    let fs = &fs;
    let b_done = std::thread::scope(|sc| {
        let a = sc.spawn(|| read(fs, ino, 0, BLOCK as u32));
        inside_rx.recv_timeout(Duration::from_secs(5)).expect("A parked inside the read");
        let (done_tx, done_rx) = channel::<Vec<u8>>();
        let b = sc.spawn(move || {
            let _ = done_tx.send(read(fs, ino, BLOCK as u64, BLOCK as u32));
        });
        let b_done = done_rx.recv_timeout(Duration::from_secs(5));
        let _ = go_tx.send(());
        assert!(a.join().unwrap() == bytes[..BLOCK], "A's read");
        b.join().unwrap();
        b_done
    });
    fs.test_set_read_hook(None);
    let got = b_done.expect("B finished while A held the per-inode reader");
    assert!(got == bytes[BLOCK..2 * BLOCK], "B's read");
    assert_eq!(fs.test_cold_reader_opens(), cold_after_warm, "B forked the seed: no cold reader");
}

/// The seed of the per-inode reader is used only for its own content. The
/// file changes after a warm read, so the seed holds the old content. A
/// reopens the per-inode reader on the new content and parks inside its
/// read; B finds the reader busy and the seed of the old content: it opens
/// a reader of the new content (one cold open) and gets the new bytes.
#[test]
fn a_busy_reader_never_forks_a_seed_of_old_content() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::channel;
    use std::time::Duration;

    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    let old = data(7, 4 * BLOCK);
    write(&fs, fh, 0, &old);
    release(&fs, ino, fh);
    assert!(read(&fs, ino, 0, BLOCK as u32) == old[..BLOCK], "warm read: the seed holds the old content");
    let new = data(8, 4 * BLOCK);
    let w = open(&fs, ino, libc::O_RDWR);
    write(&fs, w, 0, &new);
    release(&fs, ino, w);
    assert!(committed(&fs, ino) == new, "the file has the new content");
    let cold_before = fs.test_cold_reader_opens();

    let (inside_tx, inside_rx) = channel::<()>();
    let (go_tx, go_rx) = channel::<()>();
    let (inside_tx, go_rx) = (Mutex::new(inside_tx), Mutex::new(go_rx));
    let parked = AtomicBool::new(false);
    fs.test_set_read_hook(Some(Arc::new(move || {
        if !parked.swap(true, Ordering::SeqCst) {
            let _ = inside_tx.lock().unwrap().send(());
            // real time: watchdog: the hook goes on by itself after 10 s, so a test that fails does not hang
            let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
    })));
    let fs = &fs;
    let b_got = std::thread::scope(|sc| {
        let a = sc.spawn(|| read(fs, ino, 0, BLOCK as u32));
        inside_rx.recv_timeout(Duration::from_secs(5)).expect("A parked inside the read");
        let cold_a = fs.test_cold_reader_opens();
        let b = read(fs, ino, BLOCK as u64, BLOCK as u32);
        let cold_b = fs.test_cold_reader_opens() - cold_a;
        let _ = go_tx.send(());
        assert!(a.join().unwrap() == new[..BLOCK], "A's read");
        (b, cold_a - cold_before, cold_b)
    });
    fs.test_set_read_hook(None);
    let (got, cold_a, cold_b) = b_got;
    assert!(got == new[BLOCK..2 * BLOCK], "B's read gives the new bytes, not the bytes of the old seed");
    assert_eq!((cold_a, cold_b), (1, 1), "A reopened the reader, B opened one: the old seed was not forked");
}

/// D-12: an `O_APPEND` handle writes at the end of file taken under the
/// cell lock; the offset in the request is ignored.
#[test]
fn append_handle_ignores_the_request_offset() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    release(&fs, ino, fh);
    let ap = open(&fs, ino, libc::O_RDWR | libc::O_APPEND);
    let rec = data(8, 300);
    let len = rec.len() as u64;
    for (i, off) in [0u64, 0, 999_999].into_iter().enumerate() {
        assert_eq!(fs.test_write_at(ap, off, &rec), Ok((len as u32, i as u64 * len)), "append {i}");
    }
    assert!(read(&fs, ino, 0, 4 * len as u32) == [&rec[..], &rec[..], &rec[..]].concat());
    release(&fs, ino, ap);
}

/// The end of file of a fresh cell on a file with committed content is the
/// committed size; an append past MAX_FILE_SIZE is EFBIG.
#[test]
fn append_starts_at_the_committed_size_and_stops_at_the_max() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    let first = data(9, 5000);
    write(&fs, fh, 0, &first);
    release(&fs, ino, fh);
    let ap = open(&fs, ino, libc::O_WRONLY | libc::O_APPEND);
    assert_eq!(fs.test_write_at(ap, 0, b"xyz"), Ok((3, 5000)));
    release(&fs, ino, ap);
    assert!(read(&fs, ino, 0, 6000) == [&first[..], b"xyz"].concat());

    // A stream extended by setattr records only the size. Nothing is
    // written there: a write at the end would stream 1 TiB of zeros.
    let max = slicefs_cli::filesystem::MAX_FILE_SIZE;
    let (big, bfh) = create(&fs, 1, "big");
    fs.test_setattr_size(big, Some(bfh), max - 10).unwrap();
    let ap = open(&fs, big, libc::O_WRONLY | libc::O_APPEND);
    assert_eq!(fs.test_write_at(ap, 0, &[1u8; 100]), Err(libc::EFBIG), "EOF + len past the max");
    // Back to 0 before the release, so the finalize pads no zeros.
    fs.test_setattr_size(big, Some(bfh), 0).unwrap();
    release(&fs, big, ap);
    release(&fs, big, bfh);
}

/// A write request whose flags carry O_APPEND appends, also on a handle
/// opened without it.
#[test]
fn a_write_request_with_o_append_appends() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    write(&fs, fh, 0, b"0123456789");
    assert!(matches!(h::handle_write_flags(&fs, fh, 0, b"ab", libc::O_APPEND), WriteResult::Ok(2)));
    assert_eq!(read(&fs, ino, 0, 64), b"0123456789ab");
    release(&fs, ino, fh);
}

/// POSIX.1 2.9.7 with a read-only, a read-write and an `O_APPEND` handle on
/// one inode: a write completed through one handle is read through the
/// others.
#[test]
fn visibility_across_ro_rw_append_handles() {
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    let (ino, fh) = create(&fs, 1, "f");
    release(&fs, ino, fh);
    let ro = open(&fs, ino, libc::O_RDONLY);
    let rw = open(&fs, ino, libc::O_RDWR);
    let ap = open(&fs, ino, libc::O_RDWR | libc::O_APPEND);
    let a = data(10, BLOCK);
    write(&fs, rw, 0, &a);
    assert!(read(&fs, ino, 0, BLOCK as u32) == a, "the RW write, read through RO and through the append handle's inode");
    let b = data(11, 1000);
    assert_eq!(fs.test_write_at(ap, 0, &b), Ok((1000, BLOCK as u64)), "the append goes to the end of the RW write");
    assert!(read(&fs, ino, BLOCK as u64, 4096) == b, "the append, read through RO");
    write(&fs, rw, 10, b"patch");
    assert_eq!(read(&fs, ino, 10, 5), b"patch", "a later RW write, read through RO");
    for h in [ro, rw, ap] {
        release(&fs, ino, h);
    }
    let mut model = [a, b].concat();
    model[10..15].copy_from_slice(b"patch");
    assert!(read(&fs, ino, 0, model.len() as u32 + 1) == model, "after the last release");
}

/// A 64 KiB unit in which every 8-byte word is `tag(writer, unit, version)`
/// (writer 0: the initial content). A read of a unit that is not one write
/// shows two tags.
fn unit(writer: u64, u: u64, version: u64) -> Vec<u8> {
    let tag = (writer << 48) | (u << 32) | version;
    tag.to_le_bytes().repeat(BLOCK / 8)
}

/// POSIX.1 2.9.7: a read sees all of a concurrent write or none of it. Two
/// writers write whole units of 4 ranges (`WRITES` each, a count and not a
/// time), two readers read them until the writers have ended, with rebases (dirty limit 256 KiB) while they run. Each read unit must
/// be exactly one write: one tag in every word, of this unit, from a known
/// writer.
#[test]
fn all_or_none_reads() {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    const UNITS: u64 = 4;
    /// The writes of each writer. Many reads make each write slow, so the
    /// count is small: the old run of 1 s did 20 to 70 writes on a busy host.
    const WRITES: u64 = 50;
    /// Lowers the count of running writers when dropped.
    struct Ended<'a>(&'a AtomicUsize);
    impl Drop for Ended<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path());
    fs.test_set_dirty_limit(256 << 10);
    let (ino, fh) = create(&fs, 1, "f");
    for u in 0..UNITS {
        write(&fs, fh, u * BLOCK as u64, &unit(0, u, 0));
    }
    release(&fs, ino, fh);
    let rebases = fs.test_rebase_count();
    let reads = AtomicU64::new(0);
    let writers = AtomicUsize::new(2);
    let (fs, reads, writers) = (&fs, &reads, &writers);
    std::thread::scope(|sc| {
        for w in 1..=2u64 {
            sc.spawn(move || {
                let fh = open(fs, ino, libc::O_RDWR);
                {
                    // The writes count as ended also on a panic, so the
                    // readers end.
                    let _ended = Ended(writers);
                    for v in 1..=WRITES {
                        let u = (v + w) % UNITS;
                        write(fs, fh, u * BLOCK as u64, &unit(w, u, v));
                    }
                }
                release(fs, ino, fh);
            });
        }
        for r in 0..2u64 {
            sc.spawn(move || {
                let mut i = r;
                // At least one read, then until both writers have ended
                // their writes.
                loop {
                    let done = writers.load(Ordering::SeqCst) == 0;
                    let u = i % UNITS;
                    i += 1;
                    let got = read(fs, ino, u * BLOCK as u64, BLOCK as u32);
                    assert_eq!(got.len(), BLOCK, "unit {u}: whole");
                    let first = &got[..8];
                    assert!(got.chunks(8).all(|w| w == first), "unit {u}: a mix of writes");
                    let tag = u64::from_le_bytes(first.try_into().unwrap());
                    assert_eq!((tag >> 32) & 0xffff, u, "unit {u}: bytes of another unit");
                    assert!(tag >> 48 <= 2, "unit {u}: unknown writer");
                    reads.fetch_add(1, Ordering::Relaxed);
                    if done {
                        break;
                    }
                }
            });
        }
    });
    assert!(reads.load(Ordering::Relaxed) > 0, "the readers ran");
    assert!(fs.test_rebase_count() > rebases, "rebases ran during the reads");
}

/// One 512-byte append record: `t`, `i`, filler from both, a check byte.
fn record(t: u64, i: u64) -> Vec<u8> {
    let mut r = vec![0u8; 512];
    r[..8].copy_from_slice(&t.to_le_bytes());
    r[8..16].copy_from_slice(&i.to_le_bytes());
    for (k, b) in r[16..511].iter_mut().enumerate() {
        *b = (t as usize * 31 + i as usize * 7 + k) as u8;
    }
    r[511] = r[..511].iter().fold(0, |x, b| x ^ b);
    r
}

/// Check that the file `ino` is exactly `k * n` whole records, each once
/// (read in 64 KiB pieces, a bit set for the records seen). Returns a
/// fingerprint of the content.
fn check_records(fs: &SliceFsFilesystem, ino: u64, k: u64, n: u64) -> u64 {
    let size = k * n * 512;
    assert_eq!(fs.test_getattr(ino).unwrap().size, size, "size");
    let mut seen = vec![0u64; ((k * n) as usize).div_ceil(64)];
    let mut fp = 0xcbf2_9ce4_8422_2325u64;
    let mut off = 0;
    while off < size {
        let piece = read(fs, ino, off, BLOCK as u32);
        assert_eq!(piece.len() as u64, (size - off).min(BLOCK as u64), "piece at {off}");
        for r in piece.chunks(512) {
            let t = u64::from_le_bytes(r[..8].try_into().unwrap());
            let i = u64::from_le_bytes(r[8..16].try_into().unwrap());
            assert!(t < k && i < n, "record at {off}: not a record");
            assert!(r == record(t, i), "record ({t}, {i}) is not whole");
            let bit = (t * n + i) as usize;
            assert!(seen[bit / 64] & (1 << (bit % 64)) == 0, "record ({t}, {i}) twice");
            seen[bit / 64] |= 1 << (bit % 64);
        }
        fp = piece.iter().fold(fp, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
        off += piece.len() as u64;
    }
    fp
}

/// D-12: K append handles on K threads, N appends each, every request with
/// a wrong offset. The file is exactly K*N records, each once and whole;
/// after a crash, replay gives the same file.
#[test]
fn appends_never_overlap() {
    const K: u64 = 4;
    const N: u64 = 100;
    let dir = TempDir::new().unwrap();
    let live = {
        let fs = new_fs(dir.path());
        let (ino, fh) = create(&fs, 1, "log");
        let fsr = &fs;
        std::thread::scope(|sc| {
            for t in 0..K {
                let ap = open(fsr, ino, libc::O_WRONLY | libc::O_APPEND);
                sc.spawn(move || {
                    for i in 0..N {
                        let wrong = if i % 2 == 0 { 0 } else { 999_999 + i };
                        write(fsr, ap, wrong, &record(t, i));
                    }
                    release(fsr, ino, ap);
                });
            }
        });
        release(&fs, ino, fh);
        let fp = check_records(&fs, ino, K, N);
        fs.meta().flush_wal().unwrap();
        drop(fs); // a crash: no commit, no destroy (the journal lock and the lease go with the drop)
        (ino, fp)
    };
    let fs = reload(dir.path());
    assert_eq!(check_records(&fs, live.0, K, N), live.1, "replay gives the same file");
}
