//! One fault at each single call of one actor, while the others go on. After
//! each run the checker of the model looks at the whole store.
//!
//! `EACH_STEP_SEEDS=n` runs more seeds.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage_engine::Writer;
use storage_engine::conformance::model::{
    Shared, branch_writer, check_end, collector, collector_with, delta_writer, deleter, index_options, reader, store,
    tag_writer,
};
use storage_engine::conformance::sim::{Fate, Host, Sim};
use storage_engine::conformance::{Rng, put_tree, shape};

const TAG: usize = 0;
const BRANCH: usize = 1;
const BRANCH_2: usize = 2;
const COLLECTOR: usize = 3;
const COLLECTOR_2: usize = 4;
const DELETER: usize = 6;

fn fates() -> Vec<Fate> {
    // Shorter and longer than the time after which a process counts as dead.
    let (short, long) = (Duration::from_secs(20), Duration::from_secs(200));
    vec![
        Fate::Kill,
        Fate::KillAfter,
        Fate::KillLate(long),
        Fate::Transient,
        Fate::Lost,
        Fate::Late(short),
        Fate::Late(long),
        Fate::Stall(short),
        Fate::Stall(long),
    ]
}

/// A store with a tag, a deleted tag, and objects that nobody published. Then
/// the actors run. Gives the calls of each actor, and what is wrong. With
/// `index`, the branch writers write a delta of the store index after each
/// commit and the first collector has low rebuild limits (#709).
/// The last result is the numbers of the calls of `target` that touch the
/// store index: a value call of its space (`sindex`) or a call on a snapshot
/// object (the runs, filters and deltas are snapshot objects).
fn run(target: usize, at: u64, fate: Fate, seed: u64, index: bool) -> (Vec<u64>, Vec<String>, Arc<Sim>, Vec<u64>) {
    let sim = Sim::new(seed, |_, _| Fate::Go);
    let s = store(&sim.outside());
    let mut rng = Rng::new(seed);
    for n in 0..4 {
        let w = Writer::open(&s).unwrap();
        let root = put_tree(&w, &shape(&mut rng, 30), &mut || Ok(())).unwrap();
        if n < 2 {
            w.publish(&format!("t9{n}"), root, 2, b"").unwrap();
        } else {
            w.flush().unwrap();
        }
        w.close().unwrap();
    }
    s.delete_tag("t90").unwrap();
    let touched = Arc::new(Mutex::new(Vec::new()));
    let seen = touched.clone();
    sim.plan(move |c, _| {
        if c.actor == target && (c.key.starts_with("sindex") || c.op.starts_with("snap_")) {
            seen.lock().unwrap().push(c.number);
        }
        match c.actor == target && c.number == at {
            // These have no meaning for a call that only looks.
            true if !c.change && matches!(fate, Fate::Lost | Fate::Late(_)) => Fate::Transient,
            true if !c.change && matches!(fate, Fate::KillLate(_) | Fate::KillAfter) => Fate::Kill,
            true => fate,
            false => Fate::Go,
        }
    });
    let log = Shared::default();
    let l = || log.clone();
    let (a, b, c, d, e, f, g) = (l(), l(), l(), l(), l(), l(), l());
    let calls = sim.run(vec![
        Box::new(move |h: Arc<Host>| tag_writer(h, a, seed * 10 + 1, 2)),
        Box::new(move |h| match index {
            true => delta_writer(h, b, "b", seed * 10 + 2, 3),
            false => branch_writer(h, b, "b", seed * 10 + 2, 3),
        }),
        Box::new(move |h| match index {
            true => delta_writer(h, c, "b", seed * 10 + 3, 2),
            false => branch_writer(h, c, "b", seed * 10 + 3, 2),
        }),
        Box::new(move |h| match index {
            true => collector_with(h, d, 4, &index_options()),
            false => collector(h, d, 4),
        }),
        Box::new(move |h| collector(h, e, 3)),
        Box::new(move |h| reader(h, f, seed * 10 + 4, 4)),
        Box::new(move |h| deleter(h, g, seed * 10 + 5, 2)),
    ]);
    let wrong = check_end(&sim, &log);
    let touched = std::mem::take(&mut *touched.lock().unwrap());
    (calls, wrong, sim, touched)
}

fn each(target: usize, every: u64) {
    each_with(target, every, false);
}

fn each_with(target: usize, every: u64, index: bool) {
    let seeds: u64 = std::env::var("EACH_STEP_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let every = if seeds > 1 { 1 } else { every };
    let mut bad = Vec::new();
    let mut runs = 0;
    for seed in 1..=seeds {
        let (calls, wrong, _, touched) = run(target, u64::MAX, Fate::Go, seed, index);
        assert!(wrong.is_empty(), "no fault, seed {seed}: {wrong:#?}");
        let calls = calls[target];
        assert!(calls > 1);
        let fates = fates();
        // With the index: the calls that touch it, each one.
        let ats: Vec<u64> = match index {
            true => touched,
            false => (0..calls).collect(),
        };
        assert!(!ats.is_empty());
        if index {
            println!("actor {target}: {} of {calls} calls touch the store index", ats.len());
        }
        for at in ats {
            for (i, fate) in fates.iter().enumerate() {
                // A short run takes some of the pairs, others for each seed.
                if !(at * 7 + i as u64 + seed).is_multiple_of(every) {
                    continue;
                }
                runs += 1;
                let (_, wrong, sim, _) = run(target, at, *fate, seed, index);
                if !wrong.is_empty() {
                    println!("seed {seed}, call {at} of actor {target}, {fate:?}: {wrong:#?}");
                    if std::env::var_os("EACH_STEP_TRACE").is_some() {
                        sim.trace().iter().for_each(|l| println!("{l}"));
                    }
                    bad.push((seed, at, *fate));
                }
                assert!(bad.len() < 3, "{bad:?}");
            }
        }
    }
    println!("actor {target}: {runs} runs, seeds 1..={seeds}");
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn a_writer_of_tags() {
    each(TAG, 8);
}

#[test]
fn a_writer_of_a_branch() {
    each(BRANCH, 24);
}

#[test]
fn a_second_writer_of_a_branch() {
    each(BRANCH_2, 24);
}

#[test]
fn a_collector() {
    each(COLLECTOR, 24);
}

#[test]
fn a_second_collector() {
    each(COLLECTOR_2, 24);
}

#[test]
fn somebody_who_deletes_tags() {
    each(DELETER, 1);
}

/// The store index (#709): a fault at each call of the collector that
/// touches the index (the key lists, the build, the manifest swap, each
/// delete). With a step of 6 below 9 fates, each such call gets one or two.
#[test]
fn a_collector_of_the_store_index() {
    each_with(COLLECTOR, 6, true);
}

/// The store index (#709): a fault at each call of a branch writer that
/// touches the index (the delta object and its key, and its other snapshot
/// objects); each such call gets three of the 9 fates.
#[test]
fn a_writer_of_deltas() {
    each_with(BRANCH, 3, true);
}
