---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 06
subsystem: slicefs (release, retry park)
tags: [rel-01, sc1, release-park, endless-item, hand-back, mutation]
status: complete

requires:
  - phase: 71-05
    provides: release_detach / finalize_released, the SC5 gate wait of a release
  - phase: 71-04
    provides: MetaError::Busy (manifest_err sets the busy mark for it)
provides:
  - "Parked::endless(&self) -> bool (default false): an item with no time end; the stall counts busy_limit once per period and the item goes on; a stop or a park close gives one last attempt"
  - "Patience::restart (one progress_at snapshot, #853) and Patience::limit"
  - "fuse_callbacks::release_request_parked(fs: &Arc<SliceFsFilesystem>, park, ino, fh) and ReleaseItem (weight 0, endless, flag detached)"
  - "The FUSE release callback uses the park of the mount; the one-try release_request is gone"
affects: [71-07, 71-09, 71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "An end-to-end busy release: start the upload script only after the request replied, so no thread under test uploads into the held disk"
    - "Rounds of 50 s with slow_round (a round waits for a busy attempt first, up to about 1.2 s), then no progress for 1.5 stall limits: one exact stall period"
    - "Under loom an endless item that ended busy waits for the close (WAITS_FOR_CLOSE): a lost close is a deadlock report"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-06-red-park.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-06-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-06-suites.log
  modified:
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs/src/pool.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/reply_after_locks.rs

key-decisions:
  - "The stall periods of a parked release count from the park, not from before the first attempt: a gate wait that ended at the stall already counted gate_deadline for that period"
  - "On a follow mount the first attempt of a release runs the one-try handle_release (it frees the view of the handle); the detach and the finalize are for a write cell only"
  - "A parked attempt that fails for a reason that is not a busy store ends the item with one line (the reply was Ok already); the dirty cell stays (WR-04)"
  - "Under loom an endless item waits for the close after a busy attempt (a model has no time, so its pause has no end)"

requirements-completed: []

duration: 190min
completed: 2026-12-28

actuals:
  tokens: 18831  # chars/4 of the crate diff against the plan start (75327 bytes)
  tasks: 3
  commits: 7  # measured from the ledger before the summary commit (git rev-list --count)
plan_head_before: ce9f2127362a0b7e27300aa1791df951a90ccdd3
plan_head_after: 9b481161ca4b95bdb1862383474884f0b4ee1abc
---

# Phase 71 Plan 06: A busy release parks its work and replies at once Summary

**A release on a busy store frees its handle once, replies `Ok` at once, and parks the rest of its work as an endless item (weight 0, no deadline, no end at the stall). The item finishes the finalize later, in the FIFO of its inode, and a new mount reads every byte back. The first attempt and each parked attempt hand back at `SLOT_YIELD`, like write, flush and fsync.**

## What changed

- `retry.rs`:
  - `Parked::endless` (default `false`), cached in `Item::endless`.
  - `retry_loop`: for an endless head, `Stalled` before or after an attempt does not end it. `stay_parked` adds 1 to `busy_limit`, prints `release of ino=<n>: the store made no progress for <limit> s; the release stays parked and goes on`, and calls `Patience::restart`. After a busy attempt at a park close, an endless head ends with `give_up` and no count. A stop ends it in the common arm, as any item (one last attempt, no count). `Deadline` keeps the old rule. Items that are not endless did not change.
  - `pick`: a closed park makes an endless head due at once. Under loom an endless head that ended busy has the due time `WAITS_FOR_CLOSE` and waits for the close.
  - The module text: the callers with a park are write, flush, fsync and release; the rule of the endless release item; a close makes it due. The doc of `Parked::give_up`.
- `request.rs`: `Patience::restart` takes one `progress_at` snapshot of the count and the clock, sets the count, starts a new epoch and observes it at `now`. `Patience::limit` and the field `limit`.
- `fuse_callbacks.rs`:
  - `release_request_parked(fs, park, ino, fh)`. The time of the request is `oplog::frozen_now()` or else `system_now()`. If the inode has parked items, a `ReleaseItem` with `detached` false goes behind them (`park_behind`) and the reply is `Ok`. Else the first attempt runs on the request thread. A busy result counts one `store_busy_retries`, prints one line, parks the item with `detached` as it is, and replies `Ok`. Another result is the reply (EIO for a finalize that failed for another reason).
  - `release_attempt`: `clear_store_busy`, `HandBack::enter(slot_yield)`, `oplog::Clock::freeze_at(time)`, `without_deadline(serve(..))`. A flag that the closure of `serve` sets tells a gate wait that ended (busy, nothing detached) from a handler result (P9). Busy is `!ran`, or EIO with the busy mark.
  - `release_step`: if `detached` is false, set it; on a follow mount run `handle_release`; else `release_detach(fh)` (a read handle or no handle: `Ok`). Then `finalize_released(ino, Some(time))` and `log_write_out(lsn)`.
  - `ReleaseItem`: weight 0, endless. A busy attempt counts one `store_busy_retries`. `give_up` prints one line with the inode and leaves the dirty cell (and the handle, if not detached) for destroy.
  - The FUSE `release` callback calls `release_request_parked` with the park of the mount. The one-try `release_request` is removed. The doc of `releasedir_request` names the new function.
- `pool.rs`: the doc of `SUBMIT_WAIT`. A release job ends at its hand-back (70.2 s); 120.2 s is the bound of a truncate only. The value (200 s) did not change.
- `filesystem.rs`: one doc line of `gate_shared_bounded` names `release_request_parked`.
- `reply_after_locks.rs`: a request helper can have the suffix `_request_parked` (see Deviations).

## Tests

| Test | Level | State at the Task 1 commit |
|------|-------|-----------------------------|
| `patient_wait_tests::rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` | e2e (slow mount, read back after a new mount) | red at the plan start (EIO after 60 s) |
| `retry::tests::an_endless_item_survives_the_stall_and_counts_busy_limit_once_per_period` | unit (Fake, manual clock) | guard (M3) |
| `retry::tests::an_endless_item_gets_one_last_attempt_at_a_stop` | unit | guard (the stop rule of the item) |
| `retry::tests::a_park_close_makes_an_endless_item_due_and_ends_it` | unit | guard (M5) |
| `retry::loom_tests::loom_close_ends_an_endless_item` | loom model | passes (`MODEL crate=slicefs passed=13`) |
| `request::tests::patience_restart_reads_the_count_and_the_clock_as_one_snapshot` | unit (BumpClock) | guard (M45) |
| `patient_wait_tests::rel01_two_releases_of_one_inode_finish_in_order` | e2e | guard (M33); red on the one-try body |
| `patient_wait_tests::rel01_a_release_then_a_new_open_and_write_of_the_same_file` | e2e | guard (M34); red on the one-try body |
| `patient_wait_tests::rel01_a_parked_release_after_a_gate_wait_give_up_detaches_once_when_it_gets_the_gate` | e2e | guard (M29); red on the one-try body |
| `patient_wait_tests::e2e_eng03_a_release_on_a_mount_hands_back_parks_and_reads_back` | e2e (Phase 70 test, rewritten) | red on the one-try body (replied after 59 s) |
| `patient_wait_tests::rel01_a_release_on_a_follow_mount_frees_the_slot_of_its_view` | e2e (follow mount) | guard (passes on the one-try body too; X-follow) |
| `patient_wait_tests::rel01_a_parked_release_that_ends_at_a_stop_leaves_its_dirty_cell_for_the_unmount` | e2e (after the review) | guard (X-wr04) |
| `patient_wait_tests::sc5_a_release_whose_gate_wait_gave_up_keeps_its_handle_and_loses_no_byte` | e2e (moved, see below) | guard (X-gate) |

- The Task 2 tests pass at the Task 1 commit, because Task 1 made the whole behaviour. Each one is a guard with a mutation in Task 3. To show that the end-to-end tests see the behaviour, `71-06-red-park.log` also has a run with the body of `release_request_parked` put back to the one-try release (a temporary edit, reverted): four of the five end-to-end tests are red there.
- Moved to the new entry point (Task 1):
  - `sc5_a_release_whose_gate_wait_gave_up_keeps_its_handle_and_loses_no_byte`: the reply assert changed from `EIO` at the limit to `Ok` at the limit with one parked item. The asserts on the handle in the table, `write_handles` 1 and the open count stay (now with `park.len() == 1`). Then the mount stops with the gate still held (the stop flag, then the park close, as `destroy` does): the last attempt meets the held gate and ends, and the same asserts hold with an empty park. Destroy stores the bytes, and the read-back after a new mount stays. (A first form after Task 1 let the item get the gate and store the bytes; the review found that this lost the 71-05 meaning, and `rel01_a_parked_release_after_a_gate_wait_...` already covers that path.)
  - `fuse_callbacks::tests::a_release_after_a_passed_deadline_still_frees_its_handle`: through `release_request_parked` with a park; new assert: nothing is parked.
- Phase 70 texts: `e2e_eng03_a_release_on_a_mount_gets_no_hand_back_and_waits_while_uploads_end` is rewritten (not deleted) into `e2e_eng03_a_release_on_a_mount_hands_back_parks_and_reads_back`: the hand-back at 10 s, one put hands back, the release parks and replies `Ok`, the item finishes after the upload end at 59 s, and the file reads back. `e2e_eng01_..._release_on_a_mount` and `e2e_eng02_a_release_that_waits_for_a_slot_...` keep their asserts; only the texts that said "a release has no park" now name the one-try `test_release` (D-04).

## Red results (71-06-red-park.log)

| Part | State | Test | Red text |
|------|-------|------|----------|
| Task 1 | plan start + the stub (`release_request_parked` calls the one-try `release_request`) | `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` | "the release gave Error(5) after 60s: on a busy store it must park and reply Ok at once" |
| Task 2 | Task 1 commit | the 9 new and rewritten tests | all pass: guards |
| Task 2 extra | Task 1 code with the one-try body | eng03 rewrite, gate, new writer, order | "replied after 59s", `Ok((false, 60s))`, "the first release: Error(5)" (x2) |

## Mutations (71-06-mutations.log)

All seven ran at `a0007d2c`. `332dc9a5` (the review) changed the busy arm of `retry_loop` next to the second break of M3, so M3 and M5 ran again at `dc0adbfd` (the code of `332dc9a5`): both red again, with the same texts. The other five break code that `332dc9a5` did not change. Each revert was checked with `git diff --quiet -- <file>`.

| Mutation | Break | Killing test | Note |
|----------|-------|--------------|------|
| M3 | an endless item gives up at `Stalled` (before and after an attempt) | `an_endless_item_survives_...` (busy_limit 1, not 3) and `rel01_a_release_on_a_busy_store_...` (the item ended at 312 s, before the disk was free at 340 s) | as planned |
| M4 | the release request waits for its item and replies at its end | `rel01_a_release_on_a_busy_store_...` | red through the virtual limit of the drive of the request (120 s, no reply): the reply is not at once |
| M5 | a close does not make an endless item due | `a_park_close_makes_an_endless_item_due_and_ends_it` | red at its real-time bound (60 s) with its text, as planned |
| M29 | a parked release skips the detach (`detached` set before the attempt) | `rel01_a_parked_release_after_a_gate_wait_...` (handle stays, `write_handles` 2) | as planned |
| M33 | no `park_behind`: the release runs its own first attempt | `rel01_two_releases_of_one_inode_finish_in_order` | red at its first check: the second release hands back (one clock step) and does not go behind the item of its inode. The test also checks that the one `Release` record has the time of the second request |
| M34 | `finalize_released` ignores `write_handles > 0` in its whole finalize path | `rel01_a_release_then_a_new_open_and_write_of_the_same_file` | red earlier than the plan text says: the parked item retires the cell of the new writer, and the next write through the new handle fails with EBADF |
| M45 | `Patience::restart` reads the count and then the clock in two plain reads | `patience_restart_reads_the_count_and_the_clock_as_one_snapshot` | `Wait` where `Stalled` is due at exactly the restart time + the limit, as planned |

No mutation was equivalent. M4, M33 and M34 are red at another assert than the plan text names; the table says where.

Extra mutations (after the review: each guard gets one), at `332dc9a5`:

| Mutation | Break | Killing test |
|----------|-------|--------------|
| X-follow | the first attempt has no follow branch | `rel01_a_release_on_a_follow_mount_frees_the_slot_of_its_view` (slot held 1, want 0) |
| X-stop | a stopped endless head gives up with no last attempt | `an_endless_item_gets_one_last_attempt_at_a_stop` (log `[give_up]`, want `[attempt, give_up]`) |
| X-close | after a busy attempt at a park close an endless head stays parked | `a_park_close_makes_an_endless_item_due_and_ends_it` (real-time bound) |
| X-gate | the detach runs before the gate wait, outside `serve` | `sc5_a_release_whose_gate_wait_gave_up_...` (the handle is gone before the gate wait) |
| X-wr04 | a finalize that failed retires the dirty cell too | `rel01_a_parked_release_that_ends_at_a_stop_...` (the file cannot be read after a new mount: the unwrap in `read_back`; the log filter dropped the message line) |

`rel01_a_parked_release_that_ends_at_a_stop_...` and the end of the sc5 test check the D-28 path (destroy stores a cell that a stopped item left). The product code of that path is the #850 fix, which has its own tests; X-wr04 is the break that these two tests see in the code of this phase.

## Decision (b): a request behind a parked release keeps its own wait

- `retry.rs`: `expire_behind_endless` runs at the start of each pass of `retry_loop`. For each queue whose head is endless, each item behind the head has one check of its `Patience` (a `progress_at` snapshot). At `Stalled` or `Deadline` the item leaves its queue, counts its exit with `count_exit` (the deadline wins a tie, as at the head), frees its bytes, and is given up with no lock held (its reply is EIO). It never runs before the head, so the order per inode holds for the items that run. A stop is not an end there: the head gets its last attempt, then the next item is the head. `next_due` also looks at the time left of each item behind an endless head, so the retry thread wakes at that limit. Items behind a head that is not endless did not change. The module text says the rule.
- Tests (red log under "decision (b)"; the red run had the code of (b) turned off, which is the behaviour of `3844f733`):
  - `retry::tests::an_item_behind_an_endless_head_ends_at_its_own_stall_limit` (unit): red ("did not end by its stall limit"), now `give_up` at exactly 13 s with one `busy_limit`, the head stays parked.
  - `patient_wait_tests::rel01_a_flush_behind_a_parked_release_ends_at_its_stall_limit_with_no_progress` (e2e, the FUSE flush shape: request scope and `retry_or_park`): red (no reply within 120 s of the clock), now EIO at its stall limit (one step), one `request_deadline` for the flush (its deadline and its stall end together, and the deadline wins the tie) and one `busy_limit` for the stall period of the release; the release then finalizes and the file reads back.
  - `patient_wait_tests::rel01_a_flush_behind_a_parked_release_runs_after_it_when_the_store_is_free` (e2e, guard): with progress the flush replies `Ok` after the release retired the cell.
  - `retry::loom_tests::loom_close_ends_an_endless_head_and_then_runs_the_item_behind_it` (loom, `MODEL crate=slicefs passed=14`).
- Mutations: X-behind-full (the code before (b)) red at the asserts of the unit and the e2e test; X-behind-all (every item behind ends at once) red in the unit test (3 s, not 13 s) and the guard (EIO at 2 s); X-behind-wake (no wake in `next_due`) red in the unit test only (13.55 s), the e2e test allows one clock step. X-behind (no expiry, but the wake) is red by a spin of the retry thread at the limit, not at the asserts: the full form is the one that counts. The first run of X-behind also met the 60 s real-time limit at a load of about 300.

## Suites, gates and SC7

- Gates on the final code (`4d23110d`, decision (b); the commits after it change logs only): the same gates passed again, `MODEL crate=slicefs passed=14`. Gates on `332dc9a5`: `scripts/time-inventory.sh --gate` 0, `bash scripts/storage-inventory.sh --gate` 0, `scripts/fault-ledger.sh --strict` 0 (`LEDGER ok rows=22`), `scripts/safety/clippy.sh` ok (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`), `scripts/safety/model.sh` ok (`MODEL crate=chunk-store passed=1`, `MODEL crate=slicefs passed=13`), `cargo test -p slicefs-cli --test reply_after_locks --test no_take_out` 4 + 2 passed. Earlier runs: `model.sh` on the code of `a0007d2c` (13 passed) and clippy at `a0007d2c`; `reply_after_locks` failed once at `a0007d2c` (deviation 1) and passed after the fix.
- T-71-SC: no package added (`Cargo.lock` and `crates/*/Cargo.toml` did not change).
- SC7 loop (`PD/71-sc7-loop.sh 120 6`, in `71-06-mutations.log` under `# loop`; no build while a loop ran):
  - at `3974d6a2`: `SC7 runs=120 failed_runs=1 g839_failures=0 other_failures=3 load=131.27/106.99`. Run 102: three tests failed in the same minute at the 60 s real-time limit of `ManualClock` ("the closure of drive ... has not finished its pass"); one of them is new in this plan (`rel01_a_parked_release_after_a_gate_wait_...`). Issue #862.
  - at `543e144e` (after the review): `SC7 runs=120 failed_runs=10 g839_failures=0 other_failures=25 load=363.58/119.27`. All 25 failures have the same text (no assert failed); they come in two groups at the time of the highest load, and most of the 14 tests are older than this plan (two of them from 71-05 fail in the drive of the unmount at clock time 0 s). The data is in a comment on #862.
  - at `5a4c579e` (after decision (b)): `SC7 runs=120 failed_runs=1 g839_failures=0 other_failures=1 load=69.47/107.06`. The one failure is a Phase 70 test (`e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back`) at the same 60 s real-time limit.
  - The SC7 check of the plan passes (each of the three loops has 120 runs and `g839_failures=0`).
  - Baseline: the two loops of Plan 71-05 had `other_failures=0` at loads of 218 and 94. So the load alone does not explain the failures. This plan adds six `rel01_` tests and one rewritten `e2e_eng03_` test on the slow-mount rig, so each process has more slow-mount tests at the same time, and the plan can have raised the rate. I made no A/B run. The next step (in #862): the same loop with `SC7_SKIP=rel01_a_` at about the same load, and a stack sample at the first watchdog failure.
- Suite job (`PD/71-suites.sh PD/71-06-suites.log 60 "-p slicefs --lib"`): the saved log is at `5a4c579e` (the final code, with decision (b)): 886 passed, 0 failed, 6 ignored, `SUITES runs=1 failed=0`; the suite check of the plan passes. Runs before it: at `3974d6a2` 882 passed; at `543e144e` two runs failed only in `report::tests::the_helper_probe_has_the_order_of_fuser_and_a_time_limit` (#863) and one passed (883); at `5a4c579e` one run failed only in `e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file` (a PR #850 test: "0 slot waits in 11s", load 110 to 390; 3 of 3 passed alone; #864).

## Task commits

1. Task 1 (tracer): `2a4d8f1e` feat: a busy release parks its work and replies at once.
2. Task 2: `e1cb1bff` test: park unit tests, a loom model of the close, rel01 order, new-writer, gate and follow tests.
3. Task 3: `a0007d2c` docs: a release has a park and hands back; SUBMIT_WAIT bounds. `3974d6a2` test: mutations; reply_after_locks knows `release_request_parked`.
4. Review fix: `332dc9a5` test: a parked release that ends at a stop leaves its cell (and its handle) for destroy. `543e144e` test: the first SC7 loop and the guard mutations. `9b481161` test: the second SC7 loop and the suite log. `dc0adbfd`, `3844f733` docs: the summary.
5. Decision (b) of the orchestrator: `4d23110d` fix: a request behind a parked release keeps its own wait. `5a4c579e` test: the mutations of (b). The next commit: the third loop, the suite log and this summary.

## Deviations from Plan

### Auto-fixed issues

**1. [Rule 3 - Blocking] `reply_after_locks` did not know the name `release_request_parked`**
- Found during: the Task 3 gates.
- Issue: `every_request_callback_uses_serve` accepts a callback that calls a helper with the suffix `_job` or `_request`. The plan gives the name `release_request_parked`, so the check failed for `release`.
- Fix: the check also accepts the suffix `_request_parked`. The rule (the helper must reach `serve`) did not change.
- Files: `crates/slicefs-cli/tests/reply_after_locks.rs`. Commit `3974d6a2`.

**2. [Rule 1 - Bug] A follow mount would skip the release of its view**
- Found during: Task 1 (read of `release_logged`).
- Issue: `release_logged` handles a follow mount first (the view of the handle and its decoded-chunk slot). The detach and the finalize of the plan skip that branch.
- Fix: on a follow mount the first attempt runs the one-try `handle_release` in `serve`. Test `rel01_a_release_on_a_follow_mount_frees_the_slot_of_its_view`.
- Files: `fuse_callbacks.rs`, `patient_wait_tests.rs`. Commits `2a4d8f1e`, `e1cb1bff`. Mutation X-follow.

**3. [Rule 2 - Missing test] No test ended a real `ReleaseItem` at a stop**
- Found during: the review after Task 3.
- Issue: in each end-to-end test the park was empty before `close_and_drain`, so `ReleaseItem::give_up` never ran, and the moved sc5 test no longer showed that destroy stores the bytes of a cell that a stopped item left.
- Fix: the sc5 test ends with the stop and the park close with the gate held again; the new test `rel01_a_parked_release_that_ends_at_a_stop_leaves_its_dirty_cell_for_the_unmount` covers the detached case. Both set the stop flag first, as `destroy` does. Mutations X-gate and X-wr04.
- The `Stopped` half of the close branch in the busy arm was the same rule as the common arm (`count_exit` counts nothing for a stop), so it is gone; X-stop now breaks the stop rule before the attempt.
- Files: `retry.rs`, `patient_wait_tests.rs`. Commit `332dc9a5`.

### Other deviations

- `release_request_parked` takes `fs: &Arc<SliceFsFilesystem>` (the plan text: `&SliceFsFilesystem`): the item owns an `Arc` of the file system, as `retry_or_park` does.
- The stall periods of the item count from the park, not from before the first attempt. A gate wait that ends at the stall limit counts `gate_deadline` for that period; with the plan text the item would count `busy_limit` for the same period at its first check.
- The tracer test uses rounds of 50 s, not 59 s. A round of `slow_round` first waits for a busy attempt of the item (up to the pause and the hand-back, about 1.2 s), so a 59 s round can come more than one stall limit after the last change that the item saw, and the count of the stalls would not be exact. After the five rounds the script has no progress for 1.5 stall limits, so the item meets exactly one stall period (`busy_limit` +1) and goes on. That also makes M3 red in the end-to-end test.
- A parked attempt that fails for another reason than a busy store ends the item with one line. The reply was `Ok` already; the dirty cell stays in the map (WR-04).
- Busy classification: the finalize gives only an errno. I traced the finalize path: `manifest_err` sets the busy mark for `MetaError::Busy`, `note_store_busy` sets it for a busy store error, and `set_manifest_digest` always gives `Ok`. The kept put errors of the orchestrator note are on the commit paths (`begin_put_sync`), not on `finalize_released`. So the release keys on the busy mark (and on the flag of `serve`).
- Loom: under loom an endless item that ended busy waits for the close (`WAITS_FOR_CLOSE`), because a model has no time. Without this the retry thread would spin on an always-busy item.
- Files outside `files_modified`: `filesystem.rs` (one doc line), `reply_after_locks.rs` (deviation 1).
- `docs/design/request-handling.md` did not change: Plan 71-13 (D-25) owns that page. No docs page changed, so `scripts/docs-check.py` had nothing to check.

## The A/B of #862 (orchestrator request)

- Binaries of the slicefs lib tests at `4d23110d` (head, 72 tests in `patient_wait_tests`) and at `ce9f2127` (the start of the plan, 64 tests), 60 runs of the module each, interleaved, 6 at once, 600 s cap for each run, load 30 to 80: head 1 failed run (1 test: `rel01_a_flush_behind_a_parked_release_runs_after_it_when_the_store_is_free`, at the 60 s real-time limit, in the drive of the unmount), base 0. This does not show that the plan raised the rate; at this load the rate is too low to compare with a few hundred runs.
- Stack samples of six module processes (3 s each, load 55 to 78): the test threads are mostly in real-disk calls: `rename` and `F_FULLFSYNC` in `storage::journal::install_with_note` (the open of the branch log at each mount start, and `drop_before` at a commit), `rename` in `slicefs::ctl::write_mount_record_as`, `unlinkat` in the drop of `TempDir`, `pwrite` of the journal, and `SharedDir` writes of stores that are still on the disk. This is the cause class of #842, now for the write log, the ctl folder and the temporary folders of the slow-mount rig; each slow-mount test adds this I/O, and the plan added eight such tests.
- Not cured here. The cure is a rig change outside this plan: a `LogHome` in RAM for the branch log of the slow-mount rig (`storage_engine::conformance` has a `MemHome`), `FileSync::Skip` where a test needs no durability, and the ctl folder and the other stores in RAM. The numbers and the samples are in #862.

## Flakes and issues

- #862 (opened): the `patient_wait_tests` failures at the 60 s real-time limit of `ManualClock` under load (loop 1: 3 failures, loop 2: 25 failures with the data in a comment). The cause is not known. Nearly each failure is just after the disk of the test is free again or at the unmount, where the closure stores data and writes the write log on the real disk; there is no stack sample. Related: #842.
- #863 (opened): `report::tests::the_helper_probe_has_the_order_of_fuser_and_a_time_limit` failed in 2 of 4 runs of the suite runner (both at `543e144e`, load 180 to 400) and passed in 5 of 5 plain runs. The probe of a fake helper (a shell script that runs `echo`) gave no version. A timeout at the 20 s real-time limit is an inference: a reader thread that did not start, or output with no version, gives the same result. The plan does not change `report.rs`.
- #864 (opened): `e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file` (PR #850) counted no slot wait once in a suite job at a load of up to 390; it passed 3 of 3 alone. The plan does not change the destroy rig.
- The third loop (after decision (b)) had one failure of the #862 class in a Phase 70 test.
- No assert of a test of this plan failed in the loops or the suite jobs.

## Owner and planner notes

- **Owner question, answered by the orchestrator: option (b), done.** A request that queues behind a parked release waited with no end while the store made no progress (`retry_loop` checked only the head, and the release does not end at the stall). D-01 asks that every request wait ends at its stall limit. Now each item behind an endless head keeps its own `Patience` (see "Decision (b)" below).
- M4, M33 and M34 are red at other asserts than the plan text says (see Mutations). M34 shows a worse symptom than "write_handles is wrong": the new writer loses its cell, and its next write fails with EBADF.
- Gaps (no test): no test sends a read handle through `release_request_parked` on a normal mount (the most frequent path in production; the follow test and the gate test use write handles or a follow mount). The `Error` arm of `ReleaseItem::attempt` (a parked attempt that fails for another reason than a busy store) has no test and no mutation; the `take_over_branch` rig of `eng02` could drive it, and would also show whether a parked release ends after a lease loss or stays parked until the unmount.
- `docs/design/request-handling.md` still says that release and releasedir have no deadline and lists the hand-back callers of Phase 70. Plan 71-13 must add release to the callers with a park.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path or file access. The parked release is in the threat register (T-71-11, T-71-12).

## Self-Check: PASSED

- The 5 crate files of the plan and the 3 logs exist. The 7 plan commits (`2a4d8f1e` to `9b481161`) are ancestors of HEAD.
- The verify commands of the plan: the red grep of Task 1 (1), the 7 `RESULT M(3|4|5|29|33|34|45): red` lines, `SUBMIT_WAIT` still 200 s, the SC7 check (both loops), the suite check of `71-06-suites.log`, `reply_after_locks` and `no_take_out`, the script gates, clippy and `model.sh`.
- Acceptance greps: `fn endless` 1, `ReleaseItem` 5 in `fuse_callbacks.rs`, `pub(crate) fn restart` 1, `fn release_request_parked` 1, the old eng03 name 0 and the new one 1, `fn loom_close_ends_an_endless_item` 1, the three unit tests 3, the old texts in `retry.rs` and `pool.rs` 0.
- T-71-SC: `Cargo.lock` and `crates/*/Cargo.toml` did not change against the phase base.
- No home, temporary-folder path or e-mail address in the logs or this summary.
