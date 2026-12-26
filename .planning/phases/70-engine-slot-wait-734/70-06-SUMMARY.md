---
phase: 70-engine-slot-wait-734
plan: 06
subsystem: storage-engine writer, chunk-store front and FileWriter, slicefs mount tests
tags: [storage-engine, chunk-store, slicefs, slot-wait, window, eng-02]
status: complete

requires:
  - phase: 70-engine-slot-wait-734
    provides: "70-01: the ignored WINDOW test; 70-03: the one wait turn (slot_turn) and SlotWait; 70-05: Flight::events and slot_events"
provides:
  - "storage_engine::Put and Writer::try_put (doc hidden): a put that never waits for a slot; NoSlot changes nothing; a large object is tested before the compression"
  - "Writer::wait_slot_free and Writer::wait_slot_event (doc hidden), on the slot_turn of the put wait (claim, lost lease, close, stall, hand-back)"
  - "the front wrappers try_put, slot_events, wait_slot_free, wait_slot_event (pub(crate)); no wait on a hash-only or read-only front"
  - "the D-08 retry loop of the big-chunk cut: WINDOW is never held while a put waits for a slot"
  - "a test-only count of window copies in FileWriter (no static)"
affects: [70-07]

actuals:
  tokens: 43000
  tasks: 3
  commits: 6
plan_head_before: 96c23f3bb9d402d29adaf60fe419544c42306b29
plan_head_after: 08f38e350d812d233605450e1338349b39ec7b4b

tech-stack:
  added: []
  patterns:
    - "A lock that guards a shared buffer is held for one try only: wait before the lock, read the event count, try with no wait, let the lock go and wait for the next event"
    - "A hasher seam (a test ObjectHasher that waits in digest) holds a try at a known point under WINDOW, with no change of product code"
    - "The end of a slot wait is seen through Clock::wait_ends (the drop of the SliceScope) on a test clock"

key-files:
  created:
    - .planning/phases/70-engine-slot-wait-734/70-06-tdd-red.log
    - .planning/phases/70-engine-slot-wait-734/70-06-mutations.log
    - .planning/phases/70-engine-slot-wait-734/70-06-linux.log
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/lib.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/src/file.rs
    - crates/chunk-store/src/hash_only.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - .planning/phases/70-engine-slot-wait-734/deferred-items.md

key-decisions:
  - "70-06: try_put decides NoSlot through a may_wait switch of store_in (store_at); the early test of the large slots before the compression is an extra exit, and the switch is the real decision"
  - "70-06: the waits of the WINDOW loop reuse slot_turn, so the claim, lost lease, close, stall and hand-back rules and the .slice( line stay in one place"
  - "70-06: the front waits do nothing on a hash-only or read-only front (as wait_for_upload_slots); try_put on a hash-only front stores as put"
  - "70-06: the test of the claim step uploads on the threads of the puts (background_uploads false): with background uploads the kept error of the failed upload goes to the next try of the cut (D70-06-2)"
  - "70-06: M38 needs a new test (WINDOW free in wait_slot_event after a try that found no slot); the named test of 70-01 sees the cut in its pre-wait"

requirements-completed: [ENG-02]

duration: 75min
completed: 2026-12-26
---

# Phase 70 Plan 06: WINDOW is not held while a big-chunk cut waits for a slot Summary

**A big-chunk cut of `FileWriter` now waits for a free large slot before it takes `WINDOW`. It holds `WINDOW` only for the copy, the cut and one try of the put (`try_put`, a put that never waits). When the try finds no slot, the cut lets `WINDOW` go and waits for the next event outside it. One `SlotWait` counts the stall and the hand-back for the whole cut step. Two big-chunk writes on a mount now both hand back at 10 s. Before, the second write waited off the clock on the `WINDOW` lock. M38..M44 each turn a test red. The Linux suite (with the memory test of `WINDOW`) passes.**

## Performance

- **Duration:** about 75 min (most of it in the crate tests, the Linux suite and the loops).
- **Tasks:** 3 of 3.
- **Files:** 7 source and test files, 3 logs, 1 report file.

## Accomplishments

- **Task 1 (tracer):**
  - Engine (`writer.rs`):
    - `Put { Stored(ObjectId), NoSlot { large } }` and `try_put`.
    - `store_in` calls `store_at` with `may_wait`. With no wait, a full set of slots gives `NoSlot` before `slot_waits` moves, before any seal, pack number, entry or `fresh` change.
    - `wait_slot_free` and `wait_slot_event` run the turns of `slot_turn`, each with its own `SliceScope`.
    - `slot_free` is now the one slot test (also in `store_at`).
  - Front (`engine.rs`): `try_put` with the checks and counts of `put` (the counts move only on `Stored`), `slot_events`, `wait_slot_free`, `wait_slot_event`.
  - `file.rs`: the D-08 loop in the big-chunk branch of `cut`. The doc of `WINDOW` is rewritten.
  - The `WINDOW` test of Plan 70-01 runs (no ignore). The new end-to-end test `e2e_eng02_two_big_chunk_writes_on_a_mount_both_hand_back_at_10_s_and_read_back` passes.
- **Task 2:** 4 engine tests and 4 `file::tests` (see the behaviour list of the plan). The rig in `file.rs`:
  - a count-based turnstile;
  - a hasher seam;
  - a clock that keeps the names of the threads whose slot wait ended.
- **Task 3:** gates, the Linux suite, loops, and the mutation check. One more `WINDOW` test for M38.

## Red/green evidence

- `70-06-tdd-red.log`, block `# e2e before Task 1` (base `96c23f3b` plus the test): FAILED. The text is "no event: both big-chunk writes wait for a large slot on the clock (a write that waits for WINDOW behind the other does not)". The clock lists only one write in a slice wait. The other write waits on the `WINDOW` mutex.
- Task 2: Task 1 built the code first (the tracer), so the 8 new tests were green at once. The log has that run, and then one `# break:` block for each test, each red:
  - fresh before NoSlot;
  - the compression before the slot test;
  - a slot wait counted by a try;
  - `seen` ignored;
  - no claim;
  - no pre-wait;
  - a new `SlotWait` for each pass;
  - a retry after the busy result of the pre-wait.
- The first "new `SlotWait` for each pass" break left the race test green. The cut that lost gave its busy result from `wait_slot_event`, still with the `SlotWait` of its first pass. Commit `b822ae9a` makes that cut run a second pass (an ordinary upload end is an event that frees no large slot). Run 2 of the break is red: "cut-2 handed back at 16s".
- Hash-only front (deviation 1): the break "the front waits on a hash-only front" is red. The text is "a hash-only chunk store has no writer".

## Loops

| Binary | Parallel | Runs | Pass | Fail |
|---|---|---|---|---|
| `slicefs --lib patient_wait_tests::` (with the new e2e test) | 4 | 80 | 78 | 2, both `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` (#842, Phase 71; not fixed here) |
| `storage-engine --test upload_slots` | 4 | 40 | 40 | 0 |
| `chunk-store --test upload_slots` | 4 | 40 | 40 | 0 |
| `chunk-store --lib file::tests::` (before the M38 test) | 4 | 40 | 40 | 0 |
| `chunk-store --lib file::tests::` (with the M38 test, `87818fce`) | 4 | 40 | 40 | 0 |
| `chunk-store --lib file::tests::` (with the D70-06-2 guard, `cfbead09`) | 4 | 40 | 40 | 0 |

- The g839 failures had the known texts: "no event: the commit waits for the gate (no new reader gets in)" and "the commit ran". In each of these two module runs, the other 40 tests passed. The new e2e test failed 0 times in the 80 runs.
- The loops ran copies of the test binaries of `7f083b9b` (the second `file::tests` loop: `87818fce`).

## Mutation check (`70-06-mutations.log`)

| # | Break | Test | Result |
|---|---|---|---|
| M38 | the cut keeps the `WINDOW` guard across `wait_slot_event` | `file::tests::window_is_free_while_a_big_chunk_cut_waits_for_a_large_slot` (named) | **GREEN**: the cut of that test waits in the pre-wait, before `WINDOW` |
| M38 | same | `file::tests::window_is_free_while_a_cut_waits_after_a_try_that_found_no_slot` (new) | red: "WINDOW is held while the cut waits for an event after a try that found no slot" |
| M39 | the claim of `slot_turn` takes no pack (no claim in the turns of both waits) | `file::tests::a_big_chunk_cut_uploads_a_failed_large_pack_again_and_ends` | red: "the cut did not end after the large upload failed" |
| M40 | no pre-wait | `file::tests::a_big_chunk_cut_copies_the_window_once_while_the_large_slots_stay_full` | red: "copied its window more than once" |
| M41 | `try_put` adds the id to `fresh` before `NoSlot` | `eng02_try_put_gives_no_slot_and_changes_nothing` | red: "the later put did not store the object in one new large pack" |
| M42 | a new `SlotWait` for each pass | `file::tests::two_big_chunk_cuts_that_race_for_one_large_slot_count_the_hand_back_from_their_first_wait` | red: "cut-2 handed back at 16s" |
| M43 | `wait_slot_event` ignores `seen` | `eng02_wait_slot_event_returns_at_once_after_an_event_since_seen` | red: Timeout (1 h notify rig) |
| M44 | compression before the large-slot test | `eng02_try_put_of_a_large_object_gives_no_slot_before_the_compression` | red: "the try compressed the object before it found the large slots full" |

- 7 distinct `RESULT Mn: red` lines. The log also has one `RESULT M38: GREEN` line, with its cause.
- For the 70-07 tally: the named test of M38 did not go red, and the new test did (deviation 3).
- `git status --short -- crates` was empty after each row.

## Task Commits

1. **Task 1:** `ebe5e061` (feat: engine, front, loop, e2e test, red log, hash-only test).
2. **Task 2:**
   - `4df845e8` (test: the 8 tests and the rig);
   - `b822ae9a` (test: the race test runs a second pass);
   - `7f083b9b` (test: the red runs).
3. **Task 3:**
   - `87818fce` (test: the M38 test);
   - `08f38e35` (the mutation log, the Linux log, the reports).
4. **After the summary:** `cfbead09` (test: the D70-06-2 guard on the default tuning), and the docs commit that cites it.

## Gates

- Every test target of the four crates, one crate at a time (`cargo test -p <crate> --no-fail-fast`, each with a bound), at `7f083b9b`: 166 targets, 0 failed.
  - storage-engine: 47 targets, exit 0, 408 s. `--test upload_slots`: 30 passed, 0 ignored.
  - chunk-store: 15 targets, exit 0, 59 s. `--lib`: 88 passed, **0 ignored** (the `WINDOW` test runs). `front_bounded_memory`: 1 ignored (a long test, older than this phase).
  - slicefs: 14 targets, exit 0, 286 s. `--lib`: 822 passed, 0 ignored.
  - slicefs-cli: 90 targets, exit 0, 1003 s.
- `87818fce` adds one test to `chunk-store --lib` only. After it, `chunk-store --lib file::tests` gave 23 passed, and it ran 40 times in the loop.
- `git grep 'red until 70-' -- crates`: nothing (exit 1).
- `scripts/safety/clippy.sh` (stable): `CLIPPY result=ok`, `UNSAFE result=ok`. It ran at `7f083b9b` and again after `87818fce`.
- `scripts/safety/model.sh` (stable): exit 0 (1 passed, 12 passed). It ran at `7f083b9b`; the product code did not change after `ebe5e061`.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0).
- `bash scripts/storage-inventory.sh --gate`: exit 0 (unclassified=0). No new rule was needed.
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- Linux suite: `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` at `7f083b9b`. The log ends with `exit=0`, and it has 0 `test result: FAILED` lines (3646 passed, 33 ignored). The run is `cargo test -q --workspace`, so it includes `chunk-store/tests/file_writers_memory.rs` (8 writers with 16 MiB chunks, VmHWM below 512 MiB). The quiet output does not name each binary.
- `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml`: exit 0. No commit of this plan changes `crates/storage-engine/src/store.rs`.
- Acceptance greps:
  - `pub enum Put`: 1;
  - the `try_put` signature: 1;
  - `store.put(&win[..n])` in `cut`: 2;
  - `wait_slot_event(` in `cut`: 1;
  - `red until 70-06`: none;
  - `cfg(test)` before `window_copies`: 2;
  - `static .*COPIES`: 0.
- No FSKit run was needed: this plan changes no FUSE or FSKit path.

## The profile question of the plan

A supported profile can make the first pre-wait wait for a large slot that the chunk does not need. `ChunkProfile::new` accepts each power-of-two profile with `min < avg < max <= 16 MiB`, for example 256 KiB/1 MiB/4 MiB. A window above 1 MiB goes through `WINDOW`, and its first chunk can then be below `large_object_min` (1 MiB). The profiles of the owner (1/4/16 MiB) and of the tests (1/2/4 MiB) do not have this case: each chunk of the `WINDOW` path is at least 1 MiB. Also, a chunk that is a dedup hit waits for a large slot before its try finds the hit. The rule "at first: large" is not changed (plan rule). The wait ends by the rule of the slot wait. See D70-06-1 in `deferred-items.md`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical] The waits of the loop on a hash-only front**
- **Found during:** Task 1.
- **Issue:** the loop calls `wait_slot_free` and `slot_events` before `try_put`. Through `with_writer` these give the hash-only error, so a big-chunk file on a hash-only front would fail.
- **Fix:** the three front waits do nothing on a front with no writer that uploads, as `wait_for_upload_slots` does. New test `hash_only::tests::a_big_chunk_file_on_a_hash_only_front_gives_the_key_of_a_writer_front`, red with the guard removed.
- **Commit:** `ebe5e061`.

**2. [Rule 1 - Weak test] The race test did not see a new `SlotWait` for each pass**
- **Found during:** Task 2 (the break run).
- **Issue:** the cut that lost gave its busy result from `wait_slot_event` in its first pass. So a new `SlotWait` for each pass did not change the time.
- **Fix:** an ordinary upload end (an event that frees no large slot) sends that cut into a second pass. The test also waits for the cut on the clock before it steps (no 20 s real-time stall in the loop).
- **Commit:** `b822ae9a`.

**3. [Rule 1 - Weak test] M38 did not turn its named test red**
- **Found during:** Task 3.
- **Issue:** with the pre-wait, the cut of the `WINDOW` test of Plan 70-01 waits in `wait_slot_free`, before `WINDOW`. It never reaches `wait_slot_event`, where M38 keeps the guard.
- **Fix:** a new test, `window_is_free_while_a_cut_waits_after_a_try_that_found_no_slot`. A hasher seam keeps the try under `WINDOW` until a put of the test takes the slot. The try then finds no slot, and `WINDOW` must be free while the cut waits. Red with M38.
- **Commit:** `87818fce`.

**4. The rig of the claim test, and a guard on the default tuning**
- With background uploads, the error of the failed upload stays in `Flight::failed`. The next try of the cut gives it (`try_put` checks it as `put` does). So the claim test uploads on the threads of the puts (`background_uploads: false`). The rule "the next put or flush gives the kept error once" (#801) is not changed. See D70-06-2.
- A guard test on the default tuning proves this (commit `cfbead09`): `with_background_uploads_a_cut_that_uploads_a_failed_pack_again_gets_the_kept_error_once`. The cut takes the failed pack and uploads it again with no move of the clock. It then gets the kept error (not the busy result), the pack reads back, and a new cut of the same data stores the file. With no claim step it is red (`70-06-tdd-red.log`, last block). `chunk-store --lib`: 90 passed. `file::tests` ran 40 of 40 in a loop (4 in parallel). Clippy and both inventories passed again.

**5. TDD order**
- The plan makes Task 1 a tracer that builds the loop. So the Task 2 tests were green at once. Each rule has a `# break:` red run in `70-06-tdd-red.log`, as the plan allows.

**6. The four-crate `cargo test`**
- The orders of this run do not allow one four-crate `cargo test`. Each crate ran alone (see Gates).

### Not done (by rule)

- `state.advance-plan` was skipped (orchestrator instruction).
- No product timeout was raised, and no retry was added.
- #843 (the upload threads hold no clock track between the queue and the write) was not needed by these tests. It is not changed.

## Issues seen

- `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` failed in 2 of 80 module runs (4 in parallel). This is #842, Phase 71. It is not fixed here.
- No other failure in the loops, the crate runs or the Linux suite.

## Owner decisions needed

- None new that blocks. Two changes of behaviour for the owner to read (D70-06-1 and D70-06-2 in `deferred-items.md`; no data loss):
  - A big chunk that is a dedup hit now waits for a free large slot before its try finds the hit. The same is true for a chunk below `large_object_min` on a profile such as 256 KiB/1 MiB/4 MiB.
  - With background uploads, the kept error of a failed upload goes to the waiting cut itself (after it uploaded the failed pack again), so that write fails once.
- Not measured: the cost of a lost race. Each cut that loses a race copies and hashes its window under `WINDOW` again (RESEARCH A2 asked for a measure; this plan took none).

## Known Stubs

None.

## Threat Flags

None. The new engine calls (`Put`, `try_put`, `wait_slot_free`, `wait_slot_event`) are `#[doc(hidden)]` (D-15). The front wrappers are `pub(crate)`. No new global: the copy count is a `#[cfg(test)]` field of `FileWriter`.

## Next Phase Readiness

- ENG-02 is complete: the `WINDOW` test runs and passes, and so do the wake tests of Plan 70-05.
- Plan 70-07 can count M38..M44 from `70-06-mutations.log` (with the M38 note).

## Self-Check: PASSED

- Files: `writer.rs`, `lib.rs`, `engine.rs`, `file.rs`, `hash_only.rs`, `upload_slots.rs` (engine), `patient_wait_tests.rs`, `70-06-tdd-red.log`, `70-06-mutations.log` and `70-06-linux.log` exist.
- Commits `ebe5e061`, `4df845e8`, `b822ae9a`, `7f083b9b`, `87818fce` and `08f38e35` are ancestors of HEAD.
