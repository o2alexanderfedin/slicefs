---
phase: 44-engine-correctness
plan: 01
subsystem: storage-engine
tags: [collector, gc, fork, adopt, data-loss, sim-tests]
requires: []
provides:
  - "Collector step 8 skips the doom when the live names changed (CORR-01, #325)"
  - "Collected.skipped counter in the gc round line and sums"
  - "12 race cases and a skipped-round test in crates/storage-engine/tests/fork.rs"
affects: [crates/storage-engine/src/collect.rs, crates/slicefs/src/collector.rs]
tech-stack:
  added: []
  patterns: ["order-free fixed-size digest (count + wrapping sum of 128-bit hash) instead of a kept name list", "Sim plan closure that stalls one actor at call-order markers"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/tests/fork.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - docs/user/roots.md
key-decisions:
  - "Digest input of one live name = (space, length-prefixed key, head commit mark/number/root); not the branch record bytes (they carry the writer lease)"
  - "One walk_names fn for both roots() and live_names_digest(): one rule for what a live name is"
  - "A skipped round still runs steps 10 and 11 with an empty doomed list (one code path)"
requirements-completed: [CORR-01]
status: complete
commits: 4
plan_head_before: b0c7e37cd33619cdff334a4de0a0013e0e9f9b8c
plan_head_after: d202cb5247ee62c95afdf27d981ed616e9e62a9c
actuals:
  tokens: 6200
  tasks: 3
  commits: 4
metrics:
  completed: 2026-12-09
---

# Phase 44 Plan 01: Fork and adopt race (#325) Summary

After the second lease read of step 8, the collector walks the live names again and compares a fixed-size digest of (space, name, head commit) with the digest it folded during its own name walk; if they differ the round dooms no pack and writes no moved record, and `Collected.skipped` counts it.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/406 (base `develop`, branch `feature/44-01-fork-race`)
- Head SHA: `d202cb5247ee62c95afdf27d981ed616e9e62a9c`
- crash.yml (mode both, rounds 50): run id `48420507966`, dispatched on head `d202cb5247ee62c95afdf27d981ed616e9e62a9c`, status `in_progress` at dispatch (not waited). https://github.com/o2alexanderfedin/slicefs/actions/runs/48420507966
- Worktree: `../slicefs-44-01` (sibling of the main checkout)

## Commits (test first, then fix)

| Hash | Subject |
|------|---------|
| ecefba1d | test(44-01): fork race test at the 5 points of #325 |
| e24b7a8c | fix(44-01): collector reads the names again after step 8 (#325) |
| fb9d784c | test(44-01): one race case per point, adopt, and the skipped round (#325) |
| d202cb52 | feat(44-01): show skipped collector rounds (#325) |

## Red evidence (at ecefba1d, old collector)

`cargo test -p storage-engine --test fork race_`: 2 failed, and the 10 single-point cases (added uncommitted before the fix, to check the helper) all passed (10 passed; 2 failed):

```
---- race_fork_all_five_points stdout ----
thread 'race_fork_all_five_points' panicked at crates/storage-engine/tests/fork.rs:430:18:
called `Result::unwrap()` on an `Err` value: Corrupt("object 1ea0ca805f84a26f946bdc71f5b2a3a66389d50de74c3635f5ad3db10df7982e50 is in no pack")

---- race_adopt_all_five_points stdout ----
thread 'race_adopt_all_five_points' panicked at crates/storage-engine/tests/fork.rs:436:18:
called `Result::unwrap()` on an `Err` value: Corrupt("object 1ea0ca805f84a26f946bdc71f5b2a3a66389d50de74c3635f5ad3db10df7982e50 is in no pack")
```

At the fix commit all 12 pass. The race is therefore reachable on the old code (RESEARCH assumption A1 holds: a dedup hit on a dead pack makes condition 1).

## What was built

- `collect.rs`: `NamesDigest { count, sum }` + `fold`; `walk_names` (the one walk of live names, used by `roots` and by `live_names_digest`); `roots` takes `names: Option<&mut NamesDigest>`; `run` step 8 compares right after `roots` and before the two step-8 `mark` calls; on a mismatch `out.skipped += 1` and `doomed = []`; steps 10 and 11 run unchanged; `Collected.skipped`.
- `slicefs/collector.rs`: `round_line` ends `; skipped N`, `run_rounds` sums it, `worked()` is true on a skip (so another round runs; `MOST_ROUNDS` cap kept).
- Tests: `race(op, racy)` / `round(...)` helpers (Sim plan stalls the collector at three places), 12 `race_*` cases, `a_skipped_round_leaves_a_clean_state`.

## Test results

- `cargo test -p storage-engine`: all green (fork 22 passed, plus the whole engine suite incl. conformance and sim tests; no test went red from skips).
- `cargo test -p storage-engine --test fork race_`: 12 passed. `... skipped`: 1 passed.
- `cargo test -p slicefs --lib`: 477 passed.
- `cargo test -p slicefs-cli --test collector_tests --test gc_cli_tests`: 10 passed; 9 passed, 1 ignored.
- `cargo check --workspace --all-targets`: clean for the changed crates (existing warnings only in `vendor/fuser` and a test file of slicefs-cli).

## Deviations from Plan

1. **[Rule 3 - Blocking] Stall markers.** The plan's marker "swap number 2 of `gc/state` condemns" is wrong for a store with no earlier swaps: a normal round makes an extra `gc/state` swap before step 4 (after the name walk of `tombstones()`). Logged the actor call sequence once (as the plan asks) and anchored on `list name` counts: stall A = first `gc/state` swap after the second `list name` (step 4 walk), B = the next `list name` (step 8 walk), C = the first `list lease` after that. The test asserts that all three stalls were reached, so a drift in the call order fails loudly instead of passing without a race. Files: fork.rs.
2. **Adopt full-race test in the red commit.** `race_adopt_all_five_points` is in the first (test-only) commit, not Task 2, so the helper's `Adopt` arm is not dead code and the red evidence covers both operations. The `skipped == 1` asserts could only come in Task 2 (the field does not exist before the fix), as the plan has it.
3. **Skipped-round test data.** Plan step 3 ("full race twice, then a normal round, pack count not higher") is confounded when round 1 makes the late commit during the round: round 2 then has a different live set (tree D became live through the fork), so the collector copies D legitimately and the pack count grows by that copy (9 packs/5136 bytes then 10/5582). That is not a pile-up of copies from the skip. Final design: the commit with tree D is made before round 1 (point 1 safe), round 2 has no late commit (`late = false`), so both rounds have the same live objects. Result: round 1 copies 230 bytes into one pack, round 2 copies 0, pack count 9 and bytes equal after both. The test asserts `one.copied > 0` (so it is not vacuous) and `two.copied == 0`, plus the plan's two non-growth asserts. No change to `collect.rs` was needed (Task 2 step 4 did not trigger).
4. **`cargo test -p slicefs --lib collector` runs 0 tests** (the filter matches none of the 477 lib tests; the collector tests live in `slicefs-cli`). The verify line says that case fails. I ran the whole `-p slicefs --lib` instead (477 passed) plus the two `slicefs-cli` test files.
5. **Extra files.** `crates/slicefs-cli/tests/gc_cli_tests.rs` (an exact round-line assertion, plan step 2 allowed this) and `docs/user/roots.md` (the documented round line and field table now have `skipped`). The docs row is one short sentence and was not run through the af:plain skill.
6. **Branch name vs commit guard.** The per-commit guard in the executor protocol allows only `agent-*` branches inside a worktree; the plan and orchestrator fixed the branch name `feature/44-01-fork-race`, which is neither a protected branch nor detached. Treated as allowed.

## Open question for the orchestrator

RESEARCH left one order as an assumption and the plan has no test for it ("hold made after L2"): a name is made after the step-8 walk passed its key; a second reader takes a hold on it after L2; the name is deleted before the re-read; a fork is then made from that second reader. In this order the digest is equal (the name is gone again), so the round does not skip. Whether the protocol makes this order safe (a hold made after the condemn list was published) was not checked against `docs/design/storage-many-writers.md`. It is the same rule as for any reader opened after step 6 and not part of #325, but it is not covered by a test here.

## Known cost

A round that sees any live name added or any branch head changed during its own step-8 name walk dooms nothing (this includes an ordinary commit on a branch, by design of the digest input). Visible as `skipped N`. Under a constant stream of commits on a large store the collector can skip every round; the window is the duration of the step-8 name walk only.

## Flakes

None seen. The Sim tests are deterministic (seeded, virtual time).

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path or file access. T-44-01 mitigated (skip before `decide()`/`write_moved()`, 12 race cases, engine suite; crash.yml run dispatched). T-44-02 mitigated (`skipped` visible, `worked()` retries, non-growth test). T-44-SC: no dependency added.

## Self-Check: PASSED

- Files: `crates/storage-engine/src/collect.rs` (`fn live_names_digest`, `pub skipped: u64`), `crates/storage-engine/tests/fork.rs` (`fn race_fork_all_five_points`, 12 `fn race_`, `a_skipped_round_leaves_a_clean_state`), `crates/slicefs/src/collector.rs` (`c.skipped` 3 times) present in the worktree.
- Commits ecefba1d, e24b7a8c, fb9d784c, d202cb52 are on `feature/44-01-fork-race`; `test(44-01)` precedes `fix(44-01)`.
- `git rev-list --count b0c7e37c..HEAD` = 4.
