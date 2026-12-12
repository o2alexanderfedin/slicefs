//! Many writers, a collector, readers and a deleter on one store, and a checker:
//!
//! - Each tag and each head that somebody can see reads back whole.
//! - Each tag has one winner, and a publish with Ok is there.
//! - A commit with Ok is never lost, and no number of a branch has two.
//! - Nothing live is deleted. Dead data is gone in the end.

use super::sim::{Fate, Host, Sim};
use super::{Rng, TestRefs, put_tree, read_all, root_of_with, shape};
use crate::store::{Clock, Store, Tuning};
use crate::{CollectOptions, Error, Reader, Writer, collect};
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::{SharedPacks, Values};

/// Very small sizes, and a list page of two keys.
pub fn tuning() -> Tuning {
    Tuning {
        pack_bytes: 700,
        // The objects of the tests are small. A pack holds one and its table.
        max_object: 400,
        pack_objects: 8,
        index_in_ram: 9,
        // Four pages, so that the suites evict.
        index_cache: 16 << 10,
        parallel: 1,
        read_gap: 50,
        read_bytes: 300,
        expire: Duration::from_secs(60),
        renew: Duration::from_secs(5),
        poll: Duration::from_secs(1),
        page: 2,
        ..Tuning::default()
    }
}

/// A round that copies each pack with a dead byte.
pub fn options() -> CollectOptions {
    CollectOptions {
        dead_one_of: u64::MAX,
        small_packs: 4,
        ..CollectOptions::default()
    }
}

/// The store as a host sees it.
pub fn store(host: &Arc<Host>) -> Store {
    let packs: Arc<dyn SharedPacks> = host.clone();
    let values: Arc<dyn Values> = host.clone();
    let clock: Arc<dyn Clock> = host.clone();
    Store {
        packs,
        values,
        scratch: std::env::temp_dir(),
        clock,
        ids: {
            let host = host.clone();
            Arc::new(move || Ok(host.number()))
        },
        t: tuning(),
        hasher: host.hasher(),
        lease_home: None,
        holds: Default::default(),
    }
}

/// What the actors learned.
#[derive(Default)]
pub struct Log {
    /// The tags that a publish with Ok made, and their marks.
    pub tags: BTreeMap<String, u128>,
    /// The tags that somebody may have deleted.
    pub deleted: BTreeSet<String>,
    /// The commits with Ok, by branch and number.
    pub commits: BTreeMap<(String, u64), u128>,
    /// What must not happen.
    pub wrong: Vec<String>,
    pub published: u64,
    pub taken: u64,
    pub reads: u64,
    pub rounds: u64,
    pub removed: u64,
}

pub type Shared = Arc<Mutex<Log>>;

fn note(log: &Shared, f: impl FnOnce(&mut Log)) {
    f(&mut log.lock().unwrap_or_else(|e| e.into_inner()));
}

/// An error that a fault can cause. All others are wrong.
fn fine(host: &Arc<Host>, e: &Error) -> bool {
    let may = !matches!(
        e,
        Error::Corrupt(_) | Error::Missing(_) | Error::BadInput(_)
    );
    may || host.is_killed()
}

fn check(log: &Shared, host: &Arc<Host>, what: &str, e: &Error) {
    if !fine(host, e) {
        note(log, |l| l.wrong.push(format!("{what}: {e}")));
    }
}

/// Publishes tags. Other writers want the same names.
pub fn tag_writer(host: Arc<Host>, log: Shared, seed: u64, builds: u64) {
    let store = store(&host);
    let mut rng = Rng::new(seed);
    for _ in 0..builds {
        let r = (|| {
            let w = Writer::open(&store)?;
            for _ in 0..1 + rng.below(2) {
                let shape = shape(&mut rng, 30);
                let root = put_tree(&w, &shape, &mut || match rng.below(3) {
                    0 => w.renew(),
                    _ => Ok(()),
                })?;
                let name = format!("t{}", rng.below(12));
                if rng.below(2) == 0 {
                    store.clock.sleep(Duration::from_secs(rng.below(20)));
                    w.renew()?;
                }
                let mut done = w.publish(&name, root, 2, b"");
                for _ in 0..4 {
                    if !matches!(done, Err(Error::Unfinished(_))) {
                        break;
                    }
                    done = w.publish(&name, root, 2, b"");
                }
                match done {
                    Ok(c) => note(&log, |l| {
                        l.published += 1;
                        if let Some(old) = l.tags.insert(name.clone(), c.mark)
                            && old != c.mark
                        {
                            l.wrong.push(format!("{name} has two winners"));
                        }
                    }),
                    Err(Error::NameTaken) => note(&log, |l| l.taken += 1),
                    Err(e) => return Err(e),
                }
            }
            match rng.below(3) {
                // As a process that ends with no word.
                0 => Ok(()),
                _ => w.close(),
            }
        })();
        if let Err(e) = r {
            check(&log, &host, "tag writer", &e);
        }
    }
}

/// Commits to one branch, many times.
pub fn branch_writer(host: Arc<Host>, log: Shared, branch: &str, seed: u64, commits: u64) {
    let store = store(&host);
    let mut rng = Rng::new(seed);
    let mut left = commits;
    let mut opens = 0;
    while left > 0 && opens < 6 && !host.is_killed() {
        opens += 1;
        let r = (|| {
            let w = Writer::open_branch(&store, branch, &mut |_, _| Ok(()))?;
            while left > 0 {
                left -= 1;
                // A stream that goes over a commit of the other data.
                let stream = (rng.below(3) == 0).then(|| w.stream());
                let early = shape(&mut rng, 30);
                let early_root = put_tree(&w, &early, &mut || Ok(()))?;
                let tree = shape(&mut rng, 30);
                let root = put_tree(&w, &tree, &mut || match rng.below(4) {
                    0 => w.renew(),
                    _ => Ok(()),
                })?;
                commit(&store, &w, &log, branch, root)?;
                store.clock.sleep(Duration::from_secs(rng.below(8)));
                w.renew()?;
                if stream.is_some() {
                    // Its data is safe until the next commit needs it.
                    commit(&store, &w, &log, branch, early_root)?;
                    drop(stream);
                }
                if rng.below(4) == 0 {
                    w.refresh()?;
                }
            }
            match rng.below(3) {
                0 => Ok(()),
                _ => w.close(),
            }
        })();
        if let Err(e) = r {
            check(&log, &host, "branch writer", &e);
        }
    }
}

fn commit(
    store: &Store,
    w: &Writer,
    log: &Shared,
    branch: &str,
    root: crate::ObjectId,
) -> crate::Result<()> {
    let mut done = w.commit(root, 2, b"");
    for _ in 0..4 {
        if !matches!(done, Err(Error::Unfinished(_))) {
            break;
        }
        done = w.commit(root, 2, b"");
    }
    let c = done?;
    let _ = store;
    note(log, |l| {
        l.published += 1;
        let at = (branch.to_string(), c.number);
        if l.commits
            .insert(at, c.mark)
            .is_some_and(|old| old != c.mark)
        {
            l.wrong
                .push(format!("{branch} {} has two commits", c.number));
        }
    });
    Ok(())
}

/// Collects, again and again.
pub fn collector(host: Arc<Host>, log: Shared, rounds: u64) {
    let store = store(&host);
    for _ in 0..rounds {
        match collect(&store, &TestRefs, &options()) {
            Ok(c) => note(&log, |l| {
                l.rounds += 1;
                l.removed += c.packs;
            }),
            Err(e) => check(&log, &host, "collector", &e),
        }
        store.clock.sleep(Duration::from_secs(3));
    }
}

/// Reads all that it can see, all the time.
pub fn reader(host: Arc<Host>, log: Shared, seed: u64, rounds: u64) {
    let store = store(&host);
    let mut rng = Rng::new(seed);
    for _ in 0..rounds {
        let r = (|| {
            let mut names = store.list_tags("", None, 100)?;
            names.extend(store.list_branches("", None, 100)?);
            if names.is_empty() {
                return Ok(());
            }
            let name = &names[rng.below(names.len() as u64) as usize];
            let reader = match name.starts_with('t') {
                true => Reader::open_tag(&store, name, true)?,
                false => Reader::open_branch(&store, name, true)?,
            };
            store.clock.sleep(Duration::from_secs(rng.below(10)));
            match read_all(&reader) {
                Ok(_) => {
                    note(&log, |l| l.reads += 1);
                    reader.close()
                }
                // Only a reader that slept too long may lose its commit.
                Err(e) => match (reader.renew(), &e) {
                    (Err(Error::LeaseLost), _) => Ok(()),
                    _ => Err(e),
                },
            }
        })();
        if let Err(e) = r {
            check(&log, &host, "reader", &e);
        }
        store.clock.sleep(Duration::from_secs(1));
    }
}

/// Deletes tags.
pub fn deleter(host: Arc<Host>, log: Shared, seed: u64, rounds: u64) {
    let store = store(&host);
    let mut rng = Rng::new(seed);
    for _ in 0..rounds {
        store.clock.sleep(Duration::from_secs(rng.below(15)));
        let r = store.list_tags("", None, 100).and_then(|names| {
            let Some(name) = names.get(rng.below(names.len() as u64) as usize) else {
                return Ok(());
            };
            note(&log, |l| {
                l.deleted.insert(name.clone());
            });
            store.delete_tag(name)
        });
        if let Err(e) = r {
            check(&log, &host, "deleter", &e);
        }
    }
}

/// Looks at the store after all actors have ended. First what is there must be
/// right. Then, after some rounds, only what is live may be left.
pub fn check_end(sim: &Arc<Sim>, log: &Shared) -> Vec<String> {
    sim.plan(|_, _| Fate::Go);
    sim.land_all();
    let store = store(&sim.outside());
    let mut wrong = std::mem::take(&mut log.lock().unwrap_or_else(|e| e.into_inner()).wrong);
    for when in ["at the end", "after the first rounds", "after all rounds"] {
        wrong.extend(check_reads(&store, log, when));
        for _ in 0..2 {
            if let Err(e) = collect(&store, &TestRefs, &options()) {
                wrong.push(format!("{when}: collect: {e}"));
            }
            // A round never waits for a hold: a hold of a dead reader ends in
            // the round that sees its record unchanged for `expire`.
            store.clock.sleep(store.t.expire + store.t.poll);
        }
    }
    // Only live objects are left.
    let mut live = BTreeSet::new();
    let refs = all_readers(&store, "leak", &mut wrong);
    for r in refs {
        let mut add = |id: &crate::ObjectId, _: u8, _: &[u8]| {
            live.insert(*id);
            Ok(())
        };
        if let Err(e) = crate::walk(&r, &TestRefs, &mut add) {
            wrong.push(format!("the end: {e}"));
        }
    }
    let mut left = BTreeSet::new();
    for p in sim.pack_names() {
        match store.table(p) {
            Ok(Some(t)) => left.extend(t.entries.into_iter().map(|(id, _)| id)),
            _ => wrong.push(format!("{p} does not read")),
        }
    }
    if left != live {
        let (l, n) = (left.len(), live.len());
        wrong.push(format!("{l} objects are left, {n} are live"));
    }
    for (space, what) in [
        (storage::Space::Lease, "lease"),
        (storage::Space::Moved, "moved pack"),
    ] {
        match store.values.list(space, "", None, 10) {
            Ok(k) if k.is_empty() => {}
            // A commit can still name a moved pack.
            Ok(_) if space == storage::Space::Moved => {}
            r => wrong.push(format!("a {what} is left: {r:?}")),
        }
    }
    wrong
}

fn all_readers(store: &Store, when: &str, wrong: &mut Vec<String>) -> Vec<Reader> {
    let mut out = Vec::new();
    let names = store.list_tags("", None, 1000).and_then(|t| {
        let b = store.list_branches("", None, 1000)?;
        Ok((t, b))
    });
    let (tags, branches) = match names {
        Ok(n) => n,
        Err(e) => {
            wrong.push(format!("{when}: list: {e}"));
            return out;
        }
    };
    for t in tags {
        match Reader::open_tag(store, &t, false) {
            Ok(r) => out.push(r),
            Err(e) => wrong.push(format!("{when}: tag {t}: {e}")),
        }
    }
    for b in branches {
        match Reader::open_branch(store, &b, false) {
            Ok(r) => out.push(r),
            // Nobody committed.
            Err(Error::NotFound) => {}
            Err(e) => wrong.push(format!("{when}: branch {b}: {e}")),
        }
    }
    out
}

fn check_reads(store: &Store, log: &Shared, when: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    for r in all_readers(store, when, &mut wrong) {
        if let Err(e) = read_all(&r) {
            let root = r.commit().root.to_hex();
            wrong.push(format!("{when}: root {}: {e}", &root[..12]));
        }
    }
    let l = log.lock().unwrap_or_else(|e| e.into_inner());
    for (name, mark) in &l.tags {
        match store.tag(name) {
            Ok(c) if c.mark == *mark => {}
            Err(Error::NotFound) if l.deleted.contains(name) => {}
            r => wrong.push(format!("{when}: tag {name}: {r:?}")),
        }
    }
    let mut last: BTreeMap<&str, (u64, u128)> = BTreeMap::new();
    for ((branch, n), mark) in &l.commits {
        last.insert(branch, (*n, *mark));
    }
    for (branch, (n, mark)) in last {
        match store.branch(branch) {
            Ok(c) if c.number > n || c.mark == mark => {}
            r => wrong.push(format!("{when}: branch {branch} lost commit {n}: {r:?}")),
        }
    }
    wrong
}

/// How often faults come, as one of so many calls. 0: never.
#[derive(Clone, Copy, Debug)]
pub struct Rates {
    pub transient: u64,
    pub lost: u64,
    pub late: u64,
    pub kill: u64,
    pub stall: u64,
}

/// No faults.
pub const CALM: Rates = Rates {
    transient: 0,
    lost: 0,
    late: 0,
    kill: 0,
    stall: 0,
};

/// The faults of a seed: calm, stalls, lost answers, or all kinds.
pub fn rates_of(seed: u64) -> Rates {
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

/// A run with many actors. Gives what is wrong, and the log.
pub fn random_run(seed: u64, rates: Rates) -> (Vec<String>, Arc<Sim>, Log) {
    random_run_with(DEFAULT_HASHER, seed, rates)
}

/// The same, in a store with this hash.
pub fn random_run_with(
    hasher: &'static dyn ObjectHasher,
    seed: u64,
    rates: Rates,
) -> (Vec<String>, Arc<Sim>, Log) {
    let sim = Sim::new(seed, move |c, rng| {
        let mut hit = |n: u64| n > 0 && rng.below(n) == 0;
        if hit(rates.stall) {
            return Fate::Stall(Duration::from_secs(rng.below(180)));
        }
        let mut hit = |n: u64| n > 0 && rng.below(n) == 0;
        if hit(rates.transient) {
            return Fate::Transient;
        }
        if hit(rates.kill) {
            return match (c.change, rng.below(3)) {
                (true, 0) => Fate::KillAfter,
                (true, 1) => Fate::KillLate(Duration::from_secs(rng.below(300))),
                _ => Fate::Kill,
            };
        }
        if c.change && hit(rates.lost) {
            return Fate::Lost;
        }
        if c.change && hit(rates.late) {
            return Fate::Late(Duration::from_secs(rng.below(300)));
        }
        Fate::Go
    });
    sim.set_hasher(hasher);
    let log: Shared = Arc::default();
    type Run = Box<dyn FnOnce(Arc<Host>) + Send>;
    let mut actors: Vec<Run> = Vec::new();
    let l = |log: &Shared| log.clone();
    for i in 0..4 {
        let log = l(&log);
        actors.push(Box::new(move |h| tag_writer(h, log, seed * 100 + i, 4)));
    }
    for i in 0..3 {
        // Two of them want the same branch.
        let (log, name) = (l(&log), format!("b{}", i / 2));
        let f = move |h| branch_writer(h, log, &name, seed * 100 + 50 + i, 4);
        actors.push(Box::new(f));
    }
    for _ in 0..2 {
        let log = l(&log);
        actors.push(Box::new(move |h| collector(h, log, 8)));
    }
    for i in 0..2 {
        let log = l(&log);
        actors.push(Box::new(move |h| reader(h, log, seed * 100 + 80 + i, 8)));
    }
    let del = l(&log);
    actors.push(Box::new(move |h| deleter(h, del, seed * 100 + 90, 4)));
    sim.run(actors);
    let wrong = check_end(&sim, &log);
    let log = std::mem::take(&mut *log.lock().unwrap_or_else(|e| e.into_inner()));
    (wrong, sim, log)
}

/// The root of a shape is the one of the tree that is put. For tests.
pub fn same_root(w: &Writer, rng: &mut Rng) -> crate::Result<bool> {
    let s = shape(rng, 30);
    Ok(put_tree(w, &s, &mut || Ok(()))? == root_of_with(w.hasher(), &s))
}
