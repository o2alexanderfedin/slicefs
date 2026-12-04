//! An indicative bench of the put path. Run it by hand, in Docker:
//!
//! ```text
//! cargo test -q --release -p storage-engine --test put_bench -- --ignored --nocapture
//! ```
//!
//! `PUTBENCH_DIR` is the directory for the store (default: a temp directory).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use storage::SharedDir;
use storage_engine::{Store, Writer};

const OBJECT: usize = 8 << 10;
const TOTAL: usize = (1 << 30) / OBJECT;

fn run(root: &Path, threads: usize) -> f64 {
    let store_dir = root.join("store");
    let scratch = root.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let d = Arc::new(SharedDir::open(&store_dir).unwrap());
    let s = Store::new(d.clone(), d, scratch);
    let w = Writer::open_branch(&s, "bench", &mut |_, _| Ok(())).unwrap();
    // One block of bytes that do not compress. The first 8 bytes of each
    // object make it distinct.
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let base: Vec<u8> = (0..OBJECT)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect();
    let start = Instant::now();
    std::thread::scope(|sc| {
        for t in 0..threads {
            let (w, base) = (&w, &base);
            sc.spawn(move || {
                let mut obj = base.clone();
                for n in (t..TOTAL).step_by(threads) {
                    obj[..8].copy_from_slice(&(n as u64).to_le_bytes());
                    w.put(&obj).unwrap();
                }
            });
        }
    });
    w.flush().unwrap();
    let secs = start.elapsed().as_secs_f64();
    drop(w);
    (TOTAL * OBJECT) as f64 / (1 << 20) as f64 / secs
}

#[test]
#[ignore = "bench: run by hand in Docker"]
fn put_bench_8k_objects() {
    let base = std::env::var_os("PUTBENCH_DIR").map(std::path::PathBuf::from);
    for threads in [1, 4, 8] {
        let tmp = match &base {
            Some(b) => tempfile::tempdir_in({
                std::fs::create_dir_all(b).unwrap();
                b
            }),
            None => tempfile::tempdir(),
        }
        .unwrap();
        let rate = run(tmp.path(), threads);
        println!("PUTBENCH threads={threads} mib_per_s={rate:.1}");
    }
}
