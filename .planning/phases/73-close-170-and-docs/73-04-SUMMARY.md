---
phase: 73-close-170-and-docs
plan: 04
subsystem: testing
tags: [gates, linux, coverage, final-head, doc-01, doc-02, doc-03]

requires:
  - phase: 73-01
    provides: the code changes of the phase (tests, harness knobs, comments)
  - phase: 73-02
    provides: the waits list and the limits.md section that the docs checks read
  - phase: 73-03
    provides: the mutation proof, with no code change
provides:
  - 73-04-gates.log, 28 local gates on the final code head H, PASS=28 FAIL=0
  - 73-04-linux.log, run.sh all and coverage on H under one lock hold, with the verdict line
affects: [73-05 (S7 runs cite H), 73-06 (comment on #170 and phase summary cite H)]

actuals:
  tokens: 0
  tasks: 2
  commits: 2
plan_head_before: 02543a3bb278da39a2dbb8805be90eaee2e76dba
plan_head_after: a6793fc520ed54c849591cf96f5f771f1f3bcf4d

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/73-04-gates.log
    - .planning/phases/73-close-170-and-docs/73-04-linux.log
  modified: []

key-decisions:
  - "H is 02543a3b, the head of plan 73-03: no gate failed, so no fix commit moved it"
  - "A second touch of crates/ before coverage, so that each run of the lock hold starts from fresh dates (owner rule), with its own `# touched` line"

requirements-completed: [DOC-01, DOC-02, DOC-03]

completed: 2027-01-01
status: complete
---

# Phase 73 Plan 04: Gates on the final code head Summary

**All gates of D-15 pass on H = `02543a3bb278da39a2dbb8805be90eaee2e76dba`: 28 local gates (PASS=28 FAIL=0), `run.sh all` exit 0, and `COVERAGE floor=95.00 result=ok` (tests-only workspace 95.61). No fix was needed and no flake was seen.**

## The head H

`02543a3bb278da39a2dbb8805be90eaee2e76dba`, the last commit of plan 73-03. Every change of the phase under `crates/`, `scripts/` and `docs/` is in it. The two commits of this plan add only logs under `.planning/`, and `git diff --quiet H HEAD -- crates scripts docs Cargo.lock` exits 0 (the linux log records its HEAD as the commit of the gates log, `b1965c22`, with the same code tree).

## Local gates (Task 1, `73-04-gates.log`)

| Gate | Result |
|---|---|
| `cargo +1.101.0 check --workspace --all-targets` | ok, 100 s |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.101.0 result=ok`, `UNSAFE files=38 tokens=184 result=ok` |
| `time-inventory.sh --gate` | `unclassified=0 fixed-wait=0 busy-wait=0 unmarked=0` |
| `storage-inventory.sh --gate` | `unclassified=0` |
| `fault-ledger.sh --strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` |
| docs-check: commands, selftest, pages, index, facts (troubleshooting, reporting-bugs), inbound `limits.md`, summary of 73-02 | all ok |
| token check of `73-02-facts.md` | 23 rows, every token found once |
| `make-notes.sh --self-test` | ok, 108 cases |
| `harness-knobs-selftest.sh` | ok, 7 cases |
| `slicefs-cli` tests `store_busy_tests` (27), `patient_waits` (3), `busy_exit_codes` (7), `lock_free_io` (33), `stress_harness` (15); `stress_harness` with `extended-tests --no-run` | ok |
| `metadata --lib` (185), `slicefs --lib handlers::tests` (90) | ok |
| grep `STORE_WAIT`, `S7_STORE_WAIT_MS`, `store_wait_ms` in crates, docs, scripts, .github | no hit |
| `git diff --quiet d48dd87b -- Cargo.lock crates/*/Cargo.toml scripts/safety/coverage-floor.txt` | exit 0 (no package, manifest or floor change) |

Files under `crates/` changed since the phase base `d48dd87b`: `metadata/src/wal/mod.rs` and `slicefs-cli/tests/common/mod.rs` (doc comments only), and the tests `patient_waits.rs`, `store_busy_tests.rs`, `stress_harness.rs`. 73-03 added no test, so the whole `slicefs --lib` target was not needed.

## Linux (Task 2, `73-04-linux.log`)

One lock hold (`/tmp/slicefs-linux-run.lock`, taken after 0 s), volume `slicefs-target-4026934643`, a touch of all 437 files under `crates/` before `run.sh all` and again before coverage.

- `run.sh all`: exit 0 at 13:35:43Z, 217 `test result: ok` lines, `RESULT multi-mount: PASS`, `RESULT gc-cut: PASS`, no `FAILED` or `panicked` line.
- `scripts/safety/coverage.sh`: exit 0 at 14:00:07Z, 3871 tests run, 3871 passed, 0 skipped; `COVERAGE floor=95.00 result=ok`; tests-only workspace 95.61, merged 95.62, `fuse_callbacks` 84.89.
- The lock folder is gone after the run; no `slicefs-fusetest` container is left.
- Host load was high: 80 to 120 at start, up to 345 during coverage. No test failed under it.

Verdict line: `# VERDICT H=02543a3bb278da39a2dbb8805be90eaee2e76dba local=ok linux=ok coverage=ok`

## Deviations from Plan

- **[Rule 2 - owner rule]** A second touch of `crates/` before coverage (the plan touches once per lock hold). It has its own `# touched 437 files under crates/ before coverage` line.
- None otherwise. No gate failed, so no `fix(73-04)` commit exists and H did not move.

## Flakes, bugs, new names

- Flake: none seen (every test passed on its first run).
- Possible bug: none.
- New public name: none.
- Note (not a failure, not from this phase): `docs-check.py facts` prints `NOTE` lines that a token moved, `troubleshooting` row F54 (`ctl.rs` line 439, table says 425) and `reporting-bugs` row R18 (`cli.rs` line 733, table says 629). Both pages are unchanged by Phase 73. The check still prints `facts: ok`.

## Task Commits

1. Task 1, local gates: `b1965c22`
2. Task 2, Linux run.sh all and coverage: `a6793fc5`

## Known Stubs

None.

## Self-Check: PASSED

- `73-04-gates.log` ends with `# end ... PASS=28 FAIL=0`, has `CLIPPY os=Darwin toolchain=1.101.0 result=ok` and `# H 02543a3b...`; no home path.
- `73-04-linux.log` has `# END run.sh all ... exit=0;`, `COVERAGE floor=95.00 result=ok`, the lock line and the `# VERDICT H=` line.
- Commits `b1965c22` and `a6793fc5` are in the history; `git status --short` was empty before the summary.
