---
phase: 70-engine-slot-wait-734
plan: 03
subsystem: storage-engine slot wait, slicefs store factory
tags: [storage-engine, slicefs, slot-wait, stall, hand-back, eng-01, eng-03, manual-clock]
status: complete

requires:
  - phase: 70-engine-slot-wait-734
    provides: "70-01: Turnstile, the two-writer rig, the SC1 tests; 70-02: HandBack, slot_yields, the park hand-back, rigs on a short hand-back"
provides:
  - Tuning::slot_stall (public, default 60 s = STALL_LIMIT_DEFAULT)
  - App::open_store sets slot_stall from mount.stall_limit (a program value other than the engine default stays)
  - SlotWait (doc(hidden)), SLOT_WAKE (1 s), Writer::set_slot_wake / slot_wake (doc(hidden), per writer, DI)
  - one wait turn (slot_turn) for the three cases of store_in: claim, stall over Store::progress (observe, no stop flag), hand-back, slice capped by the wake cap
  - flush keeps its wait with no limit (flush_wait_slot); a flush slot wait counts in Writer::slot_waits
  - seal.rs tests moved to the stall rule (D-17)
affects: [70-04, 70-05, 70-06, 70-07]

actuals:
  tokens: 23136
  tasks: 4
  commits: 8
plan_head_before: 3665b519abb0c576ff8394aad77882e1c4ba7c3a
plan_head_after: 43501d832b2959bc99c84663bf6455291509f0e2

tech-stack:
  added: []
  patterns:
    - "One SlotWait value for the whole put: the Stall and the hand-back start at the first wait turn and stay across turns and across a re-upload that the waiter runs"
    - "Slice line: scope.slice(left).min(self.slot_wake()) on the condvar line (time-inventory class clock); the true left goes to the clock, the cap only limits real time"
    - "Progress in a LargeGate rig: a second writer puts a small object and flushes; its small pack passes the gate"

key-files:
  created:
    - .planning/phases/70-engine-slot-wait-734/70-03-tdd-red.log
    - .planning/phases/70-engine-slot-wait-734/70-03-mutations.log
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/error.rs
    - crates/storage-engine/src/busy.rs
    - crates/slicefs/src/opener.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/storage-engine/tests/seal.rs
    - crates/slicefs-cli/tests/seed_existing_tests.rs

key-decisions:
  - "70-03: the turn sets the start of the stall and of the hand-back at the top of the first turn, before the claim step, so a first turn that uploads a failed pack does not move the start later"
  - "70-03: Writer::wait_for_slots keeps its flag and its public call (ChunkStore::wait_for_upload_slots uses it, so its removal is an API decision for the owner); the three cases now share one rule, so no production code reads the flag"
  - "70-03: a flush that waits for a slot counts one turn in Writer::slot_waits, so a test can see that the flush is at its wait (the flush wait reads no clock)"
  - "70-03: the long-seed rig of seed_existing_tests sets slot_stall above all virtual time of its hooks; its clock jumps are not the time of its real uploads"

requirements-completed: []  # ENG-01 and ENG-03 are not marked: the front, mount and CLI tests of Plan 70-01 that Plan 70-04 owns are still ignored.

duration: 97min
completed: 2026-12-26
---

# Phase 70 Plan 03: One stall turn for the engine slot wait Summary

**The fixed 10 s slot wait is gone. All three cases of `store_in` use one wait turn. The turn gives `Busy` only when `Store::progress` does not move for `Tuning::slot_stall` (60 s, from `mount.stall_limit`), or at the hand-back of a caller with a park. A slice blocks at most the wake cap of the writer (1 s, injected per writer).**

## Performance

- **Duration:** about 97 min
- **Started:** 2026-12-26T04:12:23Z
- **Completed:** 2026-12-26T05:49Z
- **Tasks:** 4 of 4
- **Files:** 10 source and test files, 2 logs

## Accomplishments

- `store.rs`: the public field `Tuning::slot_stall` (default 60 s), with a full doc. The doc of `slot_wait` now says that no code reads it (Plan 70-04 removes it). The docs of `large_seals_in_flight` and `background_uploads` name the stall rule and not the old wait.
- `writer.rs`:
  - `SlotWait` (stall and hand-back start), `SLOT_WAKE` = 1 s, and `Writer::set_slot_wake` / `slot_wake`. These have no global and no static.
  - `slot_turn` does one turn in this order: claim of a failed pack of the same kind, then the stall (`Stall::observe` over `Store::progress`, with no stop flag), then the hand-back. Then it waits one slice.
  - Cases 1, 2 and 3 call the same turn. `HandBackEnd` and the fixed deadline are gone.
  - `wait_slot` became `flush_wait_slot`. It is the wait of `flush` only, with no limit, no clock and no hand-back.
- `error.rs` and `busy.rs`: the docs of `Error::Busy` (D-14) and of `busy.slot_wait` now name both exits (D-13).
- `opener.rs`: `open_store` sets `slot_stall` from `HostPlaces::stall_limit()`, by the `prepare` rule. Its doc names this. There are three new unit tests.
- Tracer e2e: `e2e_eng01_the_stall_limit_of_the_config_ends_the_slot_wait_of_a_release_on_a_mount`. A config stall limit of 7 s ends the slot wait of a release on a mount at 7 s (one step of the clock). `busy.slot_wait` goes up by 1. There is no hand-back. `slow_mount_on(config, tuning)` is new.

## TDD red evidence (`70-03-tdd-red.log`)

On the Task 1 code (commit `18046b8c`), the new tests ran before the cases 2 and 3 code:

| Test | Result on the Task 1 code |
|---|---|
| `sc1_case2_a_large_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | FAILED: "the put does not wait on the clock" (case 2 waits off the clock with no limit) |
| `sc1_case3_a_backpressure_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | FAILED: the same reason (case 3) |
| `eng03_a_large_put_and_a_backpressure_put_hand_back_in_a_scope` | FAILED: the same reason (case 2 has no hand-back) |
| the other new engine tests and the three opener tests | ok (Task 1 already had the turn of case 1 and the config wiring) |

On the phase base `030a3894`, the case-1 tests were red (`70-01-red-sc1.log`, `70-01-red-engine.log`). The tracer check: with `open_store` not setting the value, the tracer failed (the drive limit of the clock, 28 s, was reached, as the 60 s stall had not ended).

## Mutation check (`70-03-mutations.log`, base `4b79b900`)

| # | Break | Test | Result |
|---|---|---|---|
| M8 | the stall gets the limit + 1 ns | `sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | red (read at 60.000000001 s, not 60 s) |
| M9 | `observe` with one fixed count (the stall never restarts) | `sc1_case1_a_put_waits_through_ten_rounds_of_store_progress` | red (`Busy(60s)` in round 2) |
| M10 | the hand-back is checked before the stall | `eng01_a_tie_of_the_stall_and_the_hand_back_goes_to_the_stall` | red (`slot_yields` 1, not 0) |
| M11 | `Stall::check` with the stop flag | `eng01_the_slot_wait_does_not_end_at_the_stop_flag` | red (the put left at its first turn) |
| M12 | the slice ignores the wake cap | `eng01_a_slot_wait_looks_again_at_the_wake_cap_of_the_writer` | red (1 turn, no second look) |
| M13 | case 2 keeps the wait with no limit | `sc1_case2_..._stall_limit_with_no_progress` | red (waits off the clock) |
| M14 | case 3 keeps the wait with no limit | `sc1_case3_..._stall_limit_with_no_progress` | red (waits off the clock) |
| M15 | no claim step | `sc2_a_waiting_put_wakes_at_an_upload_failure_and_uploads_the_pack_again` | red (no end at the failure) |
| M16 | `open_store` does not set the config value | `opener::tests::the_stall_limit_of_the_config_reaches_each_store_of_an_app` | red (60 s, not 30 s) |
| M17 | `open_store` also overwrites a program value | `opener::tests::a_stall_limit_that_the_program_set_in_its_tuning_stays` | red (30 s, not 7 s) |
| M18 | `flush` waits on the turn | `eng01_a_flush_waits_past_the_stall_limit_for_its_uploads` | red (`Busy(60s)` at 60 s) |
| M19 | the hand-back only in case 1 | `eng03_a_large_put_and_a_backpressure_put_hand_back_in_a_scope` | red (case 2 no hand-back at 10 s) |
| M20 | case 2: one fixed count | `sc1_case2_a_large_put_waits_through_ten_rounds_of_store_progress` | red (`Busy(60s)` in round 2) |
| M21 | case 3: one fixed count | `sc1_case3_a_backpressure_put_waits_through_ten_rounds_of_store_progress` | red (`Busy(60s)` in round 2) |
| M22 | the count is the in-flight packs of the writer, not `Store::progress` | `sc1_case1_a_put_waits_through_ten_rounds_of_store_progress` | red (`Busy(60s)` in round 2) |

There are 15 distinct `RESULT Mn: red` lines. The tree under `crates/` was clean after each row. Each break was undone with `git checkout -- <file>` on committed code.

## Task Commits

1. **Task 1 (tracer): slot_stall, the turn, case 1, the config wiring, the e2e** - `18046b8c` (feat)
2. **Task 2: cases 2 and 3 on the turn, the rules, the docs, the red log** - `6f367a64` (feat)
3. **Task 3: seal.rs tests moved to the stall rule** - `46dc3fe5` (test)
4. **Task 4: gates and mutations**
   - the long-seed rig fix: `12e8dbbf` (test)
   - the flush guard: `81d1d652`, `8c046b3a` and `4b79b900` (test; `4b79b900` adds one count in `flush`)
   - the mutation log: `43501d83` (test)

## Gates

- Tests of the four crates (one target at a time, `each_step` last), at commit `46dc3fe5`:
  - `storage-engine`: lib 161 and every test binary passed. `seal` 30, `upload_slots` 16 passed and 1 ignored (the lost-lease test of 70-05), `each_step` 11 (351 s).
  - `chunk-store`: lib 82 passed and 1 ignored. `upload_slots` 1 passed and 3 ignored (70-04, 70-05, 70-06). All other binaries passed.
  - `slicefs`: lib 816 passed and 2 ignored (the two e2e tests of 70-04). All other binaries passed.
  - `slicefs-cli`: all binaries passed except `seed_existing_tests` (2 of 9 failed; see Deviation 2). After the fix it passed 10 of 10 runs. `upload_slot_waits` has 2 ignored (70-04).
- Commit `4b79b900` adds one line to production `flush` (a count in `slot_waits`). The full four-crate run was before it, so this summary does not say that the four crates pass at HEAD. After it: `storage-engine --lib` 161, `--test seal` 30, `--test upload_slots` 16 + 1 ignored, `chunk-store --test upload_slots --test front_bounded_memory` green. Only `seal.rs` and `upload_slots.rs` read that count.
- I ran the binaries of the same class as `seed_existing_tests` 5 times each, with no failure in 65 runs: `seed_parallel`, `seed_repeat`, `collector`, `gc_cli`, `lease`, `follow`, `mount_roots`, `tar_view`, `fixed_commit_mount`, `lock_free_io`, `stress_harness`, `store_busy_tests` and `patient_waits`. The only other rig with an `after_file` hook (a clock jump while a seed uploads) is `seed_repeat_tests`, which is in this list. Not looped (one green run each): `rehash_tests` (about 240 s; its two `drive` calls move the clock around a collector round and a mount start, not around a seed) and the lib tests of `seed.rs` and `import.rs` (they do not move the clock).
- `scripts/safety/clippy.sh` (stable): `CLIPPY result=ok`, `UNSAFE result=ok`. I ran it two times, the second time after the last code commit.
- `scripts/safety/model.sh` (stable, at `81d1d652`): `MODEL crate=chunk-store passed=1`, `MODEL crate=slicefs passed=12`, `MODEL ok`. This proves the `cfg(loom)` build with the new engine. The engine wait itself has no loom model.
- `cargo check --workspace --all-targets`: ok.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0). `bash scripts/storage-inventory.sh --gate`: exit 0. `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml`: exit 0.
- Acceptance greps:
  - Task 1: `pub slot_stall: Duration` 1, `pub struct SlotWait` 1, `.slice(left).min(self.slot_wake())` 1, `set_slot_wake` 1, `store.t.slot_stall = self.stall_limit()` 1, `deadline` in `store_in` 0, case-1 ignores 0.
  - Task 2: `wait_slot(fl, large, None)` in `store_in` 0. `slot_turn`/`slot_stall`/`HandBack` in `flush` 0. `.stop` in `slot_turn` 0. "no time limit" in the doc of `wait_for_slots` 0.
  - Task 3: the `slot_wait` field grep of `seal.rs` 0 lines.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Four more `seal.rs` tests encoded the old rule**
- **Found during:** Task 3
- **Issue:** `background_uploads_keep_the_large_slot_bound` and the helper `held_puts` asserted "a wait for background uploads is not on the clock" (`manual.next_deadline().is_none()`). The helper is used by `a_small_budget_still_gives_two_large_slots`, `an_explicit_large_slot_count_wins_over_the_budget` and `the_large_bytes_in_flight_stay_in_the_budget`. The research table did not list them.
- **Fix:** each test now waits (event poll) until the case-2 wait is on the clock (`next_deadline().is_some()`). Their docs say this.
- **Commit:** `46dc3fe5`

**2. [Rule 1 - Bug] The long-seed rig of `seed_existing_tests` failed at the new stall of case 3**
- **Found during:** Task 4 (2 of 9 tests failed in the suite. Then 2 of 3 runs of the binary failed. Alone, the test passed.)
- **Issue:** the `after_file` hook moves the `ManualClock` by 120 s and drives a collector round, while the seed jobs upload in real time, off the clock. A job put that waits for a slot (case 3, `wait_for_upload_slots`) saw 60 s of virtual time with no upload end. The error was "the chunk store waited 60 s for a free upload slot of a pack". This is a rig problem: the virtual clock of the rig is not the time of the uploads. On the system clock, uploads and time go together, so no product code changed.
- **Fix:** `long_tuning()` sets `slot_stall = (STEP + expire + 4 x poll) x LONG_FILES`. That is above all the virtual time that the hooks can move. A comment gives the reason. This is a rig value, and D-02 keeps it. No product limit changed. Then 10 of 10 runs of the binary passed.
- **Note for the owner:** this sets a wait limit in a test rig. The cause (clock jumps while uploads run off the clock) cannot be fixed in the product.
- **Commit:** `12e8dbbf`

**3. [Rule 1 - Bug] The flush guard (M18) could pass by a race**
- **Found during:** Task 4 (M18 was not red in 2 runs)
- **Issue:** the flush wait reads no clock, so the test could not see when the flush thread reached it. The clock steps ran before the flush thread was at its wait.
- **Fix:**
  - First, a start event and a loop that moves the clock 3 stall limits past the first clock read of the flush. This was still not enough (1 more run was not red).
  - Then a flush that waits for a slot counts one turn in `Writer::slot_waits`. That count is for tests and counts, and its doc now names a flush. The guard waits for this count before the clock moves. After this change, 5 of 5 extra M18 runs and the full run were red. The wait of `flush` itself did not change.
- **Commits:** `81d1d652`, `8c046b3a`, `4b79b900`

**4. Progress in the `seal.rs` rigs comes from a second writer, not from the gate**
- The plan says "the gate lets one upload end between the clock steps". `LargeGate` has no release-one call, and `MemShared::hold_writes` holds every write. In the new tests, a second writer of the same store puts a small object and flushes it. Its small pack passes the gate (1000 bytes or less), so `Store::progress` moves. This is a real upload end of the store, which is what D-03 counts.
- `a_writer_that_waits_for_slots_...` moved from `MemShared::hold_writes` to `LargeGate` for this reason. It checks both parts: no `Busy` through 10 steps of 9 s with progress, then `Busy(10 s)` with no progress.

**5. The case 2 and case 3 stall tests wait for the slice**
- `wait_turn(&p, true)` replaced `false` in the two stall tests. The wait is on the clock now, and the exact-limit check must not race the first clock read. The 10-round guards keep `false`. They pass either way, and M20 and M21 prove them.

**6. A mistake that I corrected at once (no commit)**
- In Task 1, a quick break check of the tracer used `git checkout -- opener.rs` before the opener change was committed. That command removed the change. I wrote the change again at once and ran the tracer again. From then on, every mutation ran only on committed code.

### Other notes

- `Writer::wait_for_slots` keeps its flag and its public call, because `ChunkStore::wait_for_upload_slots` uses it and its removal is an API decision. **For the owner:** all three cases now follow one rule, so no production code reads the flag. Its doc now says what a batch writer gets: `Busy` only after `slot_stall` with no store progress.
- Rig rule for Plans 70-04 and later: on a `ManualClock`, a put of case 2 or 3 (and of case 1) gives `Busy` when a test moves the clock by `slot_stall` while an upload runs off the clock. A rig that jumps the clock while real uploads run must either let the uploads end first or set its own `slot_stall`.
- `state.advance-plan` was skipped (orchestrator instruction). `requirements.mark-complete` was not run. ENG-01 and ENG-03 are not complete while the tests that Plan 70-04 owns stay ignored.

## Known Stubs

None.

## Next Phase Readiness

- Plan 70-04 removes `Tuning::slot_wait`. No code reads it now. Only `front_bounded_memory.rs` and `stress_harness.rs` name it.
- The doc of `ChunkStore::wait_for_upload_slots` (`engine.rs:792`) still says that there is no time limit. Plan 70-04 lists it (D-14).
- The later plans name no count or line of `wait_slot`, `slot_waits` or `seal.rs` that this plan changed (checked with `git grep` over `70-04`..`70-07`).
- Plan 70-06 can use `SlotWait` and the claim step of `slot_turn` for `wait_slot_event`.
- Plan 70-05 adds steps 2 and 3 of D-01 (lost lease, close) to `slot_turn`, between the claim step and the stall.

## Self-Check: PASSED

- Files: `store.rs`, `writer.rs`, `lib.rs`, `error.rs`, `busy.rs`, `opener.rs`, `patient_wait_tests.rs`, `upload_slots.rs`, `seal.rs`, `seed_existing_tests.rs`, `70-03-tdd-red.log` and `70-03-mutations.log` exist.
- Commits `18046b8c`, `6f367a64`, `46dc3fe5`, `12e8dbbf`, `81d1d652`, `8c046b3a`, `4b79b900` and `43501d83` are ancestors of HEAD.
