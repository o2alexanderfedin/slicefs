---
phase: 70-engine-slot-wait-734
verified: 2026-12-26T16:47:33Z
status: human_needed
score: 9/10 must-haves verified (1 uncertain)
covered_files: [".planning/phases/70-engine-slot-wait-734/70-01-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-01-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-02-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-02-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-03-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-03-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-04-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-04-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-05-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-05-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-06-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-06-SUMMARY.md",".planning/phases/70-engine-slot-wait-734/70-07-PLAN.md",".planning/phases/70-engine-slot-wait-734/70-07-SUMMARY.md","crates/chunk-store/src/engine.rs","crates/chunk-store/src/file.rs","crates/chunk-store/src/hash_only.rs","crates/chunk-store/src/lib.rs","crates/chunk-store/tests/front_bounded_memory.rs","crates/chunk-store/tests/upload_slots.rs","crates/slicefs-cli/tests/patient_waits.rs","crates/slicefs-cli/tests/seed_existing_tests.rs","crates/slicefs-cli/tests/store_busy_tests.rs","crates/slicefs-cli/tests/stress_harness.rs","crates/slicefs-cli/tests/upload_slot_waits.rs","crates/slicefs/src/app.rs","crates/slicefs/src/config.rs","crates/slicefs/src/filesystem.rs","crates/slicefs/src/mount.rs","crates/slicefs/src/opener.rs","crates/slicefs/src/patient_wait_tests.rs","crates/slicefs/src/pool.rs","crates/slicefs/src/retry.rs","crates/storage-engine/src/busy.rs","crates/storage-engine/src/error.rs","crates/storage-engine/src/lib.rs","crates/storage-engine/src/stall.rs","crates/storage-engine/src/store.rs","crates/storage-engine/src/writer.rs","crates/storage-engine/tests/seal.rs","crates/storage-engine/tests/upload_slots.rs","docs/design/chunk-store.md","docs/design/clocks.md","docs/design/request-handling.md","docs/releases/whats-new.md","docs/user/config.md","docs/user/limits.md","scripts/docker-linux-test/run.sh"]
covered_digest: "v4:sha256:a7fc1d9c5783f04a25b84b539e59f297fdac8a3caabc220934a4e1208dcda8a3"
behavior_unverified: 0
overrides_applied: 0
decision_coverage:
  honored: null
  total: null
  not_honored: []
  note: "gate could not parse the D-NN bullets of 70-CONTEXT.md (format); D-01..D-15 checked by hand below"
human_verification:
  - test: "Push the branch (HEAD c6c88fc2 and later) and dispatch the Safety workflow on it. Or the owner accepts run 51957478210 (head 356b7374) as the coverage gate of the phase."
    expected: "COVERAGE floor=95.00 result=ok and all jobs green on a head that has the review-fix commits"
    why_human: "Plan 70-07 truth: the Safety workflow on the pushed phase branch gives COVERAGE result=ok. The only run (51957478210) is on 356b7374. After it, 15 commits changed 13 crate files (+458/-42, the review fixes). These commits are not pushed (branch is ahead 13). The verifier must not push or dispatch, and Safety does not run on push/PR."
---

# Phase 70: Engine slot wait (#734) Verification Report

**Phase Goal:** A put of a pack of many objects waits for an upload slot while uploads finish. It fails with `Busy` only when no upload ends for the stall limit, also on a slow disk or link.
**Verified:** 2026-12-26T16:47:33Z (branch `gsd/phase-70-slot-wait`, HEAD `c6c88fc2`, base `030a3894`)
**Status:** human_needed (one item: coverage gate on the final head)
**Re-verification:** No. This is the first verification.

## Goal Achievement

### Observable Truths

Truths 1-4 are the ROADMAP success criteria. Truths 5-9 are the checks that the orchestrator asked for, from CONTEXT D-01..D-15. Truth 10 is the one PLAN truth (70-07) that the rows above do not cover. The mapping of all PLAN truths is in the next section.

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 (ENG-01): on a fake backend and a manual clock, with an upload that ends every 59 s for 10 rounds, a put does not fail with `Busy`. With no upload end, it fails with `Busy` at exactly the stall limit. This is true for all three cases of `store_in`. The tests were red before the change. | VERIFIED | One wait for the three cases: `store_at` writer.rs:2189-2202 calls `slot_turn` for a full pack (case 1), a large object (case 2) and a seed writer (case 3). The old `background \|\| slot_backpressure` branch with `t.slot_wait` (base writer.rs:1942-1953) is gone. `slot_backpressure` is now only written (writer.rs:334, :1396). Tests `sc1_case{1,2,3}_*_ten_rounds_*` and `sc1_case{1,2,3}_*_busy_at_exactly_the_stall_limit_*` (storage-engine/tests/upload_slots.rs:672-751) pass in my run (31/31). Red on the base: `70-01-red-sc1.log` (case 1, both tests) and `70-01-red-engine.log` (the stall tests of cases 2 and 3). The ten-round tests of cases 2 and 3 are guards: the base waited with no limit, and the log shows `ok`. |
| 2 | SC2 (ENG-02): a waiting put wakes when an upload ends, when an upload fails, when the lease is lost and at `close()`. Each wake is tested by its event, with no clock move. | VERIFIED | Wake sites: upload end with Ok or an error at writer.rs:3497-3505 (`events += 1` under `flight`, then `notify_all` after the lock); a panic at writer.rs:516-522 (`Unwound`); a lost lease at writer.rs:636-640 (`HeldGuard::drop` releases `held` first, then `wake_slot_waiters`; every `held` lock goes through `Writer::held()`, writer.rs:1270-1271); close at writer.rs:1429-1431 and engine.rs:941/944. The tests use a 1 h stall and a 1 h wake cap with whole slices (`notify_rig`, upload_slots.rs:818-823), so only the notify can end the wait in time: `sc2_a_waiting_put_wakes_at_an_upload_end_*`, `*_upload_failure_*`, `eng02_a_lost_lease_wakes_the_waiter_by_its_notify`, `eng02_a_close_flag_wakes_the_waiter_by_its_notify`, front `sc2_close_wakes_a_waiting_put_and_returns`. All pass in my runs. |
| 3 | SC3 (ENG-02): while a put waits, the lease is renewed, `close()` returns, and another thread can take the global `WINDOW` lock. | VERIFIED | `sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods` (chunk-store/tests/upload_slots.rs:490; 12 of 12 renewals Ok), `sc3_a_renewal_does_not_wait_behind_a_put_that_waits_for_a_slot` (engine), `sc2_close_wakes_a_waiting_put_and_returns` (close returns Ok), and `file::tests::window_is_free_while_a_big_chunk_cut_waits_for_a_large_slot` and `window_is_free_while_a_cut_waits_after_a_try_that_found_no_slot` all pass in my runs. The code is the `WINDOW` loop at file.rs:344-370 (truth 7). |
| 4 | SC4 (ENG-03): with the mount's 10 s `slot_yield`, a waiting request goes to the retry queue, its thread is free, and the call does not fail; it finishes when a slot is free. A put on the engine alone, with the engine default, has no hand-back. | VERIFIED | `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back` (case 1) and `e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back` (case 2) check that `retry_or_park` returns at 10 s with no reply (`parked`), `slot_yields == 1`, the parked write gives `Ok(CHUNK)` after the first upload end, and a new mount reads the file back (patient_wait_tests.rs:2322-2420, :2474-2555). `eng03_a_large_put_and_a_backpressure_put_hand_back_in_a_scope` covers case 3. Engine default: `sc1_case1_*_ten_rounds` asserts `slot_yields() == 0` with no scope. All pass in my runs. |
| 5 | `Tuning::slot_wait` is gone. `Tuning::slot_stall` exists, with a default of 60 s, is set from `mount.stall_limit`, refuses 0, and a mount refuses a value above 66 s. | VERIFIED | No `Tuning::slot_wait` field: a grep finds only the counter `busy.slot_wait` and doc text. `slot_stall` field at store.rs:325, default `from_secs(60)` at store.rs:432. The test `Tuning::default().slot_stall == STALL_LIMIT_DEFAULT` is at opener.rs:351. The value comes from config at opener.rs:69 and :94-99 (a program value that is not the default stays; otherwise `stall_limit()`). The engine refuses 0 at writer.rs:1954-1955. The mount check is `check_slot_stall` at config.rs:270-278, called at mount.rs:1126, with a compile-time assert at config.rs:282. Tests: `the_slot_stall_of_a_mount_is_checked_against_the_pool_bound` and `a_mount_refuses_a_slot_stall_of_the_program_that_breaks_the_pool_bound` pass in my run. |
| 6 | Only a write, a flush or an fsync hands back, through `HandBack`. | VERIFIED | `HandBack` is a thread scope (stall.rs:130-155) that `slot_turn` reads (writer.rs:2402-2410). In production code, only `retry.rs` enters it: around `first()` at retry.rs:859 and around each parked attempt at retry.rs:765, with `park.slot_yield()` = `SLOT_YIELD` (10 s, retry.rs:230, :302). The production callers of `retry_or_park` are only flush, fsync and write (fuse_callbacks.rs:178, :235, :315). The other uses (fuse_callbacks.rs:1518, :1564; engine.rs:1128; file.rs:2462; mount.rs:4878) are in `#[cfg(test)]` modules. Test `e2e_eng03_a_release_on_a_mount_gets_no_hand_back_*` (`yielded == 0`) passes. |
| 7 | The big-chunk cut never waits while it holds `WINDOW`. | VERIFIED | file.rs:344-370: it waits before the lock (`wait_slot_free`), reads `slot_events` before the try, and calls `try_put` (writer.rs:1602-1628, which never waits). On `NoSlot` it runs `drop(win)` before `wait_slot_event` (file.rs:362-366). `wait_slot_event` keeps the claim step (re-upload of a failed pack) through `slot_turn` (writer.rs:2383-2387). The WINDOW tests in `file::tests` pass (24/24 in my run). |
| 8 | Request bounds: 70.2 s for a write, flush or fsync and 120.2 s for a release or truncate. The worst case is 133.2 s, below the 200 s watchdog, with a compile-time assert. | VERIFIED | pool.rs:47-58 (`SUBMIT_WAIT` doc: 70.2 s and 120.2 s, the 1 s slice, and the 66 s refusal), docs/design/request-handling.md:114-138 (both bounds and 66 + 66 + 0.2 + 1 = 133.2 s). Compile-time assert `2 * STALL_LIMIT_MAX + 2 < SUBMIT_WAIT` at config.rs:282 (134 < 200). |
| 9 | The release note names the rename, and every requirement test is un-ignored. | VERIFIED | docs/releases/whats-new.md:14-19 names `Tuning::slot_wait` -> `Tuning::slot_stall`, with no alias, the new meaning, the 60 s default, `mount.stall_limit` and the 0 / >66 s refusal. A grep of `#[ignore` in the four crates finds 29 markers. None names 70-, a plan, ENG or a slot test: all are older long, bench, child, spike or S3 tests. My runs report `0 ignored` for every Phase 70 test binary. |
| 10 | 70-07 PLAN truth: the Safety workflow on the pushed phase branch gives `COVERAGE floor=95.00 result=ok` before the merge. | UNCERTAIN | `gh run list --branch gsd/phase-70-slot-wait` shows one run: Safety 51957478210, success, head `356b7374` (`70-07-coverage.log`: workspace 95.44). After that head, 15 commits changed 13 crate files (+458/-42: WR-01, IN-03, IN-04, IN-05 and new tests). The local branch is 13 commits ahead of `origin`, so no CI run covers these commits. Most of the added lines are tests, so a large drop is unlikely, but no run proves it. A human must decide (see Human Verification). |

**Score:** 9/10 truths verified, 1 uncertain (0 present, behavior-unverified)

### PLAN must_haves.truths (7 plans) mapped to evidence

| Plan | Truth (short) | Status | Evidence |
|------|---------------|--------|----------|
| 70-01 | Criterion tests red on the base, logs saved; guards green | VERIFIED | `70-01-red-{sc1,engine,front,mount}.log` (read, not re-run) |
| 70-01 | Red tests committed with `ignore = "red until 70-NN"`; the tree stays green | VERIFIED (historical) | The markers are now all removed (truth 9). This is the intended end state, and the reason `verify.artifacts` misses the pattern. |
| 70-01 | ManualClock only; real-time bounds marked; time inventory gate | VERIFIED | `// real time:` lines in the test files; `70-REVIEW-FIX.md` records `time-inventory.sh --gate` exit 0 (read) |
| 70-02 | `HandBack::enter` RAII scope, nested, per thread | VERIFIED | stall.rs:130-155; unit tests at stall.rs:255-298 |
| 70-02 | Only callers with a park hand back; mount park `Some(SLOT_YIELD)` | VERIFIED | Truth 6 |
| 70-02 | Hand-back gives `Busy(yield)`, +1 `busy.slot_wait`, +1 `slot_yields`; parks and completes | VERIFIED | writer.rs:2402-2410; truth 4 |
| 70-02 | Rigs use a short hand-back, not `slot_wait`; retry.rs text names the hand-back | VERIFIED | retry.rs:41-45; `with_slot_yield` in the rigs; no `Tuning::slot_wait` anywhere |
| 70-03 | SC1 on the engine; one turn; stall wins a tie; wake cap `SLOT_WAKE` injectable | VERIFIED | Truth 1; writer.rs:281, :1416-1419; `eng01_a_tie_*`, `eng01_a_slot_wait_looks_again_at_the_wake_cap_*`, `eng01_the_default_wake_cap_is_one_second` pass |
| 70-03 | `flush` keeps its wait with no limit and reads no stall | VERIFIED | `flush_wait_slot` writer.rs:2336-2342; `eng01_a_flush_waits_past_the_stall_limit_for_its_uploads` passes |
| 70-03 | `Tuning::slot_stall` default 60 s, from `mount.stall_limit` unless the program changed it | VERIFIED | Truth 5 |
| 70-03 | Engine default has no hand-back; large and backpressure puts hand back in a scope | VERIFIED | Truth 4 |
| 70-03 | `seal.rs` tests rewritten, not deleted | VERIFIED | seal.rs +128/-63 in the diff; gates log storage-engine 569 passed (read) |
| 70-04 | Front, flusher, commit, release wait while uploads end; no hand-back for them | VERIFIED | `sc1_a_front_put_*`, `eight_file_writers_*`, `a_flusher_step_*`, `a_commit_waits_*`, `e2e_eng03_a_release_*` pass in my runs |
| 70-04 | Case-2 big-chunk write on a mount hands back at 10 s and completes | VERIFIED | Truth 4 |
| 70-04 | `Tuning` has no `slot_wait`; no code names it | VERIFIED | Truth 5 |
| 70-04 | `front_bounded_memory.rs`, `stress_harness.rs` rewritten; docs of `timed_out` / `with_progress` | VERIFIED | Both files are in the diff; chunk-store lib.rs:53-80 (text of `timed_out`) |
| 70-05 | Wakes at lost lease and close with no clock move; notify-only proofs; event counter; lost-lease wake after `held` | VERIFIED | Truth 2 |
| 70-05 | `close` sets the flag before its flush and clears it on failure; `flush` ignores the flag | VERIFIED | engine.rs:941-944; `sc2_a_failed_close_does_not_leave_the_front_closing`, `eng02_flush_does_not_read_the_close_flag` pass |
| 70-05 | Mount e2e: release ends at lease loss; front close wakes a put; data reads back | VERIFIED | `e2e_eng02_a_release_that_waits_for_a_slot_ends_at_the_lease_loss_*`, `e2e_eng02_close_of_the_mount_front_*` pass in my run |
| 70-05 | Lease renews and `close()` returns while a put waits | VERIFIED | Truth 3 |
| 70-06 | `WINDOW` free during the wait; D-08 loop; `try_put` changes nothing on `NoSlot`; claim step | VERIFIED | Truth 7; `eng02_try_put_*` tests pass |
| 70-06 | One-copy memory bound; Linux `file_writers_memory` below 512 MiB | VERIFIED (executor log) | `70-07-linux.log` line 2 and the summary line `passed=3648` (read, not re-run: Docker Linux) |
| 70-07 | Texts: stall rule, 10 s hand-back, other callers; slow-link floor; config.md D-02 sentence; constants rows | VERIFIED | docs/user/config.md:108; docs/user/limits.md:303-308; docs/design/request-handling.md:291-292 |
| 70-07 | Release note of the rename | VERIFIED | Truth 9 |
| 70-07 | Both request bounds; no `STORE_WAIT` | VERIFIED | Truth 8; grep finds no `STORE_WAIT` in docs/ or pool.rs |
| 70-07 | Design text: STALL-04 does not cover the slot wait; commit cut waits under the gate | VERIFIED | docs/design/request-handling.md:90-108 |
| 70-07 | Final gate: suites, clippy, loom, inventories, docs, Linux; no 70-01 test ignored; 44 mutations red | VERIFIED (executor logs + my re-count) | `70-07-gates.log`; 44 distinct `RESULT M*: red` |
| 70-07 | Safety coverage gate on the pushed phase branch | UNCERTAIN | Truth 10 |

### Required Artifacts (gsd `verify.artifacts` per plan)

| Plan | Result | Notes |
|------|--------|-------|
| 70-01 | 2/4 | Failed only on the patterns `ignore = "red until 70-0…"` in chunk-store/tests/upload_slots.rs and slicefs-cli/tests/upload_slot_waits.rs. These were the Wave 0 markers, and later plans had to remove them. Their absence is the intended end state (truth 9). Not a gap. |
| 70-02 | 3/3 | |
| 70-03 | 2/3 | Failed only on the pattern `store.t.slot_stall = self.stall_limit()` in opener.rs. The code is `store.t.slot_stall = StoreOpener::slot_stall(self)` (opener.rs:69). That helper gives `stall_limit()` for the default value and keeps a program value (D-02 precedence, review WR-01). This meets the intent. Not a gap. |
| 70-04 | 2/2 | |
| 70-05 | 3/3 | |
| 70-06 | 3/3 | |
| 70-07 | 5/5 | |

### Key Link Verification

`verify.key-links`: 13/13 verified (70-01 2/2, 70-02 2/2, 70-03 2/2, 70-04 1/1, 70-05 2/2, 70-06 2/2, 70-07 2/2). I also checked the main links in the code: park -> `HandBack::enter` -> `slot_turn` (truth 6); `App::open_store` -> `Tuning::slot_stall` (truth 5); `ChunkStore::close` -> `set_closing` -> `wake_slot_waiters` (truth 2); `FileWriter::cut` -> `try_put` / `wait_slot_event` (truth 7).

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real | Status |
|----------|------|--------|------|--------|
| `slot_turn` stall | `Store::progress` | `progress.fetch_add` at each upload end (writer.rs:3500) and at a panic (:519) | yes | FLOWING |
| `Tuning::slot_stall` of a mount store | `mount.stall_limit` | `HostPlaces::stall_limit()` -> opener.rs:94-99 -> :69 | yes | FLOWING |
| hand-back time | `RetryPark::slot_yield` | `SLOT_YIELD` set at park start (retry.rs:302) -> `Req.slot_yield` (:842) -> `HandBack::enter` (:765, :859) | yes | FLOWING |

### Behavioral Spot-Checks (run by the verifier, one binary at a time)

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| SC1, SC2, SC3 (engine), ENG-03 scope, tie, stop flag, try_put | `cargo test -p storage-engine --test upload_slots` | 31 passed, 0 failed, 0 ignored | PASS |
| SC1, SC2, SC3 (front) | `cargo test -p chunk-store --test upload_slots` | 6 passed, 0 ignored | PASS |
| `WINDOW` loop (D-08) | `cargo test -p chunk-store --lib -- file::tests` | 24 passed | PASS |
| SC4, ENG-01/02/03 end to end on a mount, slot_stall checks, park hand-back | `cargo test -p slicefs --lib -- patient_wait_tests::e2e_eng hand_back slot_stall slot_yield busy_text` | 11 passed, 0 ignored | PASS |
| Flusher and commit wait while uploads end; busy text | `cargo test -p slicefs-cli --test upload_slot_waits --test store_busy_tests` | 11 + 2 passed | PASS |

I did not run the full four-crate suite. That filter keeps the g839 test (#842) out.

### Executor Evidence Read (not re-run by the verifier)

- `70-01-red-*.log`: the criterion tests are red on base `030a3894`.
- Mutation logs `70-02..70-06-mutations.log`: 44 distinct `RESULT M*: red` (M1-M44, my recount). `D70-04-1-mutations.log` (M25a-d) and `70-REVIEW-FIX-mutations.log` (WR-01, IN-03, IN-04, IN-05; M-WR02 is an equivalent mutant, as the report states).
- `70-07-gates.log`: four crates green (storage-engine 569, chunk-store 216, slicefs 890, slicefs-cli 1291), clippy, loom models, and the inventories. `70-07-linux.log`: 3648 passed.
- `70-07-coverage.log`: Safety run 51957478210, `COVERAGE floor=95.00 result=ok` (workspace 95.44). This run is on head `356b7374`, 15 commits before HEAD. The review fixes after it changed 13 crate files (+458/-42). The coverage number thus does not include the review-fix code. `70-REVIEW-FIX-linux.log` ends with `exit=0`.

### Requirements Coverage

| Requirement | Source Plans | Description | Status | Evidence |
|-------------|--------------|-------------|--------|----------|
| ENG-01 | 70-01, 70-03, 70-04, 70-07 | No `Busy` while uploads finish; `slot_wait` replaced by the stall limit for all three cases | SATISFIED | Truths 1, 5 |
| ENG-02 | 70-01, 70-05, 70-06 | Wake on upload end, failure, lost lease, close; renewal not blocked; `WINDOW` not held | SATISFIED | Truths 2, 3, 7 |
| ENG-03 | 70-01, 70-02, 70-04 | Mount 10 s hand-back to the retry queue, the thread is freed, the call does not fail; no hand-back in the engine default | SATISFIED | Truths 4, 6 |

REQUIREMENTS.md maps no other ID to Phase 70. There are no orphaned requirements.

### Decisions (CONTEXT D-01..D-15, checked by hand)

The gate (`check.decision-coverage-verify`) returned `reason: could-not-parse`: the D-NN bullets have no `:` or ` — ` separator. The gate is non-blocking. I checked the decisions in the code:

- D-01: the order of one turn is in `slot_turn` (writer.rs:2375-2416). The caller does the free-slot test first (`store_at` :2189, `wait_slot_free` :1639, `wait_slot_event` :1656). Inside the turn: claim and re-upload of a failed pack (:2383-2387), then `LeaseLost` (:2389), then `Stopped` (:2392), then the stall `Busy(slot_stall)` with +1 on `busy.slot_wait` (:2395-2398), then the hand-back `Busy(y)` with +1 on `busy.slot_wait` and on `slot_yields` (:2402-2410). The stall comes before the hand-back, so a tie goes to the stall (test `eng01_a_tie_of_the_stall_and_the_hand_back_goes_to_the_stall`).
- D-02: truth 5. D-03: the wait reads the store-wide `Store::progress`, with a 1 s `SLOT_WAKE` cap (writer.rs:281, :2413).
- D-04: `slot_turn` does not read `StopFlag` (test `eng01_the_slot_wait_does_not_end_at_the_stop_flag`).
- D-05, D-06, D-07: truth 2. D-08: truth 7.
- D-10, D-11: truth 6. D-12: truth 8.
- D-13: `busy.slot_wait` counts at both exits. D-14: no new error variant; `Busy`, `Stopped` and `LeaseLost` are used.
- D-15: `try_put`, `Put`, `slot_events`, `wait_slot_event`, `SlotWait`, `HandBack`, `set_closing` and `slot_yields` are `#[doc(hidden)]`.

### Test Quality Audit

| Test file | Req | Active | Skipped | Circular | Assertion level | Verdict |
|-----------|-----|--------|---------|----------|-----------------|---------|
| storage-engine/tests/upload_slots.rs | ENG-01/02/03 | 31 | 0 | no | behavioral (result, exact clock reads, counters, read back) | OK |
| chunk-store/tests/upload_slots.rs | ENG-01/02 | 6 | 0 | no | behavioral | OK |
| chunk-store/src/file.rs tests (WINDOW) | ENG-02 | 24 run | 0 | no | behavioral (`WINDOW.try_lock` while waiting, copy counts) | OK |
| slicefs/src/patient_wait_tests.rs (e2e_eng*) | ENG-01/02/03 | 7 | 0 | no | behavioral end to end (park, reply, read back after a new mount) | OK |
| slicefs-cli/tests/upload_slot_waits.rs | ENG-01 | 2 | 0 | no | behavioral | OK |

Disabled tests on requirements: 0. Circular patterns: 0. Weak assertions: 0. The wake tests use a 1 h stall and a 1 h wake cap with whole slices, so a missing notify cannot pass through a periodic re-check (review IN-05 class).

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all 34 changed files) | - | `TBD\|FIXME\|XXX` | none found | - |
| crates/storage-engine/src/writer.rs | 334, 1396 | `slot_backpressure` is now only written and never read | Info | `wait_for_slots` is kept, and this is accepted. The flag no longer changes the behavior. |
| crates/storage-engine/src/writer.rs | 3390 | `LeaseLost` with no `held.lost = true` | Info | In `Writer::close(mut self)`, which owns the writer, so no put of this writer can wait. Not an IN-03-class gap. |

### Known and Accepted (not gaps)

- #842: g839 fails under load (Phase 71 criterion 7).
- #843 (open): upload threads do not hold a manual clock between the queue and the pack write. This is the product-side window that D70-04-1 leaves open. The rig cause of D70-04-1 is fixed (`rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends`, M25a-d). The ENG-03 case-2 e2e test passes in my run.
- `Writer::wait_for_slots` is kept. D70-06-1 and D70-06-2 are report-only. Review IN-01 and IN-02 are accepted.

### Human Verification Required

The product behavior needs no manual test. Each behavior-dependent truth (wakes, ordering, hand-back, stall) has a named test that passed in the verifier's own run. One process item is left:

#### 1. Coverage gate on the final head

**Test:** Push the branch and dispatch the Safety workflow on HEAD (`c6c88fc2` or later). Or the owner accepts run 51957478210 on `356b7374` as the coverage gate of the phase.
**Expected:** `COVERAGE floor=95.00 result=ok`, and all jobs green.
**Why human:** The only Safety run is 15 commits older than HEAD. The review fixes (+458/-42 in 13 crate files) are not pushed. The verifier may not push or dispatch, and Safety does not run on push or PR.

### Gaps Summary

No gaps. One item needs a human decision: the coverage gate of plan 70-07 has no run on a head with the review fixes. Each ROADMAP success criterion of Phase 70 and each of ENG-01, ENG-02 and ENG-03 holds in the code at HEAD `c6c88fc2`. The verifier ran the tests that prove them, and they pass. The two `verify.artifacts` misses are patterns that later plans had to change (the Wave 0 ignore markers, and the opener line that the WR-01 precedence rule replaced). They are not missing work.

---

_Verified: 2026-12-26_
_Verifier: Claude (gsd-verifier)_
