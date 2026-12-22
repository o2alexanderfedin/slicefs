---
phase: 63-gc-exit-code
verified: 2026-12-22T10:51:20Z
status: passed
score: 9/9 must-haves verified
covered_files:
  - .planning/phases/63-gc-exit-code/63-01-PLAN.md
  - .planning/phases/63-gc-exit-code/63-01-SUMMARY.md
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/tests/gc_cli_tests.rs
  - crates/slicefs/src/gc.rs
  - docs/user/README.md
  - docs/user/roots.md
covered_digest: "v4:sha256:66b6dbc57082140e465791eb07d928999bf0f639c73e6c51abf1689e5b5ca81f"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 63: GC exit code Verification Report

**Phase Goal:** An operator or a script sees from the exit code of `slicefs gc` that its store-index step failed.
**Verified:** 2026-12-22T10:51:20Z
**Status:** passed
**Re-verification:** No (initial verification)

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 / GCX-01: a `slicefs gc` run whose index step fails (injected fault) exits non-zero; text and JSON output name the failed step and still show what was freed | VERIFIED | `gc_with` prints `index_line` and `usage_line`, then returns `outcome(&total)` (gc.rs:242-244). `outcome` returns `IndexStepFailed` when `total.index == IndexBuild::Failed` (gc.rs:169-177). `offline.rs:52` calls `fail(json, "gc", &e, gc_exit_code(&*e))`; `gc_exit_code` downcasts to `gc::IndexStepFailed` and returns 3. The binary test `gc_exits_3_when_its_index_step_fails` ran (no root skip note) and passed: exit 3 as text and with `--json`, the `store index: no build; the index step failed in` and `store disk usage:` lines on stdout, the JSON `error` names `store-index step` with no `/`, then exit 0 and `store index: built` after the modes come back. |
| 2 | SC2 / GCX-02: the background collector of a mount does not stop on a failed index step and tries again next round | VERIFIED | `git diff --quiet origin/develop HEAD -- crates/storage-engine crates/slicefs/src/collector.rs crates/slicefs/src/mount.rs` exits 0. The engine's `index_failed` (storage-engine/src/collect.rs:851) returns `Ok(())` for an index error, so the round does not fail. The new `outcome` check lives only in `gc_with`, and only `run_gc` and `gc_report` call `gc_with`. Only `cmd/offline.rs` calls `run_gc`; the mount uses `gc_report` in tests only (mount.rs:3392, 3402). This is the behavior from before the phase, with no code change. Behavior: the engine test `a_failed_index_step_does_not_stop_the_deletes_of_the_round` (storage-engine/tests/collect_index.rs, `NoSnapWrites`) passed in this run: the round ends Ok with `IndexBuild::Failed`, and the next round has no index error. The mount loop (collector.rs:396-411) only writes a line for an Ok round and goes on; an Err round also goes on. |
| 3 | SC3 / GCX-03: `docs/user` lists the exit codes of `slicefs gc` | VERIFIED | roots.md has the new section `### Exit status of slicefs gc` with codes 0, 1, 2 and 3, the damage-wins rule, the `--json` form, and the note that the mount collector does not stop. README.md and the roots.md page table have a row for code 3 that links to `roots.md#exit-status-of-slicefs-gc`. `docs-check.py pages` and `inbound` both print ok. |
| 4 | D-01: the error comes only when no round built the index and the last round failed | VERIFIED | `outcome` tests `IndexBuild::Failed` on the summed `Collected` (collector.rs `add_index` is unchanged). The unit test `the_outcome_of_a_run_names_the_failed_index_step_and_lets_damage_win` covers Failed and Built, Current, BelowLimit, NotRun, Off, Foreign and NoNumber. |
| 5 | D-02: a run where a later round built the index, or found it up to date, exits 0, and its index line still names the failed rounds | VERIFIED | `only_a_run_that_never_built_and_failed_last_ends_with_the_index_error` drives scripted rounds [Failed, Current] and [Built, Failed]: both end Ok and the line ends with `failed in 1 round`. [Failed, Failed] ends with `IndexStepFailed`. |
| 6 | D-04: the report lines print before the error | VERIFIED | `a_failed_index_step_ends_gc_with_its_own_error_after_the_report` (real `snap_write` fault through `FaultBackend`) checks this order: `expiry:` first, a `gc: freed` line, one `store index: no build; the index step failed in` line, and `store disk usage:` last. The binary test checks the same lines on stdout before exit 3. |
| 7 | D-07: damage wins with exit 1 | VERIFIED | `outcome` checks damaged/missing first. The unit test checks that a run with damage (or missing) and `Failed` gives the scrub message and no `IndexStepFailed`. `gc_exit_code` gives 1 for that string error (offline.rs unit test). |
| 8 | D-05/D-06: the error text names the step, says the next gc tries again, has no path or host; `--json` gives `{"error": ...}` | VERIFIED | The Display text is fixed: `gc: the store-index step failed; the lines above say what gc freed, and the next gc tries the index step again`. `cmd::fail` prints `{"error": e.to_string()}` with `--json`. The binary test parses the JSON line. |
| 9 | Exit-code mapping: 3 for IndexStepFailed, 1 for all else | VERIFIED | `gc_exit_code_tells_the_index_step_from_other_errors` passed. |

**Score:** 9/9 truths verified (0 present, behavior-unverified)

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/gc.rs` | `pub struct IndexStepFailed`, `outcome`, tests | VERIFIED | Present, used by `gc_with`, and exercised by 3 new tests |
| `crates/slicefs-cli/src/cmd/offline.rs` | `gc_exit_code` | VERIFIED | Present and wired into the `Cmd::Gc` arm, with a unit test |
| `crates/slicefs-cli/tests/gc_cli_tests.rs` | `gc_exits_3_when_its_index_step_fails` | VERIFIED | Present; it ran (not skipped) and passed |
| `docs/user/roots.md` | `### Exit status of slicefs gc` | VERIFIED | Present, and the page links resolve |
| `docs/user/README.md` | the `\| 3 \|` row | VERIFIED | Present, and it links to the roots.md anchor |

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| offline.rs | gc.rs | `downcast_ref::<gc::IndexStepFailed>` | WIRED | offline.rs:82 |
| gc.rs | collector.rs | `run_rounds_checked` then `outcome(&total)` | WIRED | gc.rs:241-244 |
| docs/user/README.md | docs/user/roots.md | `roots.md#exit-status-of-slicefs-gc` | WIRED | docs-check pages/inbound: ok |

### Data-Flow Trace (Level 4)

| Artifact | Data Variable | Source | Produces Real Data | Status |
|----------|---------------|--------|--------------------|--------|
| gc.rs `outcome` | `total.index` | the summed `Collected` of `run_rounds_checked` (engine `index_failed` sets `Failed`) | Yes: a real `snap_write` fault in process, and a read-only `snap` tree for the binary | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| gc unit and in-process tests | `cargo test -p slicefs --lib gc` | 10 passed, 0 failed (36.8 s) | PASS |
| Binary exit 3 (text and `--json`), then exit 0 | `cargo test -p slicefs-cli --test gc_cli_tests -- --nocapture` | 10 passed, 1 ignored (child helper that was already there); no skip note, so the fault test ran | PASS |
| The engine round stays Ok on an index fault (GCX-02) | `cargo test -p storage-engine --test collect_index a_failed_index_step_does_not_stop_the_deletes_of_the_round -- --exact` | 1 passed | PASS |
| Exit-code mapping | `cargo test -p slicefs-cli --lib gc_exit_code` | 1 passed | PASS |
| No change to the engine and the mount collector | `git diff --quiet origin/develop HEAD -- crates/storage-engine crates/slicefs/src/collector.rs crates/slicefs/src/mount.rs` | exit 0 | PASS |
| Docs links/anchors | `python3 -I scripts/docs-check.py pages docs/user/roots.md docs/user/README.md` and `inbound docs/user/roots.md` | ok / ok | PASS |

### Probe Execution

Not applicable: the phase declares no probe scripts.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| GCX-01 | 63-01 | exit 3 on a failed index step; the output still shows what was freed; the `--json` error names the step | SATISFIED | Truths 1, 4-9 |
| GCX-02 | 63-01 | the background collector does not change | SATISFIED | Truth 2 (no diff) |
| GCX-03 | 63-01 | docs/user lists the exit codes and the retry | SATISFIED | Truth 3 |

No orphaned requirements: REQUIREMENTS.md maps only GCX-01..03 to Phase 63.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (none) | - | No TBD/FIXME/XXX/TODO/HACK/todo!/unimplemented! in the added lines | - | - |

Info: the SUMMARY says that the workspace coverage (floor 95.00) was not measured for this phase. Every new production line (the `IndexStepFailed` Display, both branches of `outcome`, both branches of `gc_exit_code`) runs in the unit tests. The coverage gate of the CI is still the check of record. This is not a phase success criterion.

### Human Verification Required

None. 63-01-PLAN.md has no `<human-check>` block and no checkpoint task (the grep found nothing).

### Gaps Summary

No gaps. The code shows each roadmap success criterion and each plan must-have, and the tests prove them. The tests ran again in this verification and passed.

---

_Verified: 2026-12-22_
_Verifier: Claude (gsd-verifier)_

> Note 2026-12-22: rows 4 and 5 check the first rule (D-01/D-02). After review WR-02/WR-03 the rule changed: exit 3 when the index step failed in any round (`index_errors > 0`); damage still wins with exit 1. The renamed test `a_run_with_a_failed_index_step_in_any_round_ends_with_the_index_error` covers the new rule (63-01-SUMMARY.md, Review fixes).
