# Phase 63: GC exit code - Context

**Gathered:** 2026-12-22
**Status:** Ready for planning
**Mode:** autonomous smart discuss (all choices reversible; owner answered the one product question on 2026-12-22: "yes, gc exits non-zero when its index step fails")

<domain>
## Phase Boundary

`slicefs gc` (the one-shot command) exits with a non-zero code when the run ends with a failed store-index step. The GC inside a mount (`--gc-interval`, the background collector) does not change. The user docs say the exit codes of `slicefs gc`.

Not in scope: a JSON report body for `slicefs gc` (it has none today), exit-code numbers other than the new code 3 (D-03), changes to the engine round (`storage-engine/src/collect.rs`), the background collector.
</domain>

<decisions>
## Implementation Decisions

### When the command fails
- **D-01:** Exit non-zero when the summed result of the run has `index == IndexBuild::Failed`, that is: no round of the run built the index, and the last round's index step failed. `add_index` (crates/slicefs/src/collector.rs) already keeps `Built` from any round and otherwise the last round's outcome.
- **D-02:** A run where a round failed the index step but a later round built it, or found it up to date / below the limit, exits 0. The `store index:` line still ends with "; the index step failed in N rounds, ...". Reason: nothing is left for the operator to do; the store index is in a good state at the end.

### Exit code and message
- **D-03 (owner decision 2026-12-22):** A separate exit code **3** for "the store-index step failed". Code 1 keeps its meaning (refused/failed, including damaged packs or missing live objects, where the operator must run `slicefs scrub`). Scripts can then tell "advisory step failed, the next gc tries again" (3) from "data damage" (1). This adds a public exit code; docs must list it.
- **D-04:** The report lines come first, as today: expiry, round lines, the `store index:` line, the `store disk usage:` line. So the output still shows what GC freed. Then `run_gc`/`gc_report` return an error that the caller can tell apart from other errors (for example a typed error or a result enum), and `cmd/offline.rs` calls `fail(json, "gc", e, 3)` for the index failure and `fail(json, "gc", e, 1)` for every other error.
- **D-05:** Error text names the step and says that the next run tries again, for example: `gc: the store-index step failed; the packs above were deleted, and the next gc tries the index step again`. Exact text at planner's discretion, plain English, no path, no host name.
- **D-06:** With `--json`, the error is the existing one object `{"error": "<text>"}` on stderr (`cmd::fail`). The text names the failed step. REQUIREMENTS GCX-01 said "the JSON output (schema 2) has a field for the failed step"; `slicefs gc` has no JSON report, so the `--json` error object carries it. Update GCX-01 wording to match.
- **D-07:** When the damaged/missing check also fails, that error wins with exit code 1 (it is more severe and points to `slicefs scrub`). Check order: damaged/missing first, then the index failure (code 3).

### Background collector
- **D-08:** No change to `storage-engine` or to the mount's collector thread. `gc_with` in crates/slicefs/src/gc.rs is used only by `run_gc` and `gc_report`, so the change lives there.

### Tests
- **D-09:** Unit test of the decision function (pure: `&Collected -> Option<error text>` or similar) for Failed / Built-after-failure / Current / BelowLimit / NotRun.
- **D-10:** One end-to-end test through `gc_report` that injects a failure of the index step and asserts `Err` with the step named, and that the report lines before were produced (if the existing test seams allow injecting an index-step failure — look at the tests that produce `index_errors`, for example in storage-engine or slicefs-cli tests). Virtual time only (`clock.drive`), no real sleeps.
- **D-11:** Existing tests that expect `gc_report(...).unwrap()` with a failed index step must be updated, not weakened.

### Docs
- **D-12:** docs/user/roots.md: replace "the exit status does not change" with the new rule; add an exit-status list for `slicefs gc` (0 ok, 1 refused/failed incl. damaged/missing, 2 usage, 3 store-index step failed and the next gc tries again). Add code 3 to the README.md Exit status table (gc only). Docs go through af:plain and `docs-check`.

### Claude's Discretion
- Name and place of the helper function; exact error wording within D-05.
</decisions>

<code_context>
## Existing Code Insights

- crates/slicefs/src/gc.rs `gc_with`: prints index_line + usage_line, then returns Err on damaged/missing. Add the index check after that.
- crates/slicefs/src/gc.rs `index_line`: the "; the index step failed in N rounds, the next round tries again" suffix stays.
- crates/slicefs/src/collector.rs `add_index`: sum rule for `index` across rounds.
- crates/storage-engine/src/collect.rs `index_failed`: sets `IndexBuild::Failed` only when the round's index is `NotRun`.
- crates/slicefs-cli/src/cmd/offline.rs `Cmd::Gc`: `fail(json, "gc", &e, 1)`.
- crates/slicefs-cli/src/cmd/mod.rs `fail`: `{"error": ...}` with `--json`.
- Tests calling `gc_report`: slicefs-cli/tests/{gc_clock_tests,collector_tests,lease_tests,store_header_tests}.rs.
</code_context>

<specifics>
## Specific Ideas

- Owner rule: cure causes, no new timeouts or retries. Coverage floor 95.00. Tests use virtual time.
</specifics>

<deferred>
## Deferred Ideas

- A JSON report body for `slicefs gc` (`--json` success output). Not asked for.
</deferred>
