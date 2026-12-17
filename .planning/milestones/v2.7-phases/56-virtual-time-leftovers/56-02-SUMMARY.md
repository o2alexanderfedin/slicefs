---
phase: 56-virtual-time-leftovers
plan: 02
subsystem: ctl
tags: [virtual-time, ctl, request-thread, public-api]
status: complete
requires: []
provides:
  - "pub enum slicefs::filesystem::CtlState { Running, Stopping, Stopped }"
  - "pub fn SliceFsFilesystem::ctl_state(&self) -> Option<CtlState>, lock-free"
  - "#451 test waits for the Stopping event, no fixed 300 ms wait"
affects: [scripts/time-inventory.sh rows of ctl_spool_tests.rs]
tech-stack:
  added: []
  patterns:
    - "OnceLock<Arc<StopSignal>> + AtomicBool next to the ranked handle mutex: a status read that takes no ranked lock"
key-files:
  created: []
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
decisions:
  - "#451: a read-only status accessor ctl_state() on SliceFsFilesystem, not a stop signal injected through App (smaller change, SRP next to set_ctl_thread/stop_ctl)"
  - "Stopping comes only from StopSignal::is_stopped(), never from the empty handle slot"
requirements: [VT-03]
metrics:
  duration: "about 20 min"
  completed: 2026-12-15
actuals:
  tokens: 1740
  tasks: 2
  commits: 2
plan_head_before: 7cb1be7f47a77f8eb907033de1a1b271087ccac7
plan_head_after: 1efb7a016d36f21d81b8f17ea500f135cde4729a
---

# Phase 56 Plan 02: ctl_state of the request thread; the #451 test waits for Stopping Summary

`SliceFsFilesystem::ctl_state()` returns the state of the `ctl/` request thread: `None` with no thread, then `Running`, `Stopping` (the stop signal is set, the join has not ended) and `Stopped` (`stop_ctl` joined the thread). The read takes no ranked lock. The #451 test `a_stop_with_no_shutdown_claims_no_more_requests` now waits for `Some(CtlState::Stopping)` in its bounded event poll `wait_for`. Its fixed 300 ms sleep is gone.

## What changed

- `crates/slicefs/src/filesystem.rs`: new `pub enum CtlState`, with the derives `Debug, Clone, Copy, PartialEq, Eq`. Two new private fields: `ctl_signal: OnceLock<Arc<StopSignal>>`, which `set_ctl_thread` fills, and `ctl_joined: AtomicBool`, which `stop_ctl` sets after `h.join()` returns (also after a panic of the thread). New method `pub fn ctl_state()` with a doc comment. The `ctl_thread` mutex (`Rank::Short`) for the join handle did not change. No new `test_*` method: there are still 68.
- `crates/slicefs-cli/tests/ctl_spool_tests.rs`: the #451 test waits for `Stopping` and asserts `Stopped` after the join. New test `the_ctl_state_follows_the_request_thread`: `None` on a plain file system from `common::new_fs_with`, `Running` after the mount, `Stopped` after `stop_ctl`, and `Stopped` after a second `stop_ctl`.

## Verification

| Check | Result |
|-------|--------|
| `cargo test -p slicefs-cli --test ctl_spool_tests -- --exact a_stop_with_no_shutdown_claims_no_more_requests` | 1 passed |
| The converted test, 20 runs in a row | 20/20 passed |
| Mutation: 500 ms sleep in `stop_ctl` before `stop.stop()` (not committed) | still passes (2.41 s): the test waits for the real event |
| `bash scripts/time-inventory.sh --gate` | exit 0 |
| inventory `hit` rows of the #451 test / `fixed` rows in ctl_spool_tests.rs | 0 / 0 |
| `cargo test -p slicefs-cli --test ctl_spool_tests` | 12 passed (the new test included) |
| `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` | exit 0; the only warnings are from vendor/fuser and the workspace manifest, not from the changed files |
| grep counts: `pub fn ctl_state(` 1, `pub enum CtlState` 1, `pub fn test_` 68, `CtlState::Stopping` 1, `CtlState::Running` 1, `CtlState::Stopped` 3 | as expected |

Task 2 (TDD): the lifecycle asserts passed against the Task 1 code with no change to `filesystem.rs`.

## Commits

- `25fba0a1` feat(56-02): SliceFsFilesystem::ctl_state; the #451 test waits for Stopping
- `1efb7a01` test(56-02): the ctl state follows the request thread

## Deviations from Plan

- Doc wording for the case where `stop_ctl` runs on the request thread itself: the plan said the state stays `Stopping` "until the thread ends". Nothing records the end of the thread when there is no join, so the doc says that the state stays `Stopping`. This is how the code works. There is no code change from the plan.
- The plan says to run `scripts/safety/clippy.sh`. That script runs clippy on the whole workspace. I ran its clippy command with the same pinned toolchain (1.100.0, from safety.yml) only on the two changed crates, as the plan's `<verify>` says.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/filesystem.rs (`pub fn ctl_state(`)
- FOUND: crates/slicefs-cli/tests/ctl_spool_tests.rs (`the_ctl_state_follows_the_request_thread`)
- FOUND: 25fba0a1, 1efb7a01 (ancestors of HEAD)
