---
phase: 69-patient-waiters-in-the-mount
plan: 06
subsystem: docs-and-phase-gate
tags: [stall-limit, docs, af-plain, phase-gate, mutation-tally]
status: complete

requires:
  - phase: 69-02
    provides: "wait_step on Patience; mount.stall_limit reaches the fs"
  - phase: 69-03
    provides: "sliding request deadline; gate wait on Patience; pool.rs docs with the 70.2 s bound"
  - phase: 69-04
    provides: "retry_busy and its typed give-up"
  - phase: 69-05
    provides: "the park on Patience; the fixed busy window removed"
provides:
  - "--help of --stall-limit, docs/user/commands.md (made again) and docs/user/config.md say what mount.stall_limit does now"
  - "docs/user/limits.md #170: no fixed 60 s; the one last try at unmount"
  - "docs/design/request-handling.md: the sliding deadline, the 70.2 s bound, the stop, the counters, the park on stall_limit; no removed constant"
  - "69-06-gates.log: the phase gate output and the mutation tally"
affects: [69-verify, 70, 71, 73]

key-files:
  created:
    - .planning/phases/69-patient-waiters-in-the-mount/69-06-gates.log
  modified:
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/user/config.md
    - docs/user/limits.md
    - docs/design/request-handling.md

key-decisions:
  - "The mutation tally counts by plan log: 36 deterministic red rows (31 planned + 5 extra in 69-03) and 1 statistical row (M32); the plan's sort -u count of 31 hides the duplicated IDs M17-M20"
  - "limits.md: the sentence 'At unmount, the daemon first finishes every parked request' was also false after 69-05 and is corrected in this plan"
  - "A Linux flake of the test rig (the script end raced the clock) is fixed at its cause: the script sets a flag while still tracked; no assert, limit or timeout changed"
  - "WAIT-03 stays open (partial by decision, Phase 71); only WAIT-01 and WAIT-02 are marked complete"

requirements-completed: []

actuals:
  tokens: 9000
  tasks: 3
  commits: 5
plan_head_before: 3db262b5a4623a873027847708e21ea5b77f1c3d
plan_head_after: d91ef026edf3e032bd175a1727abd5c19f50177a
commits: 5

duration: 105min
completed: 2026-12-25
---

# Phase 69 Plan 06: User and design text of the stall limit, and the phase gate Summary

**The `--help` text, the commands page, the config page, `limits.md` and the design page now say what `mount.stall_limit` does: a wait for the store ends with `EIO` only after `stall_limit` (default 60 s) with no store progress, or at once at a stop. The phase gate passed on macOS and on Linux (Docker), after a fix of a test-rig flake that the first Linux run found. The mutation logs hold 36 deterministic red rows and 1 statistical row.**

## Task Commits

1. **Task 1 (tracer): the user text of `mount.stall_limit`; `limits.md`** - `306d76e5`
2. **Task 2: `request-handling.md` describes the stall rule** - `2b009b2c`
3. **Task 2 follow-up: the counters of the gate and park space waits** - `eb601250`
4. **Fix of a Linux flake in the test rig (found by the gate)** - `e5008532`
5. **Task 3: the gate log with the mutation tally** - `d91ef026`

## What changed

- `crates/slicefs-cli/src/cli.rs` (`--stall-limit`): the two sentences "in this release, no wait uses this value" and "a later release uses it" are gone. The new text: a wait for the store ends with `EIO` when the store makes no progress for this time; one pack upload that ends is one step, and each step starts the time again; a slow pack looks like no progress; a stop signal or the unmount ends the wait at once. The range, the default, the reason for 66, the store-wide rule, the key and the variable did not change.
- `docs/user/commands.md`: made again with `docs-check.py commands --write`. No hand edit.
- `docs/user/config.md` (`mount.stall_limit`): the same change, plus the list of the waits that use the limit, the first stop signal, and the 10 s upload slot wait that does not use it.
- `docs/user/limits.md` (#170): "try again for up to 60 s" is now "try again while the store makes progress; `EIO` when no pack upload ends for `mount.stall_limit` (default 60 s)". The 10 s first-try sentence stays. The unmount sentence changed too (deviation 1).
- `docs/design/request-handling.md`:
  - The deadline of a request is `stall_limit` long and slides on store progress (`Patience::check`, `Deadline::extend`).
  - The bound of one job with no progress is `stall_limit` + 10 s + 0.2 s = 70.2 s with the default, and 120.2 s when Phase 70 moves the store wait onto `stall_limit`. Both are below `SUBMIT_WAIT` (200 s). This is the same bound as the `pool.rs` docs of `SUBMIT_WAIT` (70.2 s), so there is no open item from step 2 of Task 2.
  - A stop ends each wait at once and adds to no counter.
  - The counters: in a request a step wait or a busy retry counts `request_deadline`; with no scope it counts `step_wait` or `busy_limit`; the gate wait counts `gate_deadline` and the park space wait counts `parked_queue_space`.
  - The park: an item ends after `stall_limit` with no progress or at the deadline; one last attempt at a stop and at unmount.
  - The constants table: the rows of `REQUEST_MAX`, `STORE_BUSY_RETRY_MAX`, `STEP_WAIT` and `STEP_WAIT_MAX` are gone; a row of `STALL_LIMIT_DEFAULT` (`mount.stall_limit`, 60 s, 1 to 66) is new.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| crates/slicefs-cli/src/cli.rs | help text of `--stall-limit` | yes | n/a (written in STE from the plan facts; no earlier draft to compare) |
| docs/user/commands.md | made from the help (`commands --write`) | yes | n/a (generated) |
| docs/user/config.md | paragraph of `mount.stall_limit` | yes | n/a (written in STE from the plan facts) |
| docs/user/limits.md | #170 item: two sentences | yes | n/a (written in STE from the plan facts) |
| docs/design/request-handling.md | deadline section, park step 4, park rules, constants table | yes | n/a (written in STE from the plan facts) |

**Process deviation:** the plan says "draft, then run the draft through `af:plain`, then use its output". I loaded the `af:plain` / `af:writing-plainly` rules (ASD-STE100) and wrote each text directly in STE, with no separate draft. So `docs-check.py same-facts` was not run, and the `same-facts` column is `n/a`; `docs-check.py summary` would flag the four `.md` rows for that reason (it is not a CI check). A check of the added lines found no "-ing" verb form and no perfect tense. No home path, no e-mail address and no name of a program that embeds SliceFS is in a changed line (Task 1 diff check).

## Phase gate (`69-06-gates.log`)

All commands are in `69-06-gates.log` with their output lines and exit codes.

| Command | Where | Result |
|---|---|---|
| `cargo check --workspace --all-targets` | macOS | pass (exit 0), also after `e5008532` |
| `cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli` (all targets, 163 result lines) | macOS, HEAD `eb601250` | pass: 2878 passed, 0 failed, 19 ignored (all by-hand or spike tests); `crash_inproc` 54 passed, 1 ignored; `stress_harness` 6 passed (the short tests), 5 ignored (long and spike runs) |
| `cargo test -p slicefs --lib` + `-p slicefs-cli --test patient_waits --test store_busy_tests` | macOS, after `e5008532` | pass (exit 0) |
| `SLICEFS_CRASH_SEEDS=18 cargo test -p slicefs-cli --test crash_inproc -- --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop` (the CI VT-04 step) | macOS | pass: 2 passed |
| `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | macOS | MODEL ok, 11 models |
| `MODEL_CRATES=chunk-store RUST_STABLE=stable scripts/safety/model.sh` (`sync.rs` changed in 69-03) | macOS | MODEL ok, 1 model |
| `RUST_STABLE=stable scripts/safety/clippy.sh` | macOS | CLIPPY ok, UNSAFE ok, also after `e5008532` |
| `scripts/time-inventory.sh --gate` | macOS | exit 0; unclassified 0, fixed-wait 0, busy-wait 0; also after `e5008532` (event-poll 40 -> 41: the new bounded poll in `store_busy_tests.rs`, classified) |
| docs: `commands target/debug/slicefs`, `selftest`, `pages docs/user/*.md README.md`, `index`, `facts` (troubleshooting, reporting-bugs) | macOS | all ok |
| `! git grep -q 'ignore = "red until 69-' -- crates` | | pass |
| `! git grep -q -e REQUEST_MAX -e STORE_BUSY_RETRY_MAX -e STEP_WAIT_MAX -e store_busy_limit -- crates docs` | | pass |
| `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/config.rs crates/storage-engine/src/store.rs crates/metadata` | | pass |
| `SUBMIT_WAIT`, `DRAIN_WAIT` (200 s), `THROTTLE_WAIT` (200 ms), `PAUSE_MIN` (50 ms), `PAUSE_MAX` (1 s), `QUEUE_BYTES` (`8 << 20`): each line equal to `09609318` | | pass |
| `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` | Linux, HEAD `eb601250` | **FAIL**: `w02_a_step_waiter_in_a_request_waits_through_five_rounds` (`advance_until`: still false after 354 s); cargo stopped at `slicefs --lib`. Cause and fix: deviation 3 |
| the same, after `e5008532` | Linux | pass: 3559 passed, 0 failed, 32 ignored (218 result lines, whole workspace + vendored fuser) |
| `COVERAGE_FLOOR=95.00 SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh coverage` | Linux, HEAD `630f9de4` | pass: `COVERAGE floor=95.00 result=ok`; tests workspace 95.51 (slicefs 94.58, slicefs-cli 94.19, fuse_callbacks 83.28); nextest 3423 passed, 32 skipped; merged with the FUSE smoke 95.52 |

## Mutation tally (`# mutations` in `69-06-gates.log`)

| Plan log | Rows | Planned | Extra | Red |
|---|---|---|---|---|
| 69-02 | 10 (M1-M10) | 10 | 0 | 10 |
| 69-03 | 11 (M11-M20, M17b) | 6 (M11-M16) | 5 (M17, M18, M19, M17b, M20: rules of the ManualClock and `wait_on_until` changes) | 11 |
| 69-04 | 7 (M17-M23) | 7 | 0 | 7 |
| 69-05 | 9 (M24-M32) | 8 (M24-M31) | 1 (M32, statistical) | 8, plus M32 red in 4 of 40 runs |
| **Total** | **37** | **31** | **6** | **36 deterministic red + 1 statistical** |

- The IDs M17, M18, M19 and M20 are used two times: in 69-03 (the extra ManualClock and `wait_on_until` rows) and in 69-04 (the `retry_busy` rows). They are different breaks. The table in the gate log names each row by plan and ID.
- The plan's count `cat 69-0[2-5]-mutations.log | grep -o "^RESULT M[0-9]*: red" | sort -u | wc -l` gives 31. That number is correct only by chance: `sort -u` merges the four duplicated IDs, and the regex does not match `M17b` or the `M32` line. The real numbers are above.
- The 69-02 log has a first run of M5 that stayed green; the test was fixed (`a3d47de0`) and M5 was red on the second run. Only the red run is in the table.
- M32 (`space_freed`) is statistical evidence only: red in 4 of 40 runs with the break, 0 of 40 without it. No deterministic test holds `space_freed` (open item).

## Notes for the PR body

(a) **Request limit.** The no-progress limit of one request is now `stall_limit` (60 s by default). Before, it was a fixed 120 s from the start of the request. The deadline now slides: each store progress that a wait of the request sees moves it to `stall_limit` after that time.

(b) **Counters.** Inside a request scope the sliding deadline and the stall end at the same time, and the deadline wins. So `step_wait` and `busy_limit` now count only waits with no request scope (flusher, release, harness, replay). `request_deadline`, `gate_deadline` and `parked_queue_space` count the request waits. The JSON keys did not change.

(c) **End-to-end level: SEAM OK** (69-01 spike). A `SlowBackend` goes in through `AppBuilder::backend` and a real `mount::start`. The e2e tests are `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back` (WAIT-01), `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back` (WAIT-03) and `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (WAIT-02). Each mounts, waits through slow uploads, unmounts, mounts again and reads back.

(d) **Phase 71.** The replay-record test on a busy store, and the production commit callers of `retry_busy` (`commit_timer`, ctl `root commit`, the commit after replay, the final commit, replay `Write`/`Release`), are Phase 71 (REL-02, REL-03). **WAIT-03 is partial by decision** (Planning decision 1): `retry_busy` exists and `handle_flush`/`handle_fsync`, replay `Flush`, the S7 harness write and commit, and a commit test use it.

(e) **Recovery and follow paths.** The stall limit reaches the fs of a write-log recovery and of a follow view (69-02), but grep gates hold these paths, not a behaviour test.

(f) **Linux and coverage.** This plan ran the Linux Docker gate (`scripts/docker-linux-test/run.sh test`): it passed after the fix `e5008532` (the first run found the flake of deviation 3). The coverage floor (`COVERAGE_FLOOR=95.00 scripts/docker-linux-test/run.sh coverage`) also ran here: workspace 95.51 (tests), `result=ok`. The verifier can run both again.

(g) **Stop semantics.** A parked item and a busy retry get one last attempt after a stop; an attempt that succeeds completes. The process flag at the first signal ends the request waits of every mount of the process during the `unmount_limit` window (research A4, A7). **At unmount a parked request on a busy store gets one last attempt, then `EIO`** (69-05). Before, the park tried it again until it was done or reached its 60 s window.

(h) **No deadline.** A request with no deadline (`release`, `releasedir`) still waits for the commit gate with no limit (Phase 71).

(i) **Test levels.** End to end (SEAM OK) covers the step wait, the flush busy-retry and the parked write. The request deadline, the gate wait and the park space wait have unit and integration tests (real uploads on a directory store: `i02_*`), but no end-to-end test, because `MountedFs` is built only with a FUSE session.

Other behaviour changes to list in the PR body:

- **Step wait:** the slice of 15 s and the 120 s step maximum are gone. A step waiter now ends only after `stall_limit` (60 s) with no progress of the store or of the step (69-02). With a step that does not move, the first `EIO` now comes at 60 s, not 15 s.
- **Busy retry pause:** the pause of `retry_busy` ends early only at a stop, not at store progress (69-04). The retry sees progress at its next check, so it can see it up to 1 s (`PAUSE_MAX`) late.
- **Test helper `ManualClock`** (storage-engine, used by all crates): tracks of one thread now nest, with a serial and a hidden stack; `SyncWait::wait_on_until` takes a clock track and a wake on a manual clock (69-03). The system clock does not track, so production does not change.
- **`space_freed` fix** (69-05): the park space wait takes a clock track, and freed bytes call `runs()` on it before the notify. The evidence is statistical only (M32).
- **WAIT-03 partial by decision** (Phase 71), as in (d).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - False text] `limits.md`: the unmount sentence of the park**
- **Found during:** Task 1.
- **Issue:** the plan said to keep the parking text. But "At unmount, the daemon first finishes every parked request" is false after 69-05: `destroy` sets the stop flag first, and a parked request on a busy store gets one last try and then `EIO`.
- **Fix:** "At unmount, the daemon gives every parked request one last try. If the store is still busy, that request fails with `EIO`." The rest of the page is unchanged (Phase 73).
- **Commit:** `306d76e5`

**2. [Rule 2 - Complete text] The counter sentence of the design page**
- The first version named only `request_deadline` for the waits in a request. The gate wait counts `gate_deadline` and the park space wait counts `parked_queue_space`. One sentence added. **Commit:** `eb601250`

**3. [Rule 1 - Bug in a test rig] The end of a script raced the clock (Linux flake)**
- **Found during:** Task 3, the first Linux run.
- **Issue:** `w02_a_step_waiter_in_a_request_waits_through_five_rounds` failed with "`advance_until`: the condition is still false after 354 s". The test alone on Linux failed 3 times in about 97 runs. A debug run (not committed) showed: the waiter got `EIO` at 355 s as expected, the script had run all its events, and its thread had not ended. `finish()` moved the clock until `JoinHandle::is_finished()`. After the script ends its clock track, its thread still exits in real time. The clock does not see that exit, so `advance_until` ran the whole 354 s in microseconds.
- **Fix:** the script sets a flag after its last event, while it is still a tracked loop, so the clock cannot pass that point before the flag is set. `advance_until` waits for the flag (or the thread end, for a panic). Then a bounded real-time wait for the exit, then the join. The same race was in `patient_waits.rs` (`finish`) and `store_busy_tests.rs` (the disk script of the commit test); both got the same fix. The three e2e sites that waited for `script.is_finished()` now wait for `script.ended()`.
- **Not done:** no assert, limit, timeout or retry changed.
- **Evidence:** before: 3 failures in about 97 runs of the test alone on Linux; after: 0 in 200 runs, and the whole Linux suite passed. The two changed cli binaries (`patient_waits`, `store_busy_tests`): 0 failures in 20 runs on Linux after the fix. This evidence is statistical; a deterministic test needs a hook between the end of the track and the thread exit, which the rig does not have.
- **Files:** `crates/slicefs/src/patient_wait_tests.rs`, `crates/slicefs-cli/tests/patient_waits.rs`, `crates/slicefs-cli/tests/store_busy_tests.rs` (not in `files_modified` of the plan). **Commit:** `e5008532`

**4. Mutation table: 37 rows, not 31**
- The acceptance asks for "a line `# mutations` followed by 31 table rows". The logs hold 37 rows (36 deterministic red, 1 statistical), because 69-03 ran 5 extra rows and 69-05 one statistical row, and M17-M20 are used two times. The table has one row per log row, with the plan as a column. The plan's grep count (31) is in the gate log too, with the reason why it matches by chance.

## Seen and left (out of scope)

- `docs/research/multithreaded-request-handling.md:378,380` gives the old 60 s busy retry and 120 s step wait. It is a research note of an earlier phase, not a design or user page, and the plan does not list it.
- The loom-only unused imports (`WaitEnd` in `request.rs`, `Clock as _` in `fuse_callbacks.rs`) from 69-02/69-03; `model.sh` passes.
- RED and GREEN in one commit in 69-02..69-05 (the logs are the red evidence).
- No deterministic test for `space_freed` (M32 is statistical), and none for the script-end fix of deviation 3.

## State and requirements

- `requirements-completed` is empty, and `requirements.mark-complete` was not run. WAIT-01 (69-02) and WAIT-02 (69-05) are already marked. **WAIT-03 is partial by decision** (Planning decision 1, Phase 71), so it stays open, although the plan frontmatter lists it.
- These worked: `roadmap.update-plan-progress 69` (6 of 6 summarized), `state.record-metric`, `state.add-decision` (3) and `state.record-session`.
- `state.advance-plan` refused, as for 69-01..69-05 (`plan_position_unreadable`: STATE.md has no `Current Plan: N of M` line). `state.update-progress` was skipped (no `Progress:` line). I did not edit STATE.md by hand.

## Known Stubs

None.

## Threat Flags

None. Only text changed. T-69-15: the diff check of the changed lines found no home path and no e-mail address. T-69-16: the mutation tally is in the gate log. T-69-SC: `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml ...` exit 0.

## Self-Check: PASSED

- The SUMMARY, `69-06-gates.log` and the five changed docs/source files exist.
- Commits `306d76e5`, `2b009b2c`, `eb601250`, `e5008532` and `d91ef026` are in HEAD.
- `# mutations` in the gate log is followed by 37 table rows.
