#!/bin/bash
# Time inventory: the checker of VT-01 and VT-03 (Phase 45, Phase 56).
#
# VT-01: the production code of slicefs and storage-engine (and the SyncWait
# of chunk-store) sleeps, reads the time and makes timed waits only through
# the injected Clock, except a listed few with a reason. VT-03: a test stays
# on real time only to wait for an event, never for a fixed time. The script
# finds every sleep, time read and timed wait in that code, gives each prod
# hit one class with a reason, and checks the waits of the tests: a real
# sleep call, a timed wait (recv_timeout or recv_deadline with a constant
# time, a condvar wait_timeout, park_timeout, a tokio timeout on real time)
# and a loop that only the time ends. Each must wait for an event (an event
# poll, a wait that fails the test at its limit, or a watchdog bound) or be
# a sleep of a listed by-hand spike. Limits: it does not find a sleep
# through a Clock value, a fixed wait in a prod fn that a test calls, a
# recv_timeout whose time is a variable, or a wait_for (the name of test
# helpers too); the code review must find those.
#
# Usage: scripts/time-inventory.sh [--gate | --self-test]
#   (no argument)  print the inventory; exit 1 on an unclassified prod hit
#   --gate         the same, and exit 1 also on a test wait that is a fixed
#                  wait, a busy loop or that has no reason
#   --self-test    run the cases of the script on small fixture trees
# The script can run from any directory. It prints repo-relative paths only.
# It needs bash, awk (BSD awk, mawk or gawk), grep, find and sort. It does not
# need cargo or rg.
#
# Hits (one for each source line; a comment line is no hit, and the text of a
# string is not read):
#   sleep    thread::sleep(, time::sleep(, or a bare sleep( call (fn sleep( is
#            the declaration of a clock, no hit)
#   wait     a timed wait: recv_timeout(, .wait_timeout(, .wait_for(,
#            wait_timeout_while(, park_timeout(, recv_deadline(,
#            time::timeout( (and a bare timeout( in a file that has
#            use tokio::time::...timeout)
#   wall     a wall-clock read: SystemTime::now(
#   now      a monotonic time read: Instant::now(
#   elapsed  .elapsed()
#
# Kinds of hits (from the path and the #[cfg(test)] regions):
#   prod          a hit in the production code of crates/slicefs/src,
#                 crates/storage-engine/src or crates/chunk-store/src/sync.rs
#   test          a test wait (see below) in a #[cfg(test)] region of that
#                 code, in the conformance module of storage-engine, or in a
#                 test file of crates/slicefs-cli/tests,
#                 crates/storage-engine/tests, crates/storage-s3/tests or
#                 crates/slicefs/tests
#   out-of-scope  a hit in a crate that Phase 45 does not convert (the scope
#                 records list each path and its reason): printed, not gated
#   bench         a hit under benchmarks/: printed, not gated
# The test waits in a test region or a test file: each sleep; each timed
# wait but a wait_for and a recv_timeout or recv_deadline whose time is not a
# constant (a Duration::from_* of a number, Duration::ZERO or MAX, an upper
# case const, also after "Instant::now() +"); and the first time read of a
# busy loop. A busy loop is a while or loop (not a for: a for counts passes)
# with a time read, no sleep and no timed wait in it, and no state exit (see
# test-event-poll): only the time ends it. Other time reads of a test are not
# hits: the tests read the time for their own bounds. A #[cfg(test)] item is
# a region from its line to its closing brace, so a test helper before the
# test module does not make the code after it a test.
#
# Classes of prod hits (from the RULES table below; the first rule that
# matches the file, the enclosing fn and the text of a hit wins):
#   clock          a timed condvar wait whose time the injected clock gives on
#                  the same line (the .slice( call of a SliceScope); a time
#                  from an earlier line does not count
#   clock-impl     the clock types themselves: SystemClock of store.rs and the
#                  real-time caps and waits inside ManualClock
#   primitive      a pass-through timed wait (the lock-ranked condvar wrapper
#                  of sync.rs); its callers are scanned
#   wall           a wall-clock read for a timestamp (file times, root times,
#                  request ids, log lines), not a wait
#   other-process  a wait on another process or its lock (flock retries, the
#                  ctl client poll, the waits of unmount)
#   unclassified   no rule matches
#
# Classes of test hits (from the "// real time:" line in the comment lines
# right above the hit, else from the form of a timed wait):
#   test-event-poll  "// real time: event poll: <what>", and the sleep (or the
#                    timed wait, as the pause of the poll) is in a loop that
#                    ends on a state and has a time limit. The
#                    innermost loop, while or for block that encloses the
#                    sleep in its fn (at any distance) decides; the for of an
#                    impl line is no loop, and a loop that closed above the
#                    sleep does not enclose it. A loop on the line of the
#                    sleep, and a while header of more lines with { on a line
#                    of its own, count too. The loop needs both:
#                    - a state exit: a part of the while condition (between
#                      && and ||) that does not read the time and is not
#                      true, or in the body of the loop itself a break or a
#                      return under a guard that does not read the time (the
#                      guard is the line of the exit when it has if, else or
#                      =>, else the line that opens its block; an exit right
#                      in the loop body has no guard and does not count). A
#                      break or return in an inner loop, a closure, an async
#                      block or a nested fn does not count (an exit after |
#                      on its line is taken as an exit of a closure), and a ?
#                      does not count (an error is not the event);
#                    - a time limit: a for header (a count of passes), or a
#                      time read, .elapsed() or Instant::now(), in the header
#                      or in the body of the loop itself.
#                    A sleep in a fn of UNBOUNDED needs only the state exit.
#   test-event-wait  a timed wait with no "// real time:" line that ends on
#                    the event and fails the test at its time limit: a
#                    wait_timeout_while (its predicate is the state), or a
#                    recv or tokio wait whose statement has .expect(,
#                    .unwrap(, .unwrap_or_else( or a ?, that is compared in
#                    assert_eq!( with Ok(, that is let NAME = ... with a later
#                    NAME.expect(, NAME.unwrap(, NAME.unwrap_or_else( or
#                    assert_eq!(NAME, Ok( in the same fn, or a match on it in
#                    which each arm on Err or _ panics
#   test-watchdog    a timed wait under "// real time: watchdog: <reason>":
#                    the real-time bound of an event wait (a hook that parks
#                    until the test lets it go, a hang guard). The passing
#                    run gets the event before the bound
#   test-clock       a timed wait with no "// real time:" line on virtual
#                    time: a condvar wait whose time .slice( gives on its line,
#                    or a tokio timeout in a file that pauses tokio time
#                    (start_paused or time::pause())
#   test-spike       any sleep in a by-hand spike: a fn of SPIKES that has a
#                    plain #[cfg(feature = "extended-tests")] attribute (a sleep in
#                    a closure of that fn counts; a nested fn does not). Its
#                    reason comment is not read
#   test-fixed-wait  "// real time: fixed wait (<tag>): <reason>", for any
#                    tag (an issue number #N, other-process, real-latency,
#                    watchdog or another). A fixed wait fails the gate: a test
#                    that stays on real time (real processes, signals or a
#                    FUSE mount) waits for an event, not for a fixed time
#   test-busy-wait   a busy loop (see above). It fails the gate: a test runs
#                    a count of ops or waits for an event, not for a time
#   test-unmarked    any other sleep or timed wait (for example a recv wait
#                    that the test passes only at its time limit, as in
#                    assert!(rx.recv_timeout(D).is_err())): no reason, an
#                    event poll with no enclosing loop (mark poll-noloop),
#                    with a loop that has
#                    no state exit (mark poll-noexit: for example for _ in
#                    0..3, a while on the time only, or a loop whose only
#                    break is unconditional or under a time guard) or with
#                    no time limit (mark poll-nobound: for example loop { if
#                    done() { break; } sleep }), or the old form
#                    "// real time: <reason>"
# "// real time: watchdog: <reason>" marks the real-time bound of an event
# wait (a recv_timeout of a hang guard or of a parked hook). Above a timed
# wait it is the reason (test-watchdog); above a sleep it is no reason, and
# the sleep is test-unmarked.
# SPIKES (the by-hand spikes): a spike is a test with the extended-tests feature that measures
# real time in its dedicated CI lane. It is exempt from the gate only when
# its file and fn are in SPIKES and the fn has the attribute. The attribute
# alone is no exemption: the function must be in the reviewed SPIKES list.
#
# Output records, separated by a tab, in this order:
#   hit <kind> <file>:<line> <class> <fn> <text>     (fn is - outside a fn)
#   scope <path> deferred <reason>                   (one for each path)
#   rule <class> <hits> <reason>                     (one for each rule)
#   spike <file> <fn> <hits> <reason>                (one for each spike)
#   unbounded <file> <fn> <hits> <reason>            (one for each UNBOUNDED row)
#   fixed <tag> <file>:<line>                        (one for each fixed wait)
#   total prod=<n> test=<n> out-of-scope=<n> bench=<n> <class>=<n> ...
#         (the counts of the test classes have the labels event-poll=,
#         event-wait=, watchdog=, test-clock=, fixed-wait=, busy-wait=,
#         unmarked= and spike=)
#
# Exit code: 0 when complete. 1 when a prod hit is unclassified or awk fails.
# With --gate, also 1 while a test hit is test-fixed-wait, test-busy-wait or
# test-unmarked (test-event-poll, test-event-wait, test-watchdog, test-clock
# and test-spike do not fail it). 2 on a usage error.

SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$(dirname "$0")/.." || exit 2
export LC_ALL=C

TAB=$(printf '\t')

GATE=0
MODE=run
for arg in "$@"; do
  case "$arg" in
    --gate) GATE=1 ;;
    --self-test) MODE=self-test ;;
    *)
      echo "usage: time-inventory.sh [--gate | --self-test]" >&2
      exit 2
      ;;
  esac
done

# The paths that Phase 45 does not convert (CONTEXT "[Crate scope]"). One on
# each line: <path>@<reason>. A hit under such a path is out-of-scope. The
# tests of crates/chunk-store/src/sync.rs are out-of-scope too.
read -r -d '' DEFERRED <<'DEFERRED_END'
crates/metadata/src@[Crate scope]: not converted in Phase 45 (the WAL timer and the waits of metadata)
crates/storage/src@[Crate scope]: not converted in Phase 45 (scrub_walk, journal.rs)
crates/chunk-store/src@[Crate scope]: not converted in Phase 45 (only the SyncWait of sync.rs is in scope)
crates/storage/tests@[Crate scope]: not converted in Phase 45
crates/metadata/tests@[Crate scope]: not converted in Phase 45
crates/chunk-store/tests@[Crate scope]: not converted in Phase 45
crates/storage-cli/tests@[Crate scope]: not converted in Phase 45
DEFERRED_END

# The by-hand spikes: tests that measure real time and that only a person
# runs (cargo test --features extended-tests). One on each line: <file>@<fn>@<reason>. A sleep
# in the fn is test-spike only when the fn also has an #[cfg(feature = "extended-tests")] attribute.
read -r -d '' SPIKES <<'SPIKES_END'
crates/slicefs-cli/tests/stress_harness.rs@s5_gate_fairness@spike S5 (Phase 18), run in the extended-test lane: it measures the real hold and wait times of the commit gate
crates/storage-s3/tests/stub.rs@s3_multipart_backend_ab@explicit multipart A/B spike: real synthetic per-part latency, also run by the extended-test lane
SPIKES_END

# The polls with no time limit: a loop that waits for a state and has no
# time limit, because it runs for the whole life of the test process and no
# test waits for it. One on each line: <file>@<fn>@<reason>. A sleep in the
# fn that is an event poll in all but the time limit (mark poll-nobound) is
# test-event-poll; with no state exit it stays test-unmarked.
read -r -d '' UNBOUNDED <<'UNBOUNDED_END'
crates/slicefs-cli/tests/stress_harness.rs@start_deadlock_watchdog@the lock-cycle check of the stress builds with deadlock-detect: a detached thread that asks parking_lot for a cycle once each second for the life of the process; no test waits for it, and the stall watchdog of each run bounds the run
UNBOUNDED_END

# The classes of prod hits. One rule on each line:
#   <file ERE> @ <fn ERE> @ <text ERE> @ <class> @ <reason>
# The file and fn EREs match the whole name; * matches any fn or any text.
# The text ERE matches a part of the source line. The first rule that matches
# wins, so a rule for some lines of a fn comes before the rule for that fn.
# Each rule names a file, a fn and a text, except the clock rule, which
# matches the shape of the wait line: a new wait or time read in a file with
# rules must come out unclassified.
read -r -d '' RULES <<'RULES_END'
crates/slicefs/src/.*|crates/storage-engine/src/.*|crates/chunk-store/src/sync[.]rs@*@[.]wait_(timeout|for)[(].*[.]slice[(]@clock@the clock gives the time of the wait on its line, so a test that moves the clock wakes it
crates/storage-engine/src/store[.]rs@default@SystemClock[(]Instant::now[(][)][)]@clock-impl@SystemClock: the start of the system clock
crates/storage-engine/src/store[.]rs@now@self[.]0[.]elapsed[(][)]@clock-impl@SystemClock: the time of the system clock
crates/storage-engine/src/store[.]rs@sleep@std::thread::sleep[(]d[)]@clock-impl@SystemClock: the sleep of the system clock
crates/storage-engine/src/manual_clock[.]rs@settle|sleep@Instant::now[(]|[.]elapsed[(][)]|[.]wait_timeout[(]@clock-impl@ManualClock: the real-time cap of advance and sleep (a hang guard) and its internal condvar waits
crates/chunk-store/src/sync[.]rs@wait_for@self[.]0[.]wait_for[(]&mut guard[.]g, timeout[)]@primitive@the lock-ranked condvar wrapper: a pass-through wait; its callers are scanned
crates/slicefs/src/util[.]rs@epoch|ts@SystemTime::now[(]@wall@the wall time of a log or probe line
crates/slicefs/src/roots[.]rs@read@SystemTime::now[(]@wall@the wall time of a root, a pin or a gc age
crates/slicefs/src/ctl[.]rs@send_within@SystemTime::now[(]@wall@the time part of the id of a ctl request (UUIDv7)
crates/slicefs/src/ctl[.]rs@young@SystemTime::now[(]@wall@the age of a ctl/mount-<id>.end file from its modification time, not a wait (WR-07 of the Phase 60 review)
crates/slicefs/src/filesystem[.]rs@now_pair|system_now@SystemTime::now[(]@wall@the wall time of a file time (mtime, ctime)
crates/slicefs/src/fuse_callbacks[.]rs@setattr@SystemTime::now[(]@wall@a timestamp, not a wait: the wall time that a touch sets as a file time
crates/slicefs/src/ctl[.]rs@retry_lock@Instant::now[(]|thread::sleep[(]LOCK_STEP[)]@other-process@the flock retry of a ctl lock that another process holds
crates/slicefs/src/ctl[.]rs@send_within@thread::sleep[(]POLL[)]@other-process@the ctl client poll of the reply file that the server process writes
crates/slicefs/src/ctl[.]rs@join@thread::sleep[(]POLL[)]@other-process@the poll of a joined mount client for the lock of its mount, which the store process holds
crates/slicefs/src/header[.]rs@try_store_lock@Instant::now[(]|thread::sleep[(]LOCK_POLL[)]@other-process@the flock retry of store.lock that another process holds
crates/slicefs/src/unmount[.]rs@run_unmount@thread::sleep[(]Duration::from_secs[(]1[)][)]@other-process@the pause after the kill of the processes that hold a mount
crates/slicefs/src/unmount[.]rs@wait_exit|wait_store_free|wait_lock_free|wait_daemon@Instant::now[(]|[.]elapsed[(][)]|thread::sleep[(]EXIT_POLL[)]@other-process@the wait for daemon processes to end and to free their locks
crates/slicefs/src/unmount[.]rs@stdout_within@recv_timeout[(]limit[)]|Instant::now[(]|thread::sleep[(]REAP_POLL[)]@other-process@the time limit of an external command (lsof, ps, an unmount program) that can stall on a mount that does not answer, from its start to its exit
crates/slicefs/src/unmount[.]rs@force_call_within@recv_timeout[(]cap[)]@other-process@the time limit of the forced unmount call of a signal stop on macOS (#786), which can stall on a mount whose server does not answer; the cap comes from the clock of the stop
RULES_END

# The cases of --self-test. Each case writes fixtures into a fresh tree that
# holds a copy of this script, runs the copy and checks the exit codes and
# the classes.
self_test() {
  local t fails=0 out rc rcg
  t=$(mktemp -d "${TMPDIR:-/tmp}/time-inv-self.XXXXXX") || exit 2
  trap 'rm -rf "$t"' EXIT
  fresh() {
    rm -rf "$t/tree"
    mkdir -p "$t/tree/scripts" "$t/tree/crates"
    cp "$SELF" "$t/tree/scripts/time-inventory.sh"
  }
  # fixture <file> <content>: one fixture file in the tree.
  fixture() {
    mkdir -p "$t/tree/$(dirname "$1")"
    printf '%s\n' "$2" > "$t/tree/$1"
  }
  # run_case <name> <want default rc> <want gate rc> <want hit classes>
  # The stderr of both runs goes to files; a failed case prints them.
  run_case() {
    out=$(bash "$t/tree/scripts/time-inventory.sh" 2> "$t/err")
    rc=$?
    bash "$t/tree/scripts/time-inventory.sh" --gate > /dev/null 2> "$t/err-gate"
    rcg=$?
    local cls
    cls=$(printf '%s\n' "$out" | awk -F"$TAB" '$1 == "hit" { print $4 }' | sort -u | tr '\n' ' ')
    if [ "$rc" = "$2" ] && [ "$rcg" = "$3" ] && [ "$cls" = "$4 " ]; then
      echo "ok    $1"
    else
      echo "FAIL  $1: default=$rc (want $2) gate=$rcg (want $3) classes=[$cls] (want [$4 ])"
      sed 's/^/      stderr: /' "$t/err"
      sed 's/^/      stderr (--gate): /' "$t/err-gate"
      fails=$((fails + 1))
    fi
  }

  # A: a real sleep in a production fn with no rule.
  fresh
  fixture crates/slicefs/src/work.rs 'pub fn work(d: Duration) {
    std::thread::sleep(d);
}'
  run_case "A: a real sleep in a prod fn is unclassified" 1 1 unclassified

  # B: the clock gives the time of the wait on the line of the wait.
  fresh
  fixture crates/slicefs/src/work.rs 'pub fn wait(s: &S, scope: &SliceScope, left: Duration) {
    let g = s.m.lock().unwrap();
    let _ = s.cv.wait_timeout(g, scope.slice(left)).unwrap();
}'
  run_case "B: a condvar wait with .slice( on its line is clock" 0 0 clock

  # B2: the time comes from an earlier line: the wait line decides.
  fresh
  fixture crates/slicefs/src/work.rs 'pub fn wait(s: &S, clock: &dyn Clock, left: Duration) {
    let g = s.m.lock().unwrap();
    let d = clock.slice(left);
    let _ = s.cv.wait_timeout(g, d).unwrap();
}'
  run_case "B2: a wait whose time comes from an earlier line is unclassified" 1 1 unclassified

  # H: a wall-clock read is wall only in a fn that has a wall rule.
  fresh
  fixture crates/slicefs/src/roots.rs 'pub fn new_name() -> u64 {
    std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}'
  run_case "H: a wall-clock read in a fn with no wall rule is unclassified" 1 1 unclassified
  fresh
  fixture crates/slicefs/src/util.rs 'pub(crate) fn epoch() -> u64 {
    let now = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    now.as_secs()
}'
  run_case "H: a wall-clock read in a fn with a wall rule is wall" 0 0 wall

  # C: a sleep in a #[cfg(test)] fn before a later test module is a test hit
  # (the default mode passes); the prod fn between them has no hit. The sleep
  # has no reason, so the gate fails.
  fresh
  fixture crates/slicefs/src/work.rs '#[cfg(test)]
fn settle() {
    std::thread::sleep(Duration::from_millis(5));
}

pub fn add(a: u32) -> u32 {
    a + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn adds() {
        assert_eq!(super::add(1), 2);
    }
}'
  run_case "C: a sleep in a cfg(test) fn before the test module is a test hit" 0 1 test-unmarked

  # C2: the code after a #[cfg(test)] impl block is prod again.
  fresh
  fixture crates/slicefs/src/work.rs '#[cfg(test)]
impl Prepared {
    pub(crate) fn held(&self) -> bool {
        true
    }
}

pub fn retry(d: Duration) {
    std::thread::sleep(d);
}'
  run_case "C2: a sleep after a cfg(test) impl block is prod" 1 1 unclassified

  # E: a bounded poll of a condition in a test.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let mut child = spawn();
    let begin = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        assert!(begin.elapsed() < LIMIT, "the child did not end");
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "E: an event poll in a loop is test-event-poll" 0 0 test-event-poll

  # E2: a fixed wait cannot call itself a poll.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let _child = spawn();
    // real time: event poll: a child process
    std::thread::sleep(Duration::from_millis(20));
    check();
}'
  run_case "E2: an event poll with no loop is test-unmarked" 0 1 test-unmarked

  # E3: the loop line of a poll can be far above the sleep.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let mut child = spawn();
    let begin = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if begin.elapsed() >= LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child did not end");
        }
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "E3: an event poll whose loop line is far above is test-event-poll" 0 0 test-event-poll

  # E4: a loop that closed above the sleep does not enclose it.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_after_a_loop() {
    for n in 0..3 {
        start(n);
    }
    // real time: event poll: a child process
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "E4: a sleep after a closed loop is test-unmarked" 0 1 test-unmarked

  # E5: the for of an impl line opens no loop.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs 'impl Wait for Probe {
    fn pause(&self) {
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "E5: the for of an impl line is no loop" 0 1 test-unmarked

  # E6: a fixed-count for with no exit is a fixed wait in a loop.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_three_times() {
    for _ in 0..3 {
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "E6: a sleep in a fixed-count for with no exit is test-unmarked" 0 1 test-unmarked

  # E7: a loop whose only break is unconditional ends after one pass.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_once() {
    loop {
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
        break;
    }
}'
  run_case "E7: a sleep in a loop whose only break is unconditional is test-unmarked" 0 1 test-unmarked

  # E8: a bounded for that breaks on the event is a poll.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let mut child = spawn();
    for _ in 0..50 {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "E8: a for with a conditional break is test-event-poll" 0 0 test-event-poll

  # W1 to W6: loops that the rule of Phase 56 took as event polls, but that
  # wait a fixed time, cannot end on the event or have no time limit.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_200_ms() {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(200) {
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "W1: a while on the time only is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_three_times() {
    for _ in 0..3 {
        for x in xs() {
            if x == 1 {
                break;
            }
        }
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "W2: a break that ends an inner loop is no exit" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_three_times() -> std::io::Result<()> {
    for _ in 0..3 {
        let _ = f()?;
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}'
  run_case "W3: a ? is no exit" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_three_times() {
    for _ in 0..3 {
        let g = || {
            return 1;
        };
        let h = |x: u32| if x > 1 { return x; } else { 0 };
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "W4: a return in a closure is no exit" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let mut child = spawn();
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "W5: a poll with no time limit is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_200_ms() {
    let t = Instant::now();
    loop {
        if t.elapsed() > Duration::from_millis(200) {
            break;
        }
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "W6: a break under a time guard only is test-unmarked" 0 1 test-unmarked

  # E9: a while on the time with a return on the state in its body.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs 'fn wait_until(limit: Duration, f: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < limit {
        if f() {
            return true;
        }
        // real time: event poll: a thread start
        std::thread::sleep(Duration::from_millis(10));
    }
    f()
}'
  run_case "E9: a while on the time with a return on the state is test-event-poll" 0 0 test-event-poll

  # E10: a match arm that returns on the state, and a time guard in a match.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs 'fn take(file: &File) -> Option<Held> {
    let t = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Some(Held(file)),
            Err(WouldBlock) if t.elapsed() < LIMIT => {
                // real time: event poll: the flock of another holder
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("flock: {e:?}"),
        }
    }
}'
  run_case "E10: a match arm that returns on the state is test-event-poll" 0 0 test-event-poll

  # I1, I2: a while header of more lines, and a poll on one line.
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let t = Instant::now();
    while !done()
        && t.elapsed() < LIMIT
    {
        // real time: event poll: a child process
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "I1: a while header of more lines is test-event-poll" 0 0 test-event-poll
  fresh
  fixture crates/slicefs-cli/tests/poll.rs '#[test]
fn waits_for_the_child() {
    let t = Instant::now();
    // real time: event poll: a child process
    while !done() && t.elapsed() < LIMIT { std::thread::sleep(Duration::from_millis(20)); }
}'
  run_case "I2: a poll on one line is test-event-poll" 0 0 test-event-poll

  # U1, U2: a poll with no time limit passes only in a fn of UNBOUNDED, and
  # only with a state exit.
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs 'fn start_deadlock_watchdog() {
    std::thread::spawn(|| {
        let cycles = loop {
            // real time: event poll: a lock cycle
            std::thread::sleep(Duration::from_secs(1));
            let cycles = check();
            if !cycles.is_empty() {
                break cycles;
            }
        };
    });
}'
  run_case "U1: a poll with no time limit in a fn of UNBOUNDED is test-event-poll" 0 0 test-event-poll
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs 'fn start_deadlock_watchdog() {
    std::thread::spawn(|| loop {
        // real time: event poll: a lock cycle
        std::thread::sleep(Duration::from_secs(1));
    });
}'
  run_case "U2: a loop with no state exit in a fn of UNBOUNDED is test-unmarked" 0 1 test-unmarked

  # R1 to R9: timed waits on a channel in a test (recv_timeout and
  # recv_deadline with a constant time). A wait that the test passes only
  # at its time limit is a fixed wait; a wait that fails the test at the
  # limit waits for an event.
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn a_create_must_not_end() {
    let early = done.recv_timeout(Duration::from_millis(300));
    go.send(()).unwrap();
    assert!(early.is_err(), "the create waited");
}'
  run_case "R1: a recv_timeout that must time out is test-unmarked" 0 1 test-unmarked
  if grep -q 'crates/slicefs-cli/tests/recv.rs:3' "$t/err-gate"; then
    echo "ok    R1: the gate names the file and line of the wait"
  else
    echo "FAIL  R1: the gate does not name crates/slicefs-cli/tests/recv.rs:3"
    sed 's/^/      stderr (--gate): /' "$t/err-gate"
    fails=$((fails + 1))
  fi
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn a_submit_blocks() {
    assert_eq!(
        rx.recv_timeout(Duration::from_millis(200)),
        Err(RecvTimeoutError::Timeout),
        "a submit blocks"
    );
}'
  run_case "R2: a recv_timeout compared with Timeout is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn a_deadline_must_pass() {
    let r = rx.recv_deadline(Instant::now() + LIMIT);
    assert!(r.is_err());
}'
  run_case "R3: a recv_deadline that must time out is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn the_job_runs() {
    rx.recv_timeout(Duration::from_secs(5)).expect("the job ran");
    let n = rx
        .recv_timeout(WAIT)
        .unwrap();
    let m = rx.recv_deadline(LIMIT)?;
    assert_eq!(rx.recv_timeout(WAIT), Ok(3), "the third job");
    let left = limit - t.elapsed();
    let _ = rx.recv_timeout(left);
}'
  run_case "R4: a recv wait that fails the test at its limit is test-event-wait" 0 0 test-event-wait
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn the_read_ends() {
    let read = rx.recv_timeout(WAIT);
    go.send(()).ok();
    assert!(read.expect("the read ended") == want);
    let first = event.recv_timeout(LIMIT);
    assert_eq!(first, Ok("wait"), "the first event");
}'
  run_case "R5: a recv wait whose later check fails at the limit is test-event-wait" 0 0 test-event-wait
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn the_read_ends() {
    let got = match rx.recv_timeout(WAIT) {
        Ok(r) => r,
        Err(e) => {
            go.send(()).ok();
            panic!("the read waited: {e:?}");
        }
    };
}'
  run_case "R6: a match whose Err arm panics is test-event-wait" 0 0 test-event-wait
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn a_write_waits() {
    let mut waiting = None;
    for _ in 0..20 {
        match rx.recv_timeout(WAIT) {
            Ok(r) => check(r),
            Err(_) => {
                waiting = Some(());
                break;
            }
        }
    }
}'
  run_case "R7: a match whose Err arm goes on is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/recv.rs 'fn hook(go: &Receiver<()>) {
    // real time: watchdog: the hook goes on by itself after WAIT
    let _ = go.recv_timeout(WAIT);
}

fn parker(go: &Receiver<()>) {
    let _ = go.recv_timeout(WAIT);
}'
  run_case "R8: a parked hook is test-watchdog with the mark and test-unmarked with none" 0 1 "test-unmarked test-watchdog"
  fresh
  fixture crates/slicefs-cli/tests/recv.rs '#[test]
fn waits_for_the_load() {
    for _ in 0..50 {
        // real time: event poll: the end of the load
        match rx.recv_timeout(PACE) {
            Ok(_) => return,
            Err(_) => {}
        }
    }
    panic!("no end");
}'
  run_case "R9: a recv wait as the pause of an event poll is test-event-poll" 0 0 test-event-poll

  # C1 to C4: condvar waits and park_timeout in a test.
  fresh
  fixture crates/slicefs-cli/tests/cv.rs '#[test]
fn waits_300_ms() {
    let g = m.lock().unwrap();
    let _ = cv.wait_timeout(g, Duration::from_millis(300)).unwrap();
    std::thread::park_timeout(Duration::from_millis(300));
}'
  run_case "C1: a condvar wait_timeout and a park_timeout with no loop are test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/slicefs-cli/tests/cv.rs '#[test]
fn waits_for_the_flag() {
    let t = Instant::now();
    let mut g = m.lock().unwrap();
    while !*g && t.elapsed() < LIMIT {
        // real time: event poll: the flag
        g = cv.wait_timeout(g, Duration::from_millis(10)).unwrap().0;
    }
    while !done() && t.elapsed() < LIMIT {
        // real time: event poll: the flag
        std::thread::park_timeout(Duration::from_millis(10));
    }
}'
  run_case "C2: a condvar wait or a park in an event poll is test-event-poll" 0 0 test-event-poll
  fresh
  fixture crates/slicefs-cli/tests/cv.rs '#[test]
fn waits_for_the_count() {
    let g = m.lock().unwrap();
    let (n, _) = cv.wait_timeout_while(g, Duration::from_secs(5), |n| *n < 4).unwrap();
}'
  run_case "C3: a wait_timeout_while has a state predicate: test-event-wait" 0 0 test-event-wait
  fresh
  fixture crates/storage-engine/tests/cv.rs 'fn sleep_on(cv: &Condvar, g: Guard, scope: &SliceScope, left: Duration) {
    let _ = cv.wait_timeout(g, scope.slice(left)).unwrap();
}'
  run_case "C4: a condvar wait whose time the clock gives is test-clock" 0 0 test-clock

  # T1 to T3: a tokio timeout in a test.
  fresh
  fixture crates/storage-s3/tests/late.rs 'use tokio::time::timeout;

#[tokio::test]
async fn a_call_must_not_end() {
    let r = timeout(Duration::from_millis(300), call()).await;
    assert!(r.is_err());
    let s = tokio::time::timeout(Duration::from_millis(300), call()).await;
    assert!(s.is_err());
}'
  run_case "T1: a tokio timeout on real time that must time out is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/storage-s3/tests/late.rs '#[tokio::test]
async fn a_call_ends() {
    tokio::time::timeout(LIMIT, call()).await.expect("the call ended");
}'
  run_case "T2: a tokio timeout that fails the test at its limit is test-event-wait" 0 0 test-event-wait
  fresh
  fixture crates/storage-s3/tests/late.rs '#[tokio::test(start_paused = true)]
async fn a_call_must_not_end() {
    let r = tokio::time::timeout(Duration::from_secs(30), call()).await;
    assert!(r.is_err());
}'
  run_case "T3: a tokio timeout on paused time is test-clock" 0 0 test-clock

  # B1 to B4: a loop that only the time ends is a busy loop. A loop with a
  # state exit, and a for loop that times its passes, are not.
  fresh
  fixture crates/slicefs-cli/tests/busy.rs '#[test]
fn spins_200_ms() {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(200) {}
}'
  run_case "B1: a while on the time only is test-busy-wait" 0 1 test-busy-wait
  if grep -q 'crates/slicefs-cli/tests/busy.rs:4' "$t/err-gate"; then
    echo "ok    B1: the gate names the file and line of the loop"
  else
    echo "FAIL  B1: the gate does not name crates/slicefs-cli/tests/busy.rs:4"
    sed 's/^/      stderr (--gate): /' "$t/err-gate"
    fails=$((fails + 1))
  fi
  fresh
  fixture crates/slicefs-cli/tests/busy.rs '#[test]
fn works_for_1_s() {
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        work();
    }
    let t = Instant::now();
    loop {
        work();
        if t.elapsed() > LIMIT {
            break;
        }
    }
}'
  run_case "B2: a loop of work that only the time ends is test-busy-wait" 0 1 test-busy-wait
  fresh
  fixture crates/slicefs-cli/tests/busy.rs '#[test]
fn spins_until_the_flag() {
    let t = Instant::now();
    while !done() {
        assert!(t.elapsed() < LIMIT, "the flag");
        std::thread::yield_now();
    }
    for _ in 0..50 {
        let t0 = Instant::now();
        work();
        slowest = slowest.max(t0.elapsed());
    }
    rx.recv_timeout(WAIT).expect("the end");
}'
  run_case "B3: a spin with a state exit and a timed for are no busy loop" 0 0 test-event-wait
  fresh
  fixture crates/slicefs/src/work.rs 'pub fn add(a: u32) -> u32 {
    a + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn spins() {
        let t = std::time::Instant::now();
        while t.elapsed() < LIMIT {
            std::hint::spin_loop();
        }
    }
}'
  run_case "B4: a busy loop in a test region of prod code is test-busy-wait" 0 1 test-busy-wait

  # F: a test sleep with no reason; the gate names its file and line.
  fresh
  fixture crates/storage-engine/tests/pause.rs '#[test]
fn waits() {
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F: a test sleep with no reason is test-unmarked" 0 1 test-unmarked
  if grep -q 'crates/storage-engine/tests/pause.rs:3' "$t/err-gate"; then
    echo "ok    F: the gate names the file and line"
  else
    echo "FAIL  F: the gate does not name crates/storage-engine/tests/pause.rs:3"
    sed 's/^/      stderr (--gate): /' "$t/err-gate"
    fails=$((fails + 1))
  fi

  # F2, F3: a fixed wait fails the gate, also with an issue number or a tag
  # that was an exception before Phase 56; the gate names its file and line.
  fresh
  fixture crates/slicefs/tests/drain.rs '#[test]
fn drains() {
    // real time: fixed wait (#123): no event for the drain wait
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F2: a fixed wait with an issue number fails the gate" 0 1 test-fixed-wait
  if grep -q 'crates/slicefs/tests/drain.rs:4' "$t/err-gate"; then
    echo "ok    F2: the gate names the file and line of a fixed wait"
  else
    echo "FAIL  F2: the gate does not name crates/slicefs/tests/drain.rs:4"
    sed 's/^/      stderr (--gate): /' "$t/err-gate"
    fails=$((fails + 1))
  fi
  fresh
  fixture crates/slicefs/src/work.rs 'pub fn add(a: u32) -> u32 {
    a + 1
}

#[cfg(test)]
mod tests {
    #[test]
    fn waits_for_the_lock() {
        // real time: fixed wait (other-process): a child holds the flock
        std::thread::sleep(Duration::from_millis(20));
    }
}'
  run_case "F3: a fixed wait with a former exception tag fails the gate" 0 1 test-fixed-wait

  # F4: a fixed wait with any other tag, and the old form.
  fresh
  fixture crates/storage-s3/tests/later.rs '#[test]
fn later() {
    // real time: fixed wait (later): the fix comes later
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F4: a fixed wait with any other tag fails the gate" 0 1 test-fixed-wait
  fresh
  fixture crates/storage-s3/tests/old.rs '#[test]
fn old() {
    // real time: the child needs time
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F4: the old form of the reason is test-unmarked" 0 1 test-unmarked

  # S1: a sleep in a listed spike fn with #[cfg(feature = "extended-tests")] (here in a closure).
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs '#[test]
#[cfg(feature = "extended-tests")]
fn s5_gate_fairness() {
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
        });
    });
}'
  run_case "S1: a sleep in a listed extended-test spike is test-spike" 0 0 test-spike

  # S2: the SPIKES row alone does not exempt a fn with no #[cfg(feature = "extended-tests")].
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs '#[test]
fn s5_gate_fairness() {
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
        });
    });
}'
  run_case "S2: a listed spike without the extended feature is not a spike" 0 1 test-unmarked

  # S3: #[cfg(feature = "extended-tests")] alone does not exempt a fn (only listed spikes are exempt).
  fresh
  fixture crates/slicefs-cli/tests/child.rs '#[test]
#[cfg(feature = "extended-tests")]
fn temp_child() {
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "S3: an extended test that is not listed is not a spike" 0 1 test-unmarked

  # G: a test of a crate that Phase 45 does not convert.
  fresh
  fixture crates/storage/tests/journal.rs '#[test]
fn replays() {
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "G: a test sleep under a deferred path is out-of-scope" 0 0 out-of-scope

  # D: a usage error.
  fresh
  bash "$t/tree/scripts/time-inventory.sh" --bogus > /dev/null 2>&1
  rc=$?
  if [ "$rc" = 2 ]; then
    echo "ok    D: a usage error exits 2"
  else
    echo "FAIL  D: a usage error: exit $rc (want 2)"
    fails=$((fails + 1))
  fi

  if [ "$fails" -gt 0 ]; then
    echo "TIME INVENTORY self-test FAILED: $fails case(s)"
    exit 1
  fi
  echo "TIME INVENTORY self-test ok"
  exit 0
}

if [ "$MODE" = self-test ]; then
  self_test
fi

SCR=$(mktemp -d "${TMPDIR:-/tmp}/time-inv.XXXXXX") || exit 2
trap 'rm -rf "$SCR"' EXIT
RC=0
printf '%s\n' "$RULES" > "$SCR/rules"
printf '%s\n' "$SPIKES" > "$SCR/spikes"
printf '%s\n' "$UNBOUNDED" > "$SCR/unbounded"

# One awk program for each file. It finds the test regions and the enclosing
# fn of each line and prints the raw hits. A test region is the item after a
# #[cfg(test)] or #[cfg(all(test, ...))] line (a block to its closing brace,
# or a single line item). cfg(any(test, ...)) and cfg(not(test)) are not
# test-only. The enclosing fn ends when the brace depth comes back to the
# depth of its fn line, so a line after a fn has no fn name (or the name of
# the outer fn).
#   kind      the kind of a hit outside a test region
#   tkind     the kind of a hit in a test region
#   testfile  1 for a test file: only its sleeps count
# The mark of a test sleep is from the "// real time:" line in the comment
# lines right above it: poll, poll-noloop, poll-noexit, fixed:<tag> or none.
# Each line also keeps its brace depth at the line start (D), for the walk
# of an event poll out to its enclosing loop.
read -r -d '' AWKPROG <<'AWK_END'
function strip(s) {
  sub(/[ \t]\/\/.*$/, "", s)
  gsub(/"([^"\\]|\\.)*"/, "\"\"", s)
  gsub(/'[^'\\]'/, "''", s)
  gsub(/'\\.'/, "''", s)
  return s
}
# The kind of time call on a stripped line, or "" for none.
function what(s) {
  gsub(/(^|[^A-Za-z0-9_])fn[ \t]+sleep[ \t]*[(]/, " fn _(", s)
  if (s ~ /thread::sleep[(]|time::sleep[(]|(^|[^A-Za-z0-9_.:])sleep[(]/) return "sleep"
  if (s ~ /recv_timeout[(]|[.]wait_timeout[(]|[.]wait_for[(]|wait_timeout_while[(]|park_timeout[(]|recv_deadline[(]|time::timeout[(]/) return "wait"
  if (TT && s ~ /(^|[^A-Za-z0-9_.:])timeout[(]/) return "wait"
  if (s ~ /SystemTime::now[(]/) return "wall"
  if (s ~ /Instant::now[(]/) return "now"
  if (s ~ /[.]elapsed[(][)]/) return "elapsed"
  return ""
}
# 1 when the stripped line s has the word w.
function word(s, w) {
  return s ~ ("(^|[^A-Za-z0-9_])" w "([^A-Za-z0-9_]|$)")
}
# 1 when the stripped line s opens a loop: loop, while or for (not the for
# of an impl line).
function isloop(s) {
  return (word(s, "loop") || word(s, "while") || word(s, "for")) && !word(s, "impl")
}
# 1 when the stripped text s reads the time (a time limit, not a state).
function timeterm(s) {
  return s ~ /[.]elapsed[(][)]|Instant::now[(]/
}
# 1 when the stripped line s opens a body that a break or return in it does
# not leave the loop of: an inner loop, a closure (|...| {), an async block
# or a nested fn.
function isinner(s) {
  return isloop(s) || s ~ /[|][ \t]*[{]/ || (word(s, "async") && s ~ /[{]/) || word(s, "fn")
}
# The mark of an event poll at the sleep line i: walk up through the blocks
# that enclose the sleep (a line whose start depth is below the current depth
# opens one) to the fn line. The innermost loop, while or for block decides
# (loopexit). A loop on the line of the sleep itself (before the sleep) is a
# one-line poll. A line that is only { ends a loop header of more lines
# (rustfmt form of a long while condition): the lines above it at its depth,
# up to the loop keyword, are the header. No loop before the fn line:
# poll-noloop.
function pollmark(i,    cur, q, s, h, pre) {
  pre = S[i]
  sub(/sleep[(].*$/, "", pre)
  if (isloop(pre) && pre ~ /[{]/) return loopexit(i, i)
  cur = D[i]
  for (q = i - 1; q >= 1 && cur > 0; q--) {
    s = S[q]
    if (s ~ /^[ \t]*$/ || D[q] >= cur) continue
    if (s ~ /^[ \t]*[{][ \t]*$/) {
      for (h = q - 1; h >= 1; h--) {
        if (S[h] ~ /^[ \t]*$/) continue
        if (D[h] != D[q] || S[h] ~ /[;{}][ \t]*$/ || word(S[h], "fn")) break
        if (isloop(S[h])) return loopexit(h, q)
      }
    }
    if (isloop(s)) return loopexit(q, q)
    if (word(s, "fn")) return "poll-noloop"
    cur = D[q]
  }
  return "poll-noloop"
}
# The guard of an exit (a break or return) on line j: the line itself when it
# has if, else or =>; else the line that opens the block of j (for a plain
# } else { line, the if line of that chain). "" when j is right in the loop
# body (an unconditional exit).
function guard(j, base,    g, k) {
  if (word(S[j], "if") || word(S[j], "else") || S[j] ~ /=>/) return S[j]
  if (D[j] <= base + 1) return ""
  for (g = j - 1; g > 0 && (S[g] ~ /^[ \t]*$/ || D[g] >= D[j]); g--) ;
  if (word(S[g], "else") && !word(S[g], "if")) {
    for (k = g - 1; k > 0; k--) {
      if (S[k] ~ /^[ \t]*$/ || D[k] != D[g]) continue
      if (word(S[k], "if")) return S[k]
    }
  }
  return S[g]
}
# The test of the loop whose header is the lines h to q (q opens the body;
# h == q for a header on one line). An event poll needs both:
# - a state exit: a while condition with a part (between && and ||) that is
#   not a time and not true, or in the body of the loop itself a break or a
#   return whose guard (see guard) does not read the time. A break or a
#   return in an inner loop, a closure, an async block or a nested fn does
#   not leave this loop, and a ? is an error exit, not an event.
# - a time limit: the header is a for (a count of passes), or the header or
#   a line in the body of the loop itself reads the time (.elapsed(),
#   Instant::now().
# No state exit: poll-noexit. No time limit: poll-nobound.
function loopexit(h, q,    j, k, s, hdr, c, n, P, state, bound, skip) {
  hdr = ""
  for (k = h; k <= q; k++) hdr = hdr " " S[k]
  state = 0; bound = 0
  if (word(hdr, "for")) bound = 1
  if (timeterm(hdr)) bound = 1
  if (word(hdr, "while")) {
    c = hdr
    sub(/^.*(^|[^A-Za-z0-9_])while[ \t]+/, "", c)
    sub(/[{][^{]*$/, "", c)
    n = split(c, P, /&&|[|][|]/)
    for (k = 1; k <= n; k++)
      if (P[k] !~ /^[ \t]*$/ && P[k] !~ /^[ \t]*true[ \t]*$/ && !timeterm(P[k])) state = 1
  }
  skip = -1
  for (j = q + 1; j <= NR && D[j] > D[q]; j++) {
    s = S[j]
    if (s ~ /^[ \t]*$/) continue
    if (skip >= 0) {
      if (D[j] > skip) continue
      skip = -1
    }
    if (isinner(s)) {
      if (j < NR && D[j + 1] > D[j]) skip = D[j]
      continue
    }
    if (timeterm(s)) bound = 1
    # An exit after the start of a closure on its line (|x| or || after
    # (, a comma, = or move) is taken as an exit of that closure.
    if (match(s, /(^|[^A-Za-z0-9_])(break|return)([^A-Za-z0-9_]|$)/) && substr(s, 1, RSTART) !~ /(^|[(,=]|move)[ \t]*[|]/) {
      c = guard(j, D[q])
      if (c != "" && !timeterm(c)) state = 1
    }
  }
  if (!state) return "poll-noexit"
  if (!bound) return "poll-nobound"
  return "poll"
}
# The form of a timed wait on the stripped line s of a test: recv (a
# recv_timeout or recv_deadline of a channel), condvar (a wait_timeout of a
# condvar), pred (a wait_timeout_while: it has a state predicate), park (a
# park_timeout), tokio (a tokio timeout), or "" for a form that the gate does
# not read in a test (a wait_for, which is also the name of test helpers).
function waitform(s) {
  if (s ~ /recv_timeout[(]|recv_deadline[(]/) return "recv"
  if (s ~ /wait_timeout_while[(]/) return "pred"
  if (s ~ /[.]wait_timeout[(]/) return "condvar"
  if (s ~ /park_timeout[(]/) return "park"
  if (s ~ /time::timeout[(]/ || (TT && s ~ /(^|[^A-Za-z0-9_.:])timeout[(]/)) return "tokio"
  return ""
}
# The text between the ( after the first name of the ERE n on the stripped
# line s and its closing ), or "?" when the call does not close on the line.
function callarg(s, n,    rest, d, k, ch) {
  if (!match(s, n "[(]")) return "?"
  rest = substr(s, RSTART + RLENGTH)
  d = 1
  for (k = 1; k <= length(rest); k++) {
    ch = substr(rest, k, 1)
    if (ch == "(") d++
    else if (ch == ")") {
      d--
      if (d == 0) return substr(rest, 1, k - 1)
    }
  }
  return "?"
}
# 1 when the text a is a constant time: a Duration::from_* of a number, a
# Duration::ZERO or MAX, or the name of a const (upper case), also after
# "Instant::now() +" (a deadline of recv_deadline). A call that does not
# close on its line ("?") counts as a constant, so it is read.
function constdur(a) {
  if (a == "?") return 1
  gsub(/^[ \t]+|[ \t]+$/, "", a)
  sub(/^((std::)?time::)?Instant::now[(][)][ \t]*[+][ \t]*/, "", a)
  if (a ~ /^((std::)?time::)?Duration::from_[a-z0-9_]+[(][ \t]*[0-9_.]+[ \t]*[)]$/) return 1
  if (a ~ /^((std::)?time::)?Duration::(ZERO|MAX)$/) return 1
  if (a ~ /^([A-Za-z_][A-Za-z0-9_]*::)*[A-Z][A-Z0-9_]*$/) return 1
  return 0
}
# 1 when the timed wait at line i fails the test at its time limit, so the
# test goes on only on the event. The text t is the wait call to the end of
# its statement (a line that ends with ;, { or }, at most 8 lines). One of:
# - t has .expect(, .unwrap( or .unwrap_or_else(, or a ?;
# - the line has assert_eq!( and t compares the result with Ok(;
# - the statement is let NAME = ...; and a later line of the same fn has
#   NAME.expect(, NAME.unwrap(, NAME.unwrap_or_else( or assert_eq!(NAME, Ok(;
# - the statement is a match on the wait, and each arm on Err or _ has
#   panic!, unreachable! or abort( (matcharms).
function failsat(i, n,    t, j, e, name) {
  t = S[i]
  if (match(t, n "[(]")) t = substr(t, RSTART)
  for (e = i; e < i + 8 && e < NR && t !~ /[;{}][ \t]*$/; ) {
    e++
    t = t " " S[e]
  }
  if (t ~ /[.](expect|unwrap|unwrap_or_else)[(]|[)][ \t]*([.]await[ \t]*)?[?]/) return 1
  if (S[i] ~ /assert_eq![(]/ && t ~ /[)][ \t]*,[ \t]*Ok[(]/) return 1
  if (S[i] ~ /(^|[^A-Za-z0-9_])match[ \t]/ && t ~ /[{][ \t]*$/ && matcharms(e)) return 1
  if (match(S[i], /^[ \t]*let[ \t]+(mut[ \t]+)?[A-Za-z_][A-Za-z0-9_]*[ \t]*=/)) {
    name = substr(S[i], RSTART, RLENGTH)
    sub(/^[ \t]*let[ \t]+(mut[ \t]+)?/, "", name)
    sub(/[ \t]*=$/, "", name)
    if (name == "_") return 0
    for (j = e + 1; j <= NR && FN[j] == FN[i]; j++) {
      if (S[j] ~ ("(^|[^A-Za-z0-9_.])" name "[.](expect|unwrap|unwrap_or_else)[(]")) return 1
      if (S[j] ~ ("assert_eq![(][ \t]*" name "[ \t]*,[ \t]*Ok[(]")) return 1
    }
  }
  return 0
}
# 1 when the match whose body the line q opens has an arm on Err or _ and
# each such arm (its line and the deeper lines below it) has panic!,
# unreachable! or abort(.
function matcharms(q,    j, arm, txt, seen) {
  seen = 0; arm = 0; txt = ""
  for (j = q + 1; j <= NR + 1; j++) {
    if (j <= NR && S[j] ~ /^[ \t]*$/) continue
    if (j > NR || D[j] <= D[q] + 1) {
      if (arm) {
        if (txt !~ /panic![(]|unreachable![(]|abort[(]/) return 0
        seen = 1
      }
      if (j > NR || D[j] <= D[q]) break
      arm = (S[j] ~ /=>/ && S[j] ~ /^[ \t]*(Err[(]|_[ \t]*=>|[A-Za-z_:]*Err)/)
      txt = S[j]
      continue
    }
    txt = txt " " S[j]
  }
  return seen
}
# The mark of a timed wait at line i of a test that has no "// real time:"
# line, from its form w (see waitform):
#   clock   a condvar wait with .slice( on its line: the clock gives its time
#   paused  a tokio timeout in a file that pauses tokio time (start_paused or
#           time::pause()): the time is virtual
#   event   a wait that ends on the event and has a time limit: a pred wait,
#           or a recv or tokio wait whose statement fails the test at the
#           limit (failsat)
#   var     a recv wait whose time is not a constant: not read
#   none    any other wait: no reason
function waitmark(i, w,    n) {
  if (w == "condvar") return (S[i] ~ /[.]wait_timeout[(].*[.]slice[(]/) ? "clock" : "none"
  if (w == "pred") return "event"
  if (w == "park") return "none"
  if (w == "tokio" && TP) return "paused"
  n = (w == "tokio") ? "timeout" : "(recv_timeout|recv_deadline)"
  if (w == "recv" && !constdur(callarg(S[i], n))) return "var"
  return failsat(i, n) ? "event" : "none"
}
# The loop that encloses line i, or whose header line i is: sets LH (the
# first header line) and LQ (the line that opens the body). 0 when no loop
# encloses line i in its fn.
function encloop(i,    cur, q, s, h) {
  if (isloop(S[i])) {
    if (S[i] ~ /[{]/) {
      LH = i; LQ = i
      return 1
    }
    for (q = i + 1; q <= NR && q <= i + 8; q++) {
      if (S[q] ~ /^[ \t]*$/) continue
      if (D[q] != D[i]) break
      if (S[q] ~ /^[ \t]*[{][ \t]*$/) {
        LH = i; LQ = q
        return 1
      }
      if (S[q] ~ /[;}][ \t]*$/) break
    }
  }
  cur = D[i]
  for (q = i - 1; q >= 1 && cur > 0; q--) {
    s = S[q]
    if (s ~ /^[ \t]*$/ || D[q] >= cur) continue
    if (s ~ /^[ \t]*[{][ \t]*$/) {
      for (h = q - 1; h >= 1; h--) {
        if (S[h] ~ /^[ \t]*$/) continue
        if (D[h] != D[q] || S[h] ~ /[;{}][ \t]*$/ || word(S[h], "fn")) break
        if (isloop(S[h])) {
          LH = h; LQ = q
          return 1
        }
      }
    }
    if (isloop(s)) {
      LH = q; LQ = q
      return 1
    }
    if (word(s, "fn")) return 0
    cur = D[q]
  }
  return 0
}
# 1 when the time read at line i of a test is the first time read of a busy
# loop: a while or loop (not a for: a for counts passes) that encloses it,
# with no sleep and no timed wait in it, and with no state exit (loopexit
# gives poll-noexit), so only the time ends it. Such a loop spins for a
# fixed time. One hit for each loop.
function busy(i,    j, hdr, k) {
  if (!encloop(i)) return 0
  if (LH in BUSYSEEN) return 0
  hdr = ""
  for (k = LH; k <= LQ; k++) hdr = hdr " " S[k]
  if (word(hdr, "for") && !word(hdr, "while") && !word(hdr, "loop")) return 0
  for (j = LQ + 1; j <= NR && D[j] > D[LQ]; j++)
    if (what(S[j]) == "sleep" || what(S[j]) == "wait") return 0
  if (loopexit(LH, LQ) != "poll-noexit") return 0
  BUSYSEEN[LH] = 1
  return 1
}
{ L[NR] = $0 }
END {
  depth = 0; armed = 0; intest = 0; tstart = 0; sawopen = 0; sp = 0; ignarm = 0
  for (i = 1; i <= NR; i++) {
    line = L[i]
    D[i] = depth
    cmt = (line ~ /^[ \t]*\/\//)
    s = strip(line)
    S[i] = (cmt ? "" : s)
    if (!cmt && s ~ /use[ \t]+tokio::time::/ && word(s, "timeout")) TT = 1
    if (!cmt && s ~ /start_paused|time::pause[(]/) TP = 1
    isattr = (!cmt && s ~ /^[ \t]*#\[/)
    if (isattr) {
      if (s ~ /#\[cfg\((all\()?test[,)]/ && !intest) armed = 1
      if (line ~ /^[ \t]*#\[cfg\(feature[ \t]*=[ \t]*"extended-tests"\)\][ \t]*$/) ignarm = 1
    } else if (!cmt && armed && s !~ /^[ \t]*$/) {
      armed = 0; intest = 1; tstart = depth; sawopen = 0
    }
    TI[i] = intest
    if (!cmt && match(s, /(^|[^A-Za-z0-9_])fn[ \t]+[A-Za-z_][A-Za-z0-9_]*/)) {
      piece = substr(s, RSTART, RLENGTH)
      sub(/^.*fn[ \t]+/, "", piece)
      sp++; SN[sp] = piece; SD[sp] = depth; SO[sp] = 0; SI[sp] = ignarm
    }
    if (!cmt && !isattr && s !~ /^[ \t]*$/) ignarm = 0
    FN[i] = (sp > 0 ? SN[sp] : "-")
    IG[i] = (sp > 0 ? SI[sp] : 0)
    if (!cmt) {
      t = s
      o = gsub(/[{]/, "{", t)
      c = gsub(/[}]/, "}", t)
      depth += o - c
      if (sp > 0 && !SO[sp] && o > 0) SO[sp] = 1
      while (sp > 0 && SO[sp] && depth <= SD[sp]) sp--
      if (sp > 0 && !SO[sp] && s ~ /;[ \t]*$/) sp--
      if (intest) {
        if (o > 0) sawopen = 1
        if (sawopen && depth <= tstart) intest = 0
        else if (!sawopen && s ~ /;[ \t]*$/) intest = 0
      }
    }
  }
  if (depth != 0) {
    printf "time-inventory: unbalanced braces in %s (depth %d at the end)\n", f, depth > "/dev/stderr"
    bad = 1
  }
  for (i = 1; i <= NR; i++) {
    if (S[i] == "") continue
    w = what(S[i])
    if (w == "") continue
    k = (TI[i] ? tkind : kind)
    form = ""
    if (TI[i] || testfile) {
      if (w == "wall") continue
      if (w == "now" || w == "elapsed") {
        if (!busy(i)) continue
        w = "busy"
      }
      if (w == "wait") {
        form = waitform(S[i])
        if (form == "") continue
      }
    }
    mark = "-"
    if (TI[i] || testfile) {
      mark = "none"
      for (j = i - 1; j >= 1 && L[j] ~ /^[ \t]*\/\//; j--) {
        c = L[j]
        if (c !~ /^[ \t]*\/\/[ \t]*real time:/) continue
        sub(/^[ \t]*\/\/[ \t]*real time:[ \t]*/, "", c)
        if (c ~ /^event poll:[ \t]*[^ \t]/) {
          mark = pollmark(i)
        } else if (c ~ /^fixed wait [(][^()]+[)]:[ \t]*[^ \t]/) {
          tag = c
          sub(/^fixed wait [(]/, "", tag)
          sub(/[)].*$/, "", tag)
          mark = "fixed:" tag
        } else if (c ~ /^watchdog:[ \t]*[^ \t]/ && w == "wait") {
          mark = "watchdog"
        }
        break
      }
      if (w == "busy") mark = "busy"
      else if (w == "wait" && mark == "none") mark = waitmark(i, form)
      if (mark == "var") continue
    }
    x = L[i]
    gsub(/\t/, " ", x)
    sub(/^ +/, "", x)
    printf "raw\t%s\t%s:%d\t%s\t%s\t%s\t%d\t%s\n", k, f, i, FN[i], w, mark, IG[i], x
  }
  if (bad) exit 1
}
AWK_END

# The classes. The rules file comes first, then the spikes file, then the
# unbounded-polls file, then the raw hits. Each prod hit gets the class of the first rule that matches; a test
# hit in a listed spike fn with the #[cfg(feature = "extended-tests")] mark is test-spike; each other
# test hit gets the class of its mark (a fixed-wait mark of any tag is
# test-fixed-wait). The output is the hit records, the rule, spike and fixed
# records, then one line "counts <class>=<n> ...".
read -r -d '' CLASSPROG <<'CLASS_END'
FNR == 1 { part++ }
part == 3 {
  if ($0 == "") next
  n = split($0, P, "@")
  if (n != 3) {
    printf "time-inventory: bad unbounded poll (%d fields): %s\n", n, $0 > "/dev/stderr"
    bad = 1
    next
  }
  nu++; UBFILE[nu] = P[1]; UBFN[nu] = P[2]; UBWHY[nu] = P[3]; UBK[P[1] SUBSEP P[2]] = nu; UBHITS[nu] = 0
  next
}
part == 2 {
  if ($0 == "") next
  n = split($0, P, "@")
  if (n != 3) {
    printf "time-inventory: bad spike (%d fields): %s\n", n, $0 > "/dev/stderr"
    bad = 1
    next
  }
  ns++; SPFILE[ns] = P[1]; SPFN[ns] = P[2]; SPWHY[ns] = P[3]; SPK[P[1] SUBSEP P[2]] = ns; SPHITS[ns] = 0
  next
}
part == 1 {
  if ($0 == "") next
  n = split($0, P, "@")
  if (n != 5) {
    printf "time-inventory: bad rule (%d fields): %s\n", n, $0 > "/dev/stderr"
    bad = 1
    next
  }
  nr++
  RFILE[nr] = "^(" P[1] ")$"; RFN[nr] = P[2]; RTEXT[nr] = P[3]; RCLS[nr] = P[4]; RWHY[nr] = P[5]
  if (RFN[nr] != "*") RFN[nr] = "^(" RFN[nr] ")$"
  RHITS[nr] = 0
  next
}
$1 == "raw" {
  kind = $2; loc = $3; fn = $4; mark = $6; ign = $7; text = $8
  file = loc; sub(/:[0-9]+$/, "", file)
  if (kind == "prod") {
    cls = "unclassified"
    for (r = 1; r <= nr; r++) {
      if (file !~ RFILE[r]) continue
      if (RFN[r] != "*" && fn !~ RFN[r]) continue
      if (RTEXT[r] != "*" && text !~ RTEXT[r]) continue
      cls = RCLS[r]; RHITS[r]++
      break
    }
  } else if (kind == "test" && ign == 1 && ((file SUBSEP fn) in SPK)) {
    cls = "test-spike"; SPHITS[SPK[file SUBSEP fn]]++
  } else if (kind == "test") {
    cls = "test-unmarked"
    if (mark == "poll") cls = "test-event-poll"
    else if (mark == "event") cls = "test-event-wait"
    else if (mark == "watchdog") cls = "test-watchdog"
    else if (mark == "clock" || mark == "paused") cls = "test-clock"
    else if (mark == "busy") cls = "test-busy-wait"
    else if (mark == "poll-nobound" && ((file SUBSEP fn) in UBK)) {
      cls = "test-event-poll"; UBHITS[UBK[file SUBSEP fn]]++
    }
    else if (mark ~ /^fixed:/) {
      cls = "test-fixed-wait"
      NFX++; FXTAG[NFX] = substr(mark, 7); FXLOC[NFX] = loc
    }
  } else cls = kind
  printf "hit\t%s\t%s\t%s\t%s\t%s\n", kind, loc, cls, fn, text
  CNT[kind]++
  if (kind == "prod" || kind == "test") CNT[cls]++
}
END {
  for (r = 1; r <= nr; r++) printf "rule\t%s\t%d\t%s\n", RCLS[r], RHITS[r], RWHY[r]
  for (x = 1; x <= ns; x++) printf "spike\t%s\t%s\t%d\t%s\n", SPFILE[x], SPFN[x], SPHITS[x], SPWHY[x]
  for (x = 1; x <= nu; x++) printf "unbounded\t%s\t%s\t%d\t%s\n", UBFILE[x], UBFN[x], UBHITS[x], UBWHY[x]
  for (x = 1; x <= NFX; x++) printf "fixed\t%s\t%s\n", FXTAG[x], FXLOC[x]
  printf "counts\tprod=%d\ttest=%d\tout-of-scope=%d\tbench=%d\tclock=%d\tclock-impl=%d\tprimitive=%d\twall=%d\tother-process=%d\tunclassified=%d\tevent-poll=%d\tevent-wait=%d\twatchdog=%d\ttest-clock=%d\tfixed-wait=%d\tbusy-wait=%d\tunmarked=%d\tspike=%d\n",
    CNT["prod"], CNT["test"], CNT["out-of-scope"], CNT["bench"], CNT["clock"], CNT["clock-impl"],
    CNT["primitive"], CNT["wall"], CNT["other-process"], CNT["unclassified"],
    CNT["test-event-poll"], CNT["test-event-wait"], CNT["test-watchdog"], CNT["test-clock"],
    CNT["test-fixed-wait"], CNT["test-busy-wait"], CNT["test-unmarked"], CNT["test-spike"]
  if (bad) exit 1
}
CLASS_END

# The kind of each file from its path: prod, test, out-of-scope or bench, and
# the kind of its test regions. A file of no kind is not read.
: > "$SCR/all"
ROOTS=
for d in crates benchmarks; do
  [ -d "$d" ] && ROOTS="$ROOTS $d"
done
if [ -z "$ROOTS" ]; then
  echo "time-inventory: no crates/ or benchmarks/ dir" >&2
  exit 1
fi
# shellcheck disable=SC2086
find $ROOTS \( -name target -o -name node_modules \) -prune -o -name '*.rs' -print \
  | sort > "$SCR/files"

printf '%s\n' "$DEFERRED" | cut -d@ -f1 > "$SCR/deferred"
while IFS= read -r f; do
  testfile=0
  case "$f" in
    benchmarks/*) kind=bench tkind=bench ;;
    crates/chunk-store/src/sync.rs) kind=prod tkind=out-of-scope ;;
    crates/storage-engine/src/conformance.rs | crates/storage-engine/src/conformance/*)
      kind=test tkind=test testfile=1 ;;
    crates/slicefs/src/* | crates/storage-engine/src/*) kind=prod tkind=test ;;
    crates/slicefs-cli/tests/* | crates/storage-engine/tests/* | crates/storage-s3/tests/* | crates/slicefs/tests/*)
      kind=test tkind=test testfile=1 ;;
    *)
      kind=
      while IFS= read -r p; do
        case "$f" in
          "$p"/*) kind=out-of-scope tkind=out-of-scope ;;
        esac
      done < "$SCR/deferred"
      [ -z "$kind" ] && continue
      case "$f" in
        */tests/*) testfile=1 ;;
      esac
      ;;
  esac
  awk -v f="$f" -v kind="$kind" -v tkind="$tkind" -v testfile="$testfile" \
    "$AWKPROG" "$f" >> "$SCR/all" || RC=1
done < "$SCR/files"

awk -F"$TAB" '$1 == "raw"' "$SCR/all" > "$SCR/raw"
awk -F"$TAB" "$CLASSPROG" "$SCR/rules" "$SCR/spikes" "$SCR/unbounded" "$SCR/raw" > "$SCR/classed" || RC=1
awk -F"$TAB" '$1 == "hit"' "$SCR/classed"
printf '%s\n' "$DEFERRED" | awk -F@ -v t="$TAB" 'NF >= 2 { print "scope" t $1 t "deferred" t $2 }'
awk -F"$TAB" '$1 == "rule" || $1 == "spike" || $1 == "unbounded" || $1 == "fixed"' "$SCR/classed"
COUNTS=$(awk -F"$TAB" '$1 == "counts"' "$SCR/classed" | cut -f2-)
printf 'total\t%s\n' "$COUNTS"

NUNCL=$(awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "unclassified"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$NUNCL" -gt 0 ]; then
  echo "time-inventory: $NUNCL prod hit(s) unclassified:" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "unclassified" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi
NFIX=$(awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-fixed-wait"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$GATE" = 1 ] && [ "$NFIX" -gt 0 ]; then
  echo "time-inventory: gate: $NFIX fixed wait(s); a real-time test waits for an event, not a fixed time (VT-03):" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-fixed-wait" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi
NBUSY=$(awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-busy-wait"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$GATE" = 1 ] && [ "$NBUSY" -gt 0 ]; then
  echo "time-inventory: gate: $NBUSY busy loop(s) that only the time ends; run a count of ops or wait for an event (VT-03):" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-busy-wait" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi
NUNM=$(awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-unmarked"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$GATE" = 1 ] && [ "$NUNM" -gt 0 ]; then
  echo "time-inventory: gate: $NUNM test sleep(s) or timed wait(s) with no reason (see the classes of test hits in the header):" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-unmarked" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi

exit "$RC"
