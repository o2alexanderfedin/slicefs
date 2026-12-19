//! Load for the journal sync (#716): N client threads share one journal. Each
//! client appends a record of 4 KiB and then calls `sync`, many times. The
//! journal uses the full sync on a real folder. It runs by hand, never in
//! `cargo test`; `scripts/journal-sync/ab.sh` drives it.
//!
//! ```text
//! journal_sync_bench DIR CLIENTS OPS_PER_CLIENT
//! ```
//!
//! DIR must not hold a journal yet. The result is one line on stdout:
//! `clients=N ops=N wall_s=X syncs_per_s=X mean_ms=X p50_ms=X p99_ms=X`.
//! The time of one op is the time of its `append` and its `sync`: with the
//! old code an `append` can wait for the sync of another client.
//! `syncs_per_s` is all `sync` calls over the wall time. A bad argument
//! exits 2, a journal failure exits 1.

use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::time::Instant;
use storage::{FileJournal, Journal};

const RECORD: usize = 4096;

fn usage() -> ! {
    eprintln!("usage: journal_sync_bench DIR CLIENTS OPS_PER_CLIENT");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, clients, ops] = &args[..] else { usage() };
    let dir = PathBuf::from(dir);
    let clients: usize = clients.parse().unwrap_or_else(|_| usage());
    let ops: usize = ops.parse().unwrap_or_else(|_| usage());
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
                start.wait();
                for _ in 0..ops {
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
        "clients={clients} ops={} wall_s={wall:.3} syncs_per_s={:.1} mean_ms={:.3} p50_ms={:.3} p99_ms={:.3}",
        all.len(),
        all.len() as f64 / wall,
        all.iter().sum::<f64>() / all.len() as f64,
        at(0.50),
        at(0.99)
    );
}
