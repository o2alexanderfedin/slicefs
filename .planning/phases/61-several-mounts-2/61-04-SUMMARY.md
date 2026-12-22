---
phase: 61-several-mounts-2
plan: 04
subsystem: mount start, in-process crash suite, Linux check, docs
tags: [several-mounts, MULTI-04, R4, R6, crash, replay, af:plain]
status: complete
requires:
  - phase: 61-03
    provides: one collector per store process (the host collector that a joined replay runs beside)
provides:
  - the renew thread of a branch writer starts at the branch open, before a write log replay (R4)
  - two-root rounds in crash_inproc (each root replays its own log; a GC between the crash and the remount)
  - mount::start_with_lines (start with a line sink)
  - multi-mount.sh step 6 (kill -9 of the store process with two roots)
  - docs/user/limits.md: what a crash of the store process does
affects: [61-05, 61-06, 61-12, 61-13]
actuals:
  tokens: 11672
  tasks: 3
  commits: 4
plan_head_before: d2de0fb220172fcad1b7e185db5e0dc6ca84eef3
plan_head_after: 5418a5000e07527809a845dc47570245cc19ffc5
tech-stack:
  added: []
  patterns:
    - "A test hook that waits on the ManualClock waits in a loop of short sleeps: the real-time cap of one sleep counts from its start"
    - "A test with a collector on the clock ends its roots before its asserts (catch_unwind), so a red assert leaves no thread in a clock wait"
key-files:
  created:
    - crates/slicefs-cli/tests/crash_inproc/two_roots.rs
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/crash_inproc/hosts.rs
    - crates/slicefs-cli/tests/crash_inproc/main.rs
    - .github/workflows/ci.yml
    - scripts/docker-linux-test/multi-mount.sh
    - docs/user/limits.md
decisions:
  - "R4 applied: the renew thread of the branch writer is started on the front of the branch open and is the renew thread of the root; no second thread starts later"
  - "Open Question 1: the two-root rounds are in crash_inproc; host A is two mount-lite roots on one App and one fault, host B mounts each root in turn with the real start"
  - "Step 6 of multi-mount.sh runs both roots with --commit-interval 0, so the data stays in the write logs with no timing window"
metrics:
  duration: 56 min (wall time; 61-05 code was drafted during the waits)
  completed: 2026-12-21
---

# Phase 61 Plan 04: Crash replay of each root, renewal from the branch open Summary

A joined root now renews its branch lease from the branch open on, so a write log replay longer than `expire` keeps its lease beside the collector of its store process (before: "the lease of the store is lost" at the commit after the replay). After a crash of a store process with two roots, each root replays its own write log only, in the in-process crash suite and on Linux FUSE, also with a GC between the crash and the remount.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | Renew the branch lease from the branch open on (R4) | ad5e3c72 | mount.rs |
| 2 | Two roots in the in-process crash suite; GC between the crash and the remount | 900d3222 | crash_inproc/hosts.rs, main.rs, two_roots.rs, mount.rs, ci.yml |
| 3 | kill -9 of the store process with two roots on Linux; the limits page | 589b7370 | multi-mount.sh, limits.md |
| fix | The replay hook of the R4 test waits in sleeps of 1 s (a flake seen once) | 5418a500 | mount.rs |

## Task 1: R4

- `start_in` starts the renew thread (`start_answering` for a store in a folder, `start` else) on `cs` right after `open_branch_io_with`, before `read_branch_state` and `recover_pending`. The match arm gives `(branch, RenewThread)`; the later `let renew` takes it. An early return drops it; the drop ends it.
- RED (the tests before the change): `replay_keeps_its_lease` failed with `commit after replay failed: ... the lease of the store is lost, so it writes no more`, and the collector line `gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 1; ...`. So Pitfall 1 was real, not only assumed.
- GREEN: both tests pass. `replay_keeps_its_lease`: a test backend (`ReplayHook`) makes the first pack write of the replay wait 3 x `expire` (180 s) on the ManualClock; the real collector of root a (wrapped to count) ends at least 2 rounds beside the replay and ends no lease (`expired` 0); the Replayed line names `b`; `logged.bin` reads back; a commit after the replay and the final commit work. `a_failed_start_renews_nothing`: the hook fails a pack write of the replay; the start fails ("replay" in the error); 5 renew times on the clock give no renewal; the next start replays the kept log and renews (control).
- Suites: `cargo test -p slicefs --lib -- mount:: store_host:: lease::` 116 passed; `write_log_replay_tests` 6, `lease_tests` 18 (1 ignored), `crash_recovery_tests` 34 passed.

## Task 2: crash_inproc

Seeds `0x6104000000000001` to `0x6104000000000004` (one round each, in both tests). Each mount of host B had one Replayed line of its own branch:

```text
two-roots seed 6104000000000001: mount of crash-b after 60s of virtual time; ["Replayed 11 request(s) from the write log of the branch crash-b (0 skipped)."]; check Ok(())
two-roots seed 6104000000000001: mount of crash after 60s of virtual time; ["Replayed 11 request(s) from the write log of the branch crash (0 skipped)."]; check Ok(())
gc-between seed 6104000000000002: gc Ok("... gc: freed 1 packs, 354839 bytes; copied 279595 bytes; expired 1; ...")
gc-between seed 6104000000000002: scrub Ok(("clean", 0, 0))
```

Every gc-between round: `expired 1` (the dead lease of `crash`), then the mount of `crash` replayed its log and passed the oracle; scrub `clean`, 0, 0. macOS: `two_roots_replay_their_own_logs`, `gc_between_the_crash_and_the_remount_of_a`: 2 passed (2.95 s). Docker, CI form (`SLICEFS_CRASH_SEEDS=18 run.sh crash-inproc --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop two_roots_replay_their_own_logs gc_between_the_crash_and_the_remount_of_a`): 4 passed in 77.25 s (`crash_rounds: 18 rounds in 76.5 s`). The `hosts.rs` header no longer has "refuses a second mount of the same store" (grep count 0).

## Task 3: Linux FUSE (`run.sh multi-mount`)

`RESULT multi-mount: PASS`. Step 6:

```text
  crash-two-roots: ok
  Replayed 7 request(s) from the write log of the branch b2 (0 skipped).
  b-replays-own-log: ok
  crash-b-sha: ok
  gc time crash-gc-then-a: 17 s
  crash-gc-then-a: ok
  a-joined-again: ok
  Replayed 7 request(s) from the write log of the branch main (0 skipped).
  a-replays-own-log: ok
  crash-a-sha: ok
  crash-b-writes: ok
  crash-scrub: ok
```

Note: the GC of step 6 printed `expired 0` in both rounds (`gc: freed 1 packs, 1578 bytes; ...; expired 0; ...`); the script prints only the `gc:` lines, so the Linux log does not show which step ended the dead lease of main (the remount of B may have ended it first, as the same-kernel takeover). The proof that a GC ends the dead lease before the replay is the in-process test (`expired 1` in each gc-between round). The `run.sh multi-mount` run, as the verify run below, used the working tree, which then also had the uncommitted unmount code of 61-05 Task 1.

`SLICEFS_WORKERS=4 run.sh verify`: rc 0, `Workers: 4 (set)`, `RESULT verify-phases: PASS`. The run used the working tree, which then also had the uncommitted unmount code of 61-05 Task 1. `storage-inventory.sh --gate` and `time-inventory.sh --gate`: ok for the files of this plan (the two new hits of the gate at that time were the 61-05 code; 61-05 classifies them). `docs-check.py pages docs/user/limits.md`, both facts checks, `inbound`, `index`: ok.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/limits.md | changed (crash of the store process bullet) | yes | ok |

## Deviations from Plan

**1. [Rule 3] `mount::start_with_lines` (public, in mount.rs, Task 2 commit).** `mount::start` prints its lines with `println!`, so a test cannot see the Replayed line. The new function is `start` with a line sink (`lease::Sink`); `HostB::start_root` uses it.

**2. `HostA::start_on(app, store, a_local, fault, branch, commit_interval)`** has no clock argument: the clock comes with the `App`.

**3. Step 6 uses `--commit-interval 0` for A and B** (the plan relied on the 30 s interval and a kill "within a few seconds"). With 0 there is no timed commit, so the replay check has no timing window.

**4. [Rule 1] A flake of `replay_keeps_its_lease`, seen once, fixed the same day (5418a500).** In one run of `mount:: store_host:: lease::` beside a build, the test panicked: `ManualClock::sleep: ... waited 60s of real time for the clock to reach 180s (now 21s)`. Cause: the hook made one clock sleep of 180 s; the real-time cap of a sleep counts from its start, and on the busy machine the pump moved the clock only 21 s in 60 s. The hook now waits in sleeps of 1 s (as `HostFault::halt` does). The panic also left root a in a clock wait (the test hung until killed); the test now ends its roots before it asserts (catch_unwind). After the fix, three runs of the suites under load (one beside a Docker multi-mount run) passed. No timeout or cap was raised.

## Requirement

MULTI-04 is marked complete at this plan: its proof (the in-process suite and the Linux run) is here. 61-13 lists it too; the owner can move the tick.

## Known Stubs

None.

## Threat Flags

None. T-61-06 (log of one root replayed into another), T-61-07 (long replay loses its lease) and T-61-08 (GC between crash and remount) are mitigated by the tests above.

## Self-Check: PASSED

- Files: two_roots.rs, hosts.rs, main.rs, mount.rs, ci.yml, multi-mount.sh, limits.md exist.
- Commits: ad5e3c72, 900d3222, 589b7370, 5418a500 are ancestors of HEAD.
