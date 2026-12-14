---
plan: fix-431
phase: 45-virtual-time-in-tests
branch: fix/431-scoped-slice-waits
worktree: ../slicefs-fix-431
status: PR open (#444), not merged
pr: 444
head: d9e696348462167f7465a17c688c885a903f65c5
crash_run: 48693562568 (optional, dispatched once, not waited for)
issues: [431]
---

# fix-431 Summary: every slice wait in a SliceScope, no real-time rule (#431)

## State (2026-12-10 18:00)

PR #444 into `develop`, head `d9e69634`, on develop `0d4dd995` (includes #428, #436, #440).
Commits:
1. `0f941611` test(431): red tests (unit test with no scope + backdate; spy-clock tests for the
   writer slot wait and the StopSignal wait with no track).
2. `9f532113` fix(431): `Clock::slice(left, InScope)` (sealed proof), `SliceScope::slice`,
   scopes at all sites except stop.rs.
3. `d9e69634` fix(431): StopSignal::wait_on scope; legacy `slice(left)`, `wait_starts`,
   `SliceWait::at`, `live()` and the scope count removed; compile_fail doctests.

Five whys: posted on #431 (issuecomment-7606969749) and in the PR body.
`Fixes #431` does NOT close #431 on a merge into `develop` (not the default branch):
close #431 by hand after #444 merges.

## Call sites in a scope
- storage-engine `writer.rs` `store_new` slot wait (one scope over all turns; ends before upload).
- storage-engine `build.rs` keep-alive loop (tracked: one scope per turn).
- slicefs `stop.rs` `StopSignal::wait_on` (whole wait).
- slicefs `pool.rs` `submit`, `close_and_wait` (whole loop).
- slicefs `retry.rs` `admit`, `close_and_drain` (whole loop); `retry_loop` (tracked: per turn).
- tests: storage-engine `tests/manual_clock.rs`, slicefs `tests/clock_contract.rs`.
- Not changed: `filesystem.rs` `wait_step` (real-time progress watch, WR-05; not ManualClock-visible).

## Structural guard
`InScope(())` has a private field; only `SliceScope` makes it; `Clock::slice` and
`Clock::wait_ends` take it. A slice with no scope does not compile (two compile_fail doctests:
E0061 no scope, E0423 InScope made outside the crate). ManualClock has no real-time rule.
Limit: types do not prove the scope spans the loop; the spy tests catch per-turn misuse
(mutants: writer 5/60, stop 46/100).

## Counts (taskpolicy -b, failed/runs)
Before = commit 1 on develop 4e239ce4. After = storage-engine rows: commit 3 on 4e239ce4
(same storage-engine code as head); slicefs rows: head d9e69634.

| Test | Before | After |
|---|---|---|
| seal slot wait (new) | 42/50 | 0/400 |
| slice_waits StopSignal no track (new) | 47/100 | 0/300 |
| seal all | 26/30 | 0/30 |
| tests/manual_clock.rs | 0/40 | 0/40 |
| unit manual_clock:: (red test skipped) | 0/100 | 0/100 |
| unit writer:: | 0/50 | 0/50 |
| unit stop:: | 0/150 | 0/150 |
| unit pool:: | 0/100 | 0/100 |
| unit retry:: | 0/100 | 0/100 |

## Gates on head d9e69634
build --workspace --all-targets OK; cargo test -p storage-engine (22 result lines, all ok, incl.
2 compile_fail); cargo test -p slicefs (523 unit + integration, all ok); slicefs-cli collector 11,
follow 17, lease 17, mount_clock 1, store_busy 7 OK; clippy.sh (1.100.0) OK; storage-inventory
--gate OK; loom 11/11 OK.

## Deviations
- Spy race found and cured (in all 3 commits, before the push): both spies (seal.rs,
  slice_waits.rs) marked "sliced" before they forwarded to ManualClock::slice, so the test could
  advance before the record existed. Seen once (after loop 1/100, "Some(2s)"). Probe: 50 ms
  sleep between mark and forward -> 5/5 fail; forward, sleep, mark -> 5/5 pass. Before counts
  and mutant counts were measured again with the fixed spy. No issue filed: the race was only
  in unpushed test code of this branch, cured at its cause before the push.
- Branch rebased twice after #428 (onto 4e239ce4, then onto 0d4dd995 for #440; #440 has no
  clock code). Local commits were rewritten (spy fix folded into commit 1, conflicts resolved by
  the commit's own file version + the same reorder).
- Two 90-min polls of #428 before it merged; a throwaway simulation worktree (removed).
- Beyond the issue list: `Clock::wait_starts` removed; a scope end removes the record at any
  depth; slicefs re-exports `InScope` and `SliceScope`; `Clock::slice` signature change breaks a
  clock outside this repo that overrides `slice`.
- Crash test now optional (owner rule 2026-12-10): run 48693562568 dispatched once, not a gate.

## Done-issue sweep (user request "ensure done issues are closed")
GitHub does not close issues on merges into `develop`. Sweep of all 316 merged PRs for
"Fixes/Closes/Resolves #N" with N still open:
- Closed with a note: #429 (fixed by #432), #430 (#432), #434 (#436).
- #437 was already closed (#440).
- Left open: #170. Its own status map says it stays open until the slow-disk check is done.
- #431: close by hand after #444 merges.
