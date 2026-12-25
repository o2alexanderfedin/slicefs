//! Many writers, a collector, readers and a deleter on one store, and a checker:
//!
//! - Each tag and each head that somebody can see reads back whole.
//! - Each tag has one winner, and a publish with Ok is there.
//! - A commit with Ok is never lost, and no number of a branch has two.
//! - Nothing live is deleted. Dead data is gone in the end, except dead
//!   objects in the packs of a live snapshot tag (they stay whole, O1).
//! - A collector round deletes no pack and no snapshot object of a snapshot
//!   tag that is live over the whole round.
//! - No live snapshot tag names a doomed or deleted pack, also a tag made from
//!   a held plain commit (`publish_from_with_snapshot`, #531).
//! - The pack list of each live commit reads whole: no index or page of it
//!   is gone (D-10). Lists have pages of a few packs, so consecutive commits
//!   share pages, and a branch writer can die between the write of its list
//!   objects and the swap that names them.
//! - The store index (#709): an object that an index key names is no stray
//!   snapshot object, no index object keeps a dead pack, and each entry of
//!   the index that names a pack that is there names one that has the object.
//!   A run with the index has branch writers that write a delta after each
//!   commit and a collector with low rebuild limits.
//! - The writers of one store process (MULTI-01 of Phase 60, E1 of Phase 61):
//!   in a sibling run ([`sibling_run`]) two branch writers of one process
//!   share one sibling set, so a put of one finds the durable packs of the
//!   other, beside collectors and faults. A kill of the process ends both.

use super::sim::{Fate, Host, Sim};
use super::{Rng, TestRefs, put_tree, read_all, root_of_with, shape};
use crate::pack_list::{PackListCfg, commit_objects, commit_pack_vec};
use crate::record::Commit;
use crate::store::{Clock, Store, Tuning};
use crate::{CollectOptions, Error, Reader, Writer, collect};
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use storage::{ErrorKind, PackName, SharedPacks, SnapName, Values};

/// Very small sizes, a list page of two keys, and pack-list pages of a few
/// packs (D-10).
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
        pack_list: PackListCfg { cut_one_in: 4, max_entries: 8 },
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

/// A round with the store index build on and low rebuild limits (D7): two
/// delta keys start a rebuild.
pub fn index_options() -> CollectOptions {
    CollectOptions {
        index_build: true,
        index_rebuild_keys: 2,
        ..options()
    }
}

/// The store as a host sees it, with the sibling set of the process of the
/// host ([`Host::siblings`]): `None` for an actor that is a process of its
/// own.
pub fn sibling_store(host: &Arc<Host>) -> Store {
    Store { siblings: host.siblings(), ..store(host) }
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
        bad: Default::default(),
        codecs: Default::default(),
        buffers: Default::default(),
        busy: Default::default(),
        progress: Default::default(),
        stop: Default::default(),
        siblings: None,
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
    /// Tags published with a snapshot object.
    pub snapshots: u64,
    /// Snapshot tags made from a held commit.
    pub adopted: u64,
    /// Of them, the tags whose build copied objects to new packs (#540).
    pub copied: u64,
    pub taken: u64,
    pub reads: u64,
    pub rounds: u64,
    pub removed: u64,
    /// Branch writers that died right after the write of a list object
    /// (D-10): before the swap that names it.
    pub list_crashes: u64,
    /// Deltas of the store index that branch writers wrote.
    pub deltas: u64,
    /// Rounds that built a base of the store index, and the delta keys that
    /// they merged.
    pub index_builds: u64,
    pub index_merged: u64,
    /// The packs that a commit of a writer of a sibling run names and that
    /// the other writer of its process wrote: hits of the sibling lookup.
    pub sibling_hits: u64,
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
                // D-14: one tag of three gets a snapshot object.
                let snapshot = rng.below(3) == 0;
                let publish = || match snapshot {
                    true => w.publish_with_snapshot(&name, root, 2, b"", &TestRefs),
                    false => w.publish(&name, root, 2, b""),
                };
                let mut done = publish();
                for _ in 0..4 {
                    if !matches!(done, Err(Error::Unfinished(_))) {
                        break;
                    }
                    done = publish();
                }
                match done {
                    Ok(c) => note(&log, |l| {
                        l.published += 1;
                        l.snapshots += u64::from(c.snap.is_some());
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

/// Makes snapshot tags of the heads of the branches, through a hold
/// (`publish_from_with_snapshot`, #531). The names are those of the tag
/// writers.
pub fn adopter(host: Arc<Host>, log: Shared, seed: u64, rounds: u64) {
    let store = store(&host);
    let mut rng = Rng::new(seed);
    for _ in 0..rounds {
        store.clock.sleep(Duration::from_secs(rng.below(20)));
        let r = (|| {
            let branch = format!("b{}", rng.below(2));
            let from = match Reader::open_branch(&store, &branch, true) {
                // Nobody committed yet.
                Err(Error::NotFound) => return Ok(()),
                r => r?,
            };
            let head = from.commit().clone();
            let w = Writer::open_bare(&store)?;
            let name = format!("t{}", rng.below(12));
            let publish = || w.publish_from_with_snapshot(&name, &from, head.root, head.kind, b"", &TestRefs);
            let mut done = publish();
            for _ in 0..4 {
                if !matches!(done, Err(Error::Unfinished(_))) {
                    break;
                }
                done = publish();
            }
            match done {
                Ok(c) => {
                    // A store call runs before the lock of the log: the sim
                    // lets one actor run at a time, and another actor can
                    // wait for the log.
                    let packs = commit_pack_vec(&store, &c).unwrap_or_default();
                    note(&log, |l| {
                    let own = w.own_packs();
                    l.published += 1;
                    l.snapshots += u64::from(c.snap.is_some());
                    l.adopted += 1;
                    l.copied += u64::from(packs.iter().any(|p| own.contains(p)));
                    if let Some(old) = l.tags.insert(name.clone(), c.mark)
                        && old != c.mark
                    {
                        l.wrong.push(format!("{name} has two winners"));
                    }
                    })
                }
                Err(Error::NameTaken) => note(&log, |l| l.taken += 1),
                Err(e) => return Err(e),
            }
            match rng.below(3) {
                // As a process that ends with no word.
                0 => Ok(()),
                _ => w.close().and_then(|()| from.close()),
            }
        })();
        if let Err(e) = r {
            check(&log, &host, "adopter", &e);
        }
    }
}

/// Commits to one branch, many times.
pub fn branch_writer(host: Arc<Host>, log: Shared, branch: &str, seed: u64, commits: u64) {
    branch_writer_with(host, log, branch, seed, commits, false, None);
}

/// [`branch_writer`] that writes a delta of the store index after each
/// commit. Since plan 57-09 a commit of a writer that found a manifest at its
/// open writes its own delta too, so such a commit has two deltas here; this
/// one also comes from a writer that opened before the first build.
pub fn delta_writer(host: Arc<Host>, log: Shared, branch: &str, seed: u64, commits: u64) {
    branch_writer_with(host, log, branch, seed, commits, true, None);
}

/// The writer ids of the two branch writers of one process in a sibling run,
/// by their slot (0 or 1): each open of a writer adds its id.
pub type Pair = Arc<Mutex<[BTreeSet<storage::WriterId>; 2]>>;

/// [`branch_writer`] of the slot `me` of a process with two branch writers
/// ([`sibling_run`]): its store has the sibling set of the process. After
/// each commit it counts the packs that the commit names, that the other
/// writer of the process wrote, and that were not in the store at the open
/// or the last refresh of this writer ([`Log::sibling_hits`]): an open reads
/// the tables of the packs that are there, so only the sibling lookup finds
/// a later pack.
pub fn sibling_writer(host: Arc<Host>, log: Shared, branch: &str, seed: u64, commits: u64, pair: Pair, me: usize) {
    branch_writer_with(host, log, branch, seed, commits, false, Some((pair, me)));
}

/// The packs of the commit `c` that a writer of `others` wrote and that are
/// not in `known`. A read that fails counts nothing: the count is a fact of
/// the run, not a check.
fn packs_of_others(store: &Store, c: &Commit, others: &BTreeSet<storage::WriterId>, known: &BTreeSet<PackName>) -> u64 {
    let Ok(packs) = commit_pack_vec(store, c) else { return 0 };
    packs.into_iter().filter(|p| !known.contains(p) && matches!(store.table(*p), Ok(Some(t)) if others.contains(&t.origin.writer))).count() as u64
}

/// The packs in the store now; `None` when the list fails.
fn listed(store: &Store) -> Option<BTreeSet<PackName>> {
    let mut names = BTreeSet::new();
    store.packs.each(&mut |l| {
        names.insert(l.name);
        Ok(())
    }).ok()?;
    Some(names)
}

fn branch_writer_with(host: Arc<Host>, log: Shared, branch: &str, seed: u64, commits: u64, deltas: bool, pair: Option<(Pair, usize)>) {
    let store = sibling_store(&host);
    let mut rng = Rng::new(seed);
    let mut left = commits;
    let mut opens = 0;
    while left > 0 && opens < 6 && !host.is_killed() {
        opens += 1;
        let r = (|| {
            let w = Writer::open_branch(&store, branch, &mut |_, _| Ok(()))?;
            let mut known = None;
            if let Some((pair, me)) = &pair {
                pair.lock().unwrap_or_else(|e| e.into_inner())[*me].insert(w.id());
                known = listed(&store);
            }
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
                let c = commit(&store, &w, &log, branch, root)?;
                if deltas {
                    write_commit_delta(&host, &store, &w, &log, &c);
                }
                if let (Some((pair, me)), Some(known)) = (&pair, &known) {
                    let others = pair.lock().unwrap_or_else(|e| e.into_inner())[1 - *me].clone();
                    let n = packs_of_others(&store, &c, &others, known);
                    note(&log, |l| l.sibling_hits += n);
                }
                store.clock.sleep(Duration::from_secs(rng.below(8)));
                w.renew()?;
                if stream.is_some() {
                    // Its data is safe until the next commit needs it.
                    commit(&store, &w, &log, branch, early_root)?;
                    drop(stream);
                }
                if rng.below(4) == 0 {
                    w.refresh()?;
                    if pair.is_some() {
                        known = listed(&store);
                    }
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

/// Writes the delta of the store index for the packs of the commit `c`,
/// with an origin of the writer that stays in flight until the key is
/// written (the floor keeps the object). An error is checked as any other;
/// the commit stays.
fn write_commit_delta(host: &Arc<Host>, store: &Store, w: &Writer, log: &Shared, c: &Commit) {
    let r = (|| {
        let mut entries = Vec::new();
        for p in commit_pack_vec(store, c)? {
            // A pack that is gone was moved: no entry.
            if let Some(t) = store.table(p)? {
                entries.extend(t.entries.into_iter().map(|(id, l)| (id, p, l)));
            }
        }
        entries.sort_by_key(|e| e.0);
        entries.dedup_by_key(|e| e.0);
        let origin = w.take_origins(1);
        let done = crate::store_index::write_delta(store, origin[0], entries);
        w.release_origins(&origin);
        done
    })();
    match r {
        Ok(Some(_)) => note(log, |l| l.deltas += 1),
        Ok(None) => {}
        Err(e) => check(log, host, "delta", &e),
    }
}

fn commit(
    store: &Store,
    w: &Writer,
    log: &Shared,
    branch: &str,
    root: crate::ObjectId,
) -> crate::Result<Commit> {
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
    Ok(c)
}

/// Collects, again and again. After each round: a snapshot tag that has the
/// same commit before and after the round still has its object and each of
/// its packs that was there before the round (O1).
pub fn collector(host: Arc<Host>, log: Shared, rounds: u64) {
    collector_with(host, log, rounds, &options());
}

/// [`collector`] with the options `o`.
pub fn collector_with(host: Arc<Host>, log: Shared, rounds: u64, o: &CollectOptions) {
    let store = store(&host);
    for _ in 0..rounds {
        let before = snapshot_tags(&store);
        match collect(&store, &TestRefs, o) {
            Ok(c) => note(&log, |l| {
                l.rounds += 1;
                l.removed += c.packs;
                l.index_builds += u64::from(c.index == crate::IndexBuild::Built);
                l.index_merged += c.index_merged;
            }),
            Err(e) => check(&log, &host, "collector", &e),
        }
        for (name, c, packs) in before {
            let mut gone: Vec<String> = packs
                .into_iter()
                .filter(|p| matches!(store.table(*p), Ok(None)))
                .map(|p| format!("a round deleted the pack {p} of the snapshot tag {name}"))
                .collect();
            if let Some(s) = c.snap
                && matches!(snap_there(&store, s), Ok(false))
            {
                gone.push(format!("a round deleted the snapshot object of the tag {name}"));
            }
            // Only a tag that has the same commit after these reads was live
            // all the time: a read can stall while the tag is deleted.
            if !gone.is_empty() && matches!(store.tag(&name), Ok(now) if now.mark == c.mark) {
                note(&log, |l| l.wrong.extend(gone));
            }
        }
        store.clock.sleep(Duration::from_secs(3));
    }
}

/// The live tags with a snapshot object: the name, the commit, and the packs
/// of the commit that are there now. A read that fails leaves a tag out.
fn snapshot_tags(store: &Store) -> Vec<(String, Commit, Vec<PackName>)> {
    let mut out = Vec::new();
    for name in store.list_tags("", None, 100).unwrap_or_default() {
        let Ok(c) = store.tag(&name) else { continue };
        if c.snap.is_none() {
            continue;
        }
        let Ok(packs) = commit_pack_vec(store, &c) else { continue };
        let there = packs.into_iter().filter(|p| matches!(store.table(*p), Ok(Some(_)))).collect();
        out.push((name, c, there));
    }
    out
}

/// True when the snapshot object is there.
fn snap_there(store: &Store, name: SnapName) -> crate::Result<bool> {
    let mut b = [0u8; 1];
    match store.again(|| store.packs.snap_read(name, 0, &mut b)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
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
        wrong.extend(check_dictionaries(&store, when));
        for _ in 0..2 {
            if let Err(e) = collect(&store, &TestRefs, &options()) {
                wrong.push(format!("{when}: collect: {e}"));
            }
            // A round never waits for a hold: a hold of a dead reader ends in
            // the round that sees its record unchanged for `expire`.
            store.clock.sleep(store.t.expire + store.t.poll);
        }
    }
    // Only live objects are left, and dead objects in the packs of live
    // snapshot commits (they stay whole). Only named snapshot objects and
    // the pack-list objects of live commits (D-10) are left.
    let mut live = BTreeSet::new();
    let mut frozen = BTreeSet::new();
    let mut named = BTreeSet::new();
    let refs = all_readers(&store, "leak", &mut wrong);
    for r in refs {
        let c = r.commit();
        if let Err(e) = commit_objects(&store, c, &mut |n| {
            named.insert(n);
        }) {
            wrong.push(format!("the end: the list objects of a live commit: {e}"));
        }
        // Each page of the list reads (D-10). A pack of the list of a plain
        // commit can be gone: it held nothing that the commit reaches, or
        // its objects moved (a moved/ record).
        match commit_pack_vec(&store, c) {
            Ok(p) if c.snap.is_some() => frozen.extend(p),
            Ok(_) => {}
            Err(e) => wrong.push(format!("the end: the pack list of a live commit: {e}")),
        }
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
            Ok(Some(_)) if frozen.contains(&p) => {}
            Ok(Some(t)) => left.extend(t.entries.into_iter().map(|(id, _)| id)),
            _ => wrong.push(format!("{p} does not read")),
        }
    }
    if !left.is_subset(&live) {
        let dead = left.difference(&live).count();
        wrong.push(format!("{dead} dead objects are left outside the packs of snapshot tags"));
    }
    let mut kept = BTreeSet::new();
    for p in &frozen {
        match store.table(*p) {
            Ok(Some(t)) => kept.extend(t.entries.into_iter().map(|(id, _)| id)),
            r => wrong.push(format!("the pack {p} of a snapshot tag: {r:?}")),
        }
    }
    let missing = live.iter().filter(|id| !left.contains(*id) && !kept.contains(*id)).count();
    if missing > 0 {
        wrong.push(format!("{missing} live objects are in no pack"));
    }
    // The objects that the keys of the store index name stay: they are no
    // stray snapshot objects. A key can name an object that is gone (a write
    // that landed late, after a round removed its object): the index is a
    // hint, so that is no error. Each entry of the index that names a pack
    // that is there names one that has the object.
    let index = index_objects(&store, &mut wrong).unwrap_or_else(|e| {
        wrong.push(format!("the end: the keys of the store index: {e}"));
        BTreeSet::new()
    });
    wrong.extend(check_index(&store, &live));
    let mut objects = BTreeSet::new();
    let each = store.packs.snap_each(&mut |n| {
        objects.insert(n);
        Ok(())
    });
    if let Err(e) = each {
        wrong.push(format!("the end: snap_each: {e}"));
    }
    objects.retain(|o| !index.contains(o) || named.contains(o));
    for n in named.difference(&objects) {
        wrong.push(format!("the end: a live commit names the deleted object {n}"));
    }
    if objects != named {
        let (o, n) = (objects.len(), named.len());
        wrong.push(format!("{o} snapshot objects are left, live commits name {n}"));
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

/// The objects that the keys of the store index name after all rounds: the
/// runs and filters of the newest manifest, and the object of each delta key.
/// An older manifest is wrong here: the rounds remove it (also a round that
/// builds nothing), so its objects are not exempt.
fn index_objects(store: &Store, wrong: &mut Vec<String>) -> crate::Result<BTreeSet<SnapName>> {
    use crate::store_index::{DELTA_PREFIX, IndexCfg, MANIFEST_PREFIX, StoreIndex, parse_delta_key};
    let mut out = BTreeSet::new();
    let manifests = store.values.list(storage::Space::Index, MANIFEST_PREFIX, None, 10_000)?;
    if manifests.len() > 1 {
        wrong.push(format!("the end: {} manifests of the store index are left", manifests.len()));
    }
    if let Some(ix) = StoreIndex::open(store, IndexCfg::default())? {
        out.extend(ix.manifest().objects());
    }
    for (key, _) in store.values.list(storage::Space::Index, DELTA_PREFIX, None, 10_000)? {
        out.extend(parse_delta_key(&key));
    }
    Ok(out)
}

/// Each live object that the store index finds is in the pack that it names,
/// when that pack is there.
fn check_index(store: &Store, live: &BTreeSet<crate::ObjectId>) -> Vec<String> {
    use crate::store_index::{IndexCfg, Probe, StoreIndex};
    let ix = match StoreIndex::open(store, IndexCfg::default()) {
        Ok(Some(ix)) => ix,
        Ok(None) => return Vec::new(),
        Err(e) => return vec![format!("the end: open the store index: {e}")],
    };
    let mut wrong = Vec::new();
    for id in live {
        match ix.lookup(id) {
            Ok(Probe::Found(pack, _)) => match store.table(pack) {
                Ok(Some(t)) if !t.entries.iter().any(|(i, _)| i == id) => {
                    wrong.push(format!("the store index names the pack {pack} for an object that it does not have"));
                }
                Ok(_) => {}
                Err(e) => wrong.push(format!("the end: the table of {pack}: {e}")),
            },
            Ok(Probe::Miss | Probe::Lost) => {}
            Err(e) => wrong.push(format!("the end: a lookup in the store index: {e}")),
        }
    }
    wrong
}

/// No live snapshot tag names a pack that a round doomed, or a pack that is
/// gone (#531): a reader of the tag never reads a moved/ record.
fn check_dictionaries(store: &Store, when: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    let doomed: BTreeSet<PackName> = match store.gc_state() {
        Ok(gc) => gc.map(|(g, _)| g.doomed.into_iter().collect()).unwrap_or_default(),
        Err(e) => return vec![format!("{when}: gc/state: {e}")],
    };
    let names = match store.list_tags("", None, 1000) {
        Ok(n) => n,
        Err(e) => return vec![format!("{when}: list: {e}")],
    };
    for name in names {
        let c = match store.tag(&name) {
            Ok(c) if c.snap.is_some() => c,
            Ok(_) => continue,
            Err(e) => {
                wrong.push(format!("{when}: tag {name}: {e}"));
                continue;
            }
        };
        let packs = match commit_pack_vec(store, &c) {
            Ok(p) => p,
            Err(e) => {
                wrong.push(format!("{when}: the dictionary of the tag {name}: {e}"));
                continue;
            }
        };
        for p in &packs {
            if doomed.contains(p) {
                wrong.push(format!("{when}: the snapshot tag {name} names the doomed pack {p}"));
                continue;
            }
            match store.table(*p) {
                Ok(Some(_)) => {}
                r => wrong.push(format!("{when}: the snapshot tag {name} names the pack {p}, which is gone: {r:?}")),
            }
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
    // The actors, in this order: tag writers, branch writers, collectors,
    // readers, the deleter, the adopter.
    let (tags, branches, collectors, readers) = (4, 3, 2, 2);
    let adopter_id = tags + branches + collectors + readers + 1;
    let crashes = Arc::new(AtomicU64::new(0));
    let crashed = crashes.clone();
    let sim = Sim::new(seed, move |c, rng| {
        // #531: the adopter stalls between the build of its snapshot object
        // and the tag, so a round can doom a pack of the build meanwhile.
        if c.actor == adopter_id && c.op == "snap_write" && rng.below(2) == 0 {
            return Fate::Stall(Duration::from_secs(rng.below(40)));
        }
        // D-10: a branch writer dies after it wrote a list object, before
        // the swap that names the list.
        let branch_writer = (tags..tags + branches).contains(&c.actor);
        if rates.kill > 0 && branch_writer && c.op == "snap_write" && rng.below(16) == 0 {
            crashed.fetch_add(1, Ordering::SeqCst);
            return Fate::KillAfter;
        }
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
    for i in 0..tags as u64 {
        let log = l(&log);
        actors.push(Box::new(move |h| tag_writer(h, log, seed * 100 + i, 4)));
    }
    for i in 0..branches as u64 {
        // Two of them want the same branch.
        let (log, name) = (l(&log), format!("b{}", i / 2));
        let f = move |h| branch_writer(h, log, &name, seed * 100 + 50 + i, 4);
        actors.push(Box::new(f));
    }
    for _ in 0..collectors {
        let log = l(&log);
        actors.push(Box::new(move |h| collector(h, log, 8)));
    }
    for i in 0..readers as u64 {
        let log = l(&log);
        actors.push(Box::new(move |h| reader(h, log, seed * 100 + 80 + i, 8)));
    }
    let del = l(&log);
    actors.push(Box::new(move |h| deleter(h, del, seed * 100 + 90, 4)));
    let adopt = l(&log);
    assert_eq!(actors.len(), adopter_id);
    actors.push(Box::new(move |h| adopter(h, adopt, seed * 100 + 95, 4)));
    sim.run(actors);
    let wrong = check_end(&sim, &log);
    let mut log = std::mem::take(&mut *log.lock().unwrap_or_else(|e| e.into_inner()));
    log.list_crashes = crashes.load(Ordering::SeqCst);
    (wrong, sim, log)
}

/// A run with the writers of one store process (E1 of Phase 61): two branch
/// writers of the branches `s0` and `s1` are one process
/// ([`Sim::one_process`]) and share one sibling set; they put trees of the
/// same small pool of blobs, so a put of one finds a durable pack of the
/// other. Beside them: tag writers, a branch writer of another process,
/// collectors, readers and the deleter, with the faults of `rates`. A kill of
/// a writer of the process ends both. The collectors build no store index,
/// so a commit names a pack of the other writer of the process only through
/// the sibling lookup ([`Log::sibling_hits`]). Gives what is wrong, and the
/// log.
pub fn sibling_run(seed: u64, rates: Rates) -> (Vec<String>, Arc<Sim>, Log) {
    // The actors, in this order: tag writers, the two writers of the
    // process, the other branch writer, collectors, readers, the deleter.
    let (tags, collectors, readers) = (2, 2, 2);
    let sim = Sim::new(seed, move |c, rng| {
        let mut hit = |n: u64| n > 0 && rng.below(n) == 0;
        if hit(rates.stall) {
            return Fate::Stall(Duration::from_secs(rng.below(180)));
        }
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
    sim.one_process(&[tags, tags + 1]);
    let log: Shared = Arc::default();
    let pair: Pair = Arc::default();
    let o = CollectOptions { index_build: false, ..options() };
    type Run = Box<dyn FnOnce(Arc<Host>) + Send>;
    let mut actors: Vec<Run> = Vec::new();
    let l = |log: &Shared| log.clone();
    for i in 0..tags as u64 {
        let log = l(&log);
        actors.push(Box::new(move |h| tag_writer(h, log, seed * 100 + i, 4)));
    }
    for me in 0..2 {
        let (log, pair, name) = (l(&log), Arc::clone(&pair), format!("s{me}"));
        actors.push(Box::new(move |h| sibling_writer(h, log, &name, seed * 100 + 50 + me as u64, 6, pair, me)));
    }
    let other = l(&log);
    actors.push(Box::new(move |h| branch_writer(h, other, "b0", seed * 100 + 60, 4)));
    for _ in 0..collectors {
        let (log, o) = (l(&log), o.clone());
        actors.push(Box::new(move |h| collector_with(h, log, 8, &o)));
    }
    for i in 0..readers as u64 {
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

/// A small run with the store index (R11): a tag writer, two branch writers
/// that write a delta after each commit, a collector with low rebuild limits
/// ([`index_options`]), a reader and a deleter. Gives what is wrong, and the
/// log.
pub fn index_run(seed: u64, rates: Rates) -> (Vec<String>, Arc<Sim>, Log) {
    let sim = Sim::new(seed, move |c, rng| {
        let mut hit = |n: u64| n > 0 && rng.below(n) == 0;
        if hit(rates.stall) {
            return Fate::Stall(Duration::from_secs(rng.below(180)));
        }
        if hit(rates.transient) {
            return Fate::Transient;
        }
        if hit(rates.kill) {
            return match c.change {
                true => Fate::KillAfter,
                false => Fate::Kill,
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
    let log: Shared = Arc::default();
    type Run = Box<dyn FnOnce(Arc<Host>) + Send>;
    let l = |log: &Shared| log.clone();
    let (a, b, c, d, e, f) = (l(&log), l(&log), l(&log), l(&log), l(&log), l(&log));
    let actors: Vec<Run> = vec![
        Box::new(move |h| tag_writer(h, a, seed * 100 + 1, 2)),
        Box::new(move |h| delta_writer(h, b, "b0", seed * 100 + 2, 4)),
        Box::new(move |h| delta_writer(h, c, "b1", seed * 100 + 3, 4)),
        Box::new(move |h| collector_with(h, d, 6, &index_options())),
        Box::new(move |h| reader(h, e, seed * 100 + 4, 4)),
        Box::new(move |h| deleter(h, f, seed * 100 + 5, 2)),
    ];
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
