---
phase: 56-virtual-time-leftovers
plan: 06
subsystem: tests
tags: [virtual-time, time-inventory, VT-03]
status: complete
requires: [56-03, 56-04]
provides:
  - "five slicefs-cli real-process and FUSE polls tagged test-event-poll"
  - "five slicefs-cli watchdog bounds in the form // real time: watchdog: <reason>"
affects: [56-07]
tech-stack:
  added: []
  patterns:
    - "an event-poll re-tag only after a check that the loop has a real-time bound"
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/slicefs-cli/tests/sigterm_mount_tests.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/slicefs-cli/tests/flusher_tests.rs
    - crates/slicefs-cli/tests/gc_clock_tests.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
decisions: []
metrics:
  duration: ~10 min
  completed: 2026-12-15
actuals:
  tokens: 1931
  tasks: 3
  commits: 3
plan_head_before: e8b89382be3a18a9ad3d37350c9e07e9e180edea
plan_head_after: a49ee09b516071ee34e5a83d25ed606f747e9823
---

# Phase 56 Plan 06: Event-poll re-tags and the watchdog form in the slicefs-cli tests Summary

Five bounded polls of real child processes and a busy FUSE mount are now `test-event-poll`. The five slicefs-cli watchdog bounds use `// real time: watchdog: <reason>`. Only comment lines changed.

## Bound check (T-56-15)

Before each re-tag, the loop was read to confirm that it has a real-time bound and that it re-checks a real condition:

| Site | Condition checked | Bound |
|------|-------------------|-------|
| `fuse_mount_tests.rs` `unmount_with` | fusermount/umount success, `is_mounted` | `assert!(Instant::now() < deadline)` (WAIT) |
| `sigterm_mount_tests.rs` `Reaper::wait_exit` | `child.try_wait()` | `begin.elapsed() >= WAIT` returns `None` |
| `temp_branch_tests.rs` `spawn_temp_mount` | READY line, `try_wait` | `LIMIT`, kill and panic |
| `root_commit_tests.rs` `client` | `child.try_wait()` | `DEADLINE`, kill and panic |
| `gc_cli_tests.rs` `gc_after_a_killed_hold` | READY line, `try_wait` | `CHILD_LIMIT`, kill and panic |

All five have a bound, so no code change was necessary.

## Tasks

| Task | Commit | Result |
|------|--------|--------|
| 1 (tracer): unmount, daemon exit and temp child polls | 1f0b3cb4 | gate exit 0; 0 `fixed` records in the 3 files; 3 `test-event-poll` hits |
| 2: root commit client and gc hold child polls | 81587bd4 | gate exit 0; 0 `fixed` records in the 2 files; 2 `test-event-poll` hits |
| 3: watchdog comment form | a49ee09b | 5 `real time: watchdog: ` lines; 0 `(watchdog)`; gate exit 0 |

Tracer feedback gate: the Task 1 verify passed again end to end before Task 2.

## Verification

- `bash scripts/time-inventory.sh --self-test` exits 0, and `--gate` exits 0.
- No `fixed` record remains in the five poll files. The only `fixed` records left in the inventory are three in `crates/slicefs-cli/tests/stress_harness.rs`, which belongs to plan 56-05.
- `git diff e8b89382 -- crates` has 10 changed lines. All of them are `//` comment lines.
- The five watchdog sites use `recv_timeout`, not a sleep, so the inventory has no record for them. The change is to the comment form only.
- No test run: this plan changes only `//` line comments. A comment change cannot change how a test builds or runs.

## Deviations from Plan

None. The plan was executed exactly as written.

## Self-Check: PASSED

- Commits 1f0b3cb4, 81587bd4 and a49ee09b are on HEAD (chore/56-06).
- All ten modified files exist.
