---
phase: 70-engine-slot-wait-734
plan: 04
subsystem: storage-engine Tuning, chunk-store front, slicefs mount and CLI tests
tags: [storage-engine, chunk-store, slicefs, slot-wait, stall, hand-back, eng-01, eng-03, manual-clock]
status: complete

requires:
  - phase: 70-engine-slot-wait-734
    provides: "70-01: the red tests and rigs; 70-02: HandBack, slot_yields, the park hand-back; 70-03: Tuning::slot_stall and the one stall turn"
provides:
  - Tuning has slot_stall and no slot_wait (owner decision O1, variant A, no deprecated field)
  - the six tests of 70-01 that 70-04 owns run green (front put, lease renewal, big-chunk write, release, flusher step, commit)
  - slot_yields asserts (big-chunk write +1; release, flusher step and commit +0)
  - the eight-writer guard now runs its case (the clock moves only while a writer waits for a slot)
  - the docs of chunk_store::timed_out, with_progress and ChunkStore::wait_for_upload_slots name the stall limit and the hand-back (D-14)
  - failure texts with the store state in the slow-backend rig of slicefs
affects: [70-05, 70-06, 70-07]

actuals:
  tokens: 8108
  tasks: 3
  commits: 9
plan_head_before: cbfbd45d324cc3075531225d1446ac85f7a36279
plan_head_after: 4183e9743d2c8dddc0199d80ad5bad226c7fa051

tech-stack:
  added: []
  patterns:
    - "A script event must not wait for the operation under test: while an event runs, the clock does not move"
    - "A guard on a manual clock moves the clock only while the thread under test waits on the clock (ManualClock::describe), and one look decides each step"
    - "An event wait of a rig puts the state (held writes with thread names, clock waits) in its failure text"

key-files:
  created:
    - .planning/phases/70-engine-slot-wait-734/70-04-mutations.log
    - .planning/phases/70-engine-slot-wait-734/deferred-items.md
  modified:
    - crates/storage-engine/src/store.rs
    - crates/chunk-store/src/lib.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/front_bounded_memory.rs
    - crates/chunk-store/tests/upload_slots.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/slicefs-cli/tests/upload_slot_waits.rs

key-decisions:
  - "70-04: M23 is applied in ChunkStore::with_writer (every write of the front goes through it), not only in ChunkStore::put: a break only in put would not reach the release and the flusher step, which write through put_chunks and put_kind"
  - "70-04: the big-chunk e2e uses helpers with no hand-back (Helpers::start_waiting): with the 150 ms rig hand-back, the helpers of large objects (background uploads) handed back at each clock step (slot_yields 59, not 1)"
  - "70-04: ENG-01 is marked complete; ENG-03 is not, because its case-2 e2e test has an open flake (deferred-items D70-04-1)"

requirements-completed: [ENG-01]  # ENG-03 not marked: open flake of its case-2 e2e test (2 of 88 module runs under heavy load), see deferred-items.md

duration: 300min
completed: 2026-12-26
---

# Phase 70 Plan 04: The slot-wait switch outside the engine Summary

**`Tuning::slot_wait` is gone. The front, mount and CLI tests of 70-01 run green: a big-chunk write on a mount hands back at 10 s, parks and reads back; a release, a flusher step and a commit wait while uploads end, with no hand-back. M23 and M24 turn their named tests red.**

## Performance

- **Duration:** about 5 h. Most of the time went to the full-suite runs and to the flakes below.
- **Tasks:** 3 of 3
- **Files:** 8 source and test files, 2 planning files

## Accomplishments

- Task 1: the ignore of the six tests that 70-04 owns is removed. All six pass.
  - `slot_yields` asserts: the big-chunk write +1 (read when the first attempt returned); the release, the flusher step and the commit +0.
  - The release e2e: the put of the release uploads its pack on its own thread. A diagnostic run showed that the re-armed hold at 59 s caught that upload off the clock. See deviations 1 and 4 for the final shape.
  - The big-chunk e2e: its helpers have no hand-back (deviation 2).
- Task 2: `Tuning` has no field `slot_wait` and no default line for it. The doc of `slot_stall` still says that it replaces the fixed wait of `slot_wait` of earlier releases.
  - `front_bounded_memory.rs`: no zero slot wait, no `mut`. The comment says the stall rule of a batch writer.
  - `stress_harness.rs`: the virtual time of a run stays below `slicefs_cli::retry::SLOT_YIELD`. The comment and the panic text name it.
  - The docs of `timed_out`, `with_progress` and `wait_for_upload_slots` name the stall limit and the hand-back (D-14).
- Task 3: the gates and the mutation check (see below).

## Red/green evidence

- On the base of this plan (`cbfbd45d`), with the ignores removed: 5 of the 6 tests passed at once. The release e2e failed: "ManualClock::advance: after 60s of real time, at 60s: loop the closure of drive ... has not finished its pass". A print in the hold of the slow backend showed the test thread (the release) in a held write. That is a rig problem (deviation 1), not a product problem.
- The six tests went red on the phase base `030a3894` (70-01 red logs).
- Loops after the fixes:
  - `e2e_eng03_` tests: 15 of 15 runs alone and 5 of 5 runs in parallel mode were green.
  - The release e2e (final shape): 15 runs alone and 24 runs with 8 in parallel were green.
  - `slicefs-cli --test upload_slot_waits`: 10 of 10 green.
  - `chunk-store --test upload_slots` (with the new eight-writer guard): 15 of 15 green.

## Mutation check (`70-04-mutations.log`)

| # | Break | Test | Result |
|---|---|---|---|
| M23 | `ChunkStore::with_writer` enters `HandBack::enter(Some(10 s))` (a hand-back for every caller of the front) | `e2e_eng03_a_release_on_a_mount_gets_no_hand_back_and_waits_while_uploads_end` and `a_flusher_step_waits_for_a_slot_while_uploads_end` | red: "the release gave Err(5) after 10s", "the step was busy after 10s ... busy: 1". The run was on base `8dd54b65` and again on the final base `71883767` |
| M24 | every case of the turn gives `Busy(10 s)` 10 s after its first turn, and its slice ends there | `eight_file_writers_with_big_chunks_store_all_while_uploads_end_every_59_s` | red on `8dd54b65`: "writer 1 gave ... waited 10 s for a free upload slot of a pack". The same break ran 8 more times, and all 8 runs were red |

- The first M24 run (base `a9fba9a4`) was not red. The log keeps it as a history note. The cause and the fix are in deviation 3.
- The tree under `crates/` was clean after each row. Each break was undone with `git checkout -- <file>` on committed code.

## Task Commits

1. **Task 1: the six tests green, the yields asserts** - `eab32ca7` (test)
2. **Task 2: remove `Tuning::slot_wait`, move the old-rule tests, front docs** - `a9fba9a4` (feat)
3. **Task 3: gates and mutations**
   - the eight-writer guard runs its case: `8dd54b65` (test)
   - the mutation log: `2ebb3b2c`, `4183e974` (test)
   - the release e2e does not freeze the clock: `70476ed2` (test)
   - the failure texts with the state: `8f8019ad`, `cbb92b6b`, `71883767` (test)

## Gates

- Every test target of the four crates ran one at a time, in this order: storage-engine, chunk-store, slicefs, slicefs-cli, and `each_step` last. Base: `2ebb3b2c`. 156 of 157 targets had exit 0. The one failure was `slicefs --lib`: the release e2e failed once (deviation 4). After the fix, `cargo test -p slicefs --lib` at the final HEAD `4183e974` gave 818 passed, 0 failed, 0 ignored.
- The ignored counts are exactly the counts of the plan:

| Binary | Ignored | Expected |
|---|---|---|
| `storage-engine --test upload_slots` | 1 (16 passed) | 1 (lost lease, 70-05) |
| `storage-engine --test seal` | 0 (30 passed) | 0 |
| `chunk-store --test upload_slots` | 1 (3 passed) | 1 (close, 70-05) |
| `chunk-store --test front_bounded_memory` | 1 (2 passed) | 1 (long test) |
| `chunk-store --lib` | 1 (82 passed) | 1 (`WINDOW`, 70-06) |
| `slicefs --lib` (holds `patient_wait_tests`) | 0 (818 passed) | 0 |
| `slicefs-cli --test upload_slot_waits` | 0 (2 passed) | 0 |
| `slicefs-cli --test store_busy_tests` | 0 (11 passed) | 0 |
| `slicefs-cli --test patient_waits` | 0 | 0 |

- `each_step`: 11 passed in 250 s.
- `scripts/safety/clippy.sh` (stable), run after the last code commit: `CLIPPY result=ok`, `UNSAFE result=ok`.
- `cargo check --workspace --all-targets`: ok. The only warnings come from the vendored `fuser`, and they were there before this plan.
- At the final HEAD: `scripts/time-inventory.sh --gate` exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0). `bash scripts/storage-inventory.sh --gate` exit 0. `scripts/fault-ledger.sh --strict` gave `LEDGER ok rows=22`.
- `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml`: exit 0.
- Acceptance greps:
  - `red until 70-04`: none.
  - The field gate: 0 lines. At the base of this plan it gave 5 lines, not 18, because 70-02 and 70-03 had moved the others.
  - `pub slot_wait: Duration`: 0. `Duration::ZERO` in `front_bounded_memory.rs`: 0. `SLOT_YIELD` in `stress_harness.rs`: 4. `` slot_wait` of the engine `` in `lib.rs`: 0.
  - `slot_yields()` in `patient_wait_tests.rs`: 8. It was already 4 at the base, so this grep proves little. The real checks are the new asserts.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug in a test rig] The release e2e held the release's own upload off the clock**
- **Found during:** Task 1
- **Issue:** at 59 s, `end_one_upload` ended the hold and armed it again. The put of the release took the freed slot and uploaded its pack on the release thread, into the hold. That is a wait off the clock, so `drive` could not settle. A print in `SlowBackend::before_write` showed the test thread in the hold.
- **Fix (first shape, `eab32ca7`):** the event at 59 s kept the disk free until the release returned. This was the shape of the 70-02 tracer. Deviation 4 replaced it.

**2. [Rule 1 - Bug in a test rig] The big-chunk helpers handed back at each step**
- **Found during:** Task 1 (the new `slot_yields == 1` assert read 59)
- **Issue:** the helpers put large objects, and those uploads run in the background. So a helper does not wait in a held upload; it waits for a slot. With the 150 ms rig hand-back, each helper handed back at each clock step.
- **Fix:** `Helpers::start_waiting` (no hand-back scope). The big-chunk e2e uses it. The assert stays `== 1`.
- **Commit:** `eab32ca7`

**3. [Rule 1 - Bug in a test] The eight-writer guard of 70-01 did not run its case**
- **Found during:** Task 3 (M24 was not red)
- **Issue:** a print in `slot_turn` showed that no writer reached the slot wait. The script freed each held upload at once, and the clock moved while the writers cut and hashed off the clock. So the old fixed wait could not fail the test. The 70-01 claim "passed on the base: a guard" held only because no writer waited.
- **Fix:** the clock moves 59 s only while a `file-writer-*` thread waits on the clock (`ManualClock::describe`). One look decides each step: a first version looked twice, broke the loop between two slices of one wait, and hung. Writers give their `Result` back (no `unwrap` on the thread). A new assert checks that at least one step ran.
- **Commit:** `8dd54b65`

**4. [Rule 1 - Flake seen once] The release e2e failed once in the first full-suite run**
- **Found during:** Task 3 (the `slicefs --lib` gate)
- **Issue:** "no event: the release returned after the held uploads ended". The event at 59 s waited 10 s of real time for the release, with the clock stopped. The release returned only after the clock moved again. **The cause is not confirmed.** The failure did not come again in about 70 runs alone or in parallel. A wait of the release on the clock is likely: while an event runs, the clock does not move.
- **Fix:** the event at 59 s ends the holds, stops the helpers and does not wait for the release. After that no upload is held and no helper puts, so the release cannot wait in a held upload and no helper hands back. The asserts are the same (`Ok`, `at >= 59 s`, yields 0).
- **Commit:** `70476ed2`. M23 ran again on the final base: red.

**5. Diagnostics in the slow-backend rig (no assert changed)**
- `rt::until_with` and `SlowBackend::state()` (hold flag, held writes with thread names, clock waits) are in the failure text of the event waits of `end_held_uploads` and `end_one_upload`, and of the big-chunk e2e (at the reply, or when no reply comes in 240 s).
- **Commits:** `8f8019ad`, `cbb92b6b`, `71883767`

**6. M23 is applied in `ChunkStore::with_writer`, not in `ChunkStore::put`**
- The plan names `ChunkStore::put`. The release and the flusher step write through `put_chunks` and `put_kind`, so a break only in `put` does not reach them. `with_writer` is the one way into the writer for every write of the front, so a break there is a hand-back for every caller. The log header says this.

### Open items (deferred-items.md)

- **D70-04-1 (owner item): an open flake in `e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back`.**
  - It failed 2 times in 88 runs of the whole `patient_wait_tests` module (4 processes in parallel). It did not fail in 48 runs alone.
  - Run 1: EIO at 216 s, "stayed busy for 206 s (19 new tries)". Run 2: no reply in 240 s.
  - Both failures are in virtual time. After the disk is free at 150 s, both large slots stay full and no upload of the store ends.
  - The cause is not known. The new failure text gives the store state next time.
  - This plan changed the helpers of this test (deviation 2). It is not known if the flake was there before.
  - Because of this, ENG-03 is **not** marked complete.
- **D70-04-2: real-time event bounds failed once each under heavy load.** These tests were not changed by this plan. Each passed alone and in loops.
  - `store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted`: 30 s ctl bound, with two test processes running.
  - `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move`: 10 s event bound, with 4 module processes in parallel.
  - `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (69-01): "the helpers fill both upload slots again", in a full lib run alone. 32 runs alone passed.

## Needs an owner decision

1. **ENG-03:** keep it open until D70-04-1 is understood, or accept it with the flake on record.
2. **D70-04-1:** fix it in this phase (70-05 and 70-06 touch the same rigs) or open an issue.
3. **D70-04-2:** three older tests fail at real-time bounds under heavy load. Raising a bound is not allowed. They need a cause fix or an issue.

## Known Stubs

None.

## Threat Flags

None. The public API change (`Tuning::slot_wait` removed) is T-70-21 of the plan. The owner chose the compile error, and 70-07 writes the release note.

## Next Phase Readiness

- 70-05 owns `sc2_close_wakes_a_waiting_put_and_returns` and the lost-lease test. 70-06 owns the `WINDOW` test. All are still ignored.
- 70-07: the design docs (`chunk-store.md`, `clocks.md`, `request-handling.md`) still name `Tuning::slot_wait`. The 70-07 plan lists these lines.
- `state.advance-plan` was skipped (orchestrator instruction).

## Self-Check: PASSED

- Files: `store.rs`, `lib.rs`, `engine.rs`, `front_bounded_memory.rs`, `upload_slots.rs` (chunk-store), `patient_wait_tests.rs`, `stress_harness.rs`, `upload_slot_waits.rs`, `70-04-mutations.log` and `deferred-items.md` exist.
- Commits `eab32ca7`, `a9fba9a4`, `8dd54b65`, `2ebb3b2c`, `70476ed2`, `8f8019ad`, `cbb92b6b`, `71883767` and `4183e974` are ancestors of HEAD.
