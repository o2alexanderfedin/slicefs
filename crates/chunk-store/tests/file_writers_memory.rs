//! Memory of streaming file writers on the biggest chunk profile (owner order
//! 2026-12-04). This test has its own file (its own process): the peak of the
//! process (`VmHWM`) is the number that counts, and another test in the same
//! process would add to it.

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, ObjectId, Options};

mod common;

const MIB: u32 = 1024 * 1024;

/// 8 streaming file writers on a 1/4/16 MiB front write 64 MiB each at the
/// same time and read it back (owner order 2026-12-04). Each writer holds a
/// window of 2 x max bytes (32 MiB) and the front holds its pack buffers, so
/// this is the memory of the files, not of the bare `put` of
/// `front_16mib_chunks_8_writers_stay_below_512mib`. On Linux the peak of the
/// process (`VmHWM`) must be below 512 MiB; elsewhere the test only runs.
#[test]
fn file_writers_with_16mib_chunks_stay_below_512mib() {
    let profile = ChunkProfile::new(MIB, 4 * MIB, 16 * MIB).unwrap();
    let (writers, total, piece) = (8u64, 64usize << 20, 1usize << 20);
    let dir = common::big_dir();
    let s = ChunkStore::open(dir.path(), Options { profile, ..Options::default() }).unwrap();
    let mut meter = common::Meter::start();
    let keys: Vec<ObjectId> = std::thread::scope(|sc| {
        let front = &s;
        let jobs: Vec<_> = (0..writers)
            .map(|w| {
                sc.spawn(move || {
                    let mut x = common::seed_state(500 + w);
                    let mut buf = vec![0u8; piece];
                    let mut fw = FileWriter::new();
                    for _ in 0..total / piece {
                        common::fill(&mut buf, &mut x);
                        fw.write(front, &buf).unwrap();
                    }
                    fw.finish(front).unwrap()
                })
            })
            .collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    });
    s.sync().unwrap();
    for (w, key) in keys.iter().enumerate() {
        let mut r = FileReader::open(&s, *key).unwrap();
        assert_eq!(r.len(), total as u64);
        let mut x = common::seed_state(500 + w as u64);
        let mut want = vec![0u8; piece];
        for i in 0..total / piece {
            common::fill(&mut want, &mut x);
            assert!(r.read(&s, (i * piece) as u64, piece).unwrap() == want, "writer {w}, piece {i}");
        }
    }
    let grew = meter.grew();
    let rss = common::resident();
    println!("FILEWRITERS peak_rss_mib={} grew_mib={}", rss >> 20, grew >> 20);
    s.close().unwrap();
    if cfg!(target_os = "linux") {
        assert!(rss < 512 << 20, "peak RSS {} MiB with 16 MiB chunks and {writers} file writers", rss >> 20);
    }
}
