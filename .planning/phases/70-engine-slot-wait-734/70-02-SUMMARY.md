---
phase: 70-engine-slot-wait-734
plan: 02
subsystem: storage-engine, slicefs retry park
tags: [storage-engine, slicefs, slot-wait, hand-back, retry-park, eng-03, manual-clock]
status: complete

requires:
  - phase: 70-engine-slot-wait-734
    provides: "70-01: Turnstile, the two-writer rig, slow_mount_with, Helpers::start_with, end_one_upload"
provides:
  - storage_engine::HandBack (doc(hidden) thread scope; RAII, nests, per thread)
  - the hand-back exit of the bounded slot wait (case 1) with Busy(y), +1 busy.slot_wait, +1 Writer::slot_yields
  - Writer::slot_yields and ChunkStore::slot_yields (doc(hidden), for tests)
  - slicefs::retry::SLOT_YIELD (10 s), RetryPark::slot_yield, RetryPark::with_slot_yield
  - the scope around the first attempt of retry_or_park and around each parked attempt (Req::attempt)
  - rigs of slicefs and slicefs-cli on a short hand-back, with no slot wait in the Tuning
affects: [70-03, 70-04, 70-05, 70-06, 70-07]

actuals:
  tokens: 19965
  tasks: 4
  commits: 5
plan_head_before: 9ac1486700bf2a89475178db5d80a7d996465422
plan_head_after: f2f8d07e7b34beedb2be5e6b313f3a8593b0451a

tech-stack:
  added: []
  patterns:
    - "Hand-back as a thread scope (thread_local Cell + RAII guard with PhantomData<*const ()>), entered only by the caller that owns a park"
    - "HandBackEnd: the hand-back counts from the first wait turn of a put, kept beside the fixed deadline, so Plan 70-03 can move it into its SlotWait"
    - "Rig threads that must get a quick busy result enter a short HandBack scope (helpers, fill of the open pack, flush thread) or use a park with_slot_yield"

key-files:
  created:
    - .planning/phases/70-engine-slot-wait-734/70-02-tdd-red.log
    - .planning/phases/70-engine-slot-wait-734/70-02-mutations.log
  modified:
    - crates/storage-engine/src/stall.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs

key-decisions:
  - "70-02: the hand-back exit is checked before the fixed 10 s wait, and it wins a tie (yield end <= fixed end); the stall tie rule of D-01 is for Plan 70-03"
  - "70-02: the hand-back starts at the first wait turn of the put, also when the scope is set only later in the put (HandBackEnd::end sets the start on every call)"
  - "70-02: in the ENG-03 tracer, the 59 s event keeps the disk free until the parked write replied: a parked attempt of case 1 uploads its own pack on its thread, and a re-armed hold would catch that upload off the clock"
  - "70-02: rig helpers that fill the store (fill_open_pack, fill_to_the_cap, the helper threads, request_write) enter the short hand-back inside the helper, so script threads get it too"

requirements-completed: []  # ENG-03 is not complete yet: its case-2 e2e test stays ignored until 70-04, and the stall rule comes in 70-03.

duration: 61min
completed: 2026-12-26
---

# Phase 70 Plan 02: The hand-back of the slot wait for callers with a park Summary

**A thread scope `storage_engine::HandBack` that only `retry_or_park` and the park enter (10 s `SLOT_YIELD` for a mount park). A put whose slot wait passes it gives `Busy(y)` and counts on `busy.slot_wait` and `slot_yields`. Every rig of `slicefs` and `slicefs-cli` now gets its busy results from a short hand-back, not from a short `Tuning::slot_wait`.**

## Performance

- **Duration:** about 61 min
- **Started:** 2026-12-26T02:56:33Z
- **Completed:** 2026-12-26T03:57Z
- **Tasks:** 4 of 4
- **Files:** 10 source and test files, 2 logs

## Accomplishments

- `stall.rs`: `HandBack::enter(Option<Duration>)`, `HandBack::current()`, and a `Drop` that restores the value from before the scope. It is exported next to `Stall`. Four unit tests check: no scope, nesting, restore at a panic, and that the scope stays on its own thread.
- `writer.rs`: the bounded branch (case 1) of `store_in` reads `HandBack::current()` at each turn. `HandBackEnd` keeps the start of the hand-back from the first wait turn. At the hand-back the put gives `Err(Busy(y))` and adds 1 to `busy.slot_wait` and 1 to `slot_yields`. A slice waits until the earlier of the two ends. Cases 2 and 3 do not change, and `wait_slot` with its `.slice(` line does not change either.
- `retry.rs`: `SLOT_YIELD` = 10 s. `RetryPark` has a `slot_yield` field (`Some(SLOT_YIELD)` from `with_limits`, so also from `start` and `start_for_fs`). The first attempt and `Req::attempt` run inside `HandBack::enter(..)`. The loom models build `RetryPark` through `with_limits` and do not need a new field. The module text now names the hand-back (D-11).
- Tracer e2e `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back`: on a mount (case 1), `retry_or_park` returns with no reply 10 s after `t0`, with `slot_yields` +1 and `busy.slot_wait` >= +1. The parked write completes with Ok at 59 s, and a new mount reads the file back. It passed 15 of 15 runs in a loop.

## TDD red evidence (`70-02-tdd-red.log`)

| Break of the Task 1 code | Tests red |
|---|---|
| `Drop` does not restore | `hand_back_scopes_nest_...`, `hand_back_restores_its_value_at_a_panic` |
| the cell starts at `Some(1 s)` | `hand_back_is_none_with_no_scope` (and nest, per-thread) |
| one value for the whole process, not per thread | `hand_back_is_per_thread` (and none, nest) |
| `store_in` does not read the hand-back | `eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back` |
| `HandBack::current().or(Some(5 s))` | `eng03_a_scope_of_none_inside_a_scope_has_no_hand_back` |
| `first()` outside the scope | `the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park` |
| `Req::attempt` outside the scope | the same test |
| `with_limits` sets `None` | `a_park_has_the_hand_back_of_a_mount_by_default` |

Each break was undone with an exact reverse replace (not `git checkout`), because the new tests were not committed yet.

## Mutation check (`70-02-mutations.log`, base `e8b01590`)

| # | Break | Test | Result |
|---|---|---|---|
| M1 | `Drop` of `HandBack` does not restore | `stall::tests::hand_back_scopes_nest_and_restore_the_value_before_them` | red (`Some(1s)` != `None`) |
| M2 | `first()` outside the scope | `retry::tests::the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park` | red (first `[None]`) |
| M3 | `Req::attempt` outside the scope | the same test | red (parked `[None, None]`) |
| M4 | `with_limits` sets `None` | `retry::tests::a_park_has_the_hand_back_of_a_mount_by_default` | red |
| M5 | the exit does not add 1 to `busy.slot_wait` | `eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back` | red (`slot_wait: 0`) |
| M6 | the exit does not add 1 to `slot_yields` | the same test | red (`0` != `1`) |
| M7 | `HandBack::current().or(Some(5 s))` | `eng03_a_scope_of_none_inside_a_scope_has_no_hand_back` | red (the put handed back at 5 s and did not read the clock at 6 s) |

7 distinct `RESULT Mn: red`. The tree under `crates/` was clean after each row.

## Task Commits

1. **Task 1 (tracer): the scope, the engine exit, the park wiring, the e2e test** - `09bfbe16` (feat)
2. **Task 2: rules of the scope and of the exit, test-first, red log** - `acbeb21d` (test)
3. **Task 3: rigs on a short hand-back (D-17)** - `d7a11d38` (test)
4. **Task 4: module text of retry.rs (D-11)** - `e8b01590` (docs); **mutation log** - `f2f8d07e` (test)

## Gates

- `cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli`: 131 test binaries ran with 2641 passed, 0 failed and 27 ignored. Then the run hit its 30-min bound inside `storage-engine/tests/each_step.rs`: 10 of 11 tests passed there, and `a_collector_beside_siblings` was still running. The Linux nextest config lists this binary in its slow group. I ran the rest separately. The 28 storage-engine test binaries after `each_step` (one `--test` flag each; a first try with one unsplit zsh variable matched no test and is not counted): 261 passed, 0 failed, 6 ignored. `seal` gave 30 passed. `upload_slots` gave 6 passed and 5 ignored. The doctests of the four crates: 5 passed. `each_step a_collector_beside_siblings` alone: ok (159 s).
- Tracer feedback gate: after the Task 1 commit, the tracer passed again in each later run of `patient_wait_tests`, and in both throwaway runs below.
- `cargo test -p slicefs --lib`: the e2e and rig tests pass (`patient_wait_tests` plus the replay test: 35 passed, 2 ignored). `slicefs-cli --test store_busy_tests`: 11 passed. `--test patient_waits`: 3 passed. These are the same counts as at the plan base.
- Two throwaway checks, not committed (`store.rs` was put back with `git checkout` each time, and its diff against `030a3894` is empty). I set the engine default `slot_wait` first to 60 s (the 70-03 value), then to 1 h. With 1 h, a putting thread with no scope would reach its drive limit. In both runs the four migrated targets and `retry::tests` passed (58 + 3 + 11). So no rig still depends on the fixed 10 s wait.
- `PATH=... RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY result=ok`, `UNSAFE result=ok`.
- `PATH=... RUST_STABLE=stable scripts/safety/model.sh`: `MODEL crate=chunk-store passed=1`, `MODEL crate=slicefs passed=12`, `MODEL ok`.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0). `bash scripts/storage-inventory.sh --gate`: exit 0 (unclassified=0). `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- `cargo check --workspace --all-targets`: ok.
- `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml crates/storage-engine/src/store.rs`: exit 0.
- Acceptance greps: `pub struct HandBack` 1; `SLOT_YIELD` constant 1; `HandBack::enter(` in retry.rs 2; `HandBack::current()` in writer.rs 1; `ChunkStore::slot_yields` 1. Outside retry.rs and patient_wait_tests.rs, the only `HandBack::enter(` in `chunk-store/src` and `slicefs/src` is the replay test of `mount.rs`. The rig grep of Task 3 gives 0 lines for the four files. Only the two `stress_harness.rs` lines are left, and Plan 70-04 owns them. `Residual limit` 0. `SLOT_YIELD` in retry.rs 5.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The first event of the tracer script keeps the disk free until the write replied**
- **Found during:** Task 1
- **Issue:** the `eng_script` of 70-01 holds the disk again right after an upload end. In case 1 a parked attempt that takes the freed slot uploads its own pack on the retry thread. If the hold comes back first, that upload waits in the event hold, off the clock, and the clock cannot move.
- **Fix:** the event at `t0 + 59 s` ends the hold, waits (an event, `rt::until`) until the parked write replied, then holds again and waits until the helpers fill both slots. The events at 118 s (`end_one_upload`) and 150 s (`helpers.free()`) are as the plan says. All asserts of the plan stay, including `at >= t0 + ROUND`.
- **Commit:** `09bfbe16`

**2. [Rule 3] The short hand-back of `fill_open_pack` came in Task 1, not Task 3**
- **Issue:** the tracer uses `fill_open_pack` on a rig with no slot wait in its `Tuning`.
- **Fix:** `fill_open_pack` enters `HandBack::enter(Some(RIG_HAND_BACK))` (150 ms) itself. Its script callers (`end_held_uploads`) get the same scope.

**3. [Rule 2] More threads with a short hand-back than the plan names**
- **Issue:** with no slot wait in the `Tuning`, a put on a thread with no scope waits the fixed 10 s now, and the stall limit after Plan 70-03.
- **Fix:** the scope is inside the shared rig helpers: `Helpers` threads, `fill_open_pack`, `fill_to_the_cap`, the `slow_disk` / `Disk::hold` helper threads, `request_write`, the body of `with_slow_disk`, and the drive closures of the flusher step and of the two commit tests. The parks of `store_busy_tests.rs` (3) and `patient_waits.rs` (1) use `.with_slot_yield(Some(STORE_WAIT))`. In `patient_wait_tests.rs`, the parked-write test and the park-space test use `.with_slot_yield(Some(RIG_HAND_BACK))`, and the flush test enters the scope around `handle_flush`. The ENG-03 tests keep the 10 s park. No assert changed. Some parks keep the default hand-back: `patient_wait_tests.rs` :1176 (`w02_...`), :1464 (`s04_...`) and `small_park` on `rig()`. They are on a directory store with the default tuning and fake busy marks, so no attempt of theirs meets a real slot wait.

**4. The retry test stays in `retry.rs`**
- The tests module of `retry.rs` has `make_fs` and `park0`, so `the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park` is in `retry::tests`, as the plan names it. Its first-attempt and parked-attempt records are separate, so M2 and M3 each turn it red alone.

### Other notes

- `requirements.mark-complete ENG-03` was not run. This plan adds only the wiring and the case-1 e2e. The case-2 e2e (`e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back`) stays ignored until 70-04, and the stall rule comes in 70-03.
- `state.advance-plan` was skipped (orchestrator instruction).

## Known Stubs

None.

## Next Phase Readiness

- Plan 70-03 can move `HandBackEnd` into its `SlotWait` and add the stall check before it (the tie goes to the stall then). No rig sets `Tuning::slot_wait` in `slicefs` or `slicefs-cli` now. Only `stress_harness.rs` (Plan 70-04) does.
- The tracer passes with a 60 s default fixed wait, so the change to the stall rule does not break it.

## Self-Check: PASSED

- Files: `stall.rs`, `writer.rs`, `engine.rs`, `retry.rs`, `upload_slots.rs`, `patient_wait_tests.rs`, `mount.rs`, `store_busy_tests.rs`, `patient_waits.rs`, `70-02-tdd-red.log`, `70-02-mutations.log` exist.
- Commits `09bfbe16`, `acbeb21d`, `d7a11d38`, `e8b01590`, `f2f8d07e` are ancestors of HEAD.
