---
phase: 73-close-170-and-docs
plan: 01
subsystem: testing
tags: [docker-harness, s7, run.sh, stubbed-docker, doc-cleanup]

requires:
  - phase: 72-pessimistic-step-fallback
    provides: the S7 line with busy_steps_dropped and busy_step_fallbacks
provides:
  - the dead S7 store wait variable removed from run.sh, the harness and the S7 line
  - RIG_HAND_BACK as the name of the 150 ms hand-back in the two test files
  - opt-in throttle knobs of run.sh harness (HARNESS_WRITE_BPS, HARNESS_THROTTLE_DEV, HARNESS_TMPDIR_VOL)
  - harness-knobs-selftest.sh, an argv self-check with a stubbed docker
affects: [73-05 (S7 runs use the knobs), 73-04 (docs grep gates)]

actuals:
  tokens: 9364
  tasks: 3
  commits: 4
plan_head_before: ad37b2535d6116469f0cd1687343c298b4fb094a
plan_head_after: de40ca34eb1e0fbbb88d304202af6aae04f365b9

tech-stack:
  added: []
  patterns: ["argv self-check with a PATH-stubbed docker, no Docker and no cargo"]

key-files:
  created:
    - scripts/docker-linux-test/harness-knobs-selftest.sh
    - .planning/phases/73-close-170-and-docs/73-01-checks.log
  modified:
    - scripts/docker-linux-test/run.sh
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/metadata/src/wal/mod.rs

key-decisions:
  - "Knob names HARNESS_WRITE_BPS, HARNESS_THROTTLE_DEV, HARNESS_TMPDIR_VOL (by-hand test tooling, reversible, Claude's discretion per CONTEXT D-05)"
  - "Container path /s7tmp for the TMPDIR volume"
  - "The self-check uses a positive list of S7_* variables, so it does not hold the removed name"

requirements-completed: [DOC-03, DOC-01]

duration: 75min
completed: 2027-01-01
status: complete
---

# Phase 73 Plan 01: Dead S7 variable removed, hand-back constants renamed, harness throttle knobs Summary

**The removed S7 store wait is gone from run.sh, the harness and the S7 line; `run.sh harness` has opt-in write-throttle and TMPDIR-volume knobs, proved by a stubbed-docker argv self-check that two mutations turn red.**

## Accomplishments

- Removed `S7_STORE_WAIT_MS` (the read, the print, the comment, the `store_wait_ms=` key of the S7 line, the `-e` pair and the usage text). `busy_steps_dropped=` and `busy_step_fallbacks=` stay (D-02).
- Renamed the two test-local 150 ms constants to `RIG_HAND_BACK` (the name `busy_exit_codes.rs` uses); values, asserts and test names unchanged.
- Fixed the two stale comments: the `store_wait` option example in `tests/common/mod.rs` and the `WRITE_WAIT` sentence of `is_write_wait` in `metadata/src/wal/mod.rs`. The sweep of "10 s" comments is classified in the log: 2 history, 3 live message text, 0 current-claim.
- `run.sh harness` knobs (D-05): with all three unset the argv equals the base argv minus the pair `-e S7_STORE_WAIT_MS` (checked token by token, twice). With them set it gains only `--device-write-bps <dev>:<rate>`, `-v <vol>:/s7tmp` and `-e TMPDIR=/s7tmp`, before the image name. Bad values exit 2 before `docker run`.
- `harness-knobs-selftest.sh` (7 cases: A, B, C, D x4). Cases B, C and D were red on the Task 1 code first (17 FAIL lines in the log), then green. M70 (regex check removed) and M71 (throttle filled when unset) are red.

## Task Commits

1. Task 1: `68223e95` remove the dead S7 store wait variable
2. Task 2: `d8c0065d` name the rig hand-back RIG_HAND_BACK, fix comments
3. Task 3: `599a4db5` opt-in write throttle and TMPDIR volume
4. Task 3 records: `de40ca34` mutations M70 and M71

## Results

- `stress_harness` with `--features extended-tests --no-run`: builds. `stress_harness` plain: 15 passed, 0 ignored.
- `store_busy_tests`: 27 passed. `patient_waits`: 3 passed. `cargo check -p metadata --all-targets`: ok.
- `grep -rn STORE_WAIT crates docs scripts`: 0 hits. `grep -rn WRITE_WAIT`: 0. `grep -rnE 'S7_STORE_WAIT_MS|store_wait_ms' crates docs scripts .github`: 0.
- `bash scripts/docker-linux-test/harness-knobs-selftest.sh`: `SELFTEST harness-knobs ok cases=7`.

## Deviations from Plan

- The plan expected `stress_harness` to run "14 passed, 6 ignored" (the 72-10 record). The run gave 15 passed, 0 ignored. This plan removed no test; the count difference is not from it. Not investigated further (no failure).
- M71: a first try (test of the variable inverted with `-z`) went red in case A for another reason (`set -u` exit 1). The recorded M71 edit is a fill of the array when unset, which goes red with `--device-write-bps is present`. Both are in the log.
- The plan's RED step stops at the first failed check (fail-fast self-check); the log holds all 17 FAIL lines, taken from a copy of the self-check that does not stop at the first one.
- The plan asked for the ledger file of protocol 0c; it was not created before the first commit. `commits: 4` and `plan_head_before` are measured by `git rev-list --count ad37b253..HEAD` (the head before the plan was recorded in the log).
- No Linux Docker run was needed by this plan (no code change beyond test files and a script); the shared lock was not taken.

No Rule 1-4 deviations in the code.

## New public names (owner OK wanted)

Test tooling only, by hand, not in CI, reversible: `HARNESS_WRITE_BPS`, `HARNESS_THROTTLE_DEV`, `HARNESS_TMPDIR_VOL` (env variables of `run.sh harness`) and the container path `/s7tmp`. No product name, config key, flag or stats key is added. The key `store_wait_ms=` leaves the S7 line.

## Flakes and bugs

None seen.

## Known Stubs

None.

## Threat Flags

None. T-73-01 is mitigated (strict regex before `docker run`, array elements, volume name only); T-73-02: the log has no home path (`grep -c` = 0).

## Self-Check: PASSED

- scripts/docker-linux-test/harness-knobs-selftest.sh: found, executable
- .planning/phases/73-close-170-and-docs/73-01-checks.log: found
- commits 68223e95, d8c0065d, 599a4db5, de40ca34: found in HEAD history
