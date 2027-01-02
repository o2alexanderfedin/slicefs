---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 01
subsystem: testing
tags: [replay, write-log, busy-store, red-tests, suite-runner]

requires:
  - phase: PR #850 (fix/destroy-busy-finalize, merge 28afd524)
    provides: the D-28 fix, the #847 truncate rule, the #849 lease keep, the #847 rig `crash_with_a_logged_truncate`
provides:
  - 71-base.txt (phase base fe9f9a66)
  - 71-d28.txt (pr=850, merge=28afd524, 39 test= lines)
  - 71-suites.sh (bounded background suite runner)
  - six red tests of D-10 and REL-02 in the tests module of mount.rs, ignored "red until 71-07"
  - the REL-02 rig in mount.rs tests (rel02_run, Rel02Disk, rel02_read_back, rel02_stall_run)
affects: [71-07, 71-09, 71-14]

actuals:
  tokens: 16800
  tasks: 2
  commits: 4  # measured from the ledger: dd9664d0, 1115607a, 53d49787 (first summary), f4ca9987
plan_head_before: c1255269b971a956cb78e547b6f3e161e045bc67
plan_head_after: f4ca9987bc00e7032e4259b8393ccaa4da2be5dd

tech-stack:
  added: []
  patterns:
    - "REL-02 rig: a disk script on a tracked loop of the ManualClock sees the busy puts of the recovery through `busy.slot_wait` of the store, and gives store progress only in a pause of the recovery"
    - "Assert order of a red test: rig facts, then the content after a new start, then the result, the text and the time"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-base.txt
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-d28.txt
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-suites.sh
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-01-red-truncate.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-01-red-replay.log
  modified:
    - crates/slicefs/src/mount.rs (tests module only)

key-decisions:
  - "The red runs do not use --test-threads=1: production code writes ids straight to stdout, and with one thread that output splits the libtest line `test <name> ... FAILED`"
  - "The rounds test gives store progress every 58 s, not 59 s: a round comes at most one pause and one hand-back after its time, so 59 s can put two progress events more than 60 s apart"
  - "71-suites.sh waits up to 30 s after TERM for the whole process group, then sends KILL"

requirements-completed: []

duration: 95min
completed: 2026-12-27
status: complete
---

# Phase 71 Plan 01: Precondition, suite runner and replay red tests Summary

**The D-28 fix (PR #850) is in HEAD and its 39 regression tests pass. The plan adds a bounded suite runner and six replay tests that fail on the base for the real cause: the replay stops at the first busy result and does not wait.**

REL-02 is not complete after this plan. The plan adds only red tests. Plan 71-07 makes them green.

## Performance

- **Duration:** about 95 min
- **Completed:** 2026-12-27
- **Tasks:** 2 of 2
- **Files:** 1 crate file changed (tests module only), 5 phase files added

## Task 1: precondition, records, runner, busy truncate red test

### Precondition (D-28)

- `gh pr list --head fix/destroy-busy-finalize --state merged` gives PR #850 with merge commit `28afd524d3b74b07e26da1fcecd9552ff013ed2d`. `git merge-base --is-ancestor` exits 0 on HEAD.
- The PR diff adds 39 `#[test]` functions. Each one ran by name with `-- --exact` on HEAD, and each one passed. No run said `0 passed`:
  - `-p chunk-store --lib`: 1 test.
  - `-p metadata --lib`: 1 test.
  - `-p slicefs-cli --test store_busy_tests`: 9 tests.
  - `-p slicefs-cli --test temp_branch_tests`: 3 tests.
  - `-p slicefs --lib`: 25 tests (`filesystem::tests` 6, `mount::tests` 9, `oplog::tests` 4, `patient_wait_tests` 6).
- These include the #847 tests: `oplog::tests::a_truncate_that_does_not_apply_is_an_error`, `a_busy_truncate_in_a_replay_fails_the_replay` (store_busy_tests) and `mount::tests::a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content`.
- `grep -c "fn crash_with_a_logged_truncate" crates/slicefs/src/mount.rs` is 1.
- `71-d28.txt` has `pr=850`, the `merge=` line and the 39 `test=` lines. Each line has the full test path and `-- --exact`.
- `71-base.txt` is `fe9f9a66fa60d79e37cde1366fc8435c9949e777` (`git merge-base HEAD origin/develop`).

### The base rule for a failed `O_TRUNC` open (#847)

On the base, the `Truncate` arm of `Replayer::step` skips only a gone inode (`MetaError::NotFound`). Any other failed `O_TRUNC` open stops the replay at once with `Err(bad("truncate"))`, also a busy one. There is no wait. Phase 71 adds the wait.

### Suite runner `71-suites.sh`

- Arguments: `LOG CAP_MIN SET...`. It refuses changes in `crates` that are not committed. It writes the two header lines of rule 1, then one `# suite:` line and one `exit=` line for each SET. The last line is `SUITES runs=<n> failed=<k>`.
- The cap is a `/usr/bin/perl` wrapper. The work runs in its own process group. At the cap the wrapper sends TERM to the group and waits up to 30 s until the group is gone. Then it sends KILL. The log then ends with `SUITES capped`.
- Smoke results on a clean tree (the verify command of the plan, exit 0):
  - (a) `-p slicefs --lib oplog::tests::borrowed_write_matches_replay_format`: exit 0, last line `SUITES runs=1 failed=0`.
  - (b) `-p no-such-crate-71`: exit 1, last line `SUITES runs=1 failed=1`.
  - (c) untracked `crates/71-dirty-smoke.tmp`: exit 1, log `SUITES dirty`.
- A one-time check of the cap with a fake cargo and a 1-minute cap:
  - A child that obeys TERM: `SUITES capped` after 61 s, no process of the group left.
  - A child that ignores TERM: `SUITES capped` after 90 s, no process of the group left.

### Red test `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits`

- The test uses the #847 rig as it is: `crash_with_a_logged_truncate` with 64 KiB old bytes and 3000 new bytes, `pack_objects: 4`, `slot_stall: 1 s`, and two helpers that hold both upload slots. The recovery runs with no hand-back and with `RecoverOpts.stall_limit` 7 s. The disk is free at the first slot-wait give-up.
- Red reason on the base (`71-01-red-truncate.log`): `the recovery must wait for the busy truncate and end Ok: Err("write log replay failed: write log record 0 (truncate) did not replay: errno 5: Truncate { ino: 3 }; ...")`.
- The rig asserts passed: `held >= 2` and 1 slot wait.
- The new start reads 3000 bytes, `new=true`. No byte is lost on the base.

## Task 2: setattr and REL-02 red tests

All five tests use the same rig, `rel02_run`. It has the #793 shape: the recovery runs in `drive` in a `HandBack` scope of 100 ms, and two helpers hold both upload slots. A disk script runs on a tracked loop of the clock. All five tests failed on the base (`71-01-red-replay.log`). In each test the rig asserts passed (`held 2`, 1 slot wait, no rig error). A new start then read the file back in full.

| Test | Red reason on the base |
|------|------------------------|
| `a_busy_setattr_size_in_a_replay_waits` | `the recovery must wait for the busy size change and end Ok: Err("... write log record 0 (setattr) did not replay: errno 5: Setattr { ino: 3, ... size: Some(3000) ... }")` after 100 ms |
| `rel02_a_replay_waits_on_a_busy_store_through_five_rounds` | `the recovery must wait while the store makes progress and end Ok: Err("... the release of inode 3 at the end of the write log did not replay: errno 5 ...")` after 100 ms. The first busy result is at the release at the end of the replay, not in the `Write` arm. 0 rounds ran |
| `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log` | `the error must name the stall:` the text is "... did not replay: errno 5 ..."; the error came after 100 ms. The text names `inode 3` already |
| `rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log` | `the error must name the stop:` the text is "... did not replay: errno 5 ...". The stop flag asserts pass on the base: the store flag is clear before `stop_process` and set after it, and the flag of a new `App` is clear. The error came 100 ms after the start of the recovery, before any pause. The script then set the stop |
| `rel02_recover_pending_waits_with_the_configured_stall_limit` | `the recovery failed after 100ms, before the configured stall limit 7s` |

## No loss on the base

In each of the six red tests, the new start after the failed recovery read the file back in full. A failed replay on the base keeps the write log. No GitHub issue was opened, because the base does not lose acknowledged bytes in these cases. #847 is the issue of the old truncate loss.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `dd9664d0` | test(71-01): D-28 record, phase base, suite runner, busy truncate red test |
| 2 | `1115607a` | test(71-01): red tests of the busy setattr replay and of REL-02 |
| 2 (fix) | `f4ca9987` | test(71-01): the stop test asserts that the replay returns in the hold of the clock |

## Verification

- `cargo test -p slicefs --lib mount::tests`: 96 passed, 0 failed, 6 ignored.
- `scripts/time-inventory.sh --gate`: exit 0 (`unclassified=0`, `fixed-wait=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0. `scripts/fault-ledger.sh --strict`: `LEDGER ok`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`. The first run found `clippy::type_complexity` in a new test helper. The type alias `Rel02ReadBack` fixed it. After the stop test fix (`f4ca9987`), `cargo +stable clippy -p slicefs --all-targets` with the same flags passed. The red tests ran again after each fix, with the same red reasons.
- The part of `mount.rs` before its first `#[cfg(test)]` line is the same as on the base. `Cargo.lock` and the `Cargo.toml` files did not change.
- Mutations: none. `71-VALIDATION.md` gives no mutation to 71-01 (red tests only). The red run on the base is the check that each test catches the missing behaviour.

## Deviations from Plan

**1. [Rule 3 - Blocking] The red runs do not use `--test-threads=1`.**
- `roots::clone` writes ids straight to stdout. With one test thread, libtest writes `test <name> ... ` before the test. The ids then come between the name and `FAILED`, so the count grep of the plan finds 0 lines.
- With more threads, libtest writes the whole line after the test. The command is otherwise the same as in the plan.

**2. [Rule 1 - Bug in the plan timing] The rounds test uses a 58 s round, not 59 s.**
- This comes from an analysis of the `retry_busy` doc, not from a run (no base run reaches a round).
- A round must come in a pause of the recovery. So it comes up to one pause (`PAUSE_MAX`, 1 s) and one hand-back (100 ms) after its time. With 59 s, two progress events can be 60.1 s apart, and the 60 s stall limit can end the wait.
- With 58 s the most is 59.1 s. The test asserts `waited >= 6 x 58 s = 348 s`. That is more than the plan's 5 x 59 s.

**3. [Rule 2 - Missing critical] KILL after TERM in `71-suites.sh`.**
- The plan asks for TERM to the group at the cap. A check showed that a group member that ignores TERM stays after the first child ends.
- The wrapper now waits up to 30 s for the whole group, then sends KILL. Both cases were checked.

**4. New test helpers (test module only).**
- `crash_with_a_logged_size_change` puts the `Setattr` record in with `log_op`, as `crash_with_a_logged_truncate` does. A live size change would store the new tail chunk, so the replay could find it already stored.
- `rel02_run`, `Rel02Disk`, `Rel02Run`, `rel02_read_back`, `rel02_stall_run`, `rel02_app` and `rel02_watchdog` are the shared REL-02 rig. `crash_with_a_logged_truncate` was not copied: the count is still 1.

**5. The WR-05 test asserts a range, not one exact time.**
- The plan says "exactly `start + 7 s`". The retry checks the stall at its checks, and the clock moves in steps of 10 ms. So the test asserts: at or after 7 s, under 7 s + `PAUSE_MAX` (1 s), and under 60 s (the default). The last bound catches a recovery that uses the default (M11).

**6. The stop test asserts the return in the hold of the clock.**
- The script holds the clock (a tracked loop) from the stop until the recovery returns. A check that the clock time did not move could not fail. So the test asserts that the recovery returned while the script held the clock (a real-time bound of 30 s, below the 60 s settle cap of the clock).
- A rig assert checks that the stop of one `App` does not reach a new `App`. It passes on the base.

**7. Branch.** The commits are on `gsd/phase-71-busy-store`, as the owner rules say (sequential run, `use_worktrees=false`). This is not an `agent-*` branch, and it is not a protected branch.

**8. Rule slip: two cargo processes at one time.** The D-28 runs of `-p chunk-store` and `-p metadata` started in one tool step, so they ran at the same time one time. Both passed. All other cargo runs were one at a time.

ROADMAP, STATE and REQUIREMENTS were not changed: the orchestrator said so, and REL-02 is not complete.

## Notes for Plan 71-07

- The disk scripts of the rig see the busy tries of the recovery through `busy.slot_wait` of the store. `recover_pending` makes its own file system, so `store_busy_retries` cannot be read. Each script sleeps on the clock in steps of 10 ms and stops when the recovery returns. So the base runs end fast.
- The stop test needs the stop flag to end the retry pause of the replay at once: it asserts that the recovery returns while the script holds the clock at the stop.
- No base run reached a round: `Rel02Disk::round` and the 58 s spacing of the rounds test did not run yet. Plan 71-07 runs them first. It can fix the mechanics of a round, but it must not weaken an assert.

## Flakes

None seen. Each red test ran two times on the base with the same result.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: 71-base.txt, 71-d28.txt, 71-suites.sh, 71-01-red-truncate.log, 71-01-red-replay.log
- FOUND: commits dd9664d0, 1115607a, f4ca9987 in HEAD
