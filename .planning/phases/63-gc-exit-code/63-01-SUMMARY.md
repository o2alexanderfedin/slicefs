---
phase: 63-gc-exit-code
plan: 01
subsystem: gc
status: complete
tags: [gc, exit-code, store-index, cli, docs]
requires: []
provides:
  - "gc::IndexStepFailed typed error (slicefs gc exit status 3)"
  - "gc_exit_code mapping in cmd/offline.rs (3 for IndexStepFailed, 1 for all else)"
  - "docs: exit status list of slicefs gc"
affects: [slicefs gc, docs/user/roots.md, docs/user/README.md]
tech-stack:
  added: []
  patterns:
    - "typed error + downcast_ref in the CLI arm (same as scrub::DamageFound)"
    - "test Backend that wraps DirBackend packs with a snap_write fault switch"
key-files:
  created: []
  modified:
    - crates/slicefs/src/gc.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - docs/user/roots.md
    - docs/user/README.md
decisions:
  - "slicefs gc exits 3 only when the summed index state of the run is Failed; damage wins with exit 1"
  - "The IndexStepFailed text is fixed: no path and no host name"
metrics:
  duration: 17 min
  completed: 2026-12-22
estimate:
  tokens: 75000
  tasks: 3
actuals:
  tokens: 6900
  tasks: 3
  commits: 3
plan_head_before: 4a66bd5906def650b2a7020ac742846536a6b333
plan_head_after: e2af2ed463ed6ab4621350cc5219b78a3ba95e26
---

# Phase 63 Plan 01: GC exit code Summary

`slicefs gc` now exits with code 3 (typed error `gc::IndexStepFailed`) when the index step failed in any round of the run (rule changed after review WR-02/WR-03; see "Review fixes"). It still prints the expiry, round, `store index:` and disk-usage lines first. Damaged packs and missing live objects still win with code 1. The engine and the mount collector did not change.

## Tasks

| Task | Name | Commit |
|---|---|---|
| 1 | End to end: injected index-step fault gives IndexStepFailed and exit 3 | 6a2778f9 |
| 2 | Outcome table, multi-round runs, D-11 sweep, clippy | bb85c983 |
| 3 | User docs: exit codes of slicefs gc | e2af2ed4 |

## Early check (snap folder)

The engine calls `snap_write` from `collect` only through `store_index` (the index build). `pack_list::store_object` and `snap_make` run only during commits. The `lock-snap` file is in the store root, not in `snap/`. A fresh seed has no unnamed snapshot objects, so the first round takes the clean-store path straight to `index_round`, with no `snap_remove`. I checked this by running the binary: with a read-only `snap` tree, two runs in a row exited 3 (text and `--json`) and the stdout line was `store index: no build; the index step failed in ...`. With the modes back, the next run exited 0 and printed `store index: built ...`. The test ran on macOS as a normal user, so the root check did not skip it.

## Tests

- `gc::tests` (slicefs lib): 4 passed. New: `a_failed_index_step_ends_gc_with_its_own_error_after_the_report`, `the_outcome_of_a_run_names_the_failed_index_step_and_lets_damage_win`, `only_a_run_that_never_built_and_failed_last_ends_with_the_index_error`.
- `cmd::offline::tests::gc_exit_code_tells_the_index_step_from_other_errors`: passed.
- `gc_cli_tests::gc_exits_3_when_its_index_step_fails`: passed, not skipped (about 3 s on the real clock, with no sleep).
- D-11 sweep: `cargo test -p slicefs --lib` 690 passed. The 13 slicefs-cli test files passed: collector 12, collector_wiring 5, engine_layout 17, fixed_commit_mount 3, gc_cli 10 (+1 ignored child helper, already there), gc_clock 1, lease 18 (+1 ignored, already there), crash_inproc 54, mount_roots 11, raw_objects 6, rehash 69, seed_existing 9, store_header 23. slicefs `branch_open_gets` 3 and `store_v11_fixture` 8 passed. No existing test needed a change: none of them ends a run with a failed index step.
- clippy `-p slicefs -p slicefs-cli --all-targets -D warnings -D clippy::allow_attributes_without_reason`: clean (the only warnings come from the vendored `fuser`, as before).
- docs-check selftest, pages and index: ok.
- No-diff guard on crates/storage-engine, collector.rs and mount.rs: exit 0.
- Coverage: not measured. I did not start the instrumented Docker run of the whole workspace (`scripts/docker-linux-test/coverage.sh`, nextest on the full workspace). Facts: the script ignores `/(tests|benches|benchmarks|vendor|examples)/`, so `crates/slicefs-cli/tests/gc_cli_tests.rs` is not counted. The in-source `#[cfg(test)]` module of gc.rs is counted. The last gate passes on record were 95.36 to 95.53. Unit tests run every new production line: `IndexStepFailed` Display, both branches of `outcome`, and both branches of `gc_exit_code`. The test-only `FaultPacks` forwards some methods that no test of this plan calls (for example `snap_remove`). These are a few lines out of the whole workspace, so the effect on the 95.00 floor is very small, but no run measured it.

## Deviations from Plan

None in behavior. Two small test details:
- The skip note of the binary test does not repeat the test name, so the plan's grep count of 1 holds.
- In the scripted multi-round test, each case also checks the end of the `store index:` line. For [Built, Failed], the line also ends with "failed in 1 round" (D-02).

- Task 2 has `tdd="true"`. `outcome` came from Task 1, as the plan orders, so the new Task 2 tests passed on their first run. A RED step was not possible.
- State queries: `state.advance-plan` returned `plan_position_unreadable`, and `state.update-progress` returned `no Progress: line found in STATE.md body`. The STATE.md body of milestone v2.9 has no plan-position line or Progress line in the form that these queries read. The metric row, the decision, the session and the frontmatter progress (1/1 plans) were written. `roadmap.update-plan-progress 63` marked 63-01 done (1/1 plans) and returned `complete: false`. I did not edit STATE.md by hand.

The docs text went through af:plain (ASD-STE100) before it went into the files.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/gc.rs (pub struct IndexStepFailed)
- FOUND: crates/slicefs-cli/src/cmd/offline.rs (gc_exit_code)
- FOUND: crates/slicefs-cli/tests/gc_cli_tests.rs (gc_exits_3_when_its_index_step_fails)
- FOUND: commits 6a2778f9, bb85c983, e2af2ed4 on HEAD

## Review fixes (2026-12-22)

These fixes answer 63-REVIEW.md. The orchestrator made the decisions, and they can be changed later.

| Finding | Fix | Commit |
|---|---|---|
| WR-02, WR-03 | New rule, which replaces D-01/D-02: `slicefs gc` exits 3 when the index step failed in any round (`total.index_errors > 0`). Damage still wins with exit 1. An earlier `Built` does not prove a good index, because a later round can delete packs after its rebuild failed. `outcome`, its table test, and the multi-round test (renamed `a_run_with_a_failed_index_step_in_any_round_ends_with_the_index_error`, with a clean case added) match the rule, and so do the module doc, the `run_gc` errors and 63-CONTEXT.md D-01/D-02 (old text kept as superseded). | 07eefecc |
| WR-01, IN-01 | `IndexStepFailed { report: String }`. `gc_report` downcasts the error and puts the report lines into it. `run_gc` leaves `report` empty because it printed the lines. `Display` does not print the report. New text: `gc: the store-index step failed; the report on stdout says what gc freed, and the next gc tries the index step again`. The in-process test checks that the `gc_report` error has the expiry, `store index:` and disk-usage lines. `gc_exit_code` still gives 3 for an error that has a report. | b6c1cebb |
| WR-04 | `GC_EXIT_HELP` after the options of `slicefs gc --help` (codes 0, 1, 2 and 3, the same pattern as scrub and report). The old "Exit status 1 when" sentence is gone. New test `gc_help_lists_each_exit_status`. No other test snapshots the gc help. | beaaf074 |
| WR-02, IN-01 docs | roots.md: the paragraph, row 0 (it no longer says that a later build gives 0) and row 3 (the new message). The text went through af:plain. README.md row 3 and roots.md line 407 were still correct, so they did not change. | 4d6a6599 |
| WR-05 | No code change. The Linux Docker run (`scripts/docker-linux-test/run.sh`) runs the tests as root. On Linux, `gc_exits_3_when_its_index_step_fails` takes its root skip and reports ok. The in-process test `gc::tests::a_failed_index_step_ends_gc_with_its_own_error_after_the_report` (a FaultBackend `snap_write` fault, so no root check) covers the logic there. The binary wiring (process exit code 3, stderr shapes) runs only in the macOS job. | - |

Tests after the fixes:
- `cargo test -p slicefs --lib`: 690 passed (`gc` filter: 10 passed).
- `cargo test -p slicefs-cli --lib`: 85 passed.
- slicefs-cli test files: gc_cli 10 (+1 ignored, as before), gc_clock 1, collector 12, lease 18 (+1 ignored, as before), store_header 23, collector_wiring 5, engine_layout 17, fixed_commit_mount 3, mount_roots 11, raw_objects 6, rehash 69, seed_existing 9, crash_inproc 54. All passed. No existing test needed a change: none of them has a failed index step in a successful run.
- slicefs `branch_open_gets` 3 and `store_v11_fixture` 8 passed.
- clippy `-p slicefs -p slicefs-cli --all-targets -D warnings -D clippy::allow_attributes_without_reason`: clean (only the vendored `fuser` warnings, as before).
- docs-check selftest, pages and index: ok.
- The built binary prints the `Exit status:` block (0, 1, 2, 3) in `slicefs gc --help`.
- No-diff guard on crates/storage-engine, collector.rs and mount.rs against origin/develop: no diff.
- REQUIREMENTS.md GCX-01 ("When the store-index step of `slicefs gc` fails, the command exits with code 3") already agrees with the new rule, so it did not change.
