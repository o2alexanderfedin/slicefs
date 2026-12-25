---
phase: 69-patient-waiters-in-the-mount
verified: 2026-12-25T16:48:15Z
re_verified: 2026-12-25T21:01:03Z
status: passed
score: 10/10 must-haves verified
covered_files:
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
  - .planning/phases/69-patient-waiters-in-the-mount/69-GAP-E2E-gates.log
  - .planning/phases/69-patient-waiters-in-the-mount/69-GAP-E2E-mutations.log
  - crates/chunk-store/src/sync.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/patient_waits.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs/src/app.rs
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
covered_digest: "v4:sha256:a94b4a63ec4d21b5cc05ae5f61a0c8d16ee8f3c73a244f7de4b96f52af126033"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: gaps_found
  previous_score: 9/10
  gaps_closed:
    - "Truth 8: end-to-end tests on a mount with a slow upload, read back, for the request deadline (e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back), the commit-gate wait (e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back) and the park space wait (e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back); mutations GE1-GE6 red (69-GAP-E2E-mutations.log)"
  gaps_remaining: []
  regressions: []
deferred:
  - truth: "Production commit (commit_timer, ctl root commit, the commit after replay, the final commit at unmount) uses retry_busy (ROADMAP SC3, WAIT-03)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC3: '`root commit`, the commit after replay and the final commit at unmount try again on a busy store ... with no progress the caller gets the typed busy error'. 69-CONTEXT Planning decision 1 (WAIT-03 partial by decision)."
  - truth: "Replay Write and Release records use retry_busy (ROADMAP SC3, WAIT-03); only replay Flush uses it now (oplog.rs:418 through handle_flush)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC2: 'Replay at mount waits on a busy store and does not stop.' REQUIREMENTS.md: 'REL-02 and REL-03 (Phase 71) use it for the new replay and commit cases.'"
  - truth: "Planned exception to SC2/SC4 (69-03-PLAN truth 6): release and releasedir run with no deadline and wait for the commit gate as a plain hold (gate_shared_bounded, filesystem.rs:2491), with no stall limit and no read of the stop flag. The code matches the plan."
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC1: 'A release on a busy store frees its handle once ... returns with no request deadline and finishes later through the retry queue.' Phase 71 SC1 does not say that the release gate wait will read the stop flag; check this when Phase 71 is planned."
  - truth: "A behaviour test that a busy replay in recover_pending waits with the configured mount.stall_limit (not only that the limit reaches the recovery fs)"
    addressed_in: "Phase 71"
    evidence: "Phase 71 SC2 (replay on a busy store); 69-REVIEW-FIX.md 'Left open: WR-05, recovery path ... fits Phase 71'."
---

# Phase 69: Patient waiters in the mount Verification Report

**Phase Goal:** A writer that waits for another writer, a request with its deadline, a commit that waits for the gate and a parked item that waits for queue space wait while the store makes progress, and end with an error only after the stall limit with no progress. This phase comes before the engine change, so a longer engine wait cannot give a false EIO to a waiter of a live holder.
**Verified:** 2026-12-25T16:48:15Z (HEAD `6b75c0a0`, branch `gsd/phase-69-waiters`)
**Status:** passed
**Re-verification:** Yes. The first verification found one gap (truth 8: three waits had no end-to-end test). Three end-to-end tests now close it; see truth 8, the test matrix and `69-GAP-E2E-mutations.log`, `69-GAP-E2E-gates.log`.

The behaviour of the phase goal is in the code and is held by passing tests at every level.

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 / WAIT-01: on a manual clock, a step waiter of a holder whose upload takes 40 s gets no EIO and finishes after the upload; with no progress it gets EIO at the stall limit; `STEP_WAIT_MAX` is gone; the test was red before | ✓ VERIFIED | `CellGuard::wait_step` (filesystem.rs:709) loops on `Patience::check` over the key (token identity, token count, store count); exits only at `Stopped`, `Deadline` or `Stalled`. Tests pass at HEAD: `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s`, `w01_..._gets_eio_at_the_stall_limit_with_no_progress` (EIO in [60 s, 61 s], one `step_wait`), `w01_..._five_rounds`, integration `patient_waits::a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s`, e2e `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back`. Red on base: `69-01-red-wait01.log` ("the waiter got EIO at 15s, not at the stall limit 60s"), `69-01-red-integration-e2e.log`. `grep STEP_WAIT_MAX crates docs/user`: no hit (main has 1). |
| 2 | SC2 / WAIT-02: request deadline, commit-gate wait and parked-queue space wait: with an upload end every 59 s for several rounds, no EIO; with no progress each ends at the stall limit; tests red before | ✓ VERIFIED | `Deadline` slides (`extend` with `fetch_max`, shared atomic, `seen` count for progress between waits, CR-01 fix); `gate_shared_bounded` (filesystem.rs:2490) and `RetryPark::admit` (retry.rs:300) run on `Patience`. Tests pass: `w02_a_step_waiter_in_a_request_waits_through_five_rounds` (one `request_deadline` at last+60 s), `w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline` (CR-01), `w02_the_gate_wait_..._ends_60_s_after_the_last` (one `gate_deadline`), `w02_a_write_that_waits_for_park_space_waits_through_five_rounds` (one `parked_queue_space`), `w02_a_parked_write_waits_through_five_rounds_of_store_progress`, and `i02_*` on real uploads. ROUND = 59 s, ROUNDS = 5, exit window [last+60 s, last+61 s]. Red on base: `69-01-red-rounds.log` (old fixed limits: "EIO at 15s", "gave up at 60.05s", "gate wait got EIO at 61s ... after the last progress at 295s"), `69-03-red-integration.log`, `69-05-red-integration.log`, `69-REVIEW-FIX-red-cr01.log`. |
| 3 | SC3 / WAIT-03 (in-scope part, Planning decision 1): one blocking busy-retry on `Stall` that waits while uploads end, gives the typed busy error at the stall limit and ticks the pool watchdog on each progress step; replay (Flush), the harness write and commit use it | ✓ VERIFIED (partial scope by decision) | `retry_busy` (handlers.rs:606) with `Retried::{Done, GaveUp}` and `GiveUp::{Stalled, Deadline, Stopped, ShutDown}`; `handle_write_retrying` and `busy_retrying` are thin wrappers; `handle_flush` -> `busy_retrying` -> `retry_busy`; replay `Op::Flush` calls `handle_flush` (oplog.rs:418); harness commit (stress_harness.rs:1008) and harness write (stress_harness.rs:2412) use it. `Patience::check` calls `pool::tick()` on each key change. Tests pass: `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress`, `w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog` (3 ticks for 3 changes), `handlers::tests::retry_busy_*` (6), integration `store_busy_tests::a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end` (`Done(Ok)` after the disk is free; `GaveUp{Stalled}` with one `busy_limit` when held), e2e `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back`. The production commit and replay Write/Release are deferred to Phase 71 (see Deferred Items). |
| 4 | SC4 / STALL-04: the stop flag ends each of these waits at once, on a manual clock with no clock advance | ✓ VERIFIED | Each wait checks `stop.is_set()` first (`Patience::check`) and its blocking part has a cancel that reads the flag (`wait_on_until` cancel in `wait_step`, `pause_ends` in `retry_busy`, `p.stopped()` in the gate pause, `pick` sees a stopped head, `admit` checks). Tests pass: `s04_a_stop_ends_a_step_wait_at_once`, `s04_a_stop_ends_a_gate_wait_at_once`, `s04_a_stop_ends_a_blocking_busy_retry_at_once`, `s04_a_stop_before_a_busy_retry_allows_one_attempt`, `s04_a_stop_ends_a_wait_for_park_space_at_once`, `s04_a_stop_ends_a_parked_item_at_once`, `s04_a_failed_start_sets_the_own_stop_flag`, `destroy_gives_a_parked_request_on_a_busy_store_one_last_attempt_then_eio`. `AtStop::result` asserts the clock did not move and no counter changed. Red on base: `69-01-red-stop.log`. On the system clock the flag is read within one second (slice cap); the user text says "within one second" (IN-02). |
| 5 | The fixed limits are gone: `STEP_WAIT_MAX`, `REQUEST_MAX`, `STORE_BUSY_RETRY_MAX`, `limit_at` (and the step slice, the 60 s busy window, the fixed gate deadline) | ✓ VERIFIED | `grep -rn` of each name in `crates/`, `docs/user/` and `docs/design/`: no hit at HEAD. `git grep` on `main` finds each (1, 6, 1, 1 files). No fixed 15/60/120 s wait constant left in the non-test code of `slicefs` (`grep Duration::from_secs(60|120|15)` hits only test code, `STALL_LIMIT_DEFAULT` and `STATS_LIMIT`; the hits in `opener.rs:145`, `collector.rs:491`, `ctl.rs:2447` and `pool.rs:699` are below the `#[cfg(test)]` line of their file). `time-inventory.sh --gate`: unclassified 0, fixed-wait 0, busy-wait 0. |
| 6 | `mount.stall_limit` reaches every production file system: mount, write-log recovery (also through rehash and roots), follow view | ✓ VERIFIED | Constructor `SliceFsFilesystem::with_stall_limit` (WR-05); the three production builders use it: `mount.rs:293` (`recovery_fs`, from `RecoverOpts.stall_limit`), `mount.rs:1424` (`start_in`), `follow.rs:241`. `RecoverOpts::of_app` takes `app.stall_limit()` for `root clone`, `root commit`, `rehash` and the mount recovery (bb392364). A brace-matched scan of all 88 `SliceFsFilesystem::new(`/`with_stall_limit(` calls in `crates/` finds 85 in test code (`#[cfg(test)]` modules, `tests/`, `*_tests.rs`) and only these 3 production calls, all with the configured limit. Tests pass: `the_stall_limit_of_the_config_reaches_the_file_system`, `a_follow_view_gets_the_stall_limit_of_the_config`, `recovery_settings_take_the_stall_limit_of_the_config`, `the_recovery_file_system_gets_the_stall_limit_of_its_settings`. Mutations RF11, RF12, RF16, RF17 red. |
| 7 | User and design text say what `mount.stall_limit` does now (no "no wait uses it yet"; no fixed 60 s busy window) | ✓ VERIFIED | `docs/user/config.md:100-108` lists the five waits, "within one second" at a stop, the 10 s slot wait that does not use it. `docs/user/limits.md:279-285` (#170): "try again while the store makes progress ... `EIO` when no pack upload ends for `mount.stall_limit`". `grep "no wait uses\|a later release uses"` in `docs/user` and `cli.rs`: no hit. `docs/design/request-handling.md:88-119` gives the 70.2 s bound and the WR-01 cost. |
| 8 | Each changed wait has tests at every level (unit, integration, regression red-first, end to end) (owner rule, CONTEXT [Tests]) | ✓ VERIFIED (closed on re-verification) | Unit, integration and red-first logs exist for all six waits. End to end now exists for all six. The three new tests run on `slow_mount()` (`mount::start` with the SlowBackend, manual clock, no real sleep), and each ends with an unmount, a new mount and a read back of the full file: `e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back` (a request in `fuse_callbacks::request_scope` waits for a held step; held uploads end at 50 s and 100 s; no EIO at 60 s), `e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back` (a request in `request_scope` waits for the gate behind a commit in the `file_fence` shape whose pack upload the SlowBackend holds until 130 s; other uploads end at 50 s and 100 s; it gets the gate and its write completes), `e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back` (a write in `request_scope` meets the busy store, the park is full (`small_park` 1024 bytes + `Filler`), it waits for space while held uploads end at 50 s and 100 s, is admitted at 130 s and completes). Red check (the waits were correct, so the new tests could not be red first): mutations GE1-GE6 each put back a fixed limit on one of the three waits, and the test of that wait fails on its own time assertion (EIO or give-up at 61-62 s); `69-GAP-E2E-mutations.log`. 30 runs of the three tests on macOS: see `69-GAP-E2E-gates.log`. |
| 9 | Each behaviour change has a mutation check that turns a test red | ✓ VERIFIED (with notes) | 55 deterministic red rows plus M32 (statistical) in five logs (69-02: 10, 69-03: 11, 69-04: 7, 69-05: 8 deterministic + M32 statistical, REVIEW-FIX: 19 incl. RF5b, RF5c, RF16, RF17). Re-verification adds a sixth log, `69-GAP-E2E-mutations.log`: GE1-GE6, 6 deterministic red rows against the three new e2e tests (61 in all). Each block holds real `FAILED` output (31/33/21/24/61 failure lines). Each killing test named in the logs exists at HEAD and passes: the slicefs targets in the lib run above; `sync::tests::wait_on_until_ends_on_cancel_with_no_clock_advance` (chunk-store) and `manual_clock::tests::{an_inner_track_gives_the_outer_record_back, tracks_that_end_out_of_order_leave_no_record}` (storage-engine) in targeted runs. M32 (`space_freed`) is now deterministic as RF7/RF8. Notes: IN-05 (gate pause cancel) has no row by design (no test can tell the 10 ms difference); the script-end fix copies in `slicefs-cli/tests/patient_waits.rs` and `store_busy_tests.rs` have no own test (the lib helper has `script_end_is_seen_before_the_thread_exits` and RF15). |

| 10 | Plan details (69-02, 69-04, 69-05, 69-06): `test_set_step_wait`, the `STEP_WAIT` slice and `store_busy_limit` are gone and `STEP_TRIES` stays; one `Option<Patience>` per parked item and `QUEUE_BYTES` unchanged; a request queued behind a parked head keeps its time; counter JSON keys unchanged; no limit raised; no dependency changed | ✓ VERIFIED | `grep` in `crates docs/user docs/design`: `test_set_step_wait` 0, `STEP_WAIT\b` 0, `store_busy_limit` 0, `STEP_TRIES` 13. `retry.rs:117` `patience: Option<Patience>`; `pool.rs:65` `QUEUE_BYTES = 8 << 20`, `SUBMIT_WAIT`/`DRAIN_WAIT` 200 s, none changed in the diff. `retry::tests::an_item_queued_behind_a_parked_head_keeps_its_deadline_while_the_store_makes_progress` passes (M31 red). `git diff 3097a737..HEAD -- crates/storage-engine/src/busy.rs`: doc lines only. `git diff --stat 3097a737..HEAD -- Cargo.lock crates/*/Cargo.toml`: empty. |

**Score:** 10/10 truths verified (0 present, behavior-unverified)

### Test matrix (each wait, from the code)

| Wait | Unit (manual clock) | Integration (real uploads) | Regression (red on base) | End to end (`mount::start` + SlowBackend, read back) | Mutations |
|------|---------------------|----------------------------|--------------------------|-----------------------------------------------------|-----------|
| Step wait (WAIT-01) | `w01_*` (3), `filesystem::tests::wait_step_*` | `patient_waits::a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s` | `69-01-red-wait01.log` | `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back` | M1-M5, M7, RF5 |
| Request deadline (WAIT-02) | `w02_a_step_waiter_in_a_request_*`, `w02_store_progress_before_the_first_wait_*`, `request::tests` | `i02_a_step_waiter_in_a_request_waits_while_real_uploads_end` | `69-01-red-rounds.log`, `69-03-red-integration.log`, `69-REVIEW-FIX-red-cr01.log` | `e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back` | M10-M13, M16, M19, RF1-RF4, RF13, RF14, GE1, GE2 |
| Commit-gate wait (WAIT-02) | `w02_the_gate_wait_*`, `s04_a_stop_ends_a_gate_wait_at_once` | `i02_the_gate_wait_waits_while_real_uploads_end` | `69-01-red-rounds.log`, `69-03-red-integration.log` | `e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back` | M11, M14, M15, M18, GE3, GE4 |
| Park space wait (WAIT-02) | `w02_a_write_that_waits_for_park_space_*`, `retry::tests::*under_the_state_lock` | `i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end` | `69-01-red-rounds.log`, `69-05-red-integration.log` | `e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back` | M25, M28, M30, RF7, RF8, GE5, GE6 |
| Parked item (WAIT-02) | `w02_a_parked_write_*`, `retry::tests::a_parked_item_gives_up_at_exactly_its_stall_limit` | `patient_waits::a_parked_write_waits_while_real_uploads_end` | `69-01-red-rounds.log` | `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` | M24, M26, M27, M29, M31, RF9, RF10 |
| Busy retry (WAIT-03) | `w03_*`, `handlers::tests::retry_busy_*` | `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end`, `store_busy_tests::a_commit_on_a_busy_store_waits_in_retry_busy_while_uploads_end` | `69-01-red-rounds.log`, `69-01-red-integration-e2e.log` | `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back` | M17-M23 (69-04), RF6 |

### Deferred Items

Items not yet met but explicitly addressed in later milestone phases.

| # | Item | Addressed In | Evidence |
|---|------|--------------|----------|
| 1 | Production commit (`commit_timer`, `root commit`, commit after replay, final commit) on `retry_busy` | Phase 71 | Phase 71 SC3; 69-CONTEXT Planning decision 1 |
| 2 | Replay `Write` and `Release` records on `retry_busy` (only `Flush` uses it now) | Phase 71 | Phase 71 SC2; REQUIREMENTS.md "REL-02 and REL-03 use it" |
| 3 | Planned exception (69-03-PLAN truth 6): the `release`/`releasedir` gate wait has no deadline, so it is a plain hold with no stall limit and no stop read | Phase 71 | Phase 71 SC1 changes the release path; it does not name the stop read of this wait |
| 4 | Behaviour test of a busy replay that waits with the configured stall limit | Phase 71 | Phase 71 SC2; 69-REVIEW-FIX "Left open" |

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/request.rs` | `Patience`, `Verdict`, sliding `Deadline`, `pause_watch` | ✓ VERIFIED | `verify.artifacts` 69-02/69-03 pass; wired from `filesystem.rs`, `handlers.rs`, `retry.rs` |
| `crates/chunk-store/src/sync.rs` | `SyncWait::wait_on_until`, `WaitEnd` | ✓ VERIFIED | used by `wait_step` and `pause_watch` |
| `crates/slicefs/src/filesystem.rs` | `stall_limit()`, `wait_step` and `gate_shared_bounded` on `Patience` | ✓ VERIFIED | `with_stall_limit` replaces the planned setter (WR-05) |
| `crates/slicefs/src/app.rs` | `HostPlaces::stall_limit` | ✓ VERIFIED | read by `start_in`, `follow::open_view`, `RecoverOpts::of_app` |
| `crates/slicefs/src/fuse_callbacks.rs` | request scope of `stall_limit()` | ✓ VERIFIED | `request_scope` with `Deadline::seeing(progress)` |
| `crates/slicefs/src/handlers.rs` | `retry_busy`, `Retried`, `GiveUp`, two wrappers | ✓ VERIFIED | callers listed in truth 3 |
| `crates/slicefs/src/retry.rs` | `Item` with `Patience`, `admit` on `Patience` | ✓ VERIFIED | `patience: Option<Patience>` |
| `crates/slicefs-cli/tests/stress_harness.rs` | harness commit loop on `retry_busy` | ✓ VERIFIED | line 1008 |
| `crates/slicefs/src/patient_wait_tests.rs` | criterion, stop and e2e tests | ✓ VERIFIED | `verify.artifacts` 69-01 reports "Missing pattern: ignore = red until 69-02": expected, 69-06 removed every ignore (0 ignored in the run) |
| `crates/slicefs-cli/tests/patient_waits.rs` | integration criterion tests | ✓ VERIFIED | 3 passed, 0 ignored (same "ignore" note) |
| `docs/user/config.md`, `69-06-gates.log` | user text, gate log with mutation tally | ✓ VERIFIED | |

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| `mount.rs` | `app.rs` | `fs.set_stall_limit(app.stall_limit())` | ✓ WIRED (superseded) | Pattern gone: the setter was replaced by the constructor `with_stall_limit(.., app.stall_limit())` (mount.rs:1424) in the WR-05 fix. Intent met with a compile-time check. |
| `filesystem.rs` | `request.rs` | `wait_step`, `gate_shared_bounded` call `Patience::start` | ✓ WIRED | |
| `filesystem.rs` | `sync.rs` | `wait_on_until` with stop + key cancel | ✓ WIRED | |
| `mount.rs` | `filesystem.rs` | `Started::stop` sets `stop_own` | ✓ WIRED | |
| `request.rs` | `request.rs` | `check` calls `extend` | ✓ WIRED | |
| `fuse_callbacks.rs` | `filesystem.rs` | one `request_scope` helper reads `stall_limit()` | ✓ WIRED | |
| `handlers.rs` | `request.rs` | `retry_busy` starts `Patience`, pauses with `pause_watch` | ✓ WIRED | |
| `stress_harness.rs` | `handlers.rs` | `retry_busy(&self.fs, "commit", ..)` | ✓ WIRED | |
| `retry.rs` | `request.rs` | `retry_or_park` starts `Patience`; `admit` and the retry thread call `check(NO_PART)` | ✓ WIRED | |
| `cli.rs` | `docs/user/commands.md` | `--stall-limit` help regenerated | ✓ WIRED | |

`verify.key-links`: 14/15 by pattern; the one miss is the superseded setter above.

### Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| `Patience` key | `content.progress()` | `Store.progress` (+1 per pack upload end, Phase 68) | yes: `i02_*` and `e2e_*` use real uploads | ✓ FLOWING |
| `stall_limit` of each fs | `app.stall_limit()` | `Config` `mount.stall_limit` (flag, env, TOML) | yes: tests with 7 s | ✓ FLOWING |
| `Deadline.seen` | `content.progress()` at `request_scope` | store count | yes: CR-01 test | ✓ FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| All slicefs lib tests incl. 25 `patient_wait_tests`, `request::`, `handlers::`, `retry::`, `fuse_callbacks::`, `mount::`, `follow::` | `cargo test -p slicefs --lib` (macOS, HEAD 6b75c0a0) | 801 passed, 0 failed, 0 ignored (202.8 s) | ✓ PASS |
| Integration criterion tests | `cargo test -p slicefs-cli --test patient_waits --test store_busy_tests` | 3 + 11 passed, 0 ignored | ✓ PASS |
| Whole slicefs-cli suite (rehash/roots changed after the last recorded gate) | `cargo test -p slicefs-cli` (macOS, HEAD 6b75c0a0) | exit 0; 89 test binaries, 1288 passed, 0 failed, 14 ignored | ✓ PASS |
| Lints and unsafe gate at HEAD | `RUST_STABLE=stable scripts/safety/clippy.sh` | `CLIPPY ... result=ok`, `UNSAFE files=38 tokens=184 result=ok` | ✓ PASS |
| No fixed wait added | `bash scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 | ✓ PASS |
| Loom models at HEAD | `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | exit 0; `MODEL crate=slicefs passed=11`, `MODEL ok` | ✓ PASS |
| Mutation targets outside slicefs | `cargo test -p chunk-store --lib -- sync::tests::wait_on_until`; `cargo test -p storage-engine --lib -- manual_clock::tests` | 3 passed; 13 passed | ✓ PASS |
| Removed constants | `grep -rn` of the four names in `crates docs/user docs/design` | no hit | ✓ PASS |
| Re-verification: the three new e2e tests, 30 times (macOS, HEAD `169fa951`) | the lib test binary with the three names, `--exact`, 30 runs, `timeout 300` each | 30 of 30 runs passed (7-45 s each) | ✓ PASS |
| Re-verification: all slicefs lib tests | `cargo test -p slicefs --lib` (macOS, HEAD `169fa951`) | 804 passed, 0 failed, 0 ignored (215.3 s) | ✓ PASS |
| Re-verification: lints and unsafe gate | `RUST_STABLE=stable scripts/safety/clippy.sh` | `CLIPPY ... result=ok`, `UNSAFE files=38 tokens=184 result=ok` | ✓ PASS |
| Re-verification: no fixed wait added | `bash scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 | ✓ PASS |
| Re-verification: red check of the new tests | mutations GE1-GE6 (`69-GAP-E2E-mutations.log`) | 6 of 6 red, each on the time assert of its test | ✓ PASS |

Not run by this verifier: the Docker Linux suite (running separately, per instruction), the chunk-store loom model, the coverage floor, `docs-check.py`. The last recorded Linux gate (69-REVIEW-FIX.md) is at `6951545c`, before `c49b86d0` and `bb392364`.

### Probe Execution

No `scripts/*/tests/probe-*.sh` exists and no plan declares a probe. Step 7c: not applicable.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| WAIT-01 | 69-01, 69-02 | Step waiter gets no EIO while the store makes progress, also with an upload > 15 s; `STEP_WAIT_MAX` removed | ✓ SATISFIED | Truth 1 |
| WAIT-02 | 69-01, 69-03, 69-05 | Request deadline, gate wait, park space wait do not end in EIO while the store makes progress | ✓ SATISFIED | Truth 2; end to end: truth 8 |
| WAIT-03 | 69-04 | Replay, commit and harness use one blocking busy-retry on `Stall`; the watchdog sees progress | PARTIAL (by decision) | Truth 3; rest in Phase 71. REQUIREMENTS.md keeps it `[ ]` / Pending, which is correct |
| STALL-04 (Phase 68, applied) | 69-02..69-05 | A stop ends each wait at once | ✓ SATISFIED for these waits | Truth 4 |

No orphaned requirement: REQUIREMENTS.md maps only WAIT-01..03 to Phase 69.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| 26 changed files | - | debt-marker and cleanup comments (scan of the files and of the added lines) | none found | - |
| `69-REVIEW-FIX.md` | "Left open", "Mutations: 15 rows", gate table | stale against HEAD | ℹ️ Info | Written at `6951545c`. Since then `bb392364` added recovery tests (RF16, RF17) and `c49b86d0` added RF5b/RF5c, so the log has 19 rows and the WR-05 "no test" note is partly out of date. |
| `crates/slicefs-cli/tests/store_busy_tests.rs` | ~660 | script end via `done` flag or `is_finished` (copy of the 69-06 fix) | ℹ️ Info | No own test; the lib copy is tested (RF15). |

### Known costs and open items (not gaps)

- **WR-01 cost.** The step wait and the gate wait have no upper bound while the store moves, and each store change ticks the pool watchdog. A holder that is stuck (for example on a lock) while other work uploads is not found by the 200 s watchdog. SC3 and 69-CONTEXT ask for the tick on progress; the cost is written in `docs/design/request-handling.md:103-119` and at `wait_step`/`gate_shared_bounded`. `wr01_a_step_waiter_ticks_the_pool_at_each_round_of_store_progress` shows the watchdog gives no `Abort` (RF5, RF5b, RF5c red). No code bounds the cost.
- **WR-05 recovery behaviour.** The wiring is now tested (RF16, RF17). A behaviour test of a busy replay that waits for the configured limit is Phase 71 (deferred item 4).
- **IN-05.** The gate pause ends early only at a stop; no mutation row is possible (10 ms pause).
- **Request limit change.** The no-progress limit of one request is now 60 s (was a fixed 120 s from the start). The first EIO of a still step is now at 60 s, not 15 s. Put this in the PR body (69-06 notes a, b).
- **Load-sensitive gate tests (follow-up).** Under a load of 50-57 on 32 CPUs from other programs, the existing `w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last` (evidence of truth 2) failed once: its gate wait took 120 s of real time for 128 s of the clock, and the 120 s real-time hold of its gate holder ran out. `i02_the_gate_wait_waits_while_real_uploads_end` passed in 116.8 s, near the same hold. Both passed in the full lib run. The gate wait pauses 1-10 ms of the clock at each turn, so the real time grows with the machine load. This needs a fix or an issue (flake rule); see the note in `69-GAP-E2E-gates.log`.
- **ManualClock change.** Nested tracks with serials (storage-engine test helper) change the behaviour of a public test helper; release-note item.

### Human Verification Required

No truth is left behaviour-unverified: each behaviour-dependent truth has a passing deterministic test. These items are owner decisions about rules that the tests already hold, not checks of behaviour, so they are not in a `human_verification` frontmatter. But `69-REVIEW-FIX.md` flags three fixes as "requires human verification", and no owner decision for them is recorded in the phase files. Owner confirmation is pending for:

1. **CR-01 (logic change).** The request deadline now also moves for store progress that came while no wait of the request ran (`Deadline.seen`, `Patience::start`). Tested (`w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline`, RF1-RF4 red). Confirm that this is the wanted rule (the alternative was to change the docs).
2. **WR-01 (trade-off).** The store-wide tick hides a stuck holder from the pool watchdog while the store moves for other work. SC3 and 69-CONTEXT ask for the tick on progress, and the cost is documented. The code comment says "owner choice", but the phase files record no owner decision. Confirm the trade-off.
3. **IN-05 (necessity removal).** The gate pause no longer ends at store progress (at most 10 ms later). No test can tell the difference. Confirm.

### Gaps Summary

The phase goal is achieved in the code: each of the six waits now runs on one `Patience` rule, goes on while the store makes progress, ends only after `stall_limit` with no progress (or at the sliding deadline, which moves on the same progress), and ends at once at a stop. Each fixed limit is gone. Red-first logs, passing tests and the deterministic red mutation rows hold this.

The one gap of the first verification (truth 8) is closed: the request deadline, the commit-gate wait and the park space wait now each have an end-to-end test on a mount with a slow upload and a read back after a new mount (e2e_a_request_waits_for_a_held_step_while_slow_uploads_end_and_reads_back, e2e_a_request_waits_for_the_gate_behind_a_commit_with_slow_uploads_and_reads_back, e2e_a_write_that_waits_for_park_space_while_slow_uploads_end_completes_and_reads_back). Each test fails when its wait goes back to a fixed limit (GE1-GE6). No gap remains.

The WAIT-03 rest (production commit, replay Write/Release) and the deadline-less release gate wait are Phase 71 by decision and by its success criteria; they are not gaps of this phase.

---

_Verified: 2026-12-25T16:48:15Z_
_Re-verified: 2026-12-25T21:01:03Z (gap of truth 8 closed; HEAD `169fa951`)_
_Verifier: Claude (gsd-verifier)_
