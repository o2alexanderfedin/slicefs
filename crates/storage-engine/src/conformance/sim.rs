//! A store in memory where a test decides what happens at each call.
//!
//! Each actor is a thread, but only one of them runs at a time. At each call
//! of the store or of the clock an actor stops, and the next one is picked by
//! a seed. So a seed gives the same run again. Time is a number: it goes up
//! when somebody calls, and it jumps when all actors sleep.
//!
//! A call can fail, lose its answer, or do its work later, also after the
//! process of its actor has ended.
//!
//! Actors can be one process ([`Sim::one_process`]): a kill of one of them
//! kills all of them, and their stores share one [`Siblings`] set (the
//! writers of the roots of one store process).

use super::Rng;
use crate::store::{Clock, Siblings};
use object_core::hash::{DEFAULT_HASHER, ObjectHasher};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use storage::{
    ErrorKind, Listed, PackKey, PackName, Result, SharedPacks, SnapName, Space, StoreError, Values,
    Version, check_key, check_pack, check_snap, check_value, read_snap,
};

/// What happens to a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    Go,
    /// It does nothing and gives Transient.
    Transient,
    /// It works, but the answer is lost.
    Lost,
    /// It gives Ambiguous, and does its work after this time.
    Late(Duration),
    /// The process ends before it.
    Kill,
    /// The process ends after it.
    KillAfter,
    /// The process ends, and the request lands after this time.
    KillLate(Duration),
    /// The process sleeps before it.
    Stall(Duration),
}

/// A call, as a plan sees it.
pub struct Call<'a> {
    pub actor: usize,
    /// The number of the call of this actor, from 0.
    pub number: u64,
    pub op: &'static str,
    pub key: &'a str,
    /// It changes the store.
    pub change: bool,
}

type Plan = Box<dyn FnMut(&Call<'_>, &mut Rng) -> Fate + Send>;

enum Work {
    Write(PackName, Arc<Vec<u8>>),
    Remove(Vec<PackName>),
    /// Writes a snapshot object once.
    SnapWrite(PackKey, Arc<Vec<u8>>),
    SnapRemove(Vec<PackKey>),
    Swap(Space, String, Option<u64>, Vec<u8>),
    Clear(Space, String),
    /// Removes a value of this version.
    ClearIf(Space, String, u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    /// It waits for its turn until this time.
    Waits(Duration),
    Runs,
    Ended,
}

struct Actor {
    status: Status,
    killed: bool,
    calls: u64,
}

struct State {
    rng: Rng,
    now: Duration,
    packs: BTreeMap<PackName, Arc<Vec<u8>>>,
    sent: BTreeSet<PackName>,
    snaps: BTreeMap<PackKey, Arc<Vec<u8>>>,
    values: BTreeMap<(Space, String), (Vec<u8>, u64)>,
    versions: u64,
    late: Vec<(Duration, Work)>,
    actors: Vec<Actor>,
    turn: Option<usize>,
    plan: Plan,
    trace: Vec<String>,
    /// Values that no list shows, as `space/key` starts.
    hidden: Vec<(String, Duration)>,
    /// The actors that are one process, and the sibling set of each.
    processes: Vec<(Vec<usize>, Arc<Siblings>)>,
}

/// The store.
pub struct Sim {
    state: Mutex<State>,
    /// The hash of the stores that the hosts of this sim make.
    hasher: Mutex<&'static dyn ObjectHasher>,
    wake: Condvar,
}

/// The store as one process sees it.
pub struct Host {
    sim: Arc<Sim>,
    /// `None`: a look from outside, with no turn and no fault.
    actor: Option<usize>,
}

/// The time that a call takes.
const CALL: Duration = Duration::from_millis(1);

fn version(n: u64) -> Version {
    Version(n.to_le_bytes().to_vec())
}

impl State {
    /// The process of the actor `id` ends: and with it each actor of the
    /// same process ([`Sim::one_process`]).
    fn kill(&mut self, id: usize) {
        let same: Vec<usize> = self.processes.iter().find(|(ids, _)| ids.contains(&id)).map_or_else(|| vec![id], |(ids, _)| ids.clone());
        for a in same {
            if let Some(actor) = self.actors.get_mut(a) {
                actor.killed = true;
            }
        }
    }

    fn apply(&mut self, work: Work) -> Result<Version> {
        match work {
            Work::Write(name, data) => {
                self.packs.insert(name, data);
            }
            Work::Remove(names) => {
                names.iter().for_each(|n| drop(self.packs.remove(n)));
            }
            Work::SnapWrite(key, data) => {
                if self.snaps.contains_key(&key) {
                    return Err(StoreError::new(ErrorKind::AlreadyExists, "snap_write"));
                }
                self.snaps.insert(key, data);
            }
            Work::SnapRemove(keys) => {
                keys.iter().for_each(|k| drop(self.snaps.remove(k)));
            }
            Work::Swap(space, key, expected, new) => {
                let at = (space, key);
                if self.values.get(&at).map(|v| v.1) != expected {
                    return Err(StoreError::new(ErrorKind::CasConflict, "swap"));
                }
                self.versions += 1;
                self.values.insert(at, (new, self.versions));
            }
            Work::Clear(space, key) => drop(self.values.remove(&(space, key))),
            Work::ClearIf(space, key, v) => {
                let at = (space, key);
                match self.values.get(&at).map(|x| x.1) {
                    Some(now) if now != v => {
                        return Err(StoreError::new(ErrorKind::CasConflict, "remove_if"));
                    }
                    _ => drop(self.values.remove(&at)),
                }
            }
        }
        Ok(version(self.versions))
    }

    /// Picks who runs next.
    fn schedule(&mut self) {
        self.now += CALL;
        let mut first = None;
        for a in &self.actors {
            if let Status::Waits(until) = a.status {
                first = Some(first.map_or(until, |f: Duration| f.min(until)));
            }
        }
        let Some(first) = first else {
            self.turn = None;
            return;
        };
        self.now = self.now.max(first);
        let due: Vec<usize> = (0..self.late.len())
            .filter(|i| self.late[*i].0 <= self.now)
            .collect();
        for i in due.into_iter().rev() {
            let (_, work) = self.late.swap_remove(i);
            // Nobody hears of it.
            let _ = self.apply(work);
        }
        let now = self.now;
        let ready: Vec<usize> = (0..self.actors.len())
            .filter(|i| matches!(self.actors[*i].status, Status::Waits(u) if u <= now))
            .collect();
        self.turn = Some(ready[self.rng.below(ready.len() as u64) as usize]);
    }
}

impl Sim {
    /// An empty store. The plan decides about each call.
    pub fn new(
        seed: u64,
        plan: impl FnMut(&Call<'_>, &mut Rng) -> Fate + Send + 'static,
    ) -> Arc<Sim> {
        Arc::new(Sim {
            state: Mutex::new(State {
                rng: Rng::new(seed),
                now: Duration::from_secs(1),
                packs: BTreeMap::new(),
                sent: BTreeSet::new(),
                snaps: BTreeMap::new(),
                values: BTreeMap::new(),
                versions: 0,
                late: Vec::new(),
                actors: Vec::new(),
                turn: None,
                plan: Box::new(plan),
                trace: Vec::new(),
                hidden: Vec::new(),
                processes: Vec::new(),
            }),
            hasher: Mutex::new(DEFAULT_HASHER),
            wake: Condvar::new(),
        })
    }

    /// Makes the stores of the hosts use this hash, from now on.
    pub fn set_hasher(&self, hasher: &'static dyn ObjectHasher) {
        *self.hasher.lock().unwrap_or_else(|e| e.into_inner()) = hasher;
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A look from outside.
    pub fn outside(self: &Arc<Self>) -> Arc<Host> {
        Arc::new(Host {
            sim: self.clone(),
            actor: None,
        })
    }

    /// The actors `ids` (the numbers that [`Sim::run`] gives them, from 0)
    /// are one process: a kill of one kills all, and their stores
    /// ([`Host::siblings`]) share the returned set. Call it before the run.
    pub fn one_process(&self, ids: &[usize]) -> Arc<Siblings> {
        let set = Arc::new(Siblings::default());
        self.lock().processes.push((ids.to_vec(), Arc::clone(&set)));
        set
    }

    /// Takes another plan.
    pub fn plan(&self, plan: impl FnMut(&Call<'_>, &mut Rng) -> Fate + Send + 'static) {
        self.lock().plan = Box::new(plan);
    }

    /// From now on no list shows a value whose `space/key` starts so. A read
    /// still finds it: a list that is not up to date.
    pub fn hide(&self, start: &str) {
        self.hide_until(start, Duration::MAX);
    }

    /// The same until a time.
    pub fn hide_until(&self, start: &str, until: Duration) {
        self.lock().hidden.push((start.to_string(), until));
    }

    /// The calls so far, for a person.
    pub fn trace(&self) -> Vec<String> {
        self.lock().trace.clone()
    }

    /// The names of all packs.
    pub fn pack_names(&self) -> Vec<PackName> {
        self.lock().packs.keys().copied().collect()
    }

    /// The requests that did not land yet do it now.
    pub fn land_all(&self) {
        let mut s = self.lock();
        for (_, work) in std::mem::take(&mut s.late) {
            let _ = s.apply(work);
        }
    }

    /// Changes a byte of a pack.
    pub fn damage(&self, name: PackName, off: usize) {
        let mut s = self.lock();
        let data = s.packs.get_mut(&name).expect("the pack is there");
        Arc::make_mut(data)[off] ^= 0xff;
    }

    /// Runs the actors until all have ended. Gives the calls of each one.
    pub fn run<'a>(
        self: &Arc<Self>,
        actors: Vec<Box<dyn FnOnce(Arc<Host>) + Send + 'a>>,
    ) -> Vec<u64> {
        let first = {
            let mut s = self.lock();
            let first = s.actors.len();
            let now = s.now;
            s.actors.extend(actors.iter().map(|_| Actor {
                status: Status::Waits(now),
                killed: false,
                calls: 0,
            }));
            s.schedule();
            first
        };
        std::thread::scope(|sc| {
            for (i, f) in actors.into_iter().enumerate() {
                let id = first + i;
                let host = Arc::new(Host {
                    sim: self.clone(),
                    actor: Some(id),
                });
                sc.spawn(move || {
                    // Also after a panic the others go on.
                    let end = Ends(self, id);
                    drop(self.wait(self.lock(), id));
                    f(host);
                    drop(end);
                });
            }
        });
        let s = self.lock();
        s.actors[first..].iter().map(|a| a.calls).collect()
    }

    /// Waits for the turn of an actor.
    fn wait<'a>(&'a self, mut s: MutexGuard<'a, State>, id: usize) -> MutexGuard<'a, State> {
        while s.turn != Some(id) {
            s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.actors[id].status = Status::Runs;
        s
    }

    /// Gives the turn away until a time.
    fn pass<'a>(
        &'a self,
        mut s: MutexGuard<'a, State>,
        id: usize,
        until: Duration,
    ) -> MutexGuard<'a, State> {
        s.actors[id].status = Status::Waits(until);
        s.schedule();
        self.wake.notify_all();
        self.wait(s, id)
    }
}

/// An actor ends.
struct Ends<'a>(&'a Sim, usize);

impl Drop for Ends<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.actors[self.1].status = Status::Ended;
        s.schedule();
        self.0.wake.notify_all();
    }
}

fn killed() -> StoreError {
    StoreError::with(ErrorKind::Io, "sim", "the process ended")
}

impl Host {
    /// The hash of the store of this host.
    pub fn hasher(&self) -> &'static dyn ObjectHasher {
        *self.sim.hasher.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A random number from the seed.
    pub fn number(&self) -> u128 {
        let mut s = self.sim.lock();
        u128::from(s.rng.number()) << 64 | u128::from(s.rng.number())
    }

    /// The sibling set of the process of this actor ([`Sim::one_process`]),
    /// or `None` when the actor is a process of its own.
    pub fn siblings(&self) -> Option<Arc<Siblings>> {
        let id = self.actor?;
        self.sim.lock().processes.iter().find(|(ids, _)| ids.contains(&id)).map(|(_, set)| Arc::clone(set))
    }

    /// The process of this actor has ended.
    pub fn is_killed(&self) -> bool {
        let s = self.sim.lock();
        self.actor.is_some_and(|a| s.actors[a].killed)
    }

    /// The start of a call.
    fn enter(
        &self,
        op: &'static str,
        key: &str,
        change: bool,
    ) -> Result<(MutexGuard<'_, State>, Fate)> {
        let mut s = self.sim.lock();
        let Some(id) = self.actor else {
            return Ok((s, Fate::Go));
        };
        if s.actors[id].killed {
            return Err(killed());
        }
        let now = s.now;
        s = self.sim.pass(s, id, now);
        let call = Call {
            actor: id,
            number: s.actors[id].calls,
            op,
            key,
            change,
        };
        s.actors[id].calls += 1;
        let State { plan, rng, .. } = &mut *s;
        let fate = plan(&call, rng);
        let line = format!("{:?} {id} {op} {key} {fate:?}", s.now);
        s.trace.push(line);
        let fate = match fate {
            Fate::Stall(d) => {
                let until = s.now + d;
                s = self.sim.pass(s, id, until);
                Fate::Go
            }
            f => f,
        };
        match fate {
            Fate::Kill => {
                s.kill(id);
                Err(killed())
            }
            Fate::Transient => Err(StoreError::new(ErrorKind::Transient, op)),
            f => Ok((s, f)),
        }
    }

    fn look(&self, op: &'static str, key: &str) -> Result<MutexGuard<'_, State>> {
        Ok(self.enter(op, key, false)?.0)
    }

    fn change(
        &self,
        op: &'static str,
        key: &str,
        work: impl FnOnce(&State) -> Work,
    ) -> Result<Version> {
        let (mut s, fate) = self.enter(op, key, true)?;
        let work = work(&s);
        if let Work::Write(name, _) = &work {
            assert!(s.sent.insert(*name), "a pack name is sent one time only");
        }
        let lost = |op| StoreError::with(ErrorKind::Ambiguous, op, "the answer is lost");
        let kill = |s: &mut State| {
            if let Some(id) = self.actor {
                s.kill(id);
            }
        };
        match fate {
            Fate::Lost => {
                // The caller does not learn if it worked.
                let _ = s.apply(work);
                Err(lost(op))
            }
            Fate::Late(d) | Fate::KillLate(d) => {
                let at = s.now + d;
                s.late.push((at, work));
                if matches!(fate, Fate::KillLate(_)) {
                    kill(&mut s);
                }
                Err(lost(op))
            }
            Fate::KillAfter => {
                let _ = s.apply(work);
                kill(&mut s);
                Err(killed())
            }
            _ => s.apply(work),
        }
    }
}

impl Clock for Host {
    fn now(&self) -> Duration {
        self.sim.lock().now
    }

    fn sleep(&self, d: Duration) {
        let mut s = self.sim.lock();
        match self.actor {
            Some(id) if !s.actors[id].killed => {
                let until = s.now + d;
                drop(self.sim.pass(s, id, until));
            }
            _ => s.now += d,
        }
    }
}

impl SharedPacks for Host {
    fn max_pack(&self) -> u64 {
        1 << 20
    }

    fn write(&self, name: PackName, data: &[u8]) -> Result<()> {
        check_pack(self.max_pack(), name, data)?;
        let data = Arc::new(data.to_vec());
        self.change("write", &name.to_string(), |_| Work::Write(name, data))
            .map(drop)
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let s = self.look("read", &name.to_string())?;
        let Some(data) = s.packs.get(&name) else {
            return Err(StoreError::new(ErrorKind::NotFound, "read"));
        };
        let from = data.get(off as usize..).unwrap_or(&[]);
        let n = from.len().min(buf.len());
        buf[..n].copy_from_slice(&from[..n]);
        Ok(n)
    }

    fn remove(&self, names: &[PackName]) -> Result<()> {
        let key = format!("{} packs", names.len());
        self.change("delete", &key, |_| Work::Remove(names.to_vec()))
            .map(drop)
    }

    /// Each pack is a call of its own, so others come between.
    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()> {
        let mut after: Option<PackName> = None;
        loop {
            let next = {
                let s = self.look("each", "")?;
                let mut all = s.packs.iter();
                all.find(|(n, _)| after.is_none_or(|a| **n > a))
                    .map(|(n, d)| (*n, d.len() as u64))
            };
            let Some((name, len)) = next else {
                return Ok(());
            };
            after = Some(name);
            f(Listed {
                name,
                len,
                sure: true,
            })?;
        }
    }

    /// Reads the file before the call: a test object is small.
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> Result<()> {
        check_snap(name, from)?;
        let mut data = vec![0; name.len as usize];
        read_snap(from, 0, &mut data)?;
        let data = Arc::new(data);
        self.change("snap_write", &name.to_string(), |_| Work::SnapWrite(name.key, data))
            .map(drop)
    }

    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let s = self.look("snap_read", &name.to_string())?;
        let Some(data) = s.snaps.get(&name.key) else {
            return Err(StoreError::new(ErrorKind::NotFound, "snap_read"));
        };
        let from = data.get(off as usize..).unwrap_or(&[]);
        let n = from.len().min(buf.len());
        buf[..n].copy_from_slice(&from[..n]);
        Ok(n)
    }

    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()> {
        let all: Vec<SnapName> = {
            let s = self.look("snap_each", "")?;
            let all = s.snaps.iter();
            all.map(|(key, d)| SnapName { key: *key, len: d.len() as u64 }).collect()
        };
        all.into_iter().try_for_each(f)
    }

    fn snap_remove(&self, names: &[SnapName]) -> Result<()> {
        let key = format!("{} snapshot objects", names.len());
        let keys = names.iter().map(|n| n.key).collect();
        self.change("snap_remove", &key, |_| Work::SnapRemove(keys))
            .map(drop)
    }
}

impl Values for Host {
    fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        check_key("get", key)?;
        let s = self.look("get", &format!("{}/{key}", space.dir()))?;
        let got = s.values.get(&(space, key.to_string()));
        Ok(got.map(|(v, n)| (v.clone(), version(*n))))
    }

    fn swap(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        check_key("swap", key)?;
        check_value("swap", new)?;
        let n = expected.map(|v| v.0.clone().try_into().map_or(0, u64::from_le_bytes));
        let text = format!("{}/{key}", space.dir());
        let work = Work::Swap(space, key.to_string(), n, new.to_vec());
        self.change("swap", &text, |_| work)
    }

    fn remove(&self, space: Space, key: &str) -> Result<()> {
        check_key("remove", key)?;
        let text = format!("{}/{key}", space.dir());
        self.change("remove", &text, |_| Work::Clear(space, key.to_string()))
            .map(drop)
    }

    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()> {
        check_key("remove_if", key)?;
        let n = version.0.clone().try_into().map_or(0, u64::from_le_bytes);
        let text = format!("{}/{key}", space.dir());
        let work = Work::ClearIf(space, key.to_string(), n);
        self.change("remove", &text, |_| work).map(drop)
    }

    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, u64)>> {
        let s = self.look("list", space.dir())?;
        let shown = |k: &str| {
            let full = format!("{}/{k}", space.dir());
            let hides =
                |(h, until): &(String, Duration)| s.now < *until && full.starts_with(h.as_str());
            !s.hidden.iter().any(hides)
        };
        let all = s.values.iter().filter(|((sp, k), _)| {
            let wanted =
                *sp == space && k.starts_with(prefix) && after.is_none_or(|a| k.as_str() > a);
            wanted && shown(k)
        });
        let item =
            |((_, k), (v, _)): (&(Space, String), &(Vec<u8>, u64))| (k.clone(), v.len() as u64);
        Ok(all.take(limit.max(1)).map(item).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same seed gives the same run, and a late request lands.
    #[test]
    fn a_seed_gives_the_same_run() {
        let one = |seed| {
            let sim = Sim::new(seed, |c, rng| match (c.change, rng.below(4)) {
                (true, 0) => Fate::Late(Duration::from_secs(1)),
                _ => Fate::Go,
            });
            let write = |h: Arc<Host>| {
                for i in 0..10u8 {
                    let _ = h.swap(Space::Name, &format!("k{}", i % 3), None, &[i]);
                    h.sleep(Duration::from_millis(u64::from(i)));
                }
            };
            sim.run(vec![Box::new(write), Box::new(write)]);
            sim.land_all();
            let s = sim.lock();
            (s.trace.clone(), s.values.clone())
        };
        assert!(one(7) == one(7));
        assert!(one(7).0 != one(8).0);
    }

    /// A snapshot object is written once, read by ranges, listed and
    /// removed; a lost answer leaves it there.
    #[test]
    fn snapshot_objects_in_the_sim() {
        let sim = Sim::new(1, |c, _| match c.number {
            0 => Fate::Lost,
            _ => Fate::Go,
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("spool");
        std::fs::write(&path, b"snapshot").unwrap();
        let name = SnapName { key: PackKey([7; storage::PACK_KEY]), len: 8 };
        let file = std::fs::File::open(&path).unwrap();
        let mut got = Vec::new();
        sim.run(vec![Box::new(|h: Arc<Host>| {
            let e = h.snap_write(name, &file).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Ambiguous);
            let e = h.snap_write(name, &file).unwrap_err();
            assert_eq!(e.kind, ErrorKind::AlreadyExists);
            let mut b = [0; 4];
            assert_eq!(h.snap_read(name, 4, &mut b).unwrap(), 4);
            assert_eq!(&b, b"shot");
            h.snap_each(&mut |n| {
                got.push(n);
                Ok(())
            })
            .unwrap();
            h.snap_remove(&[name]).unwrap();
            let e = h.snap_read(name, 0, &mut b).unwrap_err();
            assert_eq!(e.kind, ErrorKind::NotFound);
        })]);
        assert_eq!(got, [name]);
    }

    #[test]
    fn a_killed_process_does_nothing_more() {
        let sim = Sim::new(1, |c, _| match c.number {
            1 => Fate::KillAfter,
            _ => Fate::Go,
        });
        let calls = sim.run(vec![Box::new(|h: Arc<Host>| {
            for i in 0..5u8 {
                let _ = h.swap(Space::Name, &format!("k{i}"), None, &[i]);
            }
            assert!(h.is_killed());
        })]);
        assert_eq!(calls, [2]);
        assert_eq!(sim.lock().values.len(), 2);
    }
}
