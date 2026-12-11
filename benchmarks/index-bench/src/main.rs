//! Measure the lookups of the engine index (#227).
//!
//! ```text
//! index-bench [--sizes N,N] [--in-ram N] [--lookups N]
//! ```
//!
//! For each size the tool adds that many ids to a new index, then looks up
//! `--lookups` ids that are in it (hit) and `--lookups` ids that are not
//! (miss). Every answer is checked: a wrong answer exits 1.

use std::process::exit;
use std::sync::Arc;
use std::time::Instant;
use storage::TempScratch;
use storage_engine::index::Index;
use storage_engine::{object_id, Loc, ObjectId};

struct Args {
    sizes: Vec<u64>,
    in_ram: usize,
    lookups: u64,
}

fn bad(msg: &str) -> ! {
    eprintln!("index-bench: {msg}");
    exit(1)
}

fn num<T: std::str::FromStr>(flag: &str, v: Option<String>) -> T {
    let v = v.unwrap_or_else(|| bad(&format!("{flag} needs a value")));
    v.parse().unwrap_or_else(|_| bad(&format!("{flag}: not a number: {v}")))
}

fn parse() -> Args {
    let mut a = Args { sizes: vec![1_000_000, 4_000_000], in_ram: 32_768, lookups: 200_000 };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--sizes" => {
                let v: String = num(&flag, it.next());
                a.sizes = v.split(',').map(|s| num(&flag, Some(s.to_string()))).collect();
            }
            "--in-ram" => a.in_ram = num(&flag, it.next()),
            "--lookups" => a.lookups = num(&flag, it.next()),
            _ => bad(&format!("unknown flag {flag}")),
        }
    }
    if a.sizes.is_empty() || a.sizes.contains(&0) || a.in_ram == 0 || a.lookups == 0 {
        bad("sizes, --in-ram and --lookups must be above 0");
    }
    a
}

fn id(i: u64) -> ObjectId {
    object_id(&i.to_le_bytes())
}

fn loc(i: u64) -> Loc {
    Loc { pack: i, off: i as u32, stored: 1, raw: 2, kind: 0 }
}

/// Looks up the ids and checks each answer; gives ns per lookup.
fn time(ix: &Index, ids: &[(ObjectId, Option<Loc>)]) -> f64 {
    let t = Instant::now();
    for (id, want) in ids {
        let got = ix.find(id).unwrap_or_else(|e| bad(&format!("find: {e:?}")));
        if got != *want {
            eprintln!("index-bench: wrong answer for {id:?}: {got:?}, not {want:?}");
            exit(1);
        }
    }
    t.elapsed().as_nanos() as f64 / ids.len() as f64
}

fn main() {
    let a = parse();
    for &n in &a.sizes {
        let entries: Vec<(ObjectId, Loc)> = (0..n).map(|i| (id(i), loc(i))).collect();
        let hits: Vec<(ObjectId, Option<Loc>)> =
            (0..a.lookups).map(|k| k * n / a.lookups).map(|i| (id(i), Some(loc(i)))).collect();
        let misses: Vec<(ObjectId, Option<Loc>)> = (n..n + a.lookups).map(|i| (id(i), None)).collect();
        let dir = tempfile::tempdir().unwrap_or_else(|e| bad(&format!("temp dir: {e}")));

        let t = Instant::now();
        let mut ix = Index::new(Arc::new(TempScratch::new(dir.path())), a.in_ram);
        for (id, l) in entries {
            ix.add(id, l).unwrap_or_else(|e| bad(&format!("add: {e:?}")));
        }
        println!("size ids={n} in_ram={} build_ms={}", a.in_ram, t.elapsed().as_millis());

        for (kind, ids) in [("hit_warm", &hits), ("miss_warm", &misses)] {
            time(&ix, ids);
            let ns = time(&ix, ids);
            println!("lookup ids={n} kind={kind} ns_per_op={ns:.1}");
        }
    }
}
