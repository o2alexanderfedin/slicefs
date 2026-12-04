//! Many writers, collectors, readers and a deleter, with faults from a seed.
//!
//! `MODEL_SEED=n` runs one seed and prints its calls. `MODEL_RUNS=n` sets how
//! many seeds run.

use storage_engine::conformance::model::{Rates, random_run};

const CALM: Rates = Rates {
    transient: 0,
    lost: 0,
    late: 0,
    kill: 0,
    stall: 0,
};

fn rates(seed: u64) -> Rates {
    match seed % 4 {
        0 => CALM,
        1 => Rates { stall: 40, ..CALM },
        2 => Rates {
            transient: 60,
            lost: 60,
            late: 60,
            ..CALM
        },
        _ => Rates {
            transient: 100,
            lost: 100,
            late: 100,
            kill: 250,
            stall: 100,
        },
    }
}

fn var(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

#[test]
fn nothing_published_is_lost_and_nothing_dead_stays() {
    if let Some(seed) = var("MODEL_SEED") {
        let (wrong, sim, _) = random_run(seed, rates(seed));
        sim.trace().iter().for_each(|l| println!("{l}"));
        assert!(wrong.is_empty(), "seed {seed}: {wrong:#?}");
        return;
    }
    let runs = var("MODEL_RUNS").unwrap_or(12);
    let first = var("MODEL_FIRST").unwrap_or(0);
    let (mut published, mut taken, mut reads, mut rounds, mut removed) = (0, 0, 0, 0, 0);
    let mut bad = Vec::new();
    for seed in first..first + runs {
        let (wrong, _, log) = random_run(seed, rates(seed));
        published += log.published;
        taken += log.taken;
        reads += log.reads;
        rounds += log.rounds;
        removed += log.removed;
        if !wrong.is_empty() {
            println!("seed {seed}: {wrong:#?}");
            bad.push(seed);
            if bad.len() >= 5 {
                break;
            }
        }
    }
    println!(
        "seeds {first}..{}: {published} published, {taken} taken, {reads} reads, \
         {rounds} rounds, {removed} packs removed",
        first + runs
    );
    assert!(bad.is_empty(), "seeds {bad:?}");
    assert!(published > runs && reads > 0 && rounds > 0 && removed > 0);
}
