---
phase: 63-gc-exit-code
reviewed: 2026-12-22T10:52:55Z
depth: standard
files_reviewed: 5
files_reviewed_list:
  - crates/slicefs/src/gc.rs
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/tests/gc_cli_tests.rs
  - docs/user/roots.md
  - docs/user/README.md
findings:
  critical: 0
  warning: 5
  info: 1
  total: 6
  necessity: 0
status: resolved
resolved: 2026-12-22
resolution:
  WR-01: "fixed b6c1cebb: IndexStepFailed { report }; gc_report fills it on the exit-3 path; test asserts the report lines"
  WR-02: "fixed 07eefecc: new rule, exit 3 when index_errors > 0 in any round; module doc, roots.md paragraph and table rows match (4d6a6599)"
  WR-03: "fixed 07eefecc: an earlier Built no longer gives 0; [Built, Failed] exits 3 (orchestrator decision, D-01/D-02 updated)"
  WR-04: "fixed beaaf074: GC_EXIT_HELP after the options of slicefs gc --help lists 0, 1, 2, 3; help test added"
  WR-05: "no code change by decision: Linux Docker runs tests as root, so the binary test skips there; the in-process gc.rs test covers the logic on Linux"
  IN-01: "fixed b6c1cebb: text says the report on stdout says what gc freed, no 'lines above'; tests and roots.md row 3 updated"
---

# Phase 63: Code Review Report

**Reviewed:** 2026-12-22T10:52:55Z
**Depth:** standard
**Files Reviewed:** 5
**Status:** issues_found

## Summary

Scope: `git diff origin/develop...HEAD -- crates docs` on `gsd/phase-63-gc-exit-code`, five files.

These parts are correct (checked against the code, not only the tests):

- **Exit code mapping.** `outcome` (gc.rs:169) returns `Box::new(IndexStepFailed)` as the last expression of `gc_with`. Nothing wraps it (no `map_err`, no `format!`), so `gc_exit_code(&*e)` (offline.rs:81-83) downcasts the concrete type and maps it to 3. Every other error maps to 1.
- **Damage before index failure.** `outcome` checks damaged/missing first, so damage gives 1 even when the index step also failed (D-07).
- **Report lines in the CLI.** `run_gc` prints with `println!` (Rust stdout is a `LineWriter`, so each line is flushed at its newline). The index line and the usage line print before `outcome`, so `process::exit` in `fail` loses no line.
- **Panic safety of the permission guard.** `Writable` is declared after `TempDir`, so it drops first, on panic and on the root-skip `return`.
- **No real sleeps.** The in-process tests use `ManualClock::drive`. The binary test has no sleep. A first run took 28.75 s while the machine load average was about 41–60. A rerun took 2.86 s, which matches the SUMMARY, so the long run is not a finding.
- **Last round always reaches the index step.** Each completed engine round reaches `index_round` on both paths (collect.rs:734-738, 839). `NotRun` comes only from a busy or missing collector, so the case [Failed, NotRun] cannot occur with a real collector.

Tests run: `slicefs --lib gc::tests` 4/4, `slicefs-cli --lib gc_exit_code` 1/1, `gc_cli_tests gc_exits_3_when_its_index_step_fails` 1/1 (not skipped, macOS, non-root).

The problems are at the edges: the library entry point loses the report, the docs and `--help` do not match the exact exit rule, one exit-0 case leaves a stale index, and the binary-level test never runs on Linux CI.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: `gc_report` drops every report line when the run ends with `IndexStepFailed`, but the error text says "the lines above"

**File:** `crates/slicefs/src/gc.rs:200-203` (also `:159`, `:150-153`)
**Issue:** `gc_report` collects the lines into a local `Vec` and then runs `gc_with(...)?`. When the run ends with `IndexStepFailed`, `?` returns early and the lines are lost. Before this phase, a failed index step returned `Ok(report)`. Now a program that embeds SliceFS and calls `slicefs::gc::gc_report` gets no record of what gc freed. The error text then says "the lines above say what gc freed", and for this caller no such lines exist. The doc comment on `IndexStepFailed` (lines 150-153) names `gc_report` as a function that returns this error, so the loss is part of the public API. D-04 asked for the report to come first and the error to be distinguishable. Only `run_gc` (stdout) does both. The in-process test (gc.rs:370-372) checks only the type of the `gc_report` error. It does not check the report, so the gap is not covered.
**Fix:** Keep the lines on the error path. For example, return the report together with the outcome:
```rust
pub struct GcReport { pub lines: String, pub index_failed: bool }
// or carry the report in the error:
#[derive(Debug)]
pub struct GcFailed { pub report: String, pub source: Box<dyn std::error::Error> }
pub fn gc_report(...) -> Result<String, GcFailed> {
    let mut lines = Vec::new();
    gc_with(app, store_path, opts, &mut |l| lines.push(l.to_owned()))
        .map(|()| lines.join("\n"))
        .map_err(|source| GcFailed { report: lines.join("\n"), source })
}
```
`IndexStepFailed` stays the `source`, so a downcast still finds it. Add an assertion on `report` in the in-process test.

### WR-02: Docs and module comment say "the index step of the last round failed → 3", but the code exits 0 when that step fails after it decided `Current`, `BelowLimit` or `Built`

**File:** `crates/slicefs/src/gc.rs:173` (rule); `crates/slicefs/src/gc.rs:34-37` (module doc); `docs/user/roots.md:372`, `docs/user/roots.md:387`
**Issue:** `outcome` gives 3 only when `total.index == IndexBuild::Failed`. The engine sets `Failed` only when the step fails while `index` is still `NotRun` (collect.rs:852-860, `index_failed`). In `index_round`, `index` is set to `Current`/`BelowLimit` (collect.rs:988-991) or `Built` (collect.rs:1003) before `drop_merged` runs (collect.rs:994, 1005). `drop_merged` can fail on `values.remove` (collect.rs:1263, 1267). In that case `index_errors` is incremented but `index` keeps its value. A single-round run then prints `store index: no build, the index is up to date; the index step failed in 1 round, the next round tries again` and exits 0. The docs say otherwise. roots.md:372 says: "When no round of the run built the index and the index step of the last round failed, `slicefs gc` exits with status 3." Row 0 of the table (roots.md:387) lists exit 0 only for "a later round built the index or found that it is up to date". It omits the same-round case, the "below the rebuild limit" case and the "an earlier round built it" case. The unit test (gc.rs:418-420, `c(IndexBuild::Built, 2)` and `c(IndexBuild::BelowLimit, 1)` → Ok) shows that the code behavior is intended, so the docs are wrong.
**Fix:** State the real rule in roots.md:372, in the roots.md:387 row, and in gc.rs:34-37 / 150-153. For example: "Exit status 3 when the index step of the last round failed before it could build or check the index, and no round of the run built it. When the step only failed to delete old index objects, or when any round built the index, the status is 0. The `store index:` line still gives the count of failed rounds." Run the text through af:plain and `docs-check`.

### WR-03: [Built, Failed] exits 0 although the last round deleted packs after its forced rebuild failed, which leaves a base that names deleted packs

**File:** `crates/slicefs/src/collector.rs:232-234` (sticky `Built`), used by `crates/slicefs/src/gc.rs:173`
**Issue:** `add_index` keeps `Built` from any round, so a run whose round 1 built and whose round 2 failed ends with `index == Built` and exits 0 (D-01/D-02). In the engine, a round with doomed packs must rebuild: `Some(base) if !doomed.is_empty() ... => true` (collect.rs:973). The engine documents that "the index has no entry of a pack that the next step deletes" (collect.rs:838). If that rebuild fails, step 11 deletes the doomed packs anyway (collect.rs:840-842). The newest base, which round 1 built, then names packs that no longer exist. D-02 justifies exit 0 with "the store index is in a good state at the end", and that is false here. The script that D-03 was written for ("advisory step failed, run gc again") is told that nothing is left to do. The scripted test checks this exact case and expects Ok (gc.rs:461, `[worked(Built), idle(Failed)]`). That test uses an idle last round with no doomed packs, so it does not show the stale-base path. This is a decision to re-check with the owner, not a slip in the code.
**Fix:** Decide with the owner. One option is to also track the index state of the last round in the sums, for example `all.last_index = c.index` in `add_index`, and give 3 when `last_index == Failed`, whatever the earlier rounds did. The other option is to keep D-02 and document that exit 0 can leave the index stale until the next gc.

### WR-04: `slicefs gc --help` still lists only exit status 1

**File:** `crates/slicefs-cli/src/cli.rs:508-509` (not in the phase file list, but an omission of this phase)
**Issue:** The clap doc comment of `Cmd::Gc` ends with "Exit status 1 when a pack does not read or a live object has no pack." It does not mention the new public code 3 (D-03), which scripts are meant to branch on. roots.md and README.md list code 3, but the built-in help does not.
**Fix:** Append, for example: "Exit status 3 when the store-index step failed and no round built the index; gc still deleted what it chose, and the next gc tries the index step again."

### WR-05: The only binary-level test of the exit-3 wiring passes silently on Linux CI, which runs as root

**File:** `crates/slicefs-cli/tests/gc_cli_tests.rs:541-548`
**Issue:** The test probes `snap/` with `create_dir`. If the probe succeeds (root), the test prints a note to captured stderr and `return`s, so it reports a pass. The Linux CI job runs `scripts/docker-linux-test/run.sh all` (ci.yml:94). The `docker run` line in that script (run.sh:60-64) has no `--user`, so the tests run as root in the container, and on Linux the test always takes the skip path. It still reports "ok". The `fail(json, "gc", &e, gc_exit_code(&*e))` call in offline.rs:52 (the real process exit code, the text and `--json` stderr shapes, and the order of stdout and stderr) is exercised only on the macOS CI job (`cargo test --workspace`). The unit test of `gc_exit_code` covers the mapping only, not the wiring.
**Fix:** Make the skip visible, or remove the need for it. Options: (a) run this test in Docker as a non-root user (`docker run --user "$(id -u):$(id -g)"`, or a `su nobody -c` step for the gc_cli test binary); (b) on root, use the drop-capabilities route (`setpriv --inh-caps=-dac_override ...` / `capsh --drop=cap_dac_override`) to spawn the binary; (c) at least `panic!` when `SLICEFS_REQUIRE_NONROOT=1` is set, and set that variable in the macOS job so a later change cannot make the skip silent there too.

## Info

### IN-01: The error text "the lines above say what gc freed" is wrong when stdout and stderr are not one terminal

**File:** `crates/slicefs/src/gc.rs:159`; `docs/user/roots.md:390`
**Issue:** The report goes to stdout and the error goes to stderr. With `slicefs gc S > log`, `2>err`, or a cron/systemd capture that splits the streams, no lines are "above" the message. In `--json` mode, the stdout lines are still plain text and the JSON object goes to stderr. With `gc_report` (WR-01), the lines do not exist at all.
**Fix:** Use wording that does not depend on position, for example: `gc: the store-index step failed; gc still deleted the packs that it chose (see the report on stdout), and the next gc tries the index step again`. Update the unit-test string (gc.rs:415) and roots.md:390 to match.

---

_Reviewed: 2026-12-22T10:52:55Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
