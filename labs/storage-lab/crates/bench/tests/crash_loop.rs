//! The crash loop, on a world with a crash switch and on one without it.

use lab_bench::Run;
use lab_bench::crash_loop::{self, Call, Plan, Report};
use lab_facade::{
    BlobSpace, Candidate, CrashModel, Device, Faults, KvSpace, LocalSpace, Location, LogSpace, Lsn,
    Marks, Meter, RefSpace, Space, World, WorldSpec,
};
use lab_stub::{Stub, StubBug};
use lab_world::FaultWorld;
use std::process::Command;
use std::sync::Arc;

fn mem(model: CrashModel) -> Arc<dyn World> {
    let spec = WorldSpec {
        model,
        payload_on_disk: false,
        seed: 1,
    };
    let world: Arc<dyn World> = FaultWorld::new(spec, None, None);
    world
}

/// A run on the world with the crash switch.
fn faults_run(bug: StubBug, model: CrashModel, seed: u64, rounds: u64) -> Report {
    let candidate = Stub { bug };
    let make = || -> Run<Arc<dyn World>> { Ok(mem(model)) };
    let plan = Plan {
        candidate: &candidate,
        make: &make,
        seed,
        rounds,
        kill_ms: 1,
        spawn: &|_| panic!("a world with a crash switch needs no child"),
    };
    crash_loop::run(&plan).unwrap()
}

#[test]
fn crash_loop_passes_on_the_stub() {
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        let r = faults_run(StubBug::None, model, 5, 12);
        assert_eq!(r.ok, 12, "{model:?}: {:?}", r.bad);
        assert_eq!(r.steps.len(), 12);
        assert_eq!(r.reopen_wall_s.len(), 12);
        // The rounds did work that a crash could lose.
        assert!(r.commits > 12, "{}", r.commits);
        assert!(r.fsyncs > 12, "{}", r.fsyncs);
        assert!(r.replayed > 0);
        assert!(r.crashed > 8, "{}", r.crashed);
    }
}

#[test]
fn crash_loop_with_one_seed_has_one_list_of_steps() {
    let run = |seed| faults_run(StubBug::None, CrashModel::DirtyWindow, seed, 6).steps;
    assert_eq!(run(7), run(7));
    assert_ne!(run(7), run(8));
    assert_eq!(crash_loop::script(7, 3), crash_loop::script(7, 3));
    assert_ne!(crash_loop::script(7, 3), crash_loop::script(7, 4));
}

#[test]
fn crash_loop_finds_a_head_before_its_objects() {
    let r = faults_run(StubBug::HeadBeforeObjects, CrashModel::DirtyWindow, 5, 12);
    assert!(r.ok < 12);
    assert!(r.bad[0].contains("head"), "{:?}", r.bad);
    // With no dirty window the bug does no harm.
    let r = faults_run(StubBug::HeadBeforeObjects, CrashModel::AckDurable, 5, 12);
    assert_eq!(r.ok, 12, "{:?}", r.bad);
}

/// A world with no crash switch, as real storage is.
struct Real(Arc<dyn World>);

impl World for Real {
    fn location(&self) -> Location {
        self.0.location()
    }
    fn crash_model(&self, s: Space) -> CrashModel {
        self.0.crash_model(s)
    }
    fn blobs(&self) -> Option<&dyn BlobSpace> {
        self.0.blobs()
    }
    fn refs(&self) -> Option<&dyn RefSpace> {
        self.0.refs()
    }
    fn log(&self) -> Option<&dyn LogSpace> {
        self.0.log()
    }
    fn local(&self) -> Option<&dyn LocalSpace> {
        self.0.local()
    }
    fn device(&self) -> Option<&dyn Device> {
        self.0.device()
    }
    fn kv(&self) -> Option<&dyn KvSpace> {
        self.0.kv()
    }
    fn faults(&self) -> Option<&dyn Faults> {
        None
    }
    fn marks(&self) -> &dyn Marks {
        self.0.marks()
    }
    fn meter(&self) -> &Meter {
        self.0.meter()
    }
    fn crash(&self) {}
}

/// Runs rounds with the child that `spawn` gives for a store and a round.
fn child_run(
    seed: u64,
    rounds: u64,
    kill_ms: u64,
    spawn: &dyn Fn(&Arc<dyn World>, u64) -> Command,
) -> Report {
    let candidate: &dyn Candidate = &Stub::default();
    let store = mem(CrashModel::AckDurable);
    let make = || -> Run<Arc<dyn World>> { Ok(Arc::new(Real(store.clone()))) };
    let plan = Plan {
        candidate,
        make: &make,
        seed,
        rounds,
        kill_ms,
        spawn: &|round| Ok(spawn(&store, round)),
    };
    crash_loop::run(&plan).unwrap()
}

/// A child that prints a text in one write and then waits to be killed.
fn printer(name: &str, round: u64, text: &[u8]) -> Command {
    let file =
        std::env::temp_dir().join(format!("lab-bench-{name}-{round}-{}", std::process::id()));
    std::fs::write(&file, text).unwrap();
    let mut c = Command::new("sh");
    c.args(["-c", "cat \"$0\"; rm \"$0\"; exec sleep 600"]);
    c.arg(file);
    c
}

/// The work of a child, done here. Gives what the child would print.
fn work(store: &Arc<dyn World>, seed: u64, round: u64) -> Vec<u8> {
    let mut out = Vec::new();
    crash_loop::child(&Stub::default(), store, seed, round, &mut out).unwrap();
    out
}

#[test]
fn crash_loop_kills_a_child_and_checks_its_lines() {
    let r = child_run(9, 3, 20, &|store, round| {
        printer("good", round, &work(store, 9, round))
    });
    assert_eq!(r.ok, 3, "{:?}", r.bad);
    assert!(r.commits > 3);
    assert!(r.steps.is_empty());
}

#[test]
fn crash_loop_finds_a_child_that_acknowledged_too_much() {
    // It prints all the lines, but the store is empty.
    let other = mem(CrashModel::AckDurable);
    let r = child_run(9, 2, 20, &|_, round| {
        printer("liar", round, &work(&other, 9, round))
    });
    assert_eq!(r.ok, 0);
}

/// The script ends with a record that has an fsync and no commit.
fn ends_with_a_synced_record(seed: u64) -> bool {
    let calls = crash_loop::script(seed, 0);
    let last = calls.iter().rposition(|c| *c == Call::Commit).unwrap();
    let tail = &calls[last..];
    let at = tail.iter().position(|c| matches!(c, Call::Append(_)));
    at.is_some_and(|at| tail[at..].contains(&Call::Fsync))
}

#[test]
fn crash_loop_finds_a_lost_record() {
    let seed = (0..).find(|s| ends_with_a_synced_record(*s)).unwrap();
    let run = |lose: bool| {
        child_run(seed, 1, 20, &|store, round| {
            let text = work(store, seed, round);
            if lose {
                store.log().unwrap().drop_before(Lsn(1 << 40)).unwrap();
            }
            printer(if lose { "lose" } else { "keep" }, round, &text)
        })
    };
    let good = run(false);
    assert_eq!(good.ok, 1, "{:?}", good.bad);
    let r = run(true);
    assert_eq!(r.ok, 0);
    assert!(r.bad[0].contains("fsync"), "{:?}", r.bad);
}

#[test]
fn crash_loop_child_that_ends_by_itself_is_a_failure() {
    let r = child_run(9, 1, 20, &|_, _| {
        let mut c = Command::new("sh");
        c.args(["-c", "echo open 2; exit 0"]);
        c
    });
    assert_eq!(r.ok, 0);
    assert!(r.bad[0].contains("by itself"), "{:?}", r.bad);
}

#[test]
fn crash_loop_child_of_the_real_program() {
    // Its store is its own memory, so what it acknowledges is not in ours.
    let r = child_run(9, 1, 2000, &|_, round| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_lab-bench"));
        c.args(["run", "--candidate", "stub", "--backend", "mem"]);
        c.args(["--model", "ack", "--workload", "w5", "--scale", "smoke"]);
        c.args(["--crash-seed", "9", "--child-round", &round.to_string()]);
        c
    });
    assert_eq!(r.ok, 0);
    assert!(r.commits > 0 && r.bad[0].contains("head"), "{:?}", r.bad);
}
