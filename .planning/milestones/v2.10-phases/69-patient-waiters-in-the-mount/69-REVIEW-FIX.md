---
phase: 69-patient-waiters-in-the-mount
fixed_at: 2026-12-25T16:40:00Z
review_path: .planning/phases/69-patient-waiters-in-the-mount/69-REVIEW.md
iteration: 1
findings_in_scope: 12
fixed: 12
skipped: 0
status: all_fixed
---

# Phase 69: Code Review Fix Report

**Fixed at:** 2026-12-25T16:40:00Z
**Source review:** .planning/phases/69-patient-waiters-in-the-mount/69-REVIEW.md
**Iteration:** 1
**Scope:** all (Critical, Warning, Info, including the necessity finding IN-05)
**Where it ran:** in the main checkout on branch `gsd/phase-69-waiters` (`workflow.use_worktrees: false`, and the owner said not to use a worktree). The gates ran in this checkout and in Docker (Linux). The results can be reproduced from this tree.

**Summary:**
- Findings in scope: 12
- Fixed: 12. CR-01, WR-01 and IN-05 need human verification (a logic change, an owner trade-off, a necessity removal).
- Skipped: 0
- Mutations: 15 rows (RF1-RF15), all red. See `69-REVIEW-FIX-mutations.log`.
- Red-first log of CR-01: `69-REVIEW-FIX-red-cr01.log`.

## Fixed Issues

### CR-01: The sliding deadline does not see store progress between two waits

**Status:** fixed: requires human verification
**Files modified:** `crates/slicefs/src/request.rs`, `crates/slicefs/src/fuse_callbacks.rs`, `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/patient_wait_tests.rs`
**Commit:** 421775dd
**Applied fix:**
- `Deadline` has a new field `seen`. It holds the store progress count that the request saw last, stored as count + 1, with 0 meaning "not known". It only goes up (`fetch_max`), so a clone on another thread cannot move it back.
- `fuse_callbacks::request_scope` makes the deadline with the count at the start of the job (`Deadline::seeing`).
- `Patience::start` compares the count now with `seen`. If the count is higher, it extends the deadline on the deadline's own clock and ticks the pool watchdog.
- `Patience::check` records each count that it sees.
- A deadline with no base count (a bare `RequestScope::enter` in tests) takes the count at its first wait as the base and does not extend.
- The doc of `wait_step` said "a second wait does not move the deadline". It is corrected. The text of `wait_step_ends_at_the_request_deadline` is corrected too, with no assert weakened: a new step token with no store progress still does not move a passed deadline.

**Tests:**
- Regression, written red first: `patient_wait_tests::w02_store_progress_before_the_first_wait_of_a_request_moves_its_deadline`. It uses the production `request_scope`. Store progress comes at 50 s, the wait starts at 55 s, and EIO now comes at exactly 115 s with one `request_deadline`. The red run got EIO at 60 s.
- Unit tests in `request::tests`:
  - progress between two waits extends the deadline at the start of the second wait (one tick);
  - progress that one wait saw does not extend the deadline again at the next wait;
  - the base is the count at the request start, and a deadline with no base adopts the count;
  - the seen count never moves back.
- Mutations: RF1 (no compare in `start`), RF2 (no base at the request start), RF3 (`check` does not record the count), RF4 (a deadline with no base extends at its first wait). All four are red.

### WR-01: The step and gate waits have no upper bound, and they tick the pool watchdog on progress anywhere in the store

**Status:** fixed: requires human verification (owner trade-off)
**Files modified:** `crates/slicefs/src/patient_wait_tests.rs`, `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/pool.rs`, `docs/design/request-handling.md`
**Commit:** 50940038
**Choice:** I kept the store-wide tick. A tick only on a move of the step token cannot give the guarantee that the owner asked for:
- A holder that waits for the uploads of other work (for example, a cap wait while the flusher uploads) does not move its token.
- The stall rule (STALL-01) keeps its waiter alive while the store moves.
- So in the five-rounds case (5 x 59 s, exit at 355 s), the waiter ticked the pool 0 times in 355 s. That is past `SUBMIT_WAIT` (200 s), so the watchdog would abort the daemon during a correct wait.
- A holder that is stuck (for example, on a lock) is now hidden from the watchdog while the store moves for other work. That cost is written in `request-handling.md` and in code comments at `wait_step` and `gate_shared_bounded`.
- The gate wait keeps the store-wide tick (the holder is a commit that waits for store uploads), and this is documented.
- The pool docs (`SUBMIT_WAIT`, `Progress::ticks`) now name the wait of a request as a tick source.

**Tests:** `patient_wait_tests::wr01_a_step_waiter_ticks_the_pool_at_each_round_of_store_progress`. The step waiter runs as a pool job with a still holder and 5 rounds of store progress. It asserts exactly 5 ticks and the EIO at `stall_limit` after the last round. Mutation RF5 (tick only when the token part changes) is red: 0 ticks.

### WR-02: The 69-04 rule "only a stop ends a busy-retry pause" has no test

**Files modified:** `crates/slicefs/src/handlers.rs`
**Commit:** d63e8bd2
**Applied fix:** The pause cancel is now the named function `pause_ends(p) = p.stopped()`. The deterministic test `handlers::tests::retry_busy_pause_ends_at_a_stop_and_not_at_progress` checks two things: store progress does not end the pause, and a stop does. Mutation RF6 (`|| p.changed(NO_PART)` added back) is red.

### WR-03: The space_freed cure has only statistical evidence

**Files modified:** `crates/slicefs/src/retry.rs`
**Commit:** e0786ec9
**Applied fix:**
- The close of the park is now a function of its own, `close(s, st)`, so a test can run it under the lock.
- Two deterministic tests hold the state lock of the park and read the clock state. One test frees bytes with `pop_head`. The other test runs `close`. In both, the waiter's 10 s deadline is gone before the lock is released.
- Mutations RF7 (`pop_head` with no `space_freed`, the old statistical M32) and RF8 (`close` with no `space_freed`) are red. The tests passed in 30 of 30 runs.

### WR-04: The EIO path at destroy has no test, and limits.md is incomplete

**Files modified:** `crates/slicefs/src/fuse_callbacks.rs`, `docs/user/limits.md`
**Commit:** 61282efc
**Applied fix:**
- New test `fuse_callbacks::tests::destroy_gives_a_parked_request_on_a_busy_store_one_last_attempt_then_eio`. The park is on a manual clock, so no retry runs before `destroy`. The test asserts exactly one attempt after the stop, the EIO reply, an empty park and an unchanged `BusySnapshot`.
- Mutations RF9 (no last attempt after a stop) and RF10 (the stop exit counts `busy_limit`) are red. The test passed in 30 of 30 runs.
- `limits.md` #170 now says that from the first stop signal, a write, `flush` or `fsync` that meets a busy store fails with EIO and is not tried again. This applies to each mount of the store process, also while the mount still serves other requests.

### WR-05: Nothing proves that the stall limit reaches the recovery, rehash, roots and follow paths

**Files modified:** `crates/slicefs/src/filesystem.rs`, `crates/slicefs/src/mount.rs`, `crates/slicefs/src/follow.rs`
**Commit:** 3dae4f78
**Applied fix:**
- The new constructor `SliceFsFilesystem::with_stall_limit(meta, io, path, stall_limit)` is used by the three production builders: `mount::recover_pending` (the rehash and roots paths go through it with the required field `RecoverOpts.stall_limit`), `mount::start_in` and `follow::open_view`.
- The setter `set_stall_limit` is removed (`test_set_stall_limit` stays).
- `new()` keeps the default for tests and tools. It has about 100 call sites, so a signature change would be wide churn.
- New test `follow::tests::a_follow_view_gets_the_stall_limit_of_the_config`.
- Mutations RF11 (`with_stall_limit` ignores its argument: red on the mount and follow tests) and RF12 (the follow view passes the default) are red.

### IN-01: Dead helpers and stale docs

**Files modified:** `crates/slicefs/src/request.rs`, `crates/slicefs/src/retry.rs` (the `Progress::ticks` doc in `pool.rs` was fixed with WR-01)
**Commit:** 123c0c50
**Applied fix:**
- `request::pause`, `clamp` and `expired` are deleted.
- The tests now read `request::remaining()` and keep every assert.
- The module doc no longer says "behaves as before" and no longer points at `pause`.
- The loom model gate passed after the change.

### IN-02: User text says "at once", but the flag is read once a second

**Files modified:** `crates/slicefs-cli/src/cli.rs`, `docs/user/config.md`, `docs/user/commands.md` (made again), `docs/design/request-handling.md`
**Commit:** 00a61001
**Applied fix:** "at once" is now "within one second" in the `--stall-limit` help, `config.md` and the two lines of the design page that described the end of a wait at a stop.

### IN-03: The Deadline::at doc says that extend does not move it

**Files modified:** `crates/slicefs/src/request.rs`
**Commit:** 9ca6ff10
**Applied fix:** `extend` returns at once for a deadline with no length. The test asserts that the time does not move. Mutation RF13 is red.

### IN-04: check extends the deadline with the time of the store clock

**Files modified:** `crates/slicefs/src/request.rs`
**Commit:** 3da3dae6
**Applied fix:** `d.extend(d.clock().now())`. The new test puts the deadline on another clock. Mutation RF14 is red.

### IN-05 (necessity): The progress cancel of the gate pause

**Status:** fixed: requires human verification (necessity finding: code removed)
**Files modified:** `crates/slicefs/src/filesystem.rs`
**Commit:** 76ad99cb
**Applied fix:**
- The gate pause cancel is now `&|| p.stopped()`, as in 69-04.
- The doc of `gate_shared_bounded` gives the reason: the pause is at most 10 ms, and each turn checks progress first.
- The gate and patient-wait tests passed, also in 20 repeated runs each.
- There is no mutation row. Adding the term back gives the same behaviour within 10 ms, so no test can tell the two apart.

### IN-06: The script-end fix can have a deterministic test

**Files modified:** `crates/slicefs/src/patient_wait_tests.rs`
**Commit:** dde0733d
**Applied fix:**
- The proposed thread-local destructor hook does not work. `JoinHandle::is_finished` is true before thread-local destructors run (std drops the packet at the end of the thread main). The first version failed 1 time in 50 runs.
- Instead, the script helper (`script_held`) has an optional hold in a local that drops after the clock track ends and before the thread ends.
- `patient_wait_tests::script_end_is_seen_before_the_thread_exits` asserts two things: the clock stops at the last event, and the thread is still alive at that time.
- Mutation RF15 (the old `is_finished`-only condition) runs to the limit: red. The test passed in 200 of 200 runs.

### Docs: af:plain pass

**Commit:** 6951545c
The changed text of the `--stall-limit` help, `config.md`, `limits.md` #170 and the deadline and WR-01 paragraphs of `request-handling.md` went through the `af:plain` skill (ASD-STE100). `docs-check.py same-facts` passed for `config.md`, `limits.md` and `request-handling.md` against the drafts. `commands.md` is made again from the help text, so its fenced block differs by design.

## Verification (main checkout, HEAD 6951545c)

| Gate | Result |
|---|---|
| `cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli` (macOS) | pass: 2891 passed, 0 failed, 19 ignored (163 result lines) |
| `RUST_STABLE=stable scripts/safety/clippy.sh` | CLIPPY ok, UNSAFE ok |
| `MODEL_CRATES=slicefs scripts/safety/model.sh` | MODEL ok, 11 models |
| `MODEL_CRATES=chunk-store scripts/safety/model.sh` | MODEL ok, 1 model |
| `bash scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 |
| `docs-check.py commands target/debug/slicefs`, `selftest`, `pages docs/user/*.md README.md`, `index`, `facts` (troubleshooting, reporting-bugs) | all ok |
| `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` (Linux) | step 1 `cargo test --workspace`: pass, 3443 passed, 0 failed, 32 ignored (217 result lines). Step 2 (vendored fuser `cargo test --lib`): failed to **compile**, because the build-script outputs of `ref-cast`, `rustversion` and `serde_core` in the shared target volume were missing (`out/` empty, emptied at 16:26 during the run). This is a cache or volume problem, not a test failure. The fix commits do not change `vendor/fuser`. |
| the same fuser step, run again in the same image with `--device /dev/fuse` and a fresh `CARGO_TARGET_DIR=/tmp/ft` | pass: 129 passed, 0 failed |

Note: `scripts/safety/*.sh` need `~/.cargo/bin` on `PATH` (they call `rustup`). The first model run failed at `rustup: command not found` and passed after the `PATH` fix.

## Left open

- **WR-05, recovery path:** there is no behaviour test that `recover_pending` gives `opts.stall_limit` to its file system. The compiler now requires the value (the constructor argument and the `RecoverOpts.stall_limit` field). But a mutation that passes the default at that one call is not caught. A test needs a busy replay on the #793 rig, which fits Phase 71 (replay on `retry_busy`).
- **IN-06, the other copies:** the copies of the script-end fix in `slicefs-cli/tests/patient_waits.rs` and `store_busy_tests.rs` have no test of their own. They have the same shape as the lib helper, which is now tested.
- **Linux target volume:** the volume `slicefs-target-4026934643` has empty `out/` dirs for some build scripts, and the vendored fuser step of `run.sh test` cannot compile on it. Cleaning those packages in the volume (or the volume itself) is for the owner. I did not touch it.
- **WR-01 cost:** a stuck holder is hidden from the pool watchdog while the store moves for other work. This is the owner's chosen trade-off and is documented. No code bounds it.

---

_Fixed: 2026-12-25T16:40:00Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
