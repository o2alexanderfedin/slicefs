//! Load for the journal sync (#716): N client threads share one journal. Each
//! client appends a record of 4 KiB and then calls `sync`, many times. The
//! journal uses the full sync on a real folder. It runs by hand, never in
//! `cargo test`; `scripts/journal-sync/ab.sh` drives it.
//!
//! ```text
//! journal_sync_bench DIR CLIENTS OPS_PER_CLIENT [THINK_US]
//! ```
//!
//! With no THINK_US (or 0) each client runs in a closed loop: the next op
//! starts when the last one ends. With THINK_US each client first waits a
//! random time before each op: exponential, with a mean of THINK_US
//! microseconds, from a fixed seed for each client (the same on each build).
//!
//! DIR must not hold a journal yet. The result is one line on stdout:
//! `clients=N think_us=N ops=N wall_s=X syncs_per_s=X mean_ms=X p50_ms=X p99_ms=X`.
//! The time of one op is the time of its `append` and its `sync` (not the
//! wait before it): with old code an `append` can wait for the sync of
//! another client.
//! The example uses only `FileJournal::open`, so it builds on older code too.
//! `syncs_per_s` is all `sync` calls over the wall time. A bad argument
//! exits 2, a journal failure exits 1.

use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use storage::{FileJournal, Journal};

const RECORD: usize = 4096;

fn usage() -> ! {
    eprintln!("usage: journal_sync_bench DIR CLIENTS OPS_PER_CLIENT [THINK_US]");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (dir, clients, ops, think) = match &args[..] {
        [d, c, o] => (d, c, o, "0"),
        [d, c, o, t] => (d, c, o, t.as_str()),
        _ => usage(),
    };
    let dir = PathBuf::from(dir);
    let clients: usize = clients.parse().unwrap_or_else(|_| usage());
    let ops: usize = ops.parse().unwrap_or_else(|_| usage());
    let think: u64 = think.parse().unwrap_or_else(|_| usage());
    if clients == 0 || ops == 0 || dir.join("journal").exists() {
        usage();
    }
    let journal = Arc::new(FileJournal::open(&dir).unwrap_or_else(|e| {
        eprintln!("open: {e}");
        std::process::exit(1)
    }));
    let start = Arc::new(Barrier::new(clients + 1));
    let threads: Vec<_> = (0..clients)
        .map(|c| {
            let (journal, start) = (journal.clone(), start.clone());
            std::thread::spawn(move || {
                let rec = vec![c as u8; RECORD];
                let mut times = Vec::with_capacity(ops);
                let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ (c as u64 + 1).wrapping_mul(0x2545_f491_4f6c_dd1d));
                start.wait();
                for _ in 0..ops {
                    if think > 0 {
                        std::thread::sleep(rng.exp(think));
                    }
                    let t = Instant::now();
                    journal.append(&rec)?;
                    journal.sync()?;
                    times.push(t.elapsed().as_secs_f64() * 1e3);
                }
                Ok::<_, storage::StoreError>(times)
            })
        })
        .collect();
    start.wait();
    let t0 = Instant::now();
    let mut all = Vec::with_capacity(clients * ops);
    for t in threads {
        match t.join().expect("a client panicked") {
            Ok(times) => all.extend(times),
            Err(e) => {
                eprintln!("client: {e}");
                std::process::exit(1)
            }
        }
    }
    let wall = t0.elapsed().as_secs_f64();
    all.sort_by(f64::total_cmp);
    let at = |q: f64| all[((all.len() - 1) as f64 * q).round() as usize];
    println!(
        "clients={clients} think_us={think} ops={} wall_s={wall:.3} syncs_per_s={:.1} mean_ms={:.3} p50_ms={:.3} p99_ms={:.3}",
        all.len(),
        all.len() as f64 / wall,
        all.iter().sum::<f64>() / all.len() as f64,
        at(0.50),
        at(0.99)
    );
}

/// A small random source with a seed (xorshift).
struct Rng(u64);

impl Rng {
    /// A time from an exponential distribution with a mean of `mean_us`.
    fn exp(&mut self, mean_us: u64) -> Duration {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        // A value in (0, 1].
        let u = ((self.0 >> 11) + 1) as f64 / (1u64 << 53) as f64;
        Duration::from_secs_f64(-u.ln() * mean_us as f64 / 1e6)
    }
}
