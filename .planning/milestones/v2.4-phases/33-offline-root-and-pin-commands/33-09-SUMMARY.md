---
phase: 33-offline-root-and-pin-commands
plan: 09
subsystem: cli
tags: [expiry, pins, registry, high-water, root-lock, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: with_offline_store driver; 33-03: high_water, note_time, expires property; 33-06/33-08: RootLock, del_ref order, pin commands"
provides:
  - "expiry::run_pass(meta, store, now: u64) -> PassReport { removed, skipped, clock_behind }, Skip { Owner, Default, Held }"
  - "The pass at the start of every changing root and pin command (after the open), and a second decide on the registry that is left"
  - "docs/user/roots.md: the Expiry section"
affects: [33-10, 33-11]

actuals:
  tokens: 7100
  tasks: 2
  commits: 3

plan_head_before: 3ed91cc744875b8656544d6c566d57509b957829
plan_head_after: 34ceb5751cd30b871076b8d7239ff35debd16b22

tech-stack:
  added: []
  patterns:
    - "The pass takes one now from its caller and never reads the clock; tests plant refs with an expires property and inject now = real time + offset (no sleep)"
    - "A removal is: root lock (exclusive try), del_ref (one synced RefDel), lock file removed"

key-files:
  created:
    - crates/slicefs-cli/src/expiry.rs
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/lib.rs
    - crates/slicefs-cli/tests/pin_expiry_tests.rs
    - docs/user/roots.md

key-decisions:
  - "The clock-behind note is printed on every changing command while the clock is behind, also when no ref has ended"
  - "When the second decide refuses, the driver calls finish (not abort): the removals are durable and the store is closed the normal way"
  - "The pass notes now in the registry (note_time) after the guard; the time becomes durable with the next commit (not when a crash-left write log blocks the commit)"

requirements-completed: []

status: complete
---

# Phase 33 Plan 09: The expiry pass Summary

Every changing offline root and pin command now removes the refs that have ended, with one synced `RefDel` each, one `now` for the pass and the command, no removal while the clock is behind the registry high-water time, and no removal of the owner, the default branch or a held ref.

## What was built

- **`expiry.rs` (new):** `run_pass(meta, store, now)`.
  - If `now` is lower than `registry.high_water()`: one stderr note, `clock_behind`, nothing removed, nothing noted.
  - Else `meta.note_time(now)`; for each entry with `expires_at() <= now` (any kind; a bad value is `None`, so never): the owner is skipped (Owner), then the default (Default), then `RootLock::try_acquire(store, id, false)`: `None` skips (Held); with the lock: `del_ref`, `lock.remove()`, push to `removed`. One stderr note for each removal and each skip.
  - The file has no clock read (`SystemTime` count in code: 0).
- **`roots.rs`:** `with_offline_store` runs the pass with `now.secs` right after `open_offline`. A pass error: `abort`, return it. When the pass removed a ref, `decide` is called again on `off.meta.registry()`; its result replaces the first. If that call refuses: `finish` (the removals are durable), then the error. `root list`, `root log` and `pin list` do not call the pass.
- **`lib.rs`:** `pub mod expiry;`.
- **`docs/user/roots.md`:** new section "Expiry" (when the pass runs and which commands; readers never remove; the second check of the arguments and the `no ref matches` exit 1; the note texts; the one-time rule; the clock-behind skip with the exact stderr text and the residual first-pass risk; what is never removed, with the three skip notes; the commit). The opening line and the `--ttl` paragraph no longer say that the removal comes in a later release. The page says that a mount does not take the root lock yet (33-10 changes that).

## Tests

- `cargo test -p slicefs-cli --test pin_expiry_tests`: 18 passed (10 of 33-08, 4 library tests, 4 binary tests). `--lib the_driver_decides`: 1 passed.
  - Library: `expiry_removes_ended_refs_with_one_record_each` (also the boundary: an end time equal to `now` ends, `now + 1` does not; the epoch grows by 3; durable with no commit; lock files gone), `expiry_waits_while_the_clock_is_behind` (also: `now` equal to the high-water time works), `expiry_skips_held_owner_and_default_refs`, `the_pass_time_survives_a_commit_and_a_reload`.
  - Binary: `a_mutating_command_removes_an_ended_pin_first`, `a_mutating_command_skips_expiry_while_the_clock_is_behind`, `a_command_on_a_ref_that_just_expired_sees_it_gone`, `readers_never_expire`.
  - Unit (`roots.rs`): `the_driver_decides_again_after_a_removal` (added; see Deviations).
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `cargo test --workspace` (host): 2063 passed, 0 failed, 16 ignored (33-08: 2054; +9 = 4 library, 4 binary, 1 unit).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2172 passed, 0 failed, 16 ignored (33-08: 2163).

### TDD

Task 1: the stub `run_pass` (no-op) made the first three library tests fail (RED); then the code. Task 2: the three binary tests that change a store failed first; `readers_never_expire` passed at once (nothing expires in a reader), so it is checked by mutation.

### Mutation checks (each restored; the tree holds none)

| Mutation | Result |
|----------|--------|
| comment out `note_time(now)` | `the_pass_time_survives_a_commit_and_a_reload` fails |
| `now <= high_water` | `expiry_waits_while_the_clock_is_behind` and the held/owner/default test fail |
| `t < now` (end time equal to now not ended) | not caught by the plan's tests; caught after I added the equal-time and `now + 1` pins to the first test |
| skip the owner check | the held/owner/default test fails |
| skip the default check | the held/owner/default test fails |
| take the lock of `RefId::NIL` instead of the ref | the held/owner/default test fails |
| no expiry pass in the driver | the three binary tests fail |
| `Ok(d) => decided = d` removed (the second decide result not used) | not caught by the binary tests; caught by the new unit test |
| `pin list` hides ended pins (a lazy reader) | `readers_never_expire` fails |

## Deviations from Plan

### Auto-fixed Issues

None for product code.

### Plan expectations corrected

- **The first library test is stronger than the plan's.** It adds a pin that ends at exactly `now` and one that ends at `now + 1`, because the plan's three refs did not catch `<` for `<=` (mutation above).
- **A unit test for the second decide.** The plan's binary tests only reach the error path of the second `decide` (the clone of a removed pin). The path where the second `decide` gives the result for `act` is not reachable from the commands: no command's `decide` result depends on a ref that can both pass the first check and change in a way that is not a refusal. So `roots::tests::the_driver_decides_again_after_a_removal` plants a pin with `with_offline_store` itself and counts the `decide` calls and the value that `act` gets. It is the only test that fails when the second result is dropped.
- **The binary tests plant the refs with the library** and the test file names the local variable `ended` (not `pin`), so it does not hide the helper `pin`.
- **Task 1 test file at the first commit.** The first commit holds the Task 1 half of `pin_expiry_tests.rs` (14 tests, checked green at that tree); the Task 2 half came with the hook.

### Not tested

- `RootLock::try_acquire` failing with an I/O error (not `WouldBlock`) in the pass: the error is returned with `?`; no test makes the lock directory unwritable.
- The failure of `finish` after a refused second `decide` is ignored (`let _`), as the existing `act` error path ignores an `abort` error: the command error is the one to report.

## Docs

`docs/user/roots.md` matches the code at the end of this plan: the commands that run the pass (`root create|set|unset|clone|delete`, `pin add|rm`), the note texts copied from `expiry.rs`, and the one-`now` rule. It says that in this release no other command runs the pass and that a mount does not take the root lock yet; plan 33-10 adds the mount-start and `gc` passes and the mount lock, and must change those two lines. The new text has no "-ing" verb forms (checked with a grep: only "anything" and "nothing").

## Known Stubs

None.

## Threat Flags

None. T-33-29, T-33-31 and T-33-37 are mitigated and tested as planned. Residual risk (documented in the module doc and the user page): a clock that jumps forward before the first pass is not caught.

## Commits

- ce9fb70 feat(33-09): expiry::run_pass - one now, the high-water guard, held/owner/default skips (Task 1: expiry.rs, lib.rs, four library tests)
- 40d7bd7 feat(33-09): the expiry pass runs at the start of every changing root and pin command (Task 2: roots.rs hook, four binary tests, the unit test)
- 34ceb57 docs(33-09): roots.md describes the expiry pass
- feacae4 docs(33-09): complete the expiry pass plan (SUMMARY, STATE, ROADMAP; the measured `commits: 3` counts the three above)

The gates (clippy, host workspace, Docker) ran once on the final tree, before the three commits. All commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model. No requirement is marked complete: the plan does not say to; PIN-02 finishes with 33-10 and 33-11.

## Self-Check: PASSED

- FOUND: `crates/slicefs-cli/src/expiry.rs` (`pub fn run_pass` 1), `crates/slicefs-cli/tests/pin_expiry_tests.rs` (`fn expiry_waits_while_the_clock_is_behind` 1, `fn a_command_on_a_ref_that_just_expired_sees_it_gone` 1, `fn readers_never_expire` 1); `lib.rs` has `pub mod expiry;` (1); `roots.rs` has `expiry::run_pass` in code (1).
- FOUND commits: ce9fb70, 40d7bd7, 34ceb57 on `feat/phase-33-root-commands`.
