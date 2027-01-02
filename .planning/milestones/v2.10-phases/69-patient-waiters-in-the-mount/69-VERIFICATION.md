---
phase: 69-patient-waiters-in-the-mount
verified: 2026-12-25T23:35:09Z
status: passed
score: 10/10 must-haves verified
covered_files:
  - .planning/debug/resolved/839-gate-wait-clock-stops.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-01-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-01-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-02-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-02-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-03-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-03-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-04-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-04-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-05-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-05-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-06-PLAN.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-06-SUMMARY.md
  - .planning/phases/69-patient-waiters-in-the-mount/69-839-gates.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-839-mutations.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-839-red.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-839-timings.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-GAP-E2E-gates.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-GAP-E2E-mutations.log
  - crates/chunk-store/src/sync.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/patient_waits.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/follow.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/mount_target.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/rehash.rs
  - crates/slicefs/src/request.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/roots.rs
  - crates/storage-engine/src/busy.rs
  - crates/storage-engine/src/manual_clock.rs
  - docs/design/request-handling.md
  - docs/user/commands.md
  - docs/user/config.md
  - docs/user/limits.md
  - scripts/storage-inventory.sh
covered_digest: "v4:sha256:9d7af03aacd2da3d37cc3818404e6ffdaf4b0d52990be00af37562994ec7de0e"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: passed
  previous_score: 10/10
  reason: "the #839 fix (GateWake, commit through gate_exclusive, ManualClock::stops, g839 tests, loom M3c) and a storage-inventory rule changed covered files after the last run"
  gaps_closed: []
  gaps_remaining: []
  regressions: []
deferred:
  - truth: "Production commit (commit_timer, ctl root commit, the commit after replay, the final commit at unmount) uses retry_busy (ROADMAP SC3, WAIT-03)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC3: '`root commit`, the commit after replay and the final commit at unmount try again on a busy store ... with no progress the caller gets the typed busy error'. 69-CONTEXT Planning decision 1 (WAIT-03 partial by decision)."
  - truth: "Replay Write and Release records use retry_busy (ROADMAP SC3, WAIT-03); only replay Flush uses it now (oplog.rs through handle_flush)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC2: 'Replay at mount waits on a busy store and does not stop.' REQUIREMENTS.md: 'REL-02 and REL-03 (Phase 71) use it for the new replay and commit cases.'"
  - truth: "Planned exception to SC2/SC4 (69-03-PLAN truth 6): release and releasedir run with no deadline and wait for the commit gate as a plain hold (gate_shared_bounded -> hold_shared_until(.., None) -> hold_shared), with no stall limit and no read of the stop flag. Unchanged by #839."
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC5: 'The gate wait of `release` and `releasedir` has the stall limit and ends at the stop flag, like the other gate waits of Phase 69 (carried from the Phase 69 review).'"
  - truth: "A behaviour test that a busy replay in recover_pending waits with the configured mount.stall_limit (not only that the limit reaches the recovery fs)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC2 (replay on a busy store); 69-REVIEW-FIX.md 'Left open: WR-05, recovery path ... fits Phase 71'."
---

# Phase 69: Patient waiters in the mount Verification Report

**Phase Goal:** A writer that waits for another writer, a request with its deadline, a commit that waits for the gate and a parked item that waits for queue space wait while the store makes progress, and end with an error only after the stall limit with no progress. This phase comes before the engine change, so a longer engine wait cannot give a false EIO to a waiter of a live holder.
**Verified:** 2026-12-25T23:35:09Z (HEAD `35fde912`, branch `gsd/phase-69-close` = develop after PR #840)
**Status:** passed
**Re-verification:** Yes. The last report (passed, 10/10, HEAD `169fa951`) was stale: the #839 fix changed the commit-gate wait after it ran. This run checks every truth again at `35fde912`, with most care on the gate wait (WAIT-02, SC2, SC4).

The phase goal still holds with the #839 change. The gate wait keeps all Phase 69 rules, and it now sleeps until an event instead of a 1-10 ms poll.

## What #839 changed (`169fa951..35fde912`)

- `crates/slicefs/src/filesystem.rs`: new `GateWake` (a count of ended exclusive holds plus a condvar). `GateEnd` in `GateHold::Exclusive` drops after the write guard, so the gate is free before `GateWake::end()` wakes the waiters. `hold_shared_until` reads `wake.ends()` **before** each `try_shared` ask, so an end after a failed ask always changes the count (no lost wake). The turn of `gate_shared_bounded` calls `GateWake::wait(seen, clock, p.left(), cancel = p.stopped() || p.changed(NO_PART), track)` instead of `pause_watch` with a 1-10 ms pause. `exclusive_wait()` is removed (its only user was the inline commit).
- `crates/slicefs/src/commit_timer.rs`: `commit` takes the gate through `fs.gate_exclusive()` (it used inline `gate.write()`), so the production commit wakes the gate waiters too. A `debug_assert!` checks that the passed gate is the gate of `fs`.
- `crates/storage-engine/src/manual_clock.rs`: `ManualClock::stops()` (a test-only count of the stops of `advance`).
- `crates/slicefs/src/patient_wait_tests.rs`: 5 new `g839_*` tests. `i02_the_gate_wait_waits_while_real_uploads_end` now checks the exact release time (130 s).
- Loom model M3c `loom_gate_bounded_read_wakes_at_the_end_of_an_exclusive_hold` (filesystem.rs).
- `scripts/storage-inventory.sh`: one rule for `try_shared@TryLockError` (not-storage).
- `docs/design/request-handling.md`: the gate wait sleeps until an event.
- `crates/slicefs/src/request.rs` (`Patience`, `Verdict`, `Deadline`) and `crates/slicefs/src/fuse_callbacks.rs` (`without_deadline` for release/releasedir) are **not** in the diff.

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 / WAIT-01: on a manual clock, a step waiter of a holder whose upload takes 40 s gets no EIO and finishes after the upload; with no progress it gets EIO at the stall limit; `STEP_WAIT_MAX` is gone; the test was red before | ✓ VERIFIED | `CellGuard::wait_step` is not changed by #839. Run by this verifier at `35fde912`: `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s`, `w01_a_step_waiter_gets_eio_at_the_stall_limit_with_no_progress`, `w01_..._five_rounds`, `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back`, `filesystem::tests::wait_step_ends_at_the_stall_limit_and_counts_step_wait`, and integration `patient_waits` (3 passed). `grep -rn STEP_WAIT_MAX crates docs/user docs/design`: 0. Red on base: `69-01-red-wait01.log`. |
| 2 | SC2 / WAIT-02: request deadline, commit-gate wait and parked-queue space wait: with an upload end every 59 s for several rounds, no EIO; with no progress each ends at the stall limit; tests red before | ✓ VERIFIED | **Gate wait after #839** (`gate_shared_bounded`, filesystem.rs:2492): each turn still runs `p.check(NO_PART)` first; any verdict other than `Wait` gives up. On `None`, `verdict != Stopped` counts `gate_deadline` (so `Stalled` and `Deadline` count it, `Stopped` counts nothing), then `Err(EIO)`. The deadline wins a tie because `Patience::check` tests `Deadline` before `Stalled` (request.rs, not changed; `request::tests::patience_deadline_wins_a_tie_with_the_stall` passes). Store progress ends the sleep (cancel `p.changed(NO_PART)`). The next turn's `check` then sees the change: epoch +1, `pool::tick()`, deadline `extend`. The end of an exclusive hold ends the sleep (`ends != seen`). Run by this verifier: `w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last` (EIO in [last+60 s, last+61 s], `BusySnapshot` delta = exactly one `gate_deadline`), `i02_the_gate_wait_waits_while_real_uploads_end` (Ok at exactly 130 s), `g839_the_gate_wait_costs_a_few_clock_stops_for_each_event` (≤ 4 stops per event, EIO, one `gate_deadline`), `g839_the_end_of_an_exclusive_hold_wakes_the_gate_wait_with_no_clock_move` (counters unchanged), `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move`, `g839_store_progress_wakes_the_gate_wait_with_no_clock_move`, `g839_the_end_of_an_exclusive_hold_tells_the_clock_that_its_waiter_runs`, `filesystem::tests::the_gate_wait_ends_at_the_request_deadline`, `e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back`. **Request deadline and park space wait** are not changed by #839: `w02_a_step_waiter_in_a_request_waits_through_five_rounds`, `w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline`, `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`, `w02_a_parked_write_waits_through_five_rounds_of_store_progress`, the `i02_*` and `e2e_*` tests and `retry::tests` all pass. Red on base: `69-01-red-rounds.log`, `69-03-red-integration.log`, `69-05-red-integration.log`, `69-REVIEW-FIX-red-cr01.log`. #839 red: `69-839-red.log` (4 `g839` tests FAILED at `789c0803`, 35514 stops for 6 events). |
| 3 | SC3 / WAIT-03 (in-scope part, Planning decision 1): one blocking busy-retry on `Stall` that waits while uploads end, gives the typed busy error at the stall limit and ticks the pool watchdog on each progress step; replay (Flush), the harness write and commit use it | ✓ VERIFIED (partial scope by decision) | `retry_busy` (handlers.rs) is not changed by #839. Run by this verifier: `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress`, `w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog`, `wr01_a_step_waiter_ticks_the_pool_at_each_round_of_store_progress`, `handlers::tests::retry_busy_*`, `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back`, integration `store_busy_tests` (11 passed, including `a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end`). Pool tick on progress for the gate wait: the same `Patience::check` -> `pool::tick()` path as before, reached on the turn after a progress wake. The production commit and replay Write/Release are deferred to Phase 71. |
| 4 | SC4 / STALL-04: the stop flag ends each of these waits at once, on a manual clock with no clock advance | ✓ VERIFIED | Gate wait after #839: `GateWake::wait` reads `cancel` (`p.stopped()`) under the count lock before each sleep slice and after each wake. On a manual clock a slice is `scope.slice(left)` capped at `WAKE`, with no clock move. Then `check` returns `Stopped` with no count. Run by this verifier: `s04_a_stop_ends_a_gate_wait_at_once`, `s04_a_stop_ends_a_step_wait_at_once`, `s04_a_stop_ends_a_blocking_busy_retry_at_once`, `s04_a_stop_before_a_busy_retry_allows_one_attempt`, `s04_a_stop_ends_a_wait_for_park_space_at_once`, `s04_a_stop_ends_a_parked_item_at_once`, `s04_a_failed_start_sets_the_own_stop_flag`. `request::tests::patience_reads_the_stop_flag_first` passes. Red on base: `69-01-red-stop.log`. On the system clock the gate wait reads the flag at least once each `WAKE` (1 s), as the step wait does (before #839 the gate pause was ≤ 10 ms). `docs/user/config.md:108` says "within one second". |
| 5 | The fixed limits are gone: `STEP_WAIT_MAX`, `REQUEST_MAX`, `STORE_BUSY_RETRY_MAX`, `limit_at` (and the step slice, the 60 s busy window, the fixed gate deadline) | ✓ VERIFIED | `grep -rn` of each name in `crates docs/user docs/design` at `35fde912`: 0 hits each. #839 also removes the 1-10 ms `PAUSE_FIRST`/`PAUSE_MAX` poll of `hold_shared_until`. `time-inventory.sh --gate` (run by this verifier): exit 0; `unclassified=0 fixed-wait=0 busy-wait=0` (prod 54: the new condvar wait of `GateWake::wait` is classified). |
| 6 | `mount.stall_limit` reaches every production file system: mount, write-log recovery (also through rehash and roots), follow view | ✓ VERIFIED | Not changed by #839 (`mount.rs`, `follow.rs`, `app.rs`, `rehash.rs`, `roots.rs` are not in the diff). Run by this verifier: `mount::tests::the_stall_limit_of_the_config_reaches_the_file_system`, `mount::tests::the_stall_limit_comes_from_the_config`, `follow::tests::a_follow_view_gets_the_stall_limit_of_the_config`, `mount::tests::recovery_settings_take_the_stall_limit_of_the_config`, `mount::tests::the_recovery_file_system_gets_the_stall_limit_of_its_settings`, `config::tests::the_stall_limit_is_checked_against_the_pool_bound`. |
| 7 | User and design text say what `mount.stall_limit` does now (no "no wait uses it yet"; no fixed 60 s busy window) | ✓ VERIFIED | `docs/user/config.md:100-108` unchanged and still true (five waits, "within one second" at a stop). `docs/design/request-handling.md:151-169` (new): the gate wait sleeps until an event (end of an exclusive hold, store progress, stop flag, stall limit or deadline); progress and the stop flag are read at least once a second. `grep -nE "10 ms|1-10|pause_watch"` in `request-handling.md`, `config.md`, `limits.md`: 0 hits, so no text of the old gate poll is left. `docs-check.py pages docs/design/request-handling.md` ok in `69-839-gates.log` (recorded, not re-run). |
| 8 | Each changed wait has tests at every level (unit, integration, regression red-first, end to end) (owner rule, CONTEXT [Tests]) | ✓ VERIFIED | All six waits keep their unit, integration, red-first and e2e tests (see the matrix); all ran green in this run. The #839 change to the gate wait adds unit tests (`g839_*` x5), a stronger integration test (`i02` gate: exact 130 s), a red-first log (`69-839-red.log`), a loom model (M3c), and keeps its e2e test (`e2e_a_request_waits_for_the_gate_behind_a_commit_...`). The `ManualClock::stops` change has its own unit test (`manual_clock::tests::stops_counts_each_deadline_on_the_way_and_the_target`, run by this verifier). |
| 9 | Each behaviour change has a mutation check that turns a test red | ✓ VERIFIED (with notes) | Earlier logs: 61 deterministic rows plus M32 (statistical) (69-02..69-05, REVIEW-FIX, GAP-E2E). #839 adds `69-839-mutations.log`: GW1-GW5 and GW7 red (deterministic), GW6 red in 16 of 20 runs (statistical: it is a race of the track mark against the notify, and the fixed code cannot fail it). The log records the GW1/GW3 masking and the fixes for them (168688b0, 7a86d581), and GW7, which passed M3c until fd96e8fa made the reader ask only after the writer holds. All killing tests named there exist and pass in this run (`g839_*`, `w02`/`i02` gate, loom M3c). The old note IN-05 ("the gate pause does not end at store progress; no mutation row possible") is **superseded**: the cancel now includes `p.changed(NO_PART)`, and GW2 (cancel reads only the stop flag) is red on `w02` gate and `g839_store_progress_...`. |
| 10 | Plan details (69-02, 69-04, 69-05, 69-06): `test_set_step_wait`, the `STEP_WAIT` slice and `store_busy_limit` are gone and `STEP_TRIES` stays; one `Option<Patience>` per parked item and `QUEUE_BYTES` unchanged; a request queued behind a parked head keeps its time; counter JSON keys unchanged; no limit raised; no dependency changed | ✓ VERIFIED | At `35fde912`: `test_set_step_wait` 0, `\bSTEP_WAIT\b` 0, `store_busy_limit` 0, `STEP_TRIES` 13 (stays). `pool.rs:65` `QUEUE_BYTES = 8 << 20`. `retry::tests::an_item_queued_behind_a_parked_head_keeps_its_deadline_while_the_store_makes_progress` is in the 79-test run and passes. `git diff --stat 3097a737..HEAD -- Cargo.lock 'crates/*/Cargo.toml'`: empty. `git diff 3097a737..HEAD -- crates/storage-engine/src/busy.rs`: comment lines only. #839 adds no counter (`gate_deadline` is reused) and raises no limit. The 120 s hold of the test gate holder is not raised (owner rule). |

**Score:** 10/10 truths verified (0 present, behavior-unverified)

### WAIT-02 gate wait: semantic checks after #839

| Rule | Code at `35fde912` | Behavioural evidence (run by this verifier) | Status |
|------|--------------------|---------------------------------------------|--------|
| Deadline wins a tie with the stall | `Patience::check`: `Deadline` is tested before `Stalled` (request.rs, not in the diff) | `request::tests::patience_deadline_wins_a_tie_with_the_stall` | ✓ |
| A stop counts nothing | `if verdict != Verdict::Stopped { gate_deadline += 1 }` | `s04_a_stop_ends_a_gate_wait_at_once` (AtStop: clock not moved, no counter changed) | ✓ |
| `gate_deadline` at stall and at deadline | same branch | `w02` gate and `g839_..._clock_stops_...`: delta = exactly `gate_deadline + 1`; `filesystem::tests::the_gate_wait_ends_at_the_request_deadline` | ✓ |
| Pool tick on progress | progress cancels the sleep; next turn's `check` -> `pool::tick()` + `Deadline::extend` | `g839_store_progress_wakes_the_gate_wait_with_no_clock_move` (next deadline moves to 30 s + 60 s with no clock move); `w02` gate waits through 5 rounds; tick path shared with `w03_each_progress_step_..._ticks_the_pool_watchdog` | ✓ |
| No lost wake-up | count read before each ask; `GateEnd` drops after the write guard; `end()` marks tracks running before `notify_all` | loom M3c `loom_gate_bounded_read_wakes_at_the_end_of_an_exclusive_hold` (lost wake = deadlock report; GW1/GW7 red); `g839_the_end_of_an_exclusive_hold_tells_the_clock_that_its_waiter_runs` | ✓ |
| Production commit wakes waiters | `commit_timer::commit` -> `fs.gate_exclusive()` | `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` (GW3 red) | ✓ |
| release/releasedir unchanged | `fuse_callbacks.rs:159,165` `without_deadline` (file not in diff) -> `gate_shared_bounded` -> `hold_shared_until(.., None)` -> `hold_shared` (blocking, as before) | code read; Phase 71 SC5 covers the future change | ✓ (deferred item 3) |
| Cost follows events, not wait length | `GateWake::wait` sleeps on one tracked deadline (`until`) per sleep | `g839_the_gate_wait_costs_a_few_clock_stops_for_each_event` (11 stops for 6 events per log; bound 4/event); whole `patient_wait` filter 33 tests in 9.0 s at load 47-55 | ✓ |

### Test matrix (each wait, from the code)

| Wait | Unit (manual clock) | Integration (real uploads) | Regression (red on base) | End to end (`mount::start` + SlowBackend, read back) | Mutations |
|------|---------------------|----------------------------|--------------------------|-----------------------------------------------------|-----------|
| Step wait (WAIT-01) | `w01_*` (3), `filesystem::tests::wait_step_*` | `patient_waits::a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s` | `69-01-red-wait01.log` | `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back` | M1-M5, M7, RF5 |
| Request deadline (WAIT-02) | `w02_a_step_waiter_in_a_request_*`, `w02_store_progress_before_the_first_wait_*`, `request::tests` | `i02_a_step_waiter_in_a_request_waits_while_real_uploads_end` | `69-01-red-rounds.log`, `69-03-red-integration.log`, `69-REVIEW-FIX-red-cr01.log` | `e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back` | M10-M13, M16, M19, RF1-RF4, RF13, RF14, GE1, GE2 |
| Commit-gate wait (WAIT-02) | `w02_the_gate_wait_*`, `g839_*` (5), `s04_a_stop_ends_a_gate_wait_at_once`, loom M3/M3b/M3c | `i02_the_gate_wait_waits_while_real_uploads_end` (exact 130 s) | `69-01-red-rounds.log`, `69-03-red-integration.log`, `69-839-red.log` | `e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back` | M11, M14, M15, M18, GE3, GE4, GW1-GW7 |
| Park space wait (WAIT-02) | `w02_a_write_that_waits_for_park_space_*`, `retry::tests::*under_the_state_lock` | `i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end` | `69-01-red-rounds.log`, `69-05-red-integration.log` | `e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back` | M25, M28, M30, RF7, RF8, GE5, GE6 |
| Parked item (WAIT-02) | `w02_a_parked_write_*`, `retry::tests::a_parked_item_gives_up_at_exactly_its_stall_limit` | `patient_waits::a_parked_write_waits_while_real_uploads_end` | `69-01-red-rounds.log` | `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` | M24, M26, M27, M29, M31, RF9, RF10 |
| Busy retry (WAIT-03) | `w03_*`, `handlers::tests::retry_busy_*` | `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end`, `store_busy_tests::a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end` | `69-01-red-rounds.log`, `69-01-red-integration-e2e.log` | `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back` | M17-M23 (69-04), RF6 |

### Deferred Items

Items not yet met but explicitly addressed in later milestone phases.

| # | Item | Addressed In | Evidence |
|---|------|--------------|----------|
| 1 | Production commit (`commit_timer`, `root commit`, commit after replay, final commit) on `retry_busy` | Phase 71 | Phase 71 SC3; 69-CONTEXT Planning decision 1 |
| 2 | Replay `Write` and `Release` records on `retry_busy` (only `Flush` uses it now) | Phase 71 | Phase 71 SC2; REQUIREMENTS.md "REL-02 and REL-03 use it" |
| 3 | Planned exception (69-03-PLAN truth 6): the `release`/`releasedir` gate wait has no deadline, so it is a plain hold with no stall limit and no stop read | Phase 71 | Phase 71 SC5 now names it: "The gate wait of `release` and `releasedir` has the stall limit and ends at the stop flag" |
| 4 | Behaviour test of a busy replay that waits with the configured stall limit | Phase 71 | Phase 71 SC2; 69-REVIEW-FIX "Left open" |

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/request.rs` | `Patience`, `Verdict`, sliding `Deadline`, `pause_watch` | ✓ VERIFIED | `verify.artifacts` 69-02 4/4; not changed by #839; `pause_watch` still used by `retry_busy` |
| `crates/chunk-store/src/sync.rs` | `SyncWait::wait_on_until`, `WaitEnd` | ✓ VERIFIED | used by `wait_step` and `pause_watch` (the gate wait no longer uses it) |
| `crates/slicefs/src/filesystem.rs` | `stall_limit()`, `wait_step` and `gate_shared_bounded` on `Patience` | ✓ VERIFIED (superseded pattern) | `verify.artifacts` 69-03 reports `Missing pattern: pause_watch(` (new since the last run). #839 replaced the gate turn's `pause_watch` with `GateWake::wait`, on purpose. The 69-03 intent (a stop ends the gate pause with no clock advance, Planning decision 4) still holds: `s04_a_stop_ends_a_gate_wait_at_once` passes. The new wait also ends at progress and at the end of a hold |
| `crates/slicefs/src/commit_timer.rs` | (#839) commit takes the gate through `gate_exclusive` | ✓ VERIFIED | `let all = fs.gate_exclusive();` plus `debug_assert!` on the gate identity; GW3 red |
| `crates/storage-engine/src/manual_clock.rs` | (#839) `ManualClock::stops` | ✓ VERIFIED | `st.stops += 1` per step of `advance`; own unit test passes; read by the g839 stop-count test |
| `crates/slicefs/src/app.rs` | `HostPlaces::stall_limit` | ✓ VERIFIED | read by `start_in`, `follow::open_view`, `RecoverOpts::of_app` |
| `crates/slicefs/src/fuse_callbacks.rs` | request scope of `stall_limit()` | ✓ VERIFIED | `request_scope` with `Deadline::seeing(progress)` |
| `crates/slicefs/src/handlers.rs` | `retry_busy`, `Retried`, `GiveUp`, two wrappers | ✓ VERIFIED | `verify.artifacts` 69-04 2/2 |
| `crates/slicefs/src/retry.rs` | `Item` with `Patience`, `admit` on `Patience` | ✓ VERIFIED | `verify.artifacts` 69-05 1/1 |
| `crates/slicefs-cli/tests/stress_harness.rs` | harness commit loop on `retry_busy` | ✓ VERIFIED | |
| `crates/slicefs/src/patient_wait_tests.rs` | criterion, stop, e2e and (#839) g839 tests | ✓ VERIFIED | `verify.artifacts` 69-01 reports "Missing pattern: ignore = red until 69-02": expected, 69-06 removed every ignore (0 ignored in this run) |
| `crates/slicefs-cli/tests/patient_waits.rs` | integration criterion tests | ✓ VERIFIED | 3 passed, 0 ignored (same "ignore" note) |
| `docs/user/config.md`, `69-06-gates.log` | user text, gate log with mutation tally | ✓ VERIFIED | `verify.artifacts` 69-06 2/2 |

`verify.artifacts` at `35fde912`: 69-01 1/3 (two expected ignore-pattern misses), 69-02 4/4, 69-03 2/3 (superseded `pause_watch(` above), 69-04 2/2, 69-05 1/1, 69-06 2/2.

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| `mount.rs` | `app.rs` | `fs.set_stall_limit(app.stall_limit())` | ✓ WIRED (superseded) | The setter was replaced by the constructor `with_stall_limit(.., app.stall_limit())` in the WR-05 fix; same miss as the last run |
| `filesystem.rs` | `request.rs` | `gate_shared_bounded` drives `hold_shared_until` with a `Patience` turn | ✓ WIRED | `Patience::start` in the turn; `check(NO_PART)` each turn |
| `filesystem.rs` | `sync.rs` | `wait_on_until` with stop + key cancel | ✓ WIRED | in `wait_step` |
| `filesystem.rs` (`GateEnd`) | `filesystem.rs` (`GateWake`) | the drop of every exclusive guard calls `end()` (#839) | ✓ WIRED | `hold_exclusive` is the only maker of `GateHold::Exclusive`; production exclusive holds: `gate_exclusive` (commit_timer, GC start, destroy). No production `commit_gate().write()` (grep). The one test-only `gate.try_write()` (commit_timer.rs:396) is dropped at once with no waiter |
| `commit_timer.rs` | `filesystem.rs` | `commit` -> `fs.gate_exclusive()` (#839) | ✓ WIRED | |
| `mount.rs` | `filesystem.rs` | `Started::stop` sets `stop_own` | ✓ WIRED | |
| `request.rs` | `request.rs` | `check` calls `extend` | ✓ WIRED | |
| `fuse_callbacks.rs` | `filesystem.rs` | one `request_scope` helper reads `stall_limit()` | ✓ WIRED | |
| `handlers.rs` | `request.rs` | `retry_busy` starts `Patience`, pauses with `pause_watch` | ✓ WIRED | |
| `stress_harness.rs` | `handlers.rs` | `retry_busy(&self.fs, "commit", ..)` | ✓ WIRED | |
| `retry.rs` | `request.rs` | `retry_or_park` starts `Patience`; `admit` and the retry thread call `check(NO_PART)` | ✓ WIRED | |
| `cli.rs` | `docs/user/commands.md` | `--stall-limit` help regenerated | ✓ WIRED | |

`verify.key-links` at `35fde912`: 14/15 by pattern; the one miss is the superseded setter (no new miss from #839).

### Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| `Patience` key | `content.progress()` | `Store.progress` (+1 per pack upload end, Phase 68) | yes: `i02_*` and `e2e_*` use real uploads | ✓ FLOWING |
| `GateWake` count | `ends` (+1 in `GateEnd::drop`) | every exclusive hold through `hold_exclusive` | yes: `g839_the_end_of_a_commit_...` uses the real `timed_commit` | ✓ FLOWING |
| `stall_limit` of each fs | `app.stall_limit()` | `Config` `mount.stall_limit` (flag, env, TOML) | yes | ✓ FLOWING |
| `Deadline.seen` | `content.progress()` at `request_scope` | store count | yes: CR-01 test | ✓ FLOWING |

### Behavioral Spot-Checks

Run by this verifier at `35fde912` (macOS, 32 CPUs, load 45-55 from other work):

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| All patient-wait tests (w01/w02/w03/i02/s04/e2e/g839/wr01) | `cargo test -p slicefs --lib patient_wait` | 33 passed, 0 failed, 0 ignored; 9.00 s | ✓ PASS |
| All gate tests | `cargo test -p slicefs --lib gate` | 12 passed (g839 x5, w02/i02/e2e/s04 gate, `the_gate_wait_ends_at_the_request_deadline`, 2 commit_timer, store_host gate) | ✓ PASS |
| Patience, retry, busy retry, commit timer, stall-limit wiring, fuse callbacks | `cargo test -p slicefs --lib -- handlers::tests::retry_busy retry::tests request::tests commit_timer:: stall_limit fuse_callbacks::` | 79 passed, 0 failed (includes `patience_deadline_wins_a_tie_with_the_stall`, `patience_reads_the_stop_flag_first`) | ✓ PASS |
| `ManualClock::stops` | `cargo test -p storage-engine --lib manual_clock` | 15 passed (incl. `stops_counts_each_deadline_on_the_way_and_the_target`) | ✓ PASS |
| Integration criterion tests | `cargo test -p slicefs-cli --test patient_waits --test store_busy_tests` | 3 + 11 passed, 0 ignored | ✓ PASS |
| Loom models (incl. M3c, lost-wake check) | `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | exit 0; `MODEL crate=slicefs passed=12`, `MODEL ok` | ✓ PASS |
| No fixed or busy wait | `bash scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 | ✓ PASS |
| Storage inventory (new `try_shared` rule) | `bash scripts/storage-inventory.sh --gate` | exit 0; unclassified 0 | ✓ PASS |
| Removed constants | `grep -rn` of 6 names in `crates docs/user docs/design` | 0 hits each | ✓ PASS |
| CI of PR #840 (head `050c3c2a`, merged as `35fde912`) | `gh pr checks 840` | exit 0; Linux Docker suite, macOS cargo test, macOS FUSE-T mount, release self-tests: all pass | ✓ PASS |

Recorded by the fix agent, not re-run here (`69-839-gates.log`, head `fd96e8fa`): full `cargo test -p slicefs --lib` 809/809 (macOS), chunk-store and storage-engine full suites ok, clippy + unsafe gate ok, `docs-check.py` ok, Linux Docker suite 3586 passed / 0 failed (slicefs lib 793/793). `69-839-timings.log`: w02 gate wait 2.47-9.51 s before (load 27-31) vs 28.7-61.1 ms after (load 39-48.5), 20 of 20 runs. The only commit after `fd96e8fa` is `050c3c2a` (one storage-inventory line), and the CI run above covers it.

### Probe Execution

No `scripts/*/tests/probe-*.sh` exists and no plan declares a probe. Step 7c: not applicable.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| WAIT-01 | 69-01, 69-02 | Step waiter gets no EIO while the store makes progress, also with an upload > 15 s; `STEP_WAIT_MAX` removed | ✓ SATISFIED | Truth 1 |
| WAIT-02 | 69-01, 69-03, 69-05 | Request deadline, gate wait, park space wait do not end in EIO while the store makes progress | ✓ SATISFIED | Truth 2 and the gate-wait table; #839 keeps every rule |
| WAIT-03 | 69-04 | Replay, commit and harness use one blocking busy-retry on `Stall`; the watchdog sees progress | PARTIAL (by decision) | Truth 3; the rest is Phase 71. REQUIREMENTS.md keeps it `[ ]` / Pending, which is correct |
| STALL-04 (Phase 68, applied) | 69-02..69-05 | A stop ends each wait at once | ✓ SATISFIED for these waits | Truth 4 |

No orphaned requirement: REQUIREMENTS.md maps only WAIT-01..03 to Phase 69.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| added lines `169fa951..35fde912` in `crates`, `scripts`, `docs` | - | debt-marker and cleanup comments | none found | - |
| `crates/slicefs/src/filesystem.rs` | `gate_exclusive` doc, `commit_timer.rs:114` | the wake depends on each exclusive hold going through `gate_exclusive`. `commit_gate()` is public and returns the raw `RwLock`. Only a doc comment and a `debug_assert!` (in the commit) hold the rule | ℹ️ Info | No production bypass now (grep). A future `commit_gate().write()` would wake no waiter, so the waiter would sleep until progress, stop, stall or deadline. That is slow, but it does not hang. To make the rule a type rule, a later change can make the exclusive side private |
| `crates/slicefs/src/filesystem.rs` | `GateWake::wait` | stop flag and progress are polled (no notify) | ℹ️ Info | On the system clock a stop ends the gate wait within `WAKE` (1 s), not ≤ 10 ms as before #839. This matches the user text ("within one second") and the step wait. On a manual clock it is at once (s04) |
| `69-REVIEW-FIX.md` | "Left open", mutation count | stale against HEAD | ℹ️ Info | Written at `6951545c`; later logs (REVIEW-FIX 19 rows, GAP-E2E, 839) supersede its counts |
| `crates/slicefs-cli/tests/store_busy_tests.rs` | ~660 | script end via `done` flag or `is_finished` (copy of the 69-06 fix) | ℹ️ Info | No own test; the lib copy is tested (RF15) |

### Known costs and closed items (not gaps)

- **WR-01 cost.** The step wait and the gate wait have no upper bound while the store moves, and each store change ticks the pool watchdog. A holder that is stuck (for example on a lock) while other work uploads is not found by the 200 s watchdog. SC3 asks for the tick on progress; the cost is in `docs/design/request-handling.md`. #839 does not change this.
- **IN-05: superseded by #839.** The gate sleep now ends at store progress too (`p.changed(NO_PART)` in the cancel); `g839_store_progress_wakes_the_gate_wait_with_no_clock_move` holds it and GW2 is red.
- **Load-sensitive gate tests: closed by #839.** The w02 gate test that once took 120 s of real time under load 50-57 now waits 28.7-61.1 ms (`69-839-timings.log`). In this run the whole `patient_wait` filter (33 tests) took 9.0 s at load 47-55.
- **Request limit change.** The no-progress limit of one request is now 60 s (was a fixed 120 s from the start). The first EIO of a still step is now at 60 s, not 15 s. Release-note item.
- **ManualClock changes.** Nested tracks with serials, and now `ManualClock::stops()`, change a public test helper of `storage-engine`. Release-note item.

### Owner decisions pending (not behaviour checks)

The tests already hold these rules. They are owner confirmations that `69-REVIEW-FIX.md` asked for, not human checks of behaviour, so the status does not depend on them:

1. **CR-01 (logic change).** The request deadline also moves for store progress that came while no wait of the request ran (`Deadline.seen`, `Patience::start`). Tested (`w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline`, RF1-RF4 red).
2. **WR-01 (trade-off).** The store-wide tick hides a stuck holder from the pool watchdog while the store moves for other work. SC3 asks for the tick on progress, and the cost is documented.

(The third old item, IN-05, is superseded by #839; see above.)

### Human Verification Required

None. Each behaviour-dependent truth (sliding deadline, stop with no clock move, tie rule, wake at the end of a hold, wake on progress, no lost wake) has a passing deterministic test or a loom model in this run.

### Gaps Summary

No gap. The #839 change keeps every Phase 69 rule for the commit-gate wait: the deadline wins a tie, a stop counts nothing, stall and deadline count `gate_deadline`, progress keeps the wait and ticks the pool, and release/releasedir still hold the gate with no deadline (Phase 71 SC5). It removes the 1-10 ms poll. The wait now sleeps until the end of an exclusive hold, store progress, the stop flag or its limit, with no lost wake (loom M3c, GW1-GW7). All other waits are not changed and their tests pass again at `35fde912`. One plan artifact pattern (`pause_watch(` in filesystem.rs, 69-03) is gone on purpose. Its intent is met by `GateWake::wait`.

---

_Verified: 2026-12-25T23:35:09Z (HEAD `35fde912`; re-verification after the #839 fix)_
_Verifier: Claude (gsd-verifier)_
