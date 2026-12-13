//! Many writers, collectors, readers and a deleter, with faults from a seed.
//!
//! `MODEL_SEED=n` runs one seed and prints its calls. `MODEL_RUNS=n` sets how
//! many seeds run.

use storage_engine::conformance::model::{random_run, rates_of};

fn var(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

#[test]
fn nothing_published_is_lost_and_nothing_dead_stays() {
    if let Some(seed) = var("MODEL_SEED") {
        let (wrong, sim, _) = random_run(seed, rates_of(seed));
        sim.trace().iter().for_each(|l| println!("{l}"));
        assert!(wrong.is_empty(), "seed {seed}: {wrong:#?}");
        return;
    }
    let runs = var("MODEL_RUNS").unwrap_or(12);
    let first = var("MODEL_FIRST").unwrap_or(0);
    let (mut published, mut snapshots, mut adopted, mut copied, mut taken, mut reads, mut rounds, mut removed) = (0, 0, 0, 0, 0, 0, 0, 0);
    let mut list_crashes = 0;
    let mut bad = Vec::new();
    for seed in first..first + runs {
        let (wrong, _, log) = random_run(seed, rates_of(seed));
        published += log.published;
        snapshots += log.snapshots;
        adopted += log.adopted;
        copied += log.copied;
        taken += log.taken;
        reads += log.reads;
        rounds += log.rounds;
        removed += log.removed;
        list_crashes += log.list_crashes;
        if !wrong.is_empty() {
            println!("seed {seed}: {wrong:#?}");
            bad.push(seed);
            if bad.len() >= 5 {
                break;
            }
        }
    }
    println!(
        "seeds {first}..{}: {published} published ({snapshots} with a snapshot object, \
         {adopted} of them from a held commit, {copied} of these with copies), {taken} taken, {reads} reads, {rounds} rounds, \
         {removed} packs removed, {list_crashes} branch writers died after a list write",
        first + runs
    );
    assert!(bad.is_empty(), "seeds {bad:?}");
    assert!(published > runs && reads > 0 && rounds > 0 && removed > 0);
    assert!(snapshots > 0, "no tag with a snapshot object");
    assert!(adopted > 0, "no snapshot tag from a held commit");
    // #540: the copy path of a tag from a held commit ran.
    assert!(runs < 100 || copied > 0, "no snapshot tag from a held commit copied objects");
    // D-10: a branch writer died between its list write and its swap.
    assert!(runs < 100 || list_crashes > 0, "no branch writer died after a list write");
}
