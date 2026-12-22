---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 13
subsystem: phase gate (prolly bench, dead code, all gates)
tags: [seed, gate, coverage, flake]
status: complete
requires: [53-06, 53-07, 53-08, 53-09, 53-10, 53-11, 53-12]
provides: ["a green workspace on the final seed: build, clippy, inventories, host tests, Linux tests, coverage 95.31"]
affects: []
tech-stack:
  added: []
  patterns: ["a test wait for an event behind real CPU and I/O time has no time limit; the test watchdog stops a hang (#471)"]
key-files:
  created: []
  modified:
    - benchmarks/prolly-bench/src/main.rs
    - benchmarks/prolly-bench/src/whole.rs
    - crates/metadata/src/names.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs-cli/tests/flusher_tests.rs
    - docs/design/storage-many-writers.md
decisions:
  - "The prolly bench seeds with the three public calls (store create, seed --name tree, root clone to the branch of this host); only the seed is timed."
  - "RefMap::same_tree_root and content::check_seed_options are removed (no caller); first_of_tree folds into oldest_tag_of_tree, because its branch and view arms lost their last caller."
  - "The flusher in-step throttle test waits for the queued commit, the parked step and the commit return with no time limit, under the 60 s watchdog (#471 pattern)."
requirements: [CLI-01, CLI-02, CLI-03, CLI-04]
duration: 2h10min
completed: 2026-12-16
actuals:
  tokens: 3345
  tasks: 2
  commits: 3
plan_head_before: 1a32091373e91a8bbf3375b7ac600a12dcdb0ed7
plan_head_after: b071edaa5289dcc658bd5098da222124cd6e24c8
---

# Phase 53 Plan 13: the phase gate Summary

The prolly bench seeds with the public three-step flow. Two dead seed helpers are removed. A flake of the flusher tests is fixed at its cause. Every gate is green on the final code: the host tests, the Linux tests, and coverage 95.31 (floor 95.00).

## Task 1: the last caller, dead code, build gates (commit 19587516)

- `benchmarks/prolly-bench/src/main.rs` `seed`: `store_create::create`, then `seed::run_seed_opts` with the name `tree` (the only timed call), then `roots::clone` of `tree` to the branch of this host (`HostPlaces::branch`), so `segment_root` finds the head as before. Smoke run in the scratchpad: `gen tree --files 50` then `seed` printed `seed secs=0.437 inode_count=67`. The same run into an existing empty directory also worked. `bench.sh` reads only the lines whose first word is `seed`, so the new id lines of seed and clone do not change its output.
- `whole.rs`: the comment no longer names the removed wrapper.
- `crates/metadata/src/names.rs`: `RefMap::same_tree_root` removed. Its helper `first_of_tree` is folded into `oldest_tag_of_tree` (tags only, no view), because nothing else called it.
- `crates/slicefs/src/content.rs`: `check_seed_options` removed. `check_salt` and `check_profile` stay; they have other callers.

| Check | Result |
|-------|--------|
| `grep -rn same_tree_root crates benchmarks` | 0 |
| `grep -c 'run_seed_with(&app()?, ...)' main.rs` | 0 |
| `grep -rnE '\brun_seed(_with\|_with_salt\|_full)?\(' crates benchmarks` | 0 |
| script `seed` calls without `--name` (plan grep) | 0 |
| `cargo build -p prolly-bench` | Finished, exit 0 |
| `cargo test --workspace --no-run` | exit 0, 0 `error[E` |
| `scripts/safety/clippy.sh` (pinned 1.100.0, `-D warnings -D clippy::allow_attributes_without_reason`) | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=35 tokens=145 result=ok` (run again on b071edaa: same) |
| the same clippy command on the shell default `nightly-2026-02-11` (clippy 0.1.95) | exit 101: 2x `nonminimal_bool` in `prolly-bench/src/whole.rs:318,413` and `irrefutable_let_patterns` in `slicefs-cli/tests/multi_handle_posix.rs:58`. This phase did not change those lines (no diff against develop), and the pinned toolchain of CI and the release does not report them. Not fixed. |
| `scripts/time-inventory.sh --self-test` / `--gate` | `TIME INVENTORY self-test ok` / exit 0, `unclassified=0 unmarked=0` (on b071edaa: `event-poll=24`, one new marked test poll) |
| `bash scripts/storage-inventory.sh --self-test` / `--gate` | `INVENTORY self-test ok` / exit 0, `unclassified=0` |
| `scripts/fault-ledger.sh --strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` |

## Task 2: test suites and coverage

| Run | HEAD | Exit | Time | Result |
|-----|------|------|------|--------|
| host `timeout 3000 cargo test --workspace` (toolchain nightly-2026-02-11) | 19587516 | 0 | 1681 s | 192 result lines, 2804 passed, 0 failed, 31 ignored |
| Docker `run.sh test` (`SLICEFS_TARGET_VOL=slicefs-target-53`) | 19587516 | 0 | 952 s | 193 result lines, 2924 passed, 0 failed, 31 ignored |
| Docker `run.sh coverage`, run 1 (the host suite ran on the same machine) | 19587516 | 100 | 355 s | 1 failed: `flusher_tests::all_writers_throttled_while_a_commit_waits_flusher_in_a_step` (see below) |
| Docker `run.sh coverage`, run 2 (alone) | b071edaa | 3 | 246 s | 2793 passed; `COVERAGE tests workspace=95.32`; exit 3 = `COVERAGE floor=unset` (`run.sh` reads no floor file; `scripts/safety/coverage.sh` does) |
| Docker `run.sh coverage` with `COVERAGE_FLOOR=95.00` from `scripts/safety/coverage-floor.txt` | b071edaa | 0 | 243 s | 2793 passed, 31 skipped; `COVERAGE tests workspace=95.31`; `COVERAGE floor=95.00 result=ok`; merged 95.32 |
| host: whole `flusher_tests` file after the fix | b071edaa | 0 | 11 s | 28 passed |

The host and Docker `test` runs were on 19587516. Commit b071edaa changes only `flusher_tests.rs`. The coverage runs on b071edaa ran the whole Linux workspace suite (2793 tests) again.

## The flake and its fix (commit b071edaa)

- Test: `all_writers_throttled_while_a_commit_waits_flusher_in_a_step`, `crates/slicefs-cli/tests/flusher_tests.rs`. Failed once in coverage run 1: `panicked at crates/slicefs-cli/tests/flusher_tests.rs:1113:9: the commit is queued for the exclusive gate`.
- Cause (the test side, proved): the test gave the commit 10 s of real time to queue for the exclusive gate. Before the gate wait, `commit_timer::commit` (`crates/slicefs/src/commit_timer.rs:91-113`) holds the head lock and syncs the content store (`fs.content().sync()`, line 104). The log shows: the flusher step parked at t=...299.05. The assert gave up 10 s later, which released the step. The commit cut began only at t=...325.2 (finish 440 ms). Thus the commit thread did not reach `exclusive_wait` (line 112) for about 26 s, and 16 s of that came after the gate was free. The sibling test (`..._flusher_paused`) got the same cure in #471; this test did not. Phase 53 did not change this path: its diff in `chunk-store/src/engine.rs` adds only a hash-only arm.
- Cause of the 26 s (not measured): a stall in or before `content().sync()`. The same store did a splice with 1.7 MB of puts in 14 ms just before, and a commit finish in 440 ms just after, so slow disk I/O is not proved. `Writer::flush` (`crates/storage-engine/src/writer.rs:1560-1595`) can also wait on the condvar `slot` (`wait_slot` at line 1573, the loop at lines 1585-1592) for a pack that another thread uploads; after the panic the four writers ran again and upload packs. Three reads did not settle which wait it was. The commit message of b071edaa states "real I/O" as the cause; that part is a guess.
- Reproduction (throwaway, not committed): a pause hook at `Pause::CommitGateWait` held the commit until the old 10 s wait had returned. The test failed with the same text in 11.21 s. The fixed test, with the commit held 12 s before its gate wait, passed in 14.56 s.
- Fix: a new `wait_for` (an event poll with no time limit, marked for the time inventory). The 5 s wait for the parked step, the 10 s wait for the queued commit and the 10 s commit return now have no time limit, and `park_first_rebase` parks until `go` sends or is dropped (the 30 s limit is gone): if the step went on alone during a slow commit, the test would check the wrong order. Each user of `go` keeps it in its scope, so a failed assert drops it. The only bound is now the 60 s watchdog of the test; the slow run took 27.7 s. This is the #471 pattern; the owner decides if it agrees with the rule "do not raise timeouts". No retry was added and the test is not ignored.
- The reproduction is not committed. Its second form (after the fix) used a real 12 s sleep in the pause hook.
- Stability: 50 loops of this test and of `the_flusher_skips_a_cell_with_a_step_in_flight` (the other user of the hook), bounded at 580 s, on an idle macOS host (not under the Docker coverage load): `loops=50 pass=50 fail=0`, 151 s. The two coverage runs after the fix passed all 2793 tests.
- Same kind of wait, not seen to fail: `all_writers_ok(…, 10 s)` in both throttle tests, and the 5 s and 10 s receives in `the_flusher_skips_a_cell_with_a_step_in_flight`. These were not changed.

## Extra item: af:plain on the storage-many-writers sentence (commit 96a51bbe)

Commit e492a00f changed one sentence of `docs/design/storage-many-writers.md` without af:plain. After af:plain: "Thus a command that only reads a store adds no new entry to that store. For example, `rehash --dry-run` adds no new entry to its source store." `docs-check.py same-facts` (draft = the page at e492a00f) `ok`; `pages` `ok`.

## af:plain

| file | kind | af:plain | same-facts |
|------|------|----------|------------|
| docs/design/storage-many-writers.md | changed (one sentence of e492a00f) | yes | ok |

## Deviations from Plan

1. **[Rule 1 - Bug] A flaky test outside the files of this plan** (found in Task 2): `crates/slicefs-cli/tests/flusher_tests.rs`. The cause and the fix are above. Commit b071edaa (the owner asked for the fix in this branch).
2. **Helper fold:** the plan said to keep `oldest_tag_of_tree` "and its helper". The helper `first_of_tree` lost its only other caller with `same_tree_root`, and its branch and view arms became dead code. So it was folded into `oldest_tag_of_tree`. The behavior for tags is the same.
3. **Coverage command:** the plan's `run.sh coverage` does not read the floor file; with no `COVERAGE_FLOOR` it exits 3 after the report. The gate run passed `COVERAGE_FLOOR=95.00` from `scripts/safety/coverage-floor.txt`, which is what `scripts/safety/coverage.sh` (the release job) does.
4. **Clippy on the local default toolchain:** see the Task 1 table. The pinned gate passes; the findings of the older local nightly are not in this phase's lines.

## State tooling

`state.advance-plan` returned `plan_position_unreadable`, and `state.update-progress` found no Progress line in STATE.md. Two wrong frontmatter lines that the tools added (`current_phase_name`, `last_activity_desc`) were removed by hand.

## Known Stubs

None.

## Threat Flags

None. T-53-23: each long run had a `timeout` bound and ran in the background with a completion notice; no wait loop. T-53-24: each removed function had no caller (grep counts above).

## Self-Check: PASSED

- FOUND: benchmarks/prolly-bench/src/main.rs, crates/metadata/src/names.rs, crates/slicefs/src/content.rs, crates/slicefs-cli/tests/flusher_tests.rs, docs/design/storage-many-writers.md
- FOUND: commits 96a51bbe, 19587516 and b071edaa are ancestors of HEAD
