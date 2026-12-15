---
phase: 46-in-process-crash-suite-and-stable-timing-tests
verified: 2026-12-15T02:33:54Z
status: passed
score: 4/4 must-haves verified (SC4 by owner override)
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .github/workflows/ci.yml
  - .github/workflows/crash.yml
  - .github/workflows/release.yml
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-01-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-01-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-02-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-02-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-03-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-03-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-04-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-04-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-05-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-05-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-06-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-06-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-07-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-07-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-08-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-08-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-09-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-09-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-10-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-10-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-11-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-11-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-12-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-12-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-13-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-13-SUMMARY.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-14-PLAN.md
  - .planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-14-SUMMARY.md
  - crates/chunk-store/tests/front_faults.rs
  - crates/slicefs-cli/examples/crash_load/load.rs
  - crates/slicefs-cli/tests/collector_tests.rs
  - crates/slicefs-cli/tests/crash_inproc/control.rs
  - crates/slicefs-cli/tests/crash_inproc/fault.rs
  - crates/slicefs-cli/tests/crash_inproc/hosts.rs
  - crates/slicefs-cli/tests/crash_inproc/main.rs
  - crates/slicefs-cli/tests/crash_inproc/ops.rs
  - crates/slicefs-cli/tests/crash_inproc/oracle.rs
  - crates/slicefs-cli/tests/crash_inproc/seeds.rs
  - crates/slicefs-cli/tests/flusher_tests.rs
  - crates/slicefs-cli/tests/gc_cli_tests.rs
  - crates/slicefs-cli/tests/gc_clock_tests.rs
  - crates/slicefs-cli/tests/lease_tests.rs
  - crates/slicefs-cli/tests/lock_wait_rows.rs
  - crates/slicefs-cli/tests/pool_tests.rs
  - crates/slicefs-cli/tests/rehash_tests.rs
  - crates/slicefs-cli/tests/sigterm_mount_tests.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/temp_branch_tests.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/header.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/stop.rs
  - crates/slicefs/src/unmount.rs
  - crates/storage-engine/tests/dead_leases.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/stop.rs
  - crates/storage-engine/tests/takeover.rs
  - docs/design/write-log.md
  - scripts/docker-linux-test/run.sh
  - scripts/release/crash-gate.sh
covered_digest: "v4:sha256:afca7a8ec7418657756b79d4ba9d8f76035edd4ce9d08c6efcdef2de312c61e2"
behavior_unverified: 0
overrides_applied: 1
overrides:
  - must_have: "No test checks one wall-clock sample against a tight limit (VT-06, first sentence)"
    reason: "Owner answer of 2026-12-15: accept VT-06. lock_wait_rows.rs is the optional real-time test of the lock-stats rows (Phase 19, D-11). It compiles only with the lock-stats feature, and no CI job runs that feature, so it acts as the strict form kept off the normal runs."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:19:55Z"
re_verification:
  previous_status: human_needed
  previous_score: 3/4
  updated: "2026-12-15T04:19:55Z"
  change: "Record update. The owner accepted VT-06 on 2026-12-15: the optional lock_wait_rows real-time test behind the lock-stats feature, which no CI job runs. SC4 is passed by override. No code was read again and no code changed."
human_verification: []
resolved_human_verification:
  - test: "Owner decision on VT-06, first sentence: crates/slicefs-cli/tests/lock_wait_rows.rs (Phase 19 lock rows) asserts real-time samples against a 100 ms bound (slowest < BOUND, wait_max_ns < BOUND). The file is behind #![cfg(feature = \"lock-stats\")]. No CI lane, safety script or release lane enables lock-stats, and slicefs-cli has no default features, so it runs only by hand (the macOS job of CI run 49442488992 shows 'Running tests/lock_wait_rows.rs ... running 0 tests'). It is not #[ignore]d, and the 46-13 class grep does not match it. The 'real-latency' class of scripts/time-inventory.sh names the lock-stats rows, but that class covers sleeps, not asserts."
    expected: "The owner accepts the feature gate as the same as the '#[ignore]d strict form' of VT-06 (add the override below), or asks for #[ignore] on the two tests (or a cure by events or counts)."
    why_human: "The literal text 'No test checks one wall-clock sample against a tight limit' is not met. The intent (no CI run can go red on a busy runner) is met. Only the owner can accept this deviation. Suggested override: must_have: 'No test checks one wall-clock sample against a tight limit'; reason: 'lock_wait_rows.rs measures real lock latency by design (Phase 19, D-11); it is behind the lock-stats feature, which no CI, safety or release lane enables, so it acts as the strict form kept off the normal runs'."
---

# Phase 46: In-process crash suite and stable timing tests Verification Report

**Phase Goal:** A crash of one host and the takeover by another host is tested in process, in seconds, with many seeds on each PR. No timing test fails because a runner is busy.
**Verified:** 2026-12-15T02:33:54Z
**Status:** passed (SC4 by owner override)
**Re-verification:** Record update on 2026-12-15T04:19:55Z. The owner accepted VT-06 on 2026-12-15 (the optional `lock_wait_rows` real-time test; no CI job runs its feature). The code was not read again.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. `git diff --quiet 9338c6b6 -- . ':(exclude).planning'` exits 0, so the code is the same as `develop`. The 46-13 SUMMARY checked `c9d90221`. The numbers below are new counts on `9338c6b6`.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | A test runs two `App` hosts on one store with one shared virtual clock. A fault hook stops host A at a random point. Host B takes over, recovers and runs GC. The data matches the `crash_load` model. | VERIFIED | `crates/slicefs-cli/tests/crash_inproc/main.rs` `run_round`: one `ManualClock`, one store, host A with `HostFault` (`FaultBackend` through `AppBuilder::backend`, `hosts.rs:61`), host B by `mount::start` on a copy of the journal folder of A, then `gc_report` inside `clock.drive`, then `oracle::check_tree` (materializes the tree of B and calls `check::check` of `crash_load` in `Mode::Crashed`). `Seen::assert_taken_over` asserts: B opened after at least `EXPIRE` of virtual time, a `waiting` line, a `gc: freed` line, the fsynced write reads back, the check passes, and no thread, halt or clock waiter is left. The stop point comes from the seed (`seeds.rs` `plan`: class `seed % 6`, `n` or `k` drawn by a seeded RNG). CI run 49442488992 (head `9338c6b6`), macOS job: `a_halted_host_a_is_taken_over_by_host_b`, `a_halt_inside_a_store_call_is_taken_over`, `a_halted_host_settles_the_clock_and_ends`, `one_seed`, `crash_rounds` all `ok`. |
| 2 | Each round has a seed, and the same seed replays the same run. A round takes seconds. CI runs many seeds on each PR. | VERIFIED | `seeds::plan(seed)` is a pure function: ops from `load::Gen::new(seed, 0)`, the clock script and the stop. `SLICEFS_CRASH_SEED` (16 hex digits, strict parse) runs one round in `one_seed`; each failed round prints `run it again: SLICEFS_CRASH_SEED=<seed> cargo test ... --exact one_seed`. `a_seed_replays_the_same_round` runs one seed twice in parallel and compares ops, stop, clock script and the model journal (`ok` in run 49442488992). `ci.yml` has the step "In-process crash suite (VT-04)" in the Linux job and the macOS job, `SLICEFS_CRASH_SEEDS: "18"`, `timeout-minutes: 10`. `ci.yml` runs on `pull_request` to `develop` and `main` with no path filter. Run 49442488992 log: "18 rounds in 2.587880792s of real time" (macOS) and "18 rounds in 1.243559693s" (Linux); stop labels cover after-op, end, renew swap, pack write and commit swap. PR run 49443974099: the suite step is `success` in both jobs. Limits: the replay test compares the trees of B only when the two stop labels are equal; each PR runs the same 18 fixed seeds (not new seeds per run). |
| 3 | The gate rule of #388 is written down and in force. The in-process suite runs in `ci.yml` on every PR. `crash.yml` (both modes, 50 rounds) is optional before a merge, and a green run on `develop` is needed before each release. | VERIFIED | Written: the header of `.github/workflows/crash.yml` ("not on PRs (owner decision 2026-12-10) ... optional and does not gate the merge ... Before the real release, a run of this workflow on develop must pass: release.yml checks it") and `docs/design/write-log.md` lines 798-804. `crash.yml` has no `pull_request` trigger. In force: the suite step is in both `ci.yml` jobs (see row 2). `release.yml` job `check` runs `scripts/release/crash-gate.sh develop "$SHA"` with `ENFORCE` set from the plan output; the script needs the newest completed `crash.yml` run on `develop` to be `success` and its head to be in the release SHA. The v2.6.0 release run 49427295233 logged `CRASH ok run=49397259597 sha=d6c67871... branch=develop`; run 49397259597 is a `workflow_dispatch` on `develop` with the kill job and the stop job both `success`. Limits: the gate does not check the mode or the round count of the run, and the nightly schedule run does not count (GitHub lists it under `main`; the script says so). |
| 4 | No test checks one wall-clock sample against a tight limit. The 6 tests of #332 use the virtual clock, counts or ratios, or a margin that a loaded runner meets (the strict form is `#[ignore]`d). 10 CI runs in a row on `develop` show none of them red. | PASSED (override) | **10 runs: met.** The 10 runs 49110588963 to 49228700906 are `push` runs of CI on `develop`, `success`, attempt 1, with the suite step `success` in both jobs (`gh run view` on each). They are consecutive. Since the last red push run (49087823226, flake #578, fixed by #580) all push runs up to 49442488992 (head `9338c6b6`) are green on attempt 1. **Named tests:** the #332 body names 4 tests. `timer_commits_changes_and_waits_for_the_gate` runs on a `ManualClock` and orders events by `test_gate_exclusive_waiters` (`commit_timer.rs:201`). `a_timed_commit_holds_the_gate_...` was fixed before this phase (now `a_timed_commit_writes_its_nodes_with_the_gate_released`, pause hooks). `put_and_read_pass_a_held_keep_cap_wait` and `a_spilled_idx_is_the_same_as_one_from_ram` were deleted with the old chunk store. The "two slicefs-cli timing tests in PR #329" are not named anywhere; only the class inventory covers them. The #410/#426/#332-comment tests (`lease_tests`, `flusher_tests`, `gc_clock_tests`, `gc_cli_tests`) exist and check virtual time, lease lines or counts (for example `a_remount_after_a_kill_needs_no_machine_id`: `used < expire` of the `ManualClock`, `waiting` lines 0). **Class grep on `9338c6b6`:** 18 hits (46-13 had 17): the `store_busy_tests.rs` hit is gone; new hit `sigterm_mount_tests.rs:77` (#606), a hang guard in a bounded poll loop. Each of the 18 hits was read again on `9338c6b6`: 16 are hang guards in a `while`/`loop` poll of an event (one of them in the `#[ignore]` test `s7_budget_baseline`), one is the `ctl_spool_tests.rs:212` loop guard of a real client process, and one (`snapshot_publish.rs:821`) compares the time of a `Sim` store clock. The wider upper-bound asserts in `storage-engine/tests/stop.rs:106`, `collector_tests.rs:388`, `dead_leases.rs` (4), `manual_clock.rs:180/243` and `crash_inproc/control.rs:195` compare virtual time. The `>= EXPIRE` asserts in `lease_tests.rs` and `collector_tests.rs` are lower bounds; load cannot make them fail. **Open point:** `crates/slicefs-cli/tests/lock_wait_rows.rs` asserts real-time samples against 100 ms (`slowest < BOUND`, `wait_max_ns < BOUND`). It is behind `#![cfg(feature = "lock-stats")]`, and no CI, safety or release lane enables that feature (grep of `.github/workflows`, `scripts/safety`, `scripts/docker-linux-test`). `slicefs-cli` has no default features, and the macOS job log of run 49442488992 shows `Running tests/lock_wait_rows.rs` with `running 0 tests`. So it cannot go red in CI, but it is a test of the class and it is not `#[ignore]`d. 46-RESEARCH.md line 442 saw it and asked for an owner confirm (Open Question 4); no record of that confirm existed. **Owner override of 2026-12-15:** the owner accepted VT-06 with this optional test behind the `lock-stats` feature. |

**Score:** 4/4 truths verified (SC4 by owner override)

### Plan must-haves (merged in; none reduce the roadmap scope)

| Plan | Truth (short) | Status | Evidence |
|------|---------------|--------|----------|
| 46-01 | Tracer round end to end; fault only through `AppBuilder::backend`; B takes over after `expire`; no thread left | VERIFIED | `hosts.rs:61` `b.backend(Arc::new(FaultBackend::new(..)))`; `run_round` and `assert_taken_over` (row 1). gsd key-links 2/3; the third (`backend(`) is an invalid RE2 pattern in the tool and was checked by hand. |
| 46-02 | Round is a pure function of the seed; `SLICEFS_CRASH_SEED` and `SLICEFS_CRASH_SEEDS`; 6 stop classes; replay | VERIFIED | `seeds.rs` (`plan`, `seed_list`, `parse_seed`, `parse_count`, `DEFAULT_ROUNDS` 6, `MAX_ROUNDS` 1000); `the_fixed_seeds_hit_every_kind_of_stop` and `the_env_values_parse_strictly` `ok` in CI. |
| 46-03 | Control round: a live A keeps B busy; mutations M1 and M2 turn the suite red; not committed | VERIFIED (control), mutation not re-run | `control.rs` `live_round`, `assert_kept` (`open_used < EXPIRE`, busy text, renewals); test `ok` in CI. M1 (take at once) breaks the `open_used >= EXPIRE` and `waiting` asserts of every round; M2 (no renew) breaks the control round. The asserts are present; the mutation runs are SUMMARY evidence only. `writer.rs` has no mutation on `develop`. |
| 46-04 | Suite step in both `ci.yml` jobs, one seed count (18), step `timeout-minutes: 10`, job limits 30; gate rule in `crash.yml` and `write-log.md`; what the suite does not cover | VERIFIED | `ci.yml` lines 82-86 and 132-136; job `timeout-minutes: 30` at lines 23, 114, 159; `run.sh` case `crash-inproc` (`cargo test -q -p slicefs-cli --test crash_inproc`); `write-log.md` "The suite does not cover these cases" (journal append before sync, torn tail, OS cache loss, real fds and FUSE at a kill). |
| 46-05 to 46-12 | Each named timing test on a `ManualClock`, an event or a count, not a wall-clock sample | VERIFIED | Artifacts 2/2 to 5/5 for each plan. The 46-12 artifact check reports "Missing pattern: rig_on(" for `store_busy_tests.rs`: the later #588 fix renamed the rig. `rig()` still builds the store on a `ManualClock`, and `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` checks `took >= limit` of the manual clock inside `manual.drive`. Checked by hand. The 46-05 and 46-06 key links (`drive(`, `virtual_time(`) are invalid RE2 patterns in the tool and were checked by hand (`gc_clock_tests.rs:105`, `dead_leases.rs:74`). "200 runs beside a CPU load" is SUMMARY evidence only, not re-run; the CI history in row 4 is stronger evidence. |
| 46-13 | Closing inventory, 10-run window, #332 #410 #426 #388 closed, D-13 named | VERIFIED | Row 4. Issues: #388, #332, #410 CLOSED 2026-12-14; #426 CLOSED 2026-12-11; #390 CLOSED 2026-12-14 (Phase 45). The last comments of #388 and #332 name the window 49110588963 to 49228700906. D-13 is resolved: the VT-05 text in REQUIREMENTS.md and SC3 now state the owner decision of 2026-12-10. |
| 46-14 | `StopAt::Visit { class, n }` with Any, PackWrite, CommitSwap, RenewSwap; a halt parks in a clock wait; 20 rounds leave no thread or fd growth | VERIFIED | `fault.rs` (`Class`, `StopAt`, `RENEW_THREAD`, `COMMIT_THREAD`); `a_halt_inside_a_store_call_is_taken_over` and `a_halted_host_settles_the_clock_and_ends` `ok` in run 49442488992. |

No plan has `prohibitions:` and no plan has a `<human-check>` block.

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs-cli/tests/crash_inproc/` (7 files, 1859 lines) | Fault backend, hosts, ops, oracle, seeds, control, tests | VERIFIED | gsd artifacts check passes for 46-01, 46-02, 46-03, 46-14. Wired: test target `crash_inproc`, run by `ci.yml` and `run.sh crash-inproc`. |
| `.github/workflows/ci.yml` | Suite step in both jobs | VERIFIED | `SLICEFS_CRASH_SEEDS: "18"`, runs on every PR. |
| `.github/workflows/crash.yml` | Gate rule in the header | VERIFIED | No PR trigger; push to `main` and `ci/**`, nightly, by hand. |
| `.github/workflows/release.yml` + `scripts/release/crash-gate.sh` | Release needs a green `crash.yml` on `develop` | VERIFIED | Used by the v2.6.0 release run 49427295233. |
| `docs/design/write-log.md` | In-process suite, gate rule, what it does not cover | VERIFIED | Sections "The in-process suite" and "When it runs". |
| Converted timing tests (46-05 to 46-12) | Virtual time, events or counts | VERIFIED | gsd artifacts pass, except the stale `rig_on(` pattern (see above). |

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| `crash_inproc/hosts.rs` | `slicefs/src/app.rs` | `AppBuilder::backend(FaultBackend)` | WIRED | Checked by hand (tool pattern invalid). |
| `crash_inproc/main.rs` | `examples/crash_load/check.rs` | `#[path]` include; `oracle.rs` calls `check::check` | WIRED | gsd key-links. |
| `crash_inproc/hosts.rs` | `slicefs/src/mount.rs` | host B `mount::start`; host A `load_store_on` | WIRED | gsd key-links. |
| `crash_inproc/seeds.rs` | `examples/crash_load/load.rs` | `Gen::new(seed, 0)` | WIRED | gsd key-links. |
| `ci.yml` | `run.sh` | `run.sh crash-inproc` | WIRED | gsd key-links. |
| `run.sh` | `crash_inproc/main.rs` | `--test crash_inproc` | WIRED | gsd key-links. |
| `release.yml` | `crash-gate.sh` | step "The crash tests passed on develop" | WIRED | Release run log line `CRASH ok run=49397259597`. |

### Data-Flow Trace (Level 4)

Not applicable: test code and CI configuration, no rendered data.

### Behavioral Spot-Checks

No local test runs were needed. CI evidence on the same code:

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Suite step green on the head of `develop` | `gh run view 49442488992 --json jobs` | step "In-process crash suite (VT-04)" `success` in both jobs | PASS |
| Many seeds, seconds per round | job logs of run 49442488992 | "18 rounds in 2.59 s" (macOS), "18 rounds in 1.24 s" (Linux) | PASS |
| Suite runs on a PR | `gh run view 49443974099 --json jobs` (event `pull_request`) | suite step `success,success` | PASS |
| 10-run window | `gh run view <id>` for the 10 ids | all `push`, `develop`, `success`, attempt 1, suite step green | PASS |
| Release gate used | `gh api repos/{owner}/{repo}/actions/jobs/152143001121/logs` | `CRASH ok run=49397259597 ... branch=develop` | PASS |

### Probe Execution

Step 7c: SKIPPED. No `scripts/*/tests/probe-*.sh` exists, and no plan or SUMMARY names a probe.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| VT-04 | 46-01, 46-02, 46-03, 46-04, 46-13, 46-14 | In-process crash suite: two `App` hosts, shared virtual clock, fault hook stops A, B takes over, recovers, runs GC, `crash_load` check; seeds; seconds per round; many seeds on each PR (#388) | SATISFIED | Rows 1 and 2. #388 CLOSED. |
| VT-05 | 46-04, 46-13 | Gate rule of #388: suite in `ci.yml` on every PR; `crash.yml` optional before a merge; green `crash.yml` on `develop` before each release | SATISFIED | Row 3. The release gate ran for v2.6.0. |
| VT-06 | 46-05 to 46-12, 46-13 | No test checks one wall-clock sample against a tight limit; the 6 tests of #332 stable; 10 CI runs in a row on `develop` with none red (#332) | SATISFIED (override) | Row 4. Owner override of 2026-12-15. Everything else is met; the override covers the literal first sentence for `lock_wait_rows.rs` (feature-gated, not `#[ignore]`d). Only 4 of the "6 tests" of #332 have names. #332 CLOSED. |

No orphaned requirements: REQUIREMENTS.md maps only VT-04, VT-05 and VT-06 to Phase 46.

**Record gap (does not change the status):** the SUMMARY files do not use one key for requirements. 46-01, 02, 03, 04, 07, 08, 12 and 14 use `requirements:`; 46-06 uses `requirements-completed:`; 46-05, 09, 10, 11 and 13 have no requirements key. Tools that read `requirements-completed` see only VT-06 from 46-06.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `crates/slicefs-cli/tests/lock_wait_rows.rs` | 197, 201, 248, 305, 309 | Real-time sample compared with a 100 ms bound | Warning | Behind the `lock-stats` feature; no CI lane runs it. Literal VT-06 text not met; owner decision needed. |
| `crates/slicefs-cli/tests/sigterm_mount_tests.rs` | 77 | `begin.elapsed() < WAIT` | Info | Hang guard in a bounded poll loop (#606, after the phase). Not a bound on the work under test. |
| `.planning/.../46-12-PLAN.md` artifact | - | Stale pattern `rig_on(` | Info | The code moved on (#588); the intent holds. |

No `TBD`, `FIXME` or `XXX` marker is in the files of this phase.

### Tech Debt

All issues that the phase SUMMARY files and the `crash_inproc` files name (#332 to #591) are CLOSED or are merged PRs. A scan of the open issues found two that touch timing tests. Both are part of #390 (Phase 45), and neither is a CI failure:

| Issue | State | What | Effect on Phase 46 |
|-------|-------|------|--------------------|
| #463 | OPEN | Manual-clock tests: the 60 s real-time watchdog fired 6 times in about 630 local runs at load average 15 to 70, because each renew deadline is a real store write | A hang guard can fire on a very loaded local host. No CI run in the window or after it was red. Tech debt for the goal sentence "No timing test fails because a runner is busy". |
| #466 | OPEN | `destroy_drains_before_shutdown` keeps one fixed 100 ms sleep | The test can pass without the check on a slow host; it cannot go red. Tech debt. |

### Human Verification Required

### 1. Owner decision on `lock_wait_rows.rs` (VT-06, first sentence): accepted

The owner accepted the override on 2026-12-15. It is in the frontmatter. The text below is the record of the item.

**Test:** Read `crates/slicefs-cli/tests/lock_wait_rows.rs`. It compares real-time read times and lock waits with `BOUND` (100 ms). It is compiled only with `--features lock-stats`, and no CI, safety or release lane uses that feature.
**Expected:** The owner accepts the feature gate as the strict form that does not run in CI, or asks for `#[ignore]` (or a cure by events or counts) on its two tests.
**Why human:** The intent of VT-06 is met, but the literal text is not, and no override exists. To accept, add to the frontmatter:

```yaml
overrides:
  - must_have: "No test checks one wall-clock sample against a tight limit"
    reason: "lock_wait_rows.rs measures real lock latency by design (Phase 19, D-11). It is behind the lock-stats feature, which no CI, safety or release lane enables, so it acts as the strict form kept off the normal runs."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

### Gaps Summary

There is no blocking gap. The in-process crash suite is real and wired: two hosts, one manual clock, a fault backend, takeover after `expire`, GC, and the `crash_load` check. It runs 18 seeds in about 1 to 3 s in both CI jobs on every PR. The gate rule is written in `crash.yml` and `write-log.md`, and `release.yml` enforced it for v2.6.0. The 10-run window holds, and every `develop` push run since the last red run is green.

One point needed the owner, and the owner accepted it by override on 2026-12-15: `lock_wait_rows.rs` keeps real-time asserts with a 100 ms bound behind a feature flag, not `#[ignore]`. It cannot fail CI, but it does not match the literal first sentence of VT-06. Also, only 4 of the "6 tests" of #332 have names; the other 2 are covered only by the class inventory.

---

_Verified: 2026-12-15T02:33:54Z_
_Verifier: Claude (gsd-verifier)_
