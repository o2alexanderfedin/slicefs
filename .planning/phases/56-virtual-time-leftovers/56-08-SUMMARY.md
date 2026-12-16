---
phase: 56-virtual-time-leftovers
plan: 08
subsystem: tests
tags: [virtual-time, manual-clock, stress-harness, VT-03]
status: complete
requires:
  - phase: 56-05
    provides: the stress harness on the manual clock, OP_TIME start value 4 ms, the baseline numbers
provides:
  - "OP_TIME = 4 ms, chosen from measured runs, with its reason and its slot_wait margin in the doc line"
  - "serialize_off_target virtual seconds 1/1/2 (one-file, many-files, multi-handle): each mode at least the baseline ops"
  - "the timed tests state virtual time in their doc comments"
  - "20 runs in a row of the default stress binary; serialize_off_target in a deadlock-detect build"
affects: []
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/stress_harness.rs
decisions:
  - "OP_TIME stays 4 ms: larger values add commits to the counted runs and make the binary slower; 3.2 ms gave no gain"
  - "The 'Config field for the virtual seconds of a timed run' is the existing Config::secs (since 56-05 it is virtual on manual runs); no new field"
  - "serialize_off_target: 1 s one-file, 1 s many-files, 2 s multi-handle, so each mode makes at least its real-time baseline ops"
metrics:
  duration: 40min
  completed: 2026-12-15
estimate:
  tokens: 50000
  tasks: 2
actuals:
  tokens: 1264
  tasks: 2
  commits: 2
plan_head_before: 547016e7f977d45de867fa0d72abe7d2646c8d69
plan_head_after: 444d68dde46fc3504f565760069a25a1397cea4c
---

# Phase 56 Plan 08: OP_TIME calibration and 20 runs of the stress harness Summary

OP_TIME stays 4 ms, chosen from measured runs. `serialize_off_target` now runs 1 s / 1 s / 2 s of virtual time (one-file / many-files / multi-handle), so each mode makes at least the ops of the real-time baseline. The doc comments of the timed tests state virtual time. The default binary passed 20 runs in a row (`passed=20 of 20`), and `serialize_off_target` passed in a deadlock-detect build.

## Unmet truth (read first)

**The `finished in` part of truth 1 is not met.** The baseline median of 56-05 is 16.19 s. No setting that I tried got a median of 3 at or below it. The median of the 20 runs of the chosen setting is 18.54 s. The host load average was 11 to 27 during the runs (the Phase 53 and 54 executors were building in other worktrees), and a single setting spreads by up to 2x (18.0 to 37.1 s). That spread is larger than the difference between settings.

**The cause is not isolated.** The evidence:

For a commit stall as the cause:
- `ManualClock::advance` waits until the tracked commit loop finishes its pass, so each commit stops all 4 workers. In the real-time baseline, the commits ran beside the ops.
- A commit took 0.02 to 2.4 s in these runs (the `[commit-cut]` begin and finish stamps; up to 2.4 s in `serialize_off_target` alone, many-files mode).
- A counted run makes `ops x OP_TIME / COMMIT_EVERY` commits. `short_one_file` took 14.5 s, 21.5 s and 23.3 s with 10, 20 and 25 commits (4, 8 and 10 ms; one run each for 8 and 10 ms).

Against it, or not clear:
- The wall time of each phase of `serialize_off_target` (from the `STRESS seed=` stamps): one-file 12.3 to 13.2 s with 500 ops and 9 commits, 10.2 to 11.2 s (two runs at 15 s) with 250 ops and 5 commits. Many-files 5.8 to 6.0 s with 500 ops and 9 commits, 5.6 to 6.4 s with 250 ops and 5 commits. Half the commits saved about 2 s in one mode and nothing in the other.
- The deadlock-detect build, run alone, made 19 commits and 1000 ops in 8.51 s.
- The first phase of each test is slow while all 6 tests run in parallel: `crash_replay_matches_apply` took 4.86 s alone, but 13 to 16 s in the binary.

A simpler part-cause: a manual run does a fixed number of ops with no wall-time bound. The real-time baseline did as many ops as fit in its seconds. `crash_replay_matches_apply` still does 2.3 to 3.2 times its baseline ops (250 against 108 and 77).

Other numbers:
- The lowest OP_TIME that still gives `short_many_files` 2 commits in the run is 3.125 ms. At 3.2 ms the median was 22.02 s.
- Fewer virtual seconds in the timed tests did not move the median clearly: 1/1/1 gave 19.83 s and 1/1/2 gave 20.11 s, against 20.98 s for the start setting.
- In a same-load comparison after the 20 runs, the start setting gave 28.91, 22.20 and 21.25 s (median 22.20 s), and the chosen setting gave 23.69, 22.62 and 20.16 s (median 22.62 s).

I did not cut a timed run below its baseline ops to get under 16.19 s, because that would hide the cost. The next step is a measurement, not a cure: the wall time of setup, the worker phase and the verify of each run, on a host with no other build.

## Commits

| Task | Commit | What |
|------|--------|------|
| 1 (tracer) | 1bec0ff3 | `test(56-08): OP_TIME calibrated from the measured stress runs` |
| 2 | 444d68dd | `test(56-08): the timed stress tests state virtual time; 20 runs pass` |

## Calibration table

The ops of each test and mode (and the commits of a timed run, `secs / COMMIT_EVERY + 1`). The baseline is the real-time median of 56-05; 56-05 did not record its commits. "Start" is OP_TIME 4 ms with secs 2/2/1 (the state after 56-05). "Chosen" is OP_TIME 4 ms with secs 1/1/2. The ops of `crash_replay_matches_apply` are computed as `secs / OP_TIME`, because that test prints no `STRESS run` line.

| Test / mode | Baseline (real time) | Start (4 ms, 2/2/1) | 3.2 ms, 2/2/1 | 8 ms | 10 ms | Chosen (4 ms, 1/1/2) |
|---|---|---|---|---|---|---|
| serialize_off_target one-file | 165 | 500 (2 s, 9 commits) | 625 | 252 | 200 | 250 (1 s, 5 commits) |
| serialize_off_target many-files | 196 | 500 (2 s, 9 commits) | 625 | 250 | 200 | 250 (1 s, 5 commits) |
| serialize_off_target multi-handle | 450 | 250 (1 s, 5 commits) | 313 | 125 | 100 | 500 (2 s, 9 commits) |
| crash_replay_matches_apply many-files | 108 | 250 (1 s) | 313 | 125 | 100 | 250 (1 s) |
| crash_replay_matches_apply one-file | 77 | 250 (1 s) | 313 | 125 | 100 | 250 (1 s) |
| short_one_file (counted) | 600 | 600, 10 commits | 600, 8 commits | 600, 20 commits | 600, 25 commits | 600, 10 commits |
| short_many_files (counted) | 160 | 160, 3 commits | 160, 3 commits | 160, 6 commits | 160, 7 commits | 160, 3 commits |

`max_inflight=4` in each mode of `serialize_off_target` in every run (start, trials and chosen). `short_many_files` makes 2 commits in the run plus the final one with 4 ms (640 ms of virtual time).

`finished in` of the whole binary (debug build, macOS):

| Setting | Runs | Median |
|---|---|---|
| Baseline (56-05, before its first edit) | 15.66, 16.82, 16.19 | **16.19 s** |
| Start: 4 ms, 2/2/1 | 20.32, 20.98, 21.36 | **20.98 s** |
| 3.2 ms, 2/2/1 | 40.15, 22.02, 21.76 | 22.02 s |
| 8 ms, 2/2/1 | 23.21 | (1 run) |
| 10 ms, 2/2/1 | 23.47 | (1 run) |
| 4 ms, 1/1/1 | 27.81, 18.78, 19.83 | 19.83 s |
| Chosen: 4 ms, 1/1/2 (before the doc line) | 18.90, 29.39, 20.11 | 20.11 s |
| Chosen: 4 ms, 1/1/2 (committed, step 3) | 37.07, 22.55, 22.10 | **22.55 s** |
| Chosen, the 20 runs of Task 2 | 17.75 to 27.91 | 18.54 s |

## Virtual time and slot_wait

The longest manual run is `short_one_file`: 600 ops x 4 ms = 2.4 s (`virtual_ms=2400`). The longest timed run is multi-handle with 2 s (`virtual_ms=2000`). `Tuning::default().slot_wait` is 10 s, so the margin is 7.6 s. The `run()` assert of 56-05 held in each run, and no run printed a panic that names `slot_wait` or `sleepers`.

## Why OP_TIME is 4 ms

- At or above 3.125 ms, `short_many_files` (160 ops) makes at least 2 commits in the run. 4 ms gives 640 ms of virtual time, 140 ms above the second cut.
- A larger value adds commits to the counted runs, and each commit stops all workers. The 8 ms and 10 ms runs were slower.
- A smaller value (3.2 ms) adds ops to the timed runs and removes only 2 commits from `short_one_file`. Its median was 22.02 s.
- 600 x 4 ms = 2.4 s, so the margin to `slot_wait` is 7.6 s.

The constant cannot meet the time limit, so the plan allows a Config field for the virtual seconds of a timed run. `Config::secs` already is that field: since 56-05, `run()` sets the deadline on the clock of the run (`clock.now() + Duration::from_secs(s)`). So I changed only its values in `serialize_off_target`, with this rule: the least whole virtual second at which each mode makes at least its baseline ops (one-file 250 >= 165, many-files 250 >= 196, multi-handle 500 >= 450). `crash_replay_matches_apply` keeps 1 s (250 >= 108 and 77).

## Task 2 results

- Doc comments of `serialize_off_target`, `after_the_last_cut` and `crash_replay_matches_apply` now state virtual time: `secs` of the clock of the run, `secs / OP_TIME` ops, a cut at each `COMMIT_EVERY` with the last one at one `COMMIT_EVERY` before the deadline. The true reason for `after_the_last_cut` on the manual clock: the commit loop (`tail` in `commit_loop_every`) makes its last cut one `COMMIT_EVERY` before the deadline, so the requests of that last `COMMIT_EVERY` come after it. But the seed picks the kinds of these requests, and a read writes no record. The added create, write and release always write records.
- `grep -c "binary stays under about 10 s"`: 0. `grep -c "On a busy host the last cut"`: 0.
- `git diff -U0 1bec0ff3..444d68dd -- crates/slicefs-cli/tests/stress_harness.rs`: only `///` lines.
- deadlock-detect: `cargo test -p slicefs-cli --features deadlock-detect --test stress_harness -- --exact serialize_off_target --nocapture`: `1 passed`, `finished in 8.51s`, rc=0. It printed `one-file ops=250 commits=5`, `many-files ops=250 commits=5` and `multi-handle ops=500 commits=9`, each with `max_inflight=4`. There was no `STRESS deadlock detected` line and no `STRESS watchdog` line.
- 20 runs (two batches of 10, the plan's command form, each run with `timeout 170`): `batch 1 passed=10 of 10`, `batch 2 passed=10 of 10`, **`passed=20 of 20`**. No failure, so there is no seed to report.
- `bash scripts/time-inventory.sh --gate`: exit 0, `fixed-wait=0`.
- clippy on the pinned toolchain of the gate: `cargo +1.100.0 clippy -p slicefs-cli --tests -- -D warnings` exit 0, and `cargo +1.100.0 clippy -p slicefs-cli --features deadlock-detect --test stress_harness -- -D warnings` exit 0. No line names `stress_harness.rs`.

## Deviations from Plan

**1. No new Config field: `Config::secs` is already the virtual seconds of a timed run**
- **Found during:** Task 1 step 2
- **Issue:** One OP_TIME cannot meet the `finished in` limit, so the plan says to add a Config field for the virtual seconds of a timed run. But `secs` already is that field on a manual run (56-05).
- **What I did:** I changed the `secs` values of `serialize_off_target` (2/2/1 to 1/1/2) and added no field. Whole seconds are enough for the rule "each mode makes at least its baseline ops".
- **Commit:** 1bec0ff3

**2. The `finished in` limit is not met** (see "Unmet truth"). I did not tune a value to hide it.

**3. Extra measurements for the analysis.** I ran trial values (3.2, 8 and 10 ms, and secs 1/1/1) with temporary edits that I did not commit. I also ran three tests alone, and the start and chosen settings side by side after the 20 runs. All logs are in the session scratchpad. `--report-time` (nightly `-Z unstable-options`) gave the time of each test.

## Known Stubs

None.

## Threat Flags

None. The changes are test code and comments only.

T-56-14: the ops table above records ops at the baseline, the start value and the chosen value. The chosen setting has at least the baseline ops in every mode. The start setting had fewer in multi-handle (250 against 450).

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/stress_harness.rs (`const OP_TIME: Duration` count 1)
- FOUND: 1bec0ff3 (ancestor of HEAD)
- FOUND: 444d68dd (ancestor of HEAD)
