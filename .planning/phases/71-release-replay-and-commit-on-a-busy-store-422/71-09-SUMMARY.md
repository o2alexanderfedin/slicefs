---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 09
subsystem: slicefs (final commit at unmount), stress harness
tags: [rel-03, sc3, sc6, final-commit, destroy, busy-store, retry, d-14, d-17, d-21, d-28, mutation]
status: complete

requires:
  - phase: 71-08
    provides: retry_busy_with and RetryOpts (heed_stop, heed_shutdown, busy_by_result), MetaError::Busy at the pre-gate sync
  - pr: 850
    provides: the per-WAL branches of test_destroy, final_failure, keep_lease_at_drop, sync_for_replay
provides:
  - "shutdown runs the final unit (finalize of the live cells, the final commit and the WAL shut down once, the close) on retry_busy_with with heed_stop false, heed_shutdown false, busy_by_result true"
  - "a busy finalize or a busy commit ends the try (no commit, no keep); a busy close after a made commit is tried again alone"
  - "a give-up runs the #850 per-WAL branch once with the busy result; with a usable log the record is busy (final_failure_is_busy) and its text names the busy reason, the replay and LEASE_STAYS"
  - "SliceFsFilesystem::final_failure_is_busy() -> bool (public, additive); final_failure() keeps its v2.9.2 shape"
  - "Pause::FinalCommitMade (a test point)"
  - "the stress harness: run_with and RunRig, a clock driver in the final stage, commit_retry with busy by the type"
affects: [71-11, 71-12, 71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "A destroy test frees the store at an event of the counters (slot_wait for the end of a busy try, busy_limit for a give-up), so a commit at the wrong place would succeed and be seen"
    - "A harness hook of the final stage (RunRig) with a backend wrapper that holds only the pack writes of named helper threads"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-09-red-final.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-09-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-09-suites.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/stress_harness.rs

key-decisions:
  - "A give-up of the final unit with no usable log is not busy (exit 1, not 75): a new try cannot give the lost changes back (the reversible choice that the plan names)"
  - "The busy text of a give-up puts the busy reason first: 'the store is busy: it made no progress for <limit> (no pack upload ended); <the #850 words of the branch>'"
  - "The default words of the stop report are one const (FINAL_COMMIT_FAILED), shared by StopReport::result and the busy record; the text of StopReport::result does not change"

requirements-completed: []

duration: 190min
completed: 2026-12-28

actuals:
  tokens: 20644  # chars/4 of the crate diff against the plan start
  tasks: 3
  commits: 11  # measured from the ledger before the last docs commit (that commit is the 12th)
plan_head_before: a845be343da89738c5c74232d4dba4b01d4fe4c5
plan_head_after: 965a3e538c38318ffca6824e698973d3c1601170
---

# Phase 71 Plan 09: The final commit at unmount as one retried unit, and SC6 in the stress harness Summary

**The final commit at unmount is now one restartable unit (finalize of the open files, the final commit, the close) on the busy retry. It does not read the stop flag and does not stop at the shut-down flag. On a busy store it tries again while the store makes progress, and it gives up only after the stall limit with no progress. A give-up keeps the write log and the lease, and the final-failure record says that the store was busy. The stress harness moves its manual clock in the final stage, and its commit retry takes busy from the type of the result.**

## The D-28 fix that this plan builds on (precondition)

- `git merge-base --is-ancestor 28afd524 HEAD` exits 0 (PR #850).
- Each `test=` line of `71-d28.txt` (39 tests) passed on the plan start `a845be34`: chunk-store 1, metadata 1, slicefs lib 25, `store_busy_tests` 9, `temp_branch_tests` 3. No run said `0 passed`.
- The functions of the merged fix that this plan builds on (read in `git show 28afd524`): `SliceFsFilesystem::test_destroy` (the per-WAL branches: a failed finalize with a usable log makes no commit and keeps the log and the lease; with no usable log it commits what is stored and names the lost files; a failed commit with a usable log keeps the lease), `finalize_locked` (a cell is retired only after its content is stored), the field `final_failure` and `final_failure()`, `LEASE_STAYS`, `ChunkStore::keep_lease_at_drop` (`chunk-store/src/engine.rs`), `DictMetadataStore::sync_for_replay` (`metadata/src/store.rs`).

## What changed

- `filesystem.rs`:
  - `shutdown` sets `shut_down`, stops the flusher and the ctl, then runs `final_unit`. `final_unit` calls `retry_busy_with(self, "final commit", RetryOpts { heed_stop: false, heed_shutdown: false, busy_by_result: true, .. }, || { let _op = self.gate_shared(); self.final_try(..) }, Result::is_err)`. The gate is held only for each try.
  - `final_try` is one try of the unit, built from the #850 body of `test_destroy` (its branches are the same code, now in `final_commit_step` and `finalize_failed`). `FinalDone` keeps "the commit is made and the WAL is shut down" across the tries of one `shutdown` call (on the stack, so a second `shutdown` is a whole unit again). `FinalMode` says what a busy step does: `Once` (the #850 rule, `test_destroy`), `Retried` (the try ends with `FinalBusy`), `GaveUp(&FinalBusy)` (the #850 branch with the busy result of the last try; no step runs again).
  - At the start of each try: `final_failure = None`, `keep_lease_at_drop(false)` (as #850).
  - `Retried`: a finalize that fails with the busy mark of the thread (cleared before each cell) returns `FinalBusy::Finalize { ino, errno }`; a commit that gives `MetaError::Busy` returns `FinalBusy::Commit`; a close whose error `busy_or` maps to `MetaError::Busy` returns `FinalBusy::Close`. Before a busy finalize or commit returns, `sync_for_replay` writes out and syncs the log (IN-01). A failure that is not busy runs the #850 branch at once.
  - `final_gave_up`: the `GaveUp` try under the gate. If it kept the log (`FinalEnd::LogKept`), the one place of the busy kind sets the record `{ text: "<busy reason>; <the #850 text, or FINAL_COMMIT_FAILED; LEASE_STAYS>", busy: true }`. A close give-up prints "the close of the chunk store did not end: the store made no progress for <limit>; the final commit is made" and the unit ends clean (`final_commit_ok` true, not busy).
  - The field `final_failure` holds `Option<FinalFailure { text, busy }>`. `final_failure()` keeps `Option<String>`. New: `pub fn final_failure_is_busy(&self) -> bool`.
  - `Pause::FinalCommitMade` after the commit and the WAL shut down, before the close.
- `fuse_callbacks.rs`: the `destroy` comment now says that the final commit retries by the stall rule, does not read the stop flag, and that a second signal ends the process.
- `mount.rs`: `StopReport::result` uses the const `FINAL_COMMIT_FAILED` (same words as before). No change of `StopReport`.
- `handlers.rs`: the unit test of `heed_shutdown: false` (see "Known gap of 71-08").
- `stress_harness.rs`: `run` is `run_with(cfg, RunRig::default())`. `RunRig` gives the tuning and a backend of a run on the manual clock and two hooks of the final stage. After `stop.stop()` the final stage of a run on the manual clock moves the clock in steps of `FINAL_STEP` (`retry::PAUSE_MIN`) while `!loop_done && !committer.is_finished()`, with a bound of `3 * fs.stall_limit()` whose failure text names the waits of the clock; a real-time run keeps the plain `join`. `loop_done` is set by the commit thread after `commit_loop` returns and before its track ends (see deviation 10: the plan's `advance_until(.., || committer.is_finished())` raced). `commit_retry` holds the one retry call of `commit_loop_every` and uses `retry_busy_with` with `busy_by_result: true`, busy = `Err(MetaError::Busy { .. })`. The `STRESS commits` line prints the busy retries of the store. `ManualClock` does not change (`git diff --quiet <base> -- manual_clock.rs` exits 0).

The other `committer.join()` sites of the harness (`s5_gate_fairness`, `s7_budget_baseline`) are spikes on the system clock (`spike_ctx`, `real_time: true`, no `ManualClock`): no driver is needed there.

## Red results (`71-09-red-final.log`)

| Part | State | Test | Red reason |
|------|-------|------|------------|
| Task 1 | plan start `a845be34` + the test | `rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress` | `committed=false took=3s`: the final commit failed at the first busy result (`busy_tries=0`); the next mount replayed the log and read the file |
| Task 2 | Task 1 commit `29e90ed9` + `Pause::FinalCommitMade` + the tests | `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log` | `final_failure_is_busy()` false, `final_failure()` `None` |
| Task 2 | same | `rel03_the_final_unit_finalizes_a_busy_cell_and_commits_together` | no commit: the #850 rule gave up at the busy finalize |
| Task 2 | same | `rel03_a_busy_close_after_the_final_commit_is_tried_again_and_ends` | a put after the unit still worked: the close was one try |
| Task 2 | same | `rel03_a_busy_close_after_the_final_commit_keeps_final_commit_ok` | guard: green on the Task 1 commit (the #850 rule of the base) |
| Task 2, rig revision | `filesystem.rs` of `29e90ed9` + the pause point + the const, the tests after the rig changes for M28 and M36 | the give-up test and the busy-cell test | the same asserts (busy record; no commit) |
| Task 3 | Task 2 commits + `commit_retry` with the mark rule, `RunRig`, no driver | `sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark` | `Done(Err(Busy { stall: None, source: None }))` after 1 try |
| Task 3 | same | `sc6_a_busy_final_commit_of_the_harness_ends_when_the_store_is_free`, `sc6_a_final_commit_with_no_progress_ends_with_the_busy_error_at_the_stall` | the run did not end in 60 s of real time |

The wait that the Task 3 red shows: `clock at 640ms; loops: [stress commit loop runs its pass ...]; slice waits: [<commit thread> until 2.64s]`. That is the upload wait of the pre-gate `content().sync()` of the last commit (640 ms + `SC6_SLOT_STALL` 2 s), with two held writes, on a clock that nobody moved.

No red showed loss of acknowledged bytes on the base, so no bug issue. (Mutation M28 shows the loss that the unit prevents: `open_writes=true`, the next mount read `open.bin` with errno 5.)

## Tests

| Test | Level | File |
|------|-------|------|
| `rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress` | e2e (slow mount, FUSE `destroy`, new mount, no replay) | `patient_wait_tests.rs` |
| `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log` | e2e (give-up at the stall, busy record, lease kept, replay reads back; the store is free from the give-up on) | same |
| `rel03_the_final_unit_finalizes_a_busy_cell_and_commits_together` | e2e (busy finalize, retry, lease given back; the store is free at the end of the slot wait) | same |
| `rel03_a_busy_close_after_the_final_commit_is_tried_again_and_ends` | e2e (close retried, the store is closed after) | same |
| `rel03_a_busy_close_after_the_final_commit_keeps_final_commit_ok` | e2e guard (R3-W2) | same |
| `rel03_with_no_write_log_a_final_commit_that_gives_up_is_not_busy` | e2e (`no-wal` give-up: not busy, no replay promised, lease given back) | same |
| `rel03_a_success_after_a_busy_try_gives_the_lease_back_when_the_close_gives_up` | e2e (M47 killing form) | same |
| `retry_busy_with_heed_shutdown_false_goes_on_after_a_shut_down` | unit | `handlers.rs` |
| `sc6_a_busy_final_commit_of_the_harness_ends_when_the_store_is_free`, `sc6_a_final_commit_with_no_progress_ends_with_the_busy_error_at_the_stall` | integration (harness run, manual clock, held backend) | `stress_harness.rs` |
| `sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark` | unit of the harness retry | same |
| The #850 tests | regression | see below |

Facts of the SC6 runs (busy tries per commit, the note of 71-08): the busy-then-free run `SC6 final_commit=ok busy_tries=1 slot_waits=1 commits=3`; the no-progress run `SC6 final_commit=busy busy_tries=3 slot_waits=4 commits=2`. The short runs on a free store show `store_busy_retries=0`. These are rig facts, not saturated real writes: the harness workers end before the store is made busy. The `store_busy_retries` value of the `STRESS commits` line is a total of the run, not a count for each commit.

D-15 (the hand-back zero of `root commit`): the harness commits through `timed_commit`, which has no hand-back scope, so the SC6 runs say nothing about the D-15 value. The D-15 evidence stays as Plan 71-08 left it (the mechanism is proven; saturated real writes are not measured).

The two SC6 run tests pass with either busy rule: their first busy result is the pre-gate sync, which sets the busy mark. `sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark` is the test that needs the typed rule (M39).

## The #850 destroy tests

Kept their form and their asserts (green): `filesystem.rs` `a_failed_finalize_at_destroy_makes_no_commit_and_keeps_the_file_dirty`, `with_no_write_log_a_failed_finalize_at_destroy_commits_the_rest_and_names_the_file`, `after_a_failed_log_append_a_failed_finalize_at_destroy_commits_what_is_stored`, `the_destroy_work_syncs_the_write_log_before_the_first_finalize`, `a_destroy_that_leaves_the_write_log_keeps_the_lease_of_the_branch`, `a_second_destroy_that_leaves_no_usable_log_gives_the_lease_back`; `patient_wait_tests.rs` `e2e_a_busy_finalize_at_destroy_keeps_the_write_log_and_the_next_mount_reads_back`, `e2e_fsynced_overlay_bytes_survive_a_busy_release_and_a_busy_destroy`, `e2e_a_busy_destroy_writes_out_a_buffered_write_log`, `e2e_a_busy_destroy_syncs_a_buffered_write_log_before_the_finalize_waits`, `e2e_no_wal_a_busy_destroy_commits_what_is_stored_and_names_the_file`, `e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file` (`destroy_mount`: the stall limit and the slot stall are both 7 s, so the first busy try gives up the retry at once); `store_busy_tests.rs` `a_second_shutdown_that_leaves_no_usable_log_gives_the_lease_back`; `temp_branch_tests.rs` `a_failed_final_commit_with_a_write_log_keeps_the_lease_and_the_next_mount_replays`.

Got the no-progress form, names and asserts kept (`store_busy_tests.rs`): `a_busy_finalize_at_destroy_makes_no_final_commit`, `a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest`, `a_busy_finalize_at_destroy_after_a_failed_log_append_commits_what_is_stored`, `a_busy_destroy_syncs_the_write_log_before_the_finalize_waits`. Cause: their rig had the slot stall 1 s and the default stall limit of the file system (60 s), and it freed the disk at the end of the first slot wait. The retry saw that progress and made the final commit (the D-14 rule, not a bug). The change is in the shared rig only: `open_file_at_destroy` sets the stall limit of the file system to the slot stall, and `busy_shutdown` frees the disk at the give-up of the retry (`busy_limit` moved), not at the end of the slot wait. The disk is not free during the retry. Each of the four now shows `0 new tries; it gives up (Stalled)` after 1.0 s and the same asserts pass (3 runs by hand, the suite job).

## Mutations (`71-09-mutations.log`)

| Mutation | Break | Red test |
|----------|-------|----------|
| M16 | `heed_stop: true` in `final_unit` | the tracer (`committed=false took=3s`) |
| M28 | a busy finalize `continue`s to the commit | the busy-cell test (`open_writes=true`, the next mount read `open.bin` with errno 5). The first run, with the first rig of the test (the store free only in the retry pause), stayed green: there the commit of the same try is busy too, so the mutation is equivalent in that rig. Commit `7d7db4ec` frees the store at the end of the slot wait; then it is red |
| M36 | one more `meta.commit()` after the give-up try | the give-up test ("the head moved"); the test frees the store at the give-up (`77dca1ac`) so such a commit succeeds |
| M37 | the busy kind is never set | the give-up test (`final_failure_is_busy`) |
| M38 | a close give-up ends the unit `Lost` | `rel03_a_busy_close_after_the_final_commit_keeps_final_commit_ok` |
| M47 | the keep is reset only at the start of `final_unit`, and a busy finalize sets the keep before it returns | `rel03_a_success_after_a_busy_try_gives_the_lease_back_when_the_close_gives_up`. The plan's test (the busy-cell test) stays green: `ChunkStore::close` gives the lease back in any case, so the keep matters only at a drop with no close. The killing form adds a close give-up after the success |
| M21 | no clock driver in the final stage (run on the first form and again on the form of `349c534c`) | `sc6_a_busy_final_commit_of_the_harness_ends_when_the_store_is_free` (the run did not end in 60 s; the clock waits for the upload wait of the commit thread) |
| X-driver-end | the driver ends at `committer.is_finished()` only (the form before `349c534c`) | the whole `stress_harness` binary, 120 runs at 6 in parallel: `failed=2` (`serialize_off_target`, an sc6 test: "the last commit did not end in 180s / 21s of the clock ... loops: []"). A race under load, so a loop is the killing test, not one run |
| M39 | `commit_retry` back to `retry_busy(.., Result::is_err)` | `sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark` (`Done(Err)` after 1 try) |
| X-heed-shutdown-site | `heed_shutdown: true` in `final_unit` | the tracer |
| X-heed-shutdown-retry | `retry_busy_with` ignores `heed_shutdown` | `retry_busy_with_heed_shutdown_false_goes_on_after_a_shut_down` (`GaveUp { why: ShutDown }`) |
| X-busy-kind-no-log | the busy kind is set at every give-up, also with no usable log (`FinalEnd::Lost`) | `rel03_with_no_write_log_a_final_commit_that_gives_up_is_not_busy` (the `!busy` assert) |

After each revert `git diff --quiet -- <file>` exited 0 (in the log). The tree is clean. The log has two `RESULT ...: green` lines on purpose: the first runs of M28 and M47, which were equivalent in their first rig (see the table). For the tally of 71-14, each of M28 and M47 is red on a later line.

## Suites and gates

- SC7 loop (`# loop` of the mutation log), at `2d69c969` (all Task 2 code and tests): `SC7 runs=120 failed_runs=0 g839_failures=0 other_failures=0 load=166.02/133.14`.
- Suite job (`71-09-suites.log`, cap 120 min, HEAD `965a3e53`, after the driver fix): `-p slicefs --lib` 926 passed, 0 failed, 0 ignored (254 s); `-p slicefs-cli --test stress_harness --test store_busy_tests --test temp_branch_tests`: `store_busy_tests` 27 passed, `stress_harness` 10 passed and 6 ignored (the spikes and the long run), `temp_branch_tests` 20 passed and 1 ignored; `SUITES runs=2 failed=0`. The suite check of rule 6 passes. The first suite job (HEAD `b1c62a4f`, before the fix) had the same counts (229 s); the log of the second replaces it. Paths in the log are replaced with `<repo>`, `<tmp>`, `<home>`.
- `stress_harness` binary loops (120 runs, 6 at a time, each run its own TMPDIR): before the driver fix `failed=6` (load 92) and `failed=9` (load 130); on the fix `349c534c` `failed=0` (load 122) and `failed=0` (load 149). In the mutation log.
- Gates at `f7638a04`, and clippy and the time inventory again at `349c534c` (same results): `scripts/time-inventory.sh --gate` exit 0 (`unclassified=0 fixed-wait=0 busy-wait=0 unmarked=0`); `bash scripts/storage-inventory.sh --gate` exit 0; `scripts/fault-ledger.sh --strict` (`LEDGER ok rows=22 kept=20 retired=2 pending=0`); `RUST_STABLE=stable scripts/safety/clippy.sh` `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok` (after a fix before the commit: two type aliases for the hooks, clippy `type_complexity`). No `model.sh`: no change to `retry.rs`, the gate wake or the park.
- Task 1 verify: the tracer passes; `-p slicefs --lib -- patient_wait_tests:: mount::tests filesystem::tests` passed (329, then 467 with `commit_timer:: ctl:: handlers::` after Task 2).
- No package added: `git diff --quiet a845be34 HEAD -- Cargo.lock 'crates/*/Cargo.toml'` exits 0.

## Deviations from Plan

1. **[Rule 1 - rig] The tracer has no upload end in the middle of the first try.** As in 71-08 (deviation 1): the retry starts its stall before the first try, and an upload end while the commit thread waits for a slot lets that thread upload into the held disk (R3-B2). The rel03 tests of this plan use `rel03_mount(Some(SHORT_SLOT_STALL))` (slot stall 2 s, stall limit 7 s); the store is free in the pause of the retry (`free_at_first_retry`), at the end of the slot wait (`free_at_count(.., slot_wait)`), or at the give-up (`free_at_give_up`).
2. **[Rule 1 - rig] The time bound of the give-up test is one try, not one pause.** A try that runs at the stall limit ends at its own engine stall (2 s), so the give-up comes at most `SHORT_SLOT_STALL + STEP` after the limit (seen: 9 s of the clock for 7 s). The plan's "within one PAUSE_MAX" assumes tries that take no time.
3. **[Rule 1 - rig] The rigs of the give-up test and of the busy-cell test changed after their first red run** so that M36 and M28 are not equivalent (see the mutation table). Both were run red again at the Task 1 code with the new rigs (`# task 2, rig revision` in the red log).
4. **[Rule 2] Extra tests and mutations:** `rel03_with_no_write_log_a_final_commit_that_gives_up_is_not_busy` (the no-log give-up, a branch with no test in the plan), `rel03_a_success_after_a_busy_try_gives_the_lease_back_when_the_close_gives_up` (M47 killing form), the `heed_shutdown` unit test and the two `X-heed-shutdown-*` mutations (the gap of 71-08).
5. **Files not in `files_modified`:** `handlers.rs` (the `heed_shutdown` unit test), `mount.rs` (the shared const `FINAL_COMMIT_FAILED`; same text). `temp_branch_tests.rs` did not change.
6. **The #850 `store_busy_tests` rig changed** (see "The #850 destroy tests"). The rig of #868 (`slow_mount_full`, `rig()`) did not change.
7. **The SC6 run tests have a real-time bound of 60 s** (`run_bounded`, `// real time: watchdog`), so a hang of the final stage is a clean `FAILED` with what the clock waits for, not an abort of the process by the stall watchdog of the run (its limit is 120 s in these tests).
8. **The SC6 backend holds only the pack writes of the helper threads** (named `sc6 helper`), so the commit thread never waits inside a held write (the busy-store rig rule). The "busy then free" test frees the store 4 s (virtual) after the start of the final stage, after the first busy try; it does not end one held write in the middle of the first try (the R3-B2 reason of deviation 1).
9. **Branch:** the commits are on `gsd/phase-71-busy-store` (owner rule), not on an `agent-*` branch.
10. **[Rule 1 - bug, a flake fixed the same day] The clock driver of the plan raced.** `advance_until(STEP, BOUND, || committer.is_finished())` moved the clock to its bound in the real time between the end of the track of the commit thread and the exit of that thread: after the last commit pass, nothing holds the clock, so each step is instant. Under load the whole `stress_harness` binary failed in 6 and 9 of 120 runs (also `short_one_file` and `model_detects_planted_bug`, which make no busy store); the diagnostic text showed `3 passes ended; loops: []` at the bound. This is the race class of the owner rules (the test moves the clock before an effect that it waits for is visible). The fix (`349c534c`): the commit thread sets `loop_done` after `commit_loop` returns and before its track ends; the driver stops at that flag (or at a commit thread that panicked). `is_finished()` stays in the condition for the panic case. 240 runs on the fix: 0 failures. The first suite job (`b1c62a4f`) had passed with the racy form; it was run again on the fix.

## Known edges (no test, by reading)

- With no usable log, a finalize that failed for a reason that is not busy leaves its cell dirty. If the commit of that try is then busy, the next try (and the give-up try) runs the finalize of that cell again. It can wait one more slot stall, and it prints its line again. No byte is lost by it.
- No test asserts `final_failure_is_busy()` and the busy reason after a busy finalize gives up (the usable-log branch of a finalize). The commit path has the asserts; the line that sets the kind is shared by both (M37 covers it). The finalize give-up text is asserted for its #850 words (`store_busy_tests::a_busy_finalize_at_destroy_makes_no_final_commit`, the e2e tests). A follow-up for Plan 71-12 (the typed busy outcome of the stop).
- Coverage of the new code of `filesystem.rs` is not measured here (Plan 71-14). Two arms of the `match` in `final_unit` cannot run (`Done(Err)` with `busy_by_result`, `GaveUp` with `Ok`).
- A program that embeds SliceFS and calls `shutdown()` on a busy store now waits while the store makes progress, up to the stall limit with no progress, where it failed at the first busy result before. This is D-17; the release note (Plan 71-13) can say it.

## Flakes and issues

- One flake, in the new code of this plan, found by a loop of the `stress_harness` binary and fixed the same day (deviation 10, `349c534c`; 240 runs on the fix with 0 failures). It was never on develop, so no issue.
- No other flake in the SC7 loop (120 runs at load 166/133), the harness loops, the suite jobs, or the foreground runs. #864, #865, #866 and #867 did not show. No new issue.
- The red-run and mutation-run findings above were rig faults of new tests (equivalent mutations), fixed before the mutations were logged as red.

## Owner questions

None that block. Open, not mine: a typed busy field in `StopReport` (Plan 71-12). The reversible choices of this plan: the busy reason first in the text, exit 1 for a no-log give-up, the shared const.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `29e90ed9` | feat(71-09): the final commit at unmount retries while the store makes progress (D-14, D-17) |
| 2 | `96493e7e` | feat(71-09): a busy finalize and a busy close retry with the final unit; a give-up record is busy |
| 2 | `77dca1ac` | test(71-09): the give-up test frees the store at the give-up, so a commit after it would move the head (M36) |
| 2 | `7d7db4ec` | test(71-09): the busy-cell test frees the store at the end of the slot wait, so a commit in the same try would be made (M28) |
| 2 | `2d69c969` | test(71-09): mutations M16, M28, M36, M37, M38, M47 and two heed_shutdown mutations, all red |
| 2 | `6cf9c368` | docs(71-09): the SC7 module loop after Task 2 (120 runs, 0 failures) |
| 3 | `f7638a04` | test(71-09): SC6, the final stage of the harness moves the manual clock and its commit retry takes busy from the type (D-21) |
| 3 | `b1c62a4f` | test(71-09): mutations M21 and M39, red |
| 3 | `58650906` | docs(71-09): the suite log and the summary (first suite job) |
| 3 | `349c534c` | fix(71-09): the clock driver of the harness final stage ends at a flag that the commit loop sets under its track |
| 3 | `965a3e53` | test(71-09): mutations X-busy-kind-no-log, M21 on the new driver, X-driver-end (loop), and the harness loops (240 runs, 0 failures) |
| 3 | (this commit) | docs(71-09): the second suite log and the summary after the driver fix |

ROADMAP, STATE and REQUIREMENTS were not changed (orchestrator instruction).

## Self-Check: PASSED

- Files: `71-09-red-final.log`, `71-09-mutations.log`, `71-09-suites.log`, `71-09-SUMMARY.md` exist.
- Commits `29e90ed9`, `96493e7e`, `77dca1ac`, `7d7db4ec`, `2d69c969`, `6cf9c368`, `f7638a04`, `b1c62a4f`, `58650906`, `349c534c`, `965a3e53` are ancestors of HEAD.
- Verify commands: the tracer is `FAILED` in the red log; the three Task 2 names are `FAILED` (3 distinct); `RESULT M16/M28/M36/M37/M38/M47: red` (6 distinct); `RESULT M21/M39: red` (2 distinct); `RESULT X-heed-shutdown-site/X-heed-shutdown-retry/X-busy-kind-no-log/X-driver-end: red`; the SC7 check passes; the suite check passes; the D-28 merge is an ancestor; the gates pass.
- Acceptance: `fn final_failure_is_busy` 1; `pub fn final_failure(&self) -> Option<String>` 1; `heed_stop: false` in `filesystem.rs` 1; `decides how it waits` 0; `fn rel03_the_final_` 3; the two close tests 1 each; `is_finished()` 1; `fn sc6_` 5 (3 tests and 2 helpers); `retry_busy(&self.fs, "commit"` 0; `busy_by_result: true` 1; `manual_clock.rs` unchanged against the base.
- No home, temp or e-mail text in the phase files of this plan.
