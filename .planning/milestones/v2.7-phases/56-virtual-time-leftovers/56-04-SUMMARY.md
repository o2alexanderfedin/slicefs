---
phase: 56-virtual-time-leftovers
plan: 04
subsystem: ci-gate
tags: [virtual-time, time-inventory, VT-03]
status: complete
requires: []
provides:
  - "time-inventory.sh: event polls by enclosing loop with an exit rule (marks poll, poll-noloop, poll-noexit)"
  - "time-inventory.sh: SPIKES table, class test-spike, record spike, count spike="
  - "comment form // real time: watchdog: <reason>"
affects: [56-05, 56-06, 56-07]
tech-stack:
  added: []
  patterns:
    - "per-line brace depth at line start (D[]) and a walk out through the enclosing blocks to the fn line"
    - "an exemption needs two keys: a reviewed SPIKES row and the #[ignore] attribute"
key-files:
  created: []
  modified:
    - scripts/time-inventory.sh
    - crates/slicefs-cli/tests/store_spec_tests.rs
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/stop.rs
    - crates/storage-engine/tests/takeover.rs
decisions:
  - "Only the innermost enclosing loop decides an event poll; an outer loop with an exit does not save an inner fixed-count loop"
  - "A spike is exempt only by a SPIKES row plus a plain #[ignore]; #[cfg_attr(..., ignore)] does not arm the mark"
metrics:
  duration: ~25 min
  completed: 2026-12-15
actuals:
  tokens: 5245
  tasks: 3
  commits: 3
plan_head_before: f77b12a1dbf4b93e0312b0d4468c9e3fe63542c2
plan_head_after: e2ffc330fe56223dfb043f13c7071e14bc66ee25
---

# Phase 56 Plan 04: Gate rules for event polls and spikes Summary

The time-inventory gate now finds an event poll by its innermost enclosing loop and counts it only when that loop has an exit. A by-hand spike is exempt only through an explicit SPIKES table plus `#[ignore]`. The storage-engine watchdogs use the new `// real time: watchdog:` form.

## Inventory total line

Before (HEAD f77b12a1):

```
total prod=47 test=42 out-of-scope=36 bench=11 clock=11 clock-impl=9 primitive=1 wall=7 other-process=14 lock-stats=5 unclassified=0 event-poll=23 fixed-wait=19 unmarked=0
```

After (HEAD e2ffc330):

```
total prod=47 test=42 out-of-scope=36 bench=11 clock=11 clock-impl=9 primitive=1 wall=7 other-process=14 lock-stats=5 unclassified=0 event-poll=24 fixed-wait=12 unmarked=0 spike=6
```

The plan expected `test=44` and `fixed-wait=14`. Its numbers are from HEAD 8bcf41b3. Between 8bcf41b3 and f77b12a1, plans 56-01 and 56-02 removed two fixed-wait comments under `crates/` (checked with `git diff 8bcf41b3 f77b12a1 -- crates`). The changes this plan made are the same: event-poll +1 (store_spec_tests.rs), spike +6 (the six sleeps of `s5_gate_fairness`), fixed-wait -7.

## Tasks

| Task | Name | Commit |
| ---- | ---- | ------ |
| 1 (tracer) | Event polls are found by their enclosing loop; store_spec_tests.rs re-tag | 480f85d2 |
| 2 | SPIKES table and class test-spike | eb2c20b1 |
| 3 | Watchdog comment form; storage-engine tests reworded | e2ffc330 |

## What changed

- **Event polls.** AWKPROG keeps the brace depth at each line start (`D[i]`). The function `pollmark` walks up from the sleep through the lines that open an enclosing block, up to the fn line. The first loop, while or for line (not an impl line) is the innermost loop. The function `loopexit` gives `poll` when that loop has a while condition (not `while true`), or a `?`, a `return` or a conditional break in its body. Otherwise the mark is `poll-noexit`. No loop before the fn line gives `poll-noloop`. Both marks are class `test-unmarked`. The walk and the exit test read only stripped lines, so text in a string or a comment is not an exit.
- **Spikes.** A plain `#[ignore]` or `#[ignore = ...]` attribute arms a mark. The next fn on the fn stack takes it, and any other code line clears it. Each raw hit has a new field (1 when the top fn has the mark). CLASSPROG reads SPIKES as its third input part. A test hit whose file and fn are in a row, and whose fn has the mark, is `test-spike`. This check comes before the comment mark, so the six S5 sleeps leave the `fixed` records.
- **Watchdog form.** The three storage-engine watchdog comments now use `// real time: watchdog: <reason>`. The header says that this form marks the bound of an event wait and is no reason for a sleep. The `watchdog` row of TEST_EXCEPTIONS stays; plan 56-07 removes it.

## Verification

- `--self-test`: all cases ok, with the new cases `E3` to `E8` and `S1` to `S3`. This was checked on the macOS host (BSD awk 20200816) and in `debian:bookworm-slim` (mawk 1.3.4).
- `--gate` exits 0 on the tree, on the host and under mawk.
- Readers of the gate: only `.github/workflows/ci.yml` runs it (`--self-test`, then `--gate`, by exit code). `docs/design/clocks.md` and `docs/design/adr/0002-composition-root.md` name the script, but they do not describe the old 6-line rule or parse the output, so they need no change.
- The list of event polls before and after differs only by the added `store_spec_tests.rs:43`. No former poll was lost under the exit rule.
- Mutation checks: if the `#[ignore]` condition is removed, S2 fails. If the SPIKES lookup is removed, S3 fails.
- The child entries `lease_child`, `temp_child` and `gc_hold_child` stay `test-event-poll` (0 are `test-spike`).
- All plan acceptance criteria give the expected values. For example, `grep -c 'in the 6 lines above the sleep'` gives 0, the `(watchdog)` count gives 0, `real time: watchdog: ` gives 3, and the diffs of the `.rs` files change only comment lines.

## Deviations from Plan

None in the code. Some notes on the process:

- The baseline numbers differ from the plan (see the total lines above). The plan was written before 56-01 and 56-02 merged.
- The work branch is `chore/56-04`, as the orchestrator assigned it. This is not an `agent-*` branch, so it is outside the executor's default allow-list. The commits were made there as instructed.
- Case E5 (the for of an impl line) passes because the walk reaches the fn line of the method first. The `impl` exclusion is in the rule as the plan says, but no Rust shape puts a sleep directly in an impl block.

## Known Stubs

None.

## Self-Check: PASSED

- Files exist: scripts/time-inventory.sh, crates/slicefs-cli/tests/store_spec_tests.rs, crates/storage-engine/tests/{seal,stop,takeover}.rs
- Commits on HEAD: 480f85d2, eb2c20b1, e2ffc330
