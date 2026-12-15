# Phase 46: In-process crash suite and stable timing tests - Context

**Gathered:** 2026-12-10
**Status:** Ready for planning
**Source:** discuss-phase in auto mode, with no owner present. Each gray area was answered from issues #388, #332, #390, #410 and #426, ROADMAP.md, REQUIREMENTS.md, and the Phase 44 and 45 plans and summaries. Where two options were open, the conservative option was taken. The reason is given with each decision.

<domain>
## Phase Boundary

VT-04, VT-05, VT-06 (#388, #332, with #410 and #426 as more cases of #332):

1. An in-process crash suite: two `App` hosts on one store, one shared `ManualClock`, a fault hook that stops host A at a seeded point, host B takes over, recovers, runs GC, and the data is checked against the `crash_load` model. Each round has a seed and replays the same run. CI runs a fixed number of seeds on each PR.
2. The gate rule of #388, written down and in force, in the form the owner set on 2026-12-10 (see D-12).
3. No test checks one wall-clock sample against a tight limit (VT-06): the tests named in #332 (body and comments), #410 and #426 are made stable without a raised bound.

Not in this phase: a change to the GC wiring (Phase 47), a change to `release.yml` (Phase 50 owns it), a change to the CLI behaviour of the `crash_load` example (the real `crash.yml` uses it).

**Precondition:** Phase 45 plans 45-05 to 45-10 are not merged on `develop` at the time of writing (they have no SUMMARY). They own `flusher_tests.rs`, `lease_tests.rs` (45-06), `gc_cli_tests.rs` (45-09), the in-src `commit_timer.rs` tests (45-08) and `scripts/time-inventory.sh` (45-10). A Phase 46 plan that touches one of these files starts only after the Phase 45 plan that owns it is merged. Plans cite symbols (function and test names), not line numbers, because these files will change first.
</domain>

<decisions>
## Implementation Decisions

### Fault hook and the stop of host A
- **D-01:** The fault hook comes into host A through the composition root: an injected service of `AppBuilder` (or an extension of the existing `Pause`/`PauseHook` seam of `SliceFsFilesystem` that the `App` gives), with a no-op default. No global, no static failpoint crate, no private test-only back door. Reason: owner DI rule (no globals; `App`/`AppBuilder` give the services) and the #390 owner comment ("a test that needs a private hook ... shows a gap in the library API"). The researcher picks between a new `AppBuilder` service and the extended `Pause` seam. — **Reversibility:** costly — the hook points sit in many call sites of the engine and the file system.
- **D-02:** The stop point is a seeded count of hook visits (stop at visit N, with N drawn from the round seed), not a timer. Reason: a timer is not replayable; a visit count is, if the load of host A is single-threaded and its order is fixed by the seed. If a part of host A is not deterministic (more than one thread), the plan must say which part and how the replay is still checked (for example: the same seed gives the same model and the same stop point label).
- **D-03:** "Stop" means: every thread of host A that reaches a hook point after the fault fires halts there (it parks and never returns to host A's work); no clean shutdown, no drop that gives back the lease. The lease renew thread of host A must stop renewing. The researcher checks how the halted threads end at the end of a test (they must not keep a lock that host B needs other than what a real crash would keep, and they must not leak without bound across many seeds). The existing `common::crash` (a drop that gives the lease back) is not a valid stop for this suite, because it frees the lease, which a real crash does not.
- **D-04:** Host B takes over by the lease rules only: the test advances the shared `ManualClock` past the lease expiry in steps (`run_for`), the way Phase 45 tests do, not by a forced takeover. Reason: the takeover after expiry is the path that `crash.yml` stop mode tests, and the point of the suite is to test it fast.

### Model and oracle
- **D-05:** The suite reuses the `crash_load` model (ops, `Model`, content fill, the crashed-mode rules of `check`) as shared source. The CLI of `crash_load` and its output do not change (the real `crash.yml` and `scripts/docker-linux-test/crash.sh` use them). The check reads through the library (the file system API of host B), not through a FUSE mount. The researcher picks the sharing mechanism (a module that both the example and the test include, or a move into a test-support location), the smallest that keeps the example build unchanged. — **Reversibility:** reversible.
- **D-06:** After takeover, host B runs: open of the branch (recovery: write-log replay), GC through the same entry that the product uses (`gc_report` or the collector of `App`, as on `develop` at plan time; Phase 47 changes this later, so do not add a new GC entry), then the check. A check failure prints the seed, the stop visit and the hook point label, so that a failed round can be run again by one command.

### Seeds, CI and time budget
- **D-07:** The suite runs in `ci.yml` on each PR, with no path filter, so that `gh pr checks` exit 0 includes it. The number of seeds is fixed in the workflow (an env value), and a single seed can be given by env to replay one round. Reason: the merge gate is `gh pr checks` exit 0 (owner rule); a path filter could let a PR merge without the suite. — **Reversibility:** reversible.
- **D-08:** "A round takes seconds" and "under 10 minutes" (#388) are not asserts in the test. They are checked by a job-level or step-level `timeout-minutes` and the real-time watchdog of Phase 45 (a test on a `ManualClock` fails, not hangs). The seed count is chosen from a measured round time on CI so that the step fits in 10 minutes with margin. Reason: a wall-clock assert would be a new #332 flake.
- **D-09:** No round waits on the real clock. If a real wait shows up (a round is slow, or the watchdog fires), the cure is to move that wait to the `Clock` (per #388 "What it finds"), or to stop and report if it is outside the Phase 45 crate scope. Never raise a bound or a timeout to make a round pass.

### Evidence
- **D-10:** Mutation evidence is required (from #388 "Done when"): a known lease bug put back on purpose (for example: the takeover does not wait for expiry, or the renew is skipped) makes the suite fail. The plan records the mutation, the red output (seed and message), and that the mutation is reverted. Each converted VT-06 test also has a mutation-red check, as in Phase 45 plans.
- **D-11:** "10 CI runs in a row on `develop` show none of them red" (VT-06) is collected from the normal `ci.yml` runs on `develop` after the merges (`gh run list`), by the last plan of the phase. No one re-runs CI to make up the count. If one of the tests is red in that window, that is a flake: fix it the same day or open an issue (owner rule "flake seen once: fix now"); the count starts again.

### Gate rule (VT-05) and the owner decision of 2026-12-10
- **D-12:** Owner decision, 2026-12-10: long tests such as `crash.yml` are OPTIONAL before a merge. The merge gate is `gh pr checks` exit 0, and the PR head must contain the current `develop`. The nightly `crash.yml` run on `develop` (already in `crash.yml`: a schedule at 02:17 UTC that checks out `develop`, both modes, 50 rounds) is the safety net. Once the in-process suite is in `ci.yml`, it is part of `gh pr checks`, so a lease, GC, journal, commit, shutdown, store-wiring or mount PR gets the suite on its head with no extra step.
- **D-13:** The ROADMAP "Gates" paragraph says otherwise (a `crash.yml` run on the PR head before merge until Phase 46). This planning PR updates that paragraph in `.planning/ROADMAP.md` to the D-12 rule. VT-05 in REQUIREMENTS.md and success criterion 3 of Phase 46 are left as written: they say that `crash.yml` "runs on `develop` after such merges and before each release", which the nightly run and the release step meet. The mismatch (VT-05 says "need the in-process suite"; under D-12 the suite is simply part of the PR checks) is an owner call, listed in the report, not changed here.
- **D-14:** "Before each release": Phase 46 does not touch `release.yml` (Phase 50 owns it; plan 50-06 is in flight). Phase 46 writes the rule down (the gate text in the docs and the header comment of `crash.yml`); the release check itself (a green `crash.yml` run on the release commit) is a step for the release phases (50/51). Reason: no overlapping file ownership with Phase 50.
- **D-15:** The written gate rule goes in: the ROADMAP Gates paragraph (this PR), the header comment of `.github/workflows/crash.yml` (its "When it runs" list), and the "Crash tests" section of `docs/design/write-log.md` (where the crash tests are described). Each docs page change goes through the `af:plain` skill (owner rule). No new docs page.

### Stable timing tests (VT-06)
- **D-16:** Scope: the whole class, not only a count of 6. VT-06 starts with "No test checks one wall-clock sample against a tight limit", so the plan makes an inventory of wall-clock-sample asserts in the tests in scope (an `elapsed()` or `Instant` difference compared with a fixed limit). The named tests are the minimum:
  - #332 body: `commit_timer::tests::a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` is already fixed (commit 77038a32, now `a_timed_commit_writes_its_nodes_with_the_gate_released`, checked by pause hooks); `commit_timer::tests::timer_commits_changes_and_waits_for_the_gate` (still there); `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` and chunk-store `a_spilled_idx_is_the_same_as_one_from_ram` are gone (deleted with the old chunk store, commit 2dfc763d, plan 41-13); the "two `slicefs-cli` timing tests in PR #329" are not named anywhere (PR #329 changes no `slicefs-cli` test), so they are covered only by the inventory.
  - #332 comments, #410, #426: `lease_tests::a_same_host_remount_after_a_kill_is_fast`, `lease_tests::a_remount_after_a_kill_needs_no_machine_id`, `lease_tests::a_restart_with_a_configured_machine_id_is_taken_after_one_renew`, `lease_tests::gc_after_a_kill_keeps_what_only_the_write_log_names`, `flusher_tests::shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends`, `flusher_tests::all_writers_throttled_while_a_commit_waits_flusher_paused`, the two time-bound tests of `gc_cli_tests`, `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app`.
  The researcher checks each against `develop` after the Phase 45 plans that own the file, because Phase 45 may already have converted some.
- **D-17:** Allowed fixes, in this order: (1) the virtual clock (`ManualClock`, `SliceScope`/`InScope` since #444); (2) a check of a condition or a count, not of time (for example: the lease sink shows that the open did not wait for expiry; `expired 0`; the order of events by pause hooks, as in commit 77038a32); (3) a strict real-time form kept only as an `#[ignore]` test for a quiet host. The "margin that a loaded runner meets" option of VT-06 is NOT used, because it raises a bound, which the owner forbids ("Do not raise the limit. Cure the cause"). If a test fits none of (1) to (3), the executor stops and reports; it does not raise the limit.
- **D-18:** The lease kill tests use real child processes and `kill -9` (their point is a real process death), so they stay real-process tests (VT-03), but their pass condition changes from "start took less than 2 s / `EXPIRE`" to an event or a count (the lease lines show no wait for expiry, or the takeover reason). Their real-time waits keep a `// real time:` reason in the Phase 45 form.
- **D-19:** After the fixes, #332, #410 and #426 are closed with evidence (the PRs and the 10-run window of D-11), each with a plain comment. #388 is closed when the suite is in CI and the mutation evidence exists. #390 is not closed by Phase 46 (Phase 45 closes it).

### Plan shape
- **D-20:** Plans are small: 2 to 3 tasks each, with file ownership that does not overlap inside a wave, so that plans run in parallel worktrees (owner rule). A shared file (for example `crates/slicefs-cli/tests/common/mod.rs` or `ci.yml`) has one owner per wave.
- **D-21:** Every commit message ends with the owner trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Merge rule: `gh pr checks <N>` exits 0 and the head contains the current `develop`. A `crash.yml` run on a PR head is optional (D-12); a plan may dispatch one and not wait.

### Claude's Discretion
- The exact API of the fault hook (D-01), the hook point list, the sharing mechanism of the model (D-05), the seed count (D-08), the test file names.
- The order of the VT-06 conversions and how they are split across plans, inside D-20.
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Phase scope and rules
- `.planning/ROADMAP.md` — Phase 46 goal and success criteria; the "Gates" paragraph (updated by this PR, D-13)
- `.planning/REQUIREMENTS.md` — VT-04, VT-05, VT-06
- GitHub issues #388 (suite and gate rule), #332 (timing tests, body and comments), #390 (virtual time; owner comment on the library API), #410, #426

### Prior phases
- `.planning/phases/45-virtual-time-in-tests/45-CONTEXT.md` — clock decisions (ManualClock home, hang guard, crate scope, cross-process waits)
- `.planning/phases/45-virtual-time-in-tests/45-RESEARCH.md` — inventory of time reads and waits; the #390 test table
- `.planning/phases/45-virtual-time-in-tests/45-01-PLAN.md`, `45-06-PLAN.md`, `45-08-PLAN.md`, `45-09-PLAN.md`, `45-10-PLAN.md` — what Phase 45 converts and what it leaves for Phase 46
- `.planning/phases/45-virtual-time-in-tests/fix-431-SUMMARY.md` — `SliceScope`/`InScope` (PR #444)
- `.planning/phases/44-engine-correctness/44-CONTEXT.md` — lease and takeover decisions

### Code and docs
- `crates/slicefs-cli/examples/crash_load/` — model, content, journal, check (crashed mode), load
- `.github/workflows/crash.yml` — modes, nightly schedule on `develop`
- `.github/workflows/ci.yml` — where the suite step goes
- `scripts/docker-linux-test/crash.sh`, `crash-host.sh` — the real crash test that stays
- `docs/design/write-log.md` — "Crash tests" section
- `docs/design/adr/0002-composition-root.md`, `docs/design/composition-root.md` — DI rules, clock of `App`
</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `storage_engine::ManualClock` (`crates/storage-engine/src/manual_clock.rs`), re-exported from `slicefs`; `AppBuilder::clock`, `App::clock()` public; `SliceScope` (`crates/storage-engine/src/store.rs`).
- `lease_tests.rs` helpers: `app_of(tuning, HostIds, machine_id_file)` builds an `App` with given host ids; `manual_app(&clock)`; `watchdog(name, limit)` (real-time hang guard). Two hosts = two `App` values with different `HostIds` and one `Arc<ManualClock>`.
- `SliceFsFilesystem::test_set_pause_hook` with `Pause` points (`SizeClaimed`, `FieldsStriped`, `CommitGateWait`, `CommitGateReleased`) in `crates/slicefs/src/filesystem.rs`: a working hook seam; commit 77038a32 used it to replace a wall-clock test.
- `crates/slicefs-cli/tests/common/mod.rs`: `app`, `builder`, `short_lease`, `crash` (a drop: not a valid stop here, D-03), `reload_and_replay`, `dump`.
- `crates/chunk-store/tests/front_faults.rs`: fault tests at the chunk-store front.

### Established Patterns
- Tests on a `ManualClock` advance in steps (`run_for`) so that leases renew; each has a real-time watchdog.
- `// real time: <reason>` comment on each real wait that stays (Phase 45 rule; `scripts/time-inventory.sh` from plan 45-10 checks it).
- Mutation-red evidence for each converted test.

### Integration Points
- `ci.yml`: a new step or job for the suite, with a fixed seed count.
- `crash.yml` header comment and `docs/design/write-log.md`: the gate text.
</code_context>

<specifics>
## Specific Ideas

- A failed round prints one command line that replays it (the seed in an env value).
- The suite shows each wait that is still on real time (#388 "What it finds"); such a wait is fixed by moving it to `Clock`, not by a longer limit.
</specifics>

<deferred>
## Deferred Ideas

- The "crash.yml before each release" check in `release.yml`: Phase 50/51 (D-14).
- A rewrite of VT-05 wording in REQUIREMENTS.md and of success criterion 3: owner call (D-13).
- Waits in the `metadata` and `storage` crates (WAL timer, `scrub_walk`, `journal.rs`) stay listed exceptions from Phase 45. If the suite finds one of them slows a round, it is reported, not converted in this phase.
</deferred>

---

*Phase: 46-in-process-crash-suite-and-stable-timing-tests*
*Context gathered: 2026-12-10*
