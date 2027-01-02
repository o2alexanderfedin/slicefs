---
phase: 70-engine-slot-wait-734
fixed_at: 2026-12-26
review_path: .planning/phases/70-engine-slot-wait-734/70-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 6
skipped: 0
status: all_fixed
---

# Phase 70: Code Review Fix Report

**Fixed at:** 2026-12-26
**Source review:** `.planning/phases/70-engine-slot-wait-734/70-REVIEW.md` (review HEAD `c34ae65a`)
**Iteration:** 1

**Summary:**
- Findings in scope: 6 (WR-01, WR-02, IN-03, IN-04, IN-05, IN-06). The scope was decided by the caller.
- Fixed: 6
- Skipped: 0
- Out of scope, not changed: IN-01 (it is recorded), IN-02 (it costs only CPU), #842, #843.

All mutations are in `70-REVIEW-FIX-mutations.log`. Each break was applied to committed code with `git apply`, and undone with `git apply -R`. The tree was clean after each break.

## Fixed Issues

| Finding | Status | Commit | Tests | Mutation (result) |
|---|---|---|---|---|
| WR-01 | fixed | `fa450795`, `6829e918`, `7d88882f` (docs) | engine: `a_stall_limit_of_zero_is_a_bad_tuning_and_a_long_one_is_not` (seal.rs); slicefs: `the_slot_stall_of_a_mount_is_checked_against_the_pool_bound`, `a_large_stall_limit_of_the_program_stays_outside_a_mount`, `a_mount_refuses_a_slot_stall_of_the_program_that_breaks_the_pool_bound` | M-WR01a no 0 check (red); M-WR01b no check at mount start (red); M-WR01c no upper bound (red, 2 tests) |
| WR-02 | fixed (necessity) | `63c92c4d` | all 30 tests of `storage-engine --test upload_slots` (the wake tests too), `chunk-store --lib file::tests`, `chunk-store --test upload_slots`, `seal` | M-WR02 puts the guard back: green, as expected. The removed guard was always true, so this mutant is equivalent. No test can be red. |
| IN-03 | fixed: requires human verification (logic) | `8af975dd` | `eng02_a_commit_that_finds_another_head_wakes_the_waiter` (red first, logged) | M-IN03 undoes the fix (red) |
| IN-04 | fixed | `106e83ff` | `the_busy_text_tells_the_stall_from_the_hand_back` (unit), `a_front_put_with_no_upload_end_gives_the_stall_text_at_the_stall_limit` (front), the hand-back text in `store_busy_tests` (slicefs-cli) | M-IN04 old text (red: unit and front); M-IN04b no hand-back text (red: store_busy_tests) |
| IN-05 | fixed | `10094427` | `sc2_close_wakes_a_waiting_put_and_returns` (rewritten) | M-IN05a `set_closing` does not wake (red); M-IN05b another error at close (red) |
| IN-06 | fixed (docs) | `5372069a` | none (text only) | none (text only) |

### WR-01: No check limits a `slot_stall` that the program sets

**Files modified:** `crates/storage-engine/src/writer.rs`, `crates/storage-engine/tests/seal.rs`, `crates/slicefs/src/config.rs`, `crates/slicefs/src/app.rs`, `crates/slicefs/src/opener.rs`, `crates/slicefs/src/mount.rs`, `crates/slicefs/src/pool.rs`, `docs/design/request-handling.md`, `docs/user/config.md`, `docs/releases/whats-new.md`
**Commits:** `fa450795` (the fix), `6829e918` (the second check in `run_mount` is removed), `7d88882f` (plain-English text and a release note)
**Applied fix:**
- `check_tuning` refuses `slot_stall == 0` for each store (`BadInput`, "slot_stall is 0: ...").
- The bound comes from the code. `mount.stall_limit` is limited by `check_stall_limit` to `STALL_LIMIT_MAX = (SUBMIT_WAIT - 1) / 3` = 66 s. A job with no park and no progress ends within `stall_limit` + `slot_stall` + 0.2 s (`THROTTLE_WAIT`) + 1 s (one slice, `SLOT_WAKE`). The new `config::check_slot_stall` uses the same rule for `slot_stall`: more than 0 and at most `STALL_LIMIT_MAX`. A const assert keeps `2 x STALL_LIMIT_MAX + 2 < SUBMIT_WAIT`. Thus the worst bound is 133.2 s, below 200 s.
- The value that a store gets is now one function: `StoreOpener::slot_stall` (`#[doc(hidden)]`, default 60 s). `App::open_store` uses it. A mount checks it at the start of `start_in`, before anything is read or written. This is each root: the first root of `run_mount` (through `start_first`), and a joined root in the store process that opens its stores. `open_store` does not check it, so a seed keeps 7 h (`seed_existing_tests`).
- The first commit also had a copy of the check in the pre-flight of `run_mount`. No test could see that copy: before `start_first`, `run_mount` only prints the worker line and makes the mount point, as before each other refusal of `start_in`. `6829e918` removes that copy, so each check line has a test that turns red without it (M-WR01b).
- The check is at the top of `start_in`. Thus read-only, `--tar` and follow mounts also refuse a bad value, although they do not put. This is a choice: the value is a value of the `App`, and the check stays in one place.
- The bound is `slot_stall <= STALL_LIMIT_MAX` (66 s). It is not `slot_stall <= stall_limit` of the mount. Thus the 120.2 s of the docs is the bound with the defaults. The worst bound is 133.2 s, and it is below `SUBMIT_WAIT` (200 s).
- The error is plain: "Tuning::slot_stall of this program is 300s; a mount needs more than 0 s and at most 66 s: a request with no progress must end before the pool watchdog (SUBMIT_WAIT, 200 s) stops the daemon".
- The mount test checks that the start refuses 0 and 300 s, and that the store files did not change.

### WR-02: The `fl.events == seen` guard in `slot_turn` is always true

**Files modified:** `crates/storage-engine/src/writer.rs`
**Commit:** `63c92c4d`
**Applied fix:** `seen` and the `if` are removed. The turn calls `wait_timeout` directly, and the `.slice(` stays on the same line (time-inventory). Both docs now give the true reason: the turn holds `flight` from its checks to its wait, and each event takes `flight` before it wakes the waiters. The doc also says: do not let `flight` go between the checks and the wait. The counter `Flight::events` stays. `wait_slot_event` still needs it: it reads the count before `try_put` and lets `flight` go before its wait (the cut of a big chunk, `file.rs`).

### IN-03: A commit that finds another head returns `LeaseLost` but wakes no slot waiter

**Files modified:** `crates/storage-engine/src/writer.rs`, `crates/storage-engine/tests/upload_slots.rs`
**Commit:** `8af975dd`
**Applied fix:** `commit_on` sets `held.lost = true` before it returns at the "another head" exit. The drop of `HeldGuard` lets `held` go, then sets `Core::lost` and wakes the waiters (D-06), as at the other lost-lease exits. The lock order holds: the commit holds `listing`, and the wake takes `flight` after it.
**Test (red first):** the exit needs the head under the own lease to change between `head_list` and the second `held` lock. The test rig makes this happen:
- The `Turnstile` holds the first snapshot write of commit C (the merge of its pack list), after C read the head (commit two).
- The slots of writer A fill, and put P waits on a 1 h clock slice and a 1 h wake cap.
- A `Forge` values rig makes a renewal write the older record of commit one (own lease, older head) and give an `Io` error. Thus A does not know the result (`unsure`).
- C reads the record again, finds the older head, and gives `LeaseLost`.
- Before the fix: P was still waiting at the 20 s event bound (logged as RED-FIRST). After the fix: P ends with `LeaseLost` with no clock move.
**Human check:** in the test, the "another head" exit is reachable only through the forged branch record (the `Forge` rig). This is a change of lease state on an error path. Check that a writer whose head moved under its live lease must be dead for all later calls. Each other `LeaseLost` exit already does that.

### IN-04: The busy text says "waited 60 s" for a stall exit after a longer wait

**Files modified:** `crates/chunk-store/src/lib.rs`, `crates/chunk-store/src/engine.rs`, `crates/chunk-store/tests/upload_slots.rs`, `crates/slicefs/src/filesystem.rs` (doc), `crates/slicefs-cli/tests/store_busy_tests.rs`
**Commit:** `106e83ff`
**Applied fix:** `map_err` gives two texts. The error is mapped on the thread of the put, so the hand-back scope of that thread tells the exit:
- In a hand-back scope of the same time: "the chunk store waited 10 s for a free upload slot of a pack".
- Else: "no pack upload of the store ended for 60 s (the upload slots stay full)".

The exit is told by the hand-back scope of the thread, not by a field in the error (D-14: no new error variant). A tie (the two limits are equal) gives the hand-back text, although the engine counts that exit as a stall. That text is also true then: both limits start at the first wait turn. No other code or test matched the old text (searched in `crates`, `docs` and `scripts`). `timed_out` is renamed to `slot_busy` (it had one caller). The doc mentions are updated. The error stays a `TimedOut` `StoreWaitTimeout`, so `is_store_busy` is not changed.

### IN-05: The front close test checks only `is_err()`

**Files modified:** `crates/chunk-store/tests/upload_slots.rs`, `crates/chunk-store/src/engine.rs`
**Commit:** `10094427`
**Applied fix:** the test gives front A a 1 h stall limit and a 1 h wake cap. The new hidden seam `ChunkStore::set_slot_wake` is for tests, as `slot_yields` is. The test turns on the `whole` mode of the front `Spy` (a slice blocks for the whole time that is left, as in the engine notify tests). It asserts:
- the exact error: `Io` "the call was stopped", and not a busy error;
- the return at `t` (the stall is at `t + 1 h`);
- no move of the clock.

With no notify, the waiter sleeps for an hour, and the 20 s event bound fails (M-IN05a).

### IN-06: `config.md` says that a program value of `slot_stall` always stays

**Files modified:** `docs/user/config.md`
**Commit:** `5372069a`
**Applied fix:** this change is to the text, not the code, because it is the smaller correct change. The code rule is the rule of `ChunkStore::prepare`, and `whats-new.md` already gives it. The page now says that a program value stays when it is not the default (60 s), and that exactly 60 s is the same as no value.

## Verification

All gates ran in the main checkout (`workflow.use_worktrees: false`). The crate runs and the loops ran on `5372069a`. After that, `6829e918` (one line less in `run_mount`) and `7d88882f` (docs) came. On the final code `7d88882f`, these ran again: `cargo test -p slicefs` (14 targets, 893 passed, 0 failed), clippy, both inventories and the Linux suite.

- The tests of the touched crates, one crate at a time (`cargo test -p <crate> --no-fail-fast`, each with a bound):
  - storage-engine: 47 targets, 571 passed, 0 failed, 2 ignored;
  - chunk-store: 15 targets, 218 passed, 0 failed, 3 ignored;
  - slicefs: 14 targets, 893 passed, 0 failed;
  - slicefs-cli: 90 targets, 1291 passed, 0 failed, 15 ignored (child processes and by-hand runs, as before).
- Loops (copies of the binaries of `5372069a`, 4 processes in parallel, 10 rounds):
  - `slicefs --lib patient_wait_tests::` (41 tests): 40 module runs, 39 green, 1 red. The one failure is `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` ("no event: the commit waits for the gate (no new reader gets in)"). This is #842 (Phase 71). It is reported here and not fixed. The other 40 tests of that run passed.
  - `storage-engine --test upload_slots` (31 tests): 40 of 40 green.
  - `chunk-store --test upload_slots` (6 tests): 40 of 40 green.
- `scripts/safety/clippy.sh` (all targets, `-D warnings`, `RUST_STABLE=stable`): `result=ok`, unsafe count `ok`.
- `bash scripts/storage-inventory.sh --gate`: exit 0, `unclassified=0`.
- `scripts/time-inventory.sh --gate`: exit 0, `unclassified=0 fixed-wait=0 busy-wait=0 unmarked=0`.
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- `scripts/safety/model.sh`: `MODEL ok` (chunk-store 1, slicefs 12).
- Linux suite: `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test`. It ran on `5372069a`, and again on the final code `7d88882f`. Both runs gave the same result. The log ends with `exit=0` and has 0 `test result: FAILED` lines: 221 targets, 3655 passed, 0 failed, 33 ignored (`70-REVIEW-FIX-linux.log`).

---

_Fixed: 2026-12-26_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
