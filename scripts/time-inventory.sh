#!/bin/bash
# Time inventory: the checker of VT-01 and VT-03 (Phase 45).
#
# VT-01: the production code of slicefs and storage-engine (and the SyncWait
# of chunk-store) sleeps, reads the time and makes timed waits only through
# the injected Clock, except a listed few with a reason. VT-03: a test stays
# on real time only with a reason. The script finds every sleep, time read and
# timed wait in that code, gives each prod hit one class with a reason, and
# checks that each real sleep in a test has a "// real time:" reason.
#
# Usage: scripts/time-inventory.sh [--gate | --self-test]
#   (no argument)  print the inventory; exit 1 on an unclassified prod hit
#   --gate         the same, and exit 1 also on a test sleep with no reason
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
#            wait_timeout_while(, park_timeout(, recv_deadline(
#   wall     a wall-clock read: SystemTime::now(
#   now      a monotonic time read: Instant::now(
#   elapsed  .elapsed()
#
# Kinds of hits (from the path and the #[cfg(test)] regions):
#   prod          a hit in the production code of crates/slicefs/src,
#                 crates/storage-engine/src or crates/chunk-store/src/sync.rs
#   test          a sleep in a #[cfg(test)] region of that code, in the
#                 conformance module of storage-engine, or in a test file of
#                 crates/slicefs-cli/tests, crates/storage-engine/tests,
#                 crates/storage-s3/tests or crates/slicefs/tests
#   out-of-scope  a hit in a crate that Phase 45 does not convert (the scope
#                 records list each path and its reason): printed, not gated
#   bench         a hit under benchmarks/: printed, not gated
# Only a sleep counts in a test region or a test file: the tests read the time
# and make timed waits for their own bounds. A #[cfg(test)] item is a region
# from its line to its closing brace, so a test helper before the test module
# does not make the code after it a test.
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
#   lock-stats     the lock-stats recorder of sync.rs (feature lock-stats): a
#                  real-time measure of lock waits
#   unclassified   no rule matches
#
# Classes of test hits (from the "// real time:" line in the comment lines
# right above the sleep):
#   test-event-poll  "// real time: event poll: <what>", and the sleep is in
#                    a loop that can end on the event: a bounded poll of a
#                    condition (an event, not a fixed time). The innermost
#                    loop, while or for block that encloses the sleep in its
#                    fn (at any distance) decides; the for of an impl line is
#                    no loop. It needs an exit: a while condition (not while
#                    true), or in its body a return, a ? or a conditional
#                    break (a break on a line with if, else or =>, or nested
#                    deeper than the loop body). A loop that closed above the
#                    sleep does not enclose it.
#   test-spike       any sleep in a by-hand spike: a fn of SPIKES that has a
#                    plain #[ignore] or #[ignore = ...] attribute (a sleep in
#                    a closure of that fn counts; a nested fn does not). Its
#                    reason comment is not read
#   test-fixed-wait  "// real time: fixed wait (<tag>): <reason>", where the
#                    tag is an issue number #N or a name of TEST_EXCEPTIONS
#   test-unmarked    any other sleep: no reason, an event poll with no
#                    enclosing loop (mark poll-noloop) or with a loop that has
#                    no exit (mark poll-noexit), for example for _ in 0..3 or
#                    a loop whose only break is unconditional, an unknown tag,
#                    or the old form "// real time: <reason>"
# "// real time: watchdog: <reason>" marks the real-time bound of an event
# wait (a recv_timeout of a hang guard, or the bound of a poll loop). It is
# not a sleep and the gate does not read it; above a sleep it is no reason,
# and the sleep is test-unmarked.
# TEST_EXCEPTIONS (the tags of a fixed wait that need no issue):
#   other-process  the wait orders the test against a real child process, a
#                  FUSE mount or a lock of another holder
#                  (CONTEXT "[Cross-process waits]")
#   real-latency   the real time is what the test measures: the real time of
#                  a stop, the lock-stats rows, the pace of the stress harness
#   watchdog       a real-time bound that fails a hung test (CONTEXT
#                  "[Hang guard]")
# SPIKES (the by-hand spikes): a spike is a test with #[ignore] that measures
# real time and that only a person runs. It is exempt from the gate only when
# its file and fn are in SPIKES and the fn has the attribute. The attribute
# alone is no exemption, because CI runs some #[ignore] tests as child
# processes (lease_child, temp_child, gc_hold_child, panic_child).
# #[cfg_attr(..., ignore)] is not #[ignore].
#
# Output records, separated by a tab, in this order:
#   hit <kind> <file>:<line> <class> <fn> <text>     (fn is - outside a fn)
#   scope <path> deferred <reason>                   (one for each path)
#   rule <class> <hits> <reason>                     (one for each rule)
#   exception <name> <hits> <reason>                 (one for each exception)
#   spike <file> <fn> <hits> <reason>                (one for each spike)
#   fixed <tag> <file>:<line>                        (one for each fixed wait)
#   total prod=<n> test=<n> out-of-scope=<n> bench=<n> <class>=<n> ...
#         (the counts of the test classes have the labels event-poll=,
#         fixed-wait=, unmarked= and spike=)
#
# Exit code: 0 when complete. 1 when a prod hit is unclassified or awk fails.
# With --gate, also 1 while a test hit is test-unmarked (test-spike does not
# fail it). 2 on a usage error.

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

# The tags of a fixed wait in a test that need no issue. One on each line:
# <name>@<reason>.
read -r -d '' TEST_EXCEPTIONS <<'EXCEPTIONS_END'
other-process@the wait orders the test against a real child process, a FUSE mount or a lock of another holder
real-latency@the real time is what the test measures: the real time of a stop, the lock-stats rows, the pace of the stress harness
watchdog@a real-time bound that fails a hung test
EXCEPTIONS_END

# The by-hand spikes: tests that measure real time and that only a person
# runs (cargo test --ignored). One on each line: <file>@<fn>@<reason>. A sleep
# in the fn is test-spike only when the fn also has an #[ignore] attribute.
read -r -d '' SPIKES <<'SPIKES_END'
crates/slicefs-cli/tests/stress_harness.rs@s5_gate_fairness@spike S5 (Phase 18), run by hand with --ignored: it measures the real hold and wait times of the commit gate; cargo test and CI do not run it
SPIKES_END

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
crates/chunk-store/src/sync[.]rs@drop|acquire|try_lock@Instant::now[(]|[.]elapsed[(][)]@lock-stats@the lock-stats recorder (feature lock-stats): a real-time measure of lock waits and holds
crates/slicefs/src/util[.]rs@epoch|ts@SystemTime::now[(]@wall@the wall time of a log or probe line
crates/slicefs/src/roots[.]rs@read@SystemTime::now[(]@wall@the wall time of a root, a pin or a gc age
crates/slicefs/src/ctl[.]rs@send@SystemTime::now[(]@wall@the time part of the id of a ctl request (UUIDv7)
crates/slicefs/src/filesystem[.]rs@now_pair|system_now@SystemTime::now[(]@wall@the wall time of a file time (mtime, ctime)
crates/slicefs/src/fuse_callbacks[.]rs@setattr@SystemTime::now[(]@wall@a timestamp, not a wait: the wall time that a touch sets as a file time
crates/slicefs/src/ctl[.]rs@take_lock@Instant::now[(]|thread::sleep[(]LOCK_STEP[)]@other-process@the flock retry of a ctl lock that another process holds
crates/slicefs/src/ctl[.]rs@send@thread::sleep[(]POLL[)]@other-process@the ctl client poll of the reply file that the server process writes
crates/slicefs/src/header[.]rs@try_store_lock@Instant::now[(]|thread::sleep[(]LOCK_POLL[)]@other-process@the flock retry of store.lock that another process holds
crates/slicefs/src/unmount[.]rs@run_unmount@thread::sleep[(]Duration::from_secs[(]1[)][)]@other-process@the pause after the kill of the processes that hold a mount
crates/slicefs/src/unmount[.]rs@wait_exit|wait_store_free|wait_daemon@Instant::now[(]|[.]elapsed[(][)]|thread::sleep[(]EXIT_POLL[)]@other-process@the wait for daemon processes to end and to free their locks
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
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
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

  # F2, F3: a fixed wait that names an issue or a listed exception.
  fresh
  fixture crates/slicefs/tests/drain.rs '#[test]
fn drains() {
    // real time: fixed wait (#123): no event for the drain wait
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F2: a fixed wait with an issue number is test-fixed-wait" 0 0 test-fixed-wait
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
  run_case "F3: a fixed wait with a listed exception is test-fixed-wait" 0 0 test-fixed-wait

  # F4: a tag that is no issue and no exception, and the old form.
  fresh
  fixture crates/storage-s3/tests/later.rs '#[test]
fn later() {
    // real time: fixed wait (later): the fix comes later
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F4: a fixed wait with an unknown tag is test-unmarked" 0 1 test-unmarked
  fresh
  fixture crates/storage-s3/tests/old.rs '#[test]
fn old() {
    // real time: the child needs time
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "F4: the old form of the reason is test-unmarked" 0 1 test-unmarked

  # S1: a sleep in a listed spike fn with #[ignore] (here in a closure).
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs '#[test]
#[ignore = "spike S5, by hand"]
fn s5_gate_fairness() {
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
        });
    });
}'
  run_case "S1: a sleep in a listed #[ignore] spike is test-spike" 0 0 test-spike

  # S2: the SPIKES row alone does not exempt a fn with no #[ignore].
  fresh
  fixture crates/slicefs-cli/tests/stress_harness.rs '#[test]
fn s5_gate_fairness() {
    std::thread::scope(|s| {
        s.spawn(move || {
            std::thread::sleep(Duration::from_millis(2));
        });
    });
}'
  run_case "S2: a listed spike fn with no #[ignore] is not a spike" 0 1 test-unmarked

  # S3: #[ignore] alone does not exempt a fn (CI runs child entries).
  fresh
  fixture crates/slicefs-cli/tests/child.rs '#[test]
#[ignore = "runs as the child of a test"]
fn temp_child() {
    std::thread::sleep(Duration::from_millis(20));
}'
  run_case "S3: an #[ignore] test that is not listed is not a spike" 0 1 test-unmarked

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
printf '%s\n' "$TEST_EXCEPTIONS" > "$SCR/exceptions"
printf '%s\n' "$SPIKES" > "$SCR/spikes"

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
  if (s ~ /recv_timeout[(]|[.]wait_timeout[(]|[.]wait_for[(]|wait_timeout_while[(]|park_timeout[(]|recv_deadline[(]/) return "wait"
  if (s ~ /SystemTime::now[(]/) return "wall"
  if (s ~ /Instant::now[(]/) return "now"
  if (s ~ /[.]elapsed[(][)]/) return "elapsed"
  return ""
}
# 1 when the stripped line s has the word w.
function word(s, w) {
  return s ~ ("(^|[^A-Za-z0-9_])" w "([^A-Za-z0-9_]|$)")
}
# The mark of an event poll at the sleep line i: walk up through the blocks
# that enclose the sleep (a line whose start depth is below the current depth
# opens one) to the fn line. The innermost loop, while or for block (not the
# for of an impl line) decides: poll when it has an exit, poll-noexit when it
# has none. No such block before the fn line: poll-noloop.
function pollmark(i,    cur, q, s) {
  cur = D[i]
  for (q = i - 1; q >= 1 && cur > 0; q--) {
    s = S[q]
    if (s ~ /^[ \t]*$/ || D[q] >= cur) continue
    if ((word(s, "loop") || word(s, "while") || word(s, "for")) && !word(s, "impl")) return loopexit(q)
    if (word(s, "fn")) return "poll-noloop"
    cur = D[q]
  }
  return "poll-noloop"
}
# The exit test of the loop that line q opens: a while condition (not while
# true), or in its body a ?, a return or a conditional break (a break on a
# line with if, else or =>, or nested deeper than the loop body).
function loopexit(q,    j, s) {
  if (word(S[q], "while") && S[q] !~ /(^|[^A-Za-z0-9_])while[ \t]+true[ \t]*[{]/) return "poll"
  for (j = q + 1; j <= NR && D[j] > D[q]; j++) {
    s = S[j]
    if (s ~ /[?]/ || word(s, "return")) return "poll"
    if (word(s, "break") && (word(s, "if") || word(s, "else") || s ~ /=>/ || D[j] > D[q] + 1)) return "poll"
  }
  return "poll-noexit"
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
    isattr = (!cmt && s ~ /^[ \t]*#\[/)
    if (isattr) {
      if (s ~ /#\[cfg\((all\()?test[,)]/ && !intest) armed = 1
      if (s ~ /^[ \t]*#\[ignore([ \t]*=.*)?\][ \t]*$/) ignarm = 1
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
    if ((TI[i] || testfile) && w != "sleep") continue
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
        }
        break
      }
    }
    x = L[i]
    gsub(/\t/, " ", x)
    sub(/^ +/, "", x)
    printf "raw\t%s\t%s:%d\t%s\t%s\t%s\t%d\t%s\n", k, f, i, FN[i], w, mark, IG[i], x
  }
  if (bad) exit 1
}
AWK_END

# The classes. The rules file comes first, then the exceptions file, then the
# spikes file, then the raw hits. Each prod hit gets the class of the first
# rule that matches; a test hit in a listed spike fn with the #[ignore] mark
# is test-spike; each other test hit gets the class of its mark. The output
# is the hit records, the rule, exception, spike and fixed records, then one
# line "counts <class>=<n> ...".
read -r -d '' CLASSPROG <<'CLASS_END'
FNR == 1 { part++ }
part == 2 {
  if ($0 == "") next
  n = split($0, P, "@")
  if (n != 2) {
    printf "time-inventory: bad exception (%d fields): %s\n", n, $0 > "/dev/stderr"
    bad = 1
    next
  }
  ne++; ENAME[ne] = P[1]; EWHY[ne] = P[2]; EXC[P[1]] = ne; EHITS[ne] = 0
  next
}
part == 3 {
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
    else if (mark ~ /^fixed:/) {
      tag = substr(mark, 7)
      if (tag ~ /^#[0-9]+$/ || (tag in EXC)) {
        cls = "test-fixed-wait"
        if (tag in EXC) EHITS[EXC[tag]]++
        NFX++; FXTAG[NFX] = tag; FXLOC[NFX] = loc
      }
    }
  } else cls = kind
  printf "hit\t%s\t%s\t%s\t%s\t%s\n", kind, loc, cls, fn, text
  CNT[kind]++
  if (kind == "prod" || kind == "test") CNT[cls]++
}
END {
  for (r = 1; r <= nr; r++) printf "rule\t%s\t%d\t%s\n", RCLS[r], RHITS[r], RWHY[r]
  for (e = 1; e <= ne; e++) printf "exception\t%s\t%d\t%s\n", ENAME[e], EHITS[e], EWHY[e]
  for (x = 1; x <= ns; x++) printf "spike\t%s\t%s\t%d\t%s\n", SPFILE[x], SPFN[x], SPHITS[x], SPWHY[x]
  for (x = 1; x <= NFX; x++) printf "fixed\t%s\t%s\n", FXTAG[x], FXLOC[x]
  printf "counts\tprod=%d\ttest=%d\tout-of-scope=%d\tbench=%d\tclock=%d\tclock-impl=%d\tprimitive=%d\twall=%d\tother-process=%d\tlock-stats=%d\tunclassified=%d\tevent-poll=%d\tfixed-wait=%d\tunmarked=%d\tspike=%d\n",
    CNT["prod"], CNT["test"], CNT["out-of-scope"], CNT["bench"], CNT["clock"], CNT["clock-impl"],
    CNT["primitive"], CNT["wall"], CNT["other-process"], CNT["lock-stats"], CNT["unclassified"],
    CNT["test-event-poll"], CNT["test-fixed-wait"], CNT["test-unmarked"], CNT["test-spike"]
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
awk -F"$TAB" "$CLASSPROG" "$SCR/rules" "$SCR/exceptions" "$SCR/spikes" "$SCR/raw" > "$SCR/classed" || RC=1
awk -F"$TAB" '$1 == "hit"' "$SCR/classed"
printf '%s\n' "$DEFERRED" | awk -F@ -v t="$TAB" 'NF >= 2 { print "scope" t $1 t "deferred" t $2 }'
awk -F"$TAB" '$1 == "rule" || $1 == "exception" || $1 == "spike" || $1 == "fixed"' "$SCR/classed"
COUNTS=$(awk -F"$TAB" '$1 == "counts"' "$SCR/classed" | cut -f2-)
printf 'total\t%s\n' "$COUNTS"

NUNCL=$(awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "unclassified"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$NUNCL" -gt 0 ]; then
  echo "time-inventory: $NUNCL prod hit(s) unclassified:" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "prod" && $4 == "unclassified" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi
NUNM=$(awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-unmarked"' "$SCR/classed" | wc -l | tr -d ' ')
if [ "$GATE" = 1 ] && [ "$NUNM" -gt 0 ]; then
  echo "time-inventory: gate: $NUNM test sleep(s) with no reason (see the classes of test hits in the header):" >&2
  awk -F"$TAB" '$1 == "hit" && $2 == "test" && $4 == "test-unmarked" { print "  " $3 " fn " $5 }' "$SCR/classed" >&2
  RC=1
fi

exit "$RC"
