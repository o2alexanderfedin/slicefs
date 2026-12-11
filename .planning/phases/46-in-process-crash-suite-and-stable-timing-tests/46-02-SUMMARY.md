---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 02
subsystem: tests (slicefs-cli)
tags: [crash-suite, seeds, replay, virtual-time, VT-04]
requires:
  - 46-01 (tracer round)
  - 46-05 (no wall sample in load.rs)
  - 46-14 (StopAt::Visit, Class, halts; PR #474)
provides:
  - "seeds.rs: Stop (6 classes), RoundPlan, plan(seed), sure_calls, seed_list(count), parse_seed/parse_count, seed_from_env/count_from_env"
  - "ops.rs: exec_fs for all 10 Op kinds"
  - "tests one_seed, crash_rounds, the_fixed_seeds_hit_every_kind_of_stop, the_env_values_parse_strictly, a_seed_replays_the_same_round"
affects: [46-03, 46-04]
key-files:
  created:
    - crates/slicefs-cli/tests/crash_inproc/seeds.rs
  modified:
    - crates/slicefs-cli/tests/crash_inproc/main.rs
    - crates/slicefs-cli/tests/crash_inproc/ops.rs
    - crates/slicefs-cli/tests/crash_inproc/oracle.rs
requirements: [VT-04]
status: complete
pr: 479
branch: feature/46-02-crash-suite-seeds
commits: 9
plan_head_before: 2e128494ceae6f289b16443e6c0aaefd4308a4c9
plan_head_after: d6a5e687489163ea1528a1b4f0e422f68bec1ed1
actuals:
  tokens: 8400
  tasks: 2
  commits: 9
---

# Phase 46 Plan 02: In-process crash suite, seeded rounds and replay Summary

Each crash round is a pure function of one 64-bit seed: ops from `crash_load`'s `Gen`, a clock script of 6 s steps, and a stop target whose class is `seed % 6` and whose `n` is drawn inside the calls that the script makes sure of. `SLICEFS_CRASH_SEED` replays one round, `SLICEFS_CRASH_SEEDS` sets the round count (default 6). 50 seeds: all pass, 181 s with 4 rounds at a time.

PR **#479** into `develop`, head `d6a5e687489163ea1528a1b4f0e422f68bec1ed1` (contains `origin/develop` d6ebf70b, with 46-10 / PR #476). Test files only; no crash run (D-12). `commits` = `git rev-list --count 2e128494..HEAD` = 9 (the merge of develop brings 46-10's commits); first-parent 4. `actuals.tokens` = chars/4 of the `crash_inproc` diff (33742 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| da768ee6 | test(46-02): one seeded crash round from the crash_load generator |
| 3578249e | test(46-02): seeded rounds and the coverage of the stop classes (RED) |
| d0599b47 | test(46-02): crash rounds by seed count, coverage and replay |
| d6a5e687 | Merge develop into feature/46-02-crash-suite-seeds |

## Round plan rules (for 46-03, 46-04)

- Op count: `OPS_MIN..=OPS_MAX` = 16..=40, from `Rng::new(splitmix(seed ^ 0x4602_5eed_0000_0000))`. Ops: `load::Gen::new(seed, 0)` on `Model::empty()`.
- Clock script: `STEPS_MIN..=STEPS_MAX` = 3..=5 steps of `STEP` = 6 s, each after an op that is not a sync, in `1..op_count` (so each step has a change to commit and comes inside the load).
- Commit interval of seeded rounds: `COMMIT_EVERY` = 5.5 s. Renew period = `RENEW / 2` = 5 s. No equal deadlines before 55 s; the load moves at most 30 s, so the renew thread and the commit timer wake in a fixed order. Each step holds exactly one commit deadline.
- `sure_calls`: renewals = floor(virtual time / 5 s); commits = commit deadlines with a non-sync op since the last commit.
- Classes (`seed % 6`): 0 `Any` n in 3..=2+renewals+commits; 1 `PackWrite` n in 1..=commits; 2 `CommitSwap` n in 1..=commits; 3 `RenewSwap` n in 1..=renewals; 4 `AfterOp` k in 1..=op_count-1 (label `after-op:k`); 5 `End` (label `end`).
- `seed_list(count)`: `(splitmix(0x4602_0000_5eed_0000 ^ i) >> 4) * 6 + i % 6`.
- Replay command: `SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture` (in every failure line).
- Default seeds: `one_seed` 4602000000000002 (commit-swap), `a_seed_replays_the_same_round` 4602000000000003 (renew-swap).

## Measurements (debug, macOS, load average 22-95 from other agents)

50-seed run (`SLICEFS_CRASH_SEEDS=50 ... --exact crash_rounds --nocapture`):

- 50 passed; **181.3 s** real time for the run (4 workers).
- Round real time: mean 14.0 s, fastest 9.2 s, **slowest 18.6 s** (seed 3f64fd4e95000b9b, an `End` round). Alone a round takes 7.3-10.6 s (12 single-seed runs).
- Open file descriptors after the run: **4**.
- Stop label counts: `after-op` 8, `end` 8, `lease-renew:values.swap:Branch` 12, `slicefs-commit:packs.write_shared:Pack` 10, `slicefs-commit:values.swap:Branch` 12. Plans: Any 9, PackWrite 9, CommitSwap 8, RenewSwap 8, AfterOp 8, End 8.
- Prediction check: in all 8 `End` rounds the renew swaps and commit swaps equal the sure counts exactly (e.g. sure 6/5 got 6/5); commit pack writes 6-9, always more than the commits. Mutating labels seen: only the open of A on the worker thread, `lease-renew`, `slicefs-commit`. No `host-a-load` pack write (no pack fills in a round) and no flusher store call.
- Whole target (`cargo test -p slicefs-cli --test crash_inproc`): 51 passed in 254.8 s; the same binary with the new tests skipped: 42 passed in 253.9 s. The 20-round test of 46-14 is the long pole; the new tests run beside it. On a CI runner with fewer cores they add CPU time: about 9 rounds (6 + 1 + 2).

## Verification

- Task 1 verify: `--exact one_seed --nocapture`: 1 passed (7.8 s). `SLICEFS_CRASH_SEED=xyz`: output names the variable (count 1). `+602000000000002` also refused.
- Task 2 RED: `the_fixed_seeds_hit_every_kind_of_stop` failed with classes all "any" on 3578249e. GREEN on d0599b47.
- `SLICEFS_CRASH_SEEDS=30 ... --exact the_fixed_seeds_hit_every_kind_of_stop`: ok. `=5`: ok (5 distinct classes).
- Full target: `running 51 tests ... ok. 51 passed` twice: in 254.8 s on the tree before the clippy type alias, and in **187.3 s on the pushed head d6a5e687** (after the merge of develop).
- Failure path (throwaway, reverted, not committed): the `Any` upper bound raised by 50 gave for seed 4602000000000000 `crash round FAIL seed=4602000000000000 stop=any visit=54 label=-: stop target not reached: class any n 54; visits per label {...}; run it again: SLICEFS_CRASH_SEED=4602000000000000 cargo test ... --exact one_seed --nocapture`; the test ended in 6.0 s with no hang.
- CI: snapshot of `gh pr checks 479` after the push: Linux and macOS jobs pending, release scripts pass. The CI time of the new tests on a small runner is not measured yet (open item for 46-04).
- `cargo clippy -p slicefs-cli --all-targets`: no warning in `crash_inproc` (one `type_complexity` fixed).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --gate`: exit 0 (before and after the merge). `scripts/time-inventory.sh` is not on the branch.
- Acceptance greps: `crash_load/load.rs` in main.rs 1; `Op::` kinds in ops.rs 10; env names in seeds.rs 5; the four test fns 4. No `thread::sleep`, `static` item, `thread_local!`.
- `gh pr list --head feature/46-02-crash-suite-seeds --base develop`: 1 (PR #479).

## Deviations from Plan

1. **[Design] oracle.rs changed** (not in `files_modified`): `check_tree` returns `(Outcome, Digest)` (the `check::walk` of B's tree) so the replay test can compare trees. `oracle::Stop.kind` now carries the class name (`any`, `pack-write`, ..., `end`).
2. **[Design] Round fields:** `advance: Option<(u64, Duration)>` became `script: Vec<(u64, Duration)>`; new `after`, `end_label`, `kind`. The 46-01/46-14 tests keep their labels (`after-op:<last>` and the visit labels).
3. **[Design] Extra test `the_env_values_parse_strictly`** (T-46-04): bad seeds and counts are refused (leading `+`, spaces, 15/17 digits, 0, 1001). Whole target has 51 tests (plan: at least 7 tests).
4. **[Design] Coverage test with a count below 6** checks that the count gives `count` distinct classes (a run that small cannot cover 6).
5. **[Design] Step positions** are on ops that change the tree, so each step has a change to commit; the sure counts come from a simulation of the deadlines (`sure_calls`), not from 46-14's single-advance numbers.
6. **Context:** the 46-01 and 46-05 SUMMARY files are not in the phase folder; the 46-14 SUMMARY and the code were used.
7. **PR body fix:** the first body said the load made no store call; `host-a-load` reads the store in each round, so the body now says the load made no call that changes the store (`gh pr edit`).
8. **Process:** develop (46-10, PR #476) merged into the branch before the push. This SUMMARY is in the main checkout and not committed. No STATE/ROADMAP/REQUIREMENTS edits (owner rules).

Rule 2 (real-time wait) did not trigger: no round hit the watchdog or a cap. The 7-10 s of real time of one round alone was not investigated (46-14 also left it open).

## Issues

None filed. No flake seen (12 single seeds, 50-seed run, 3 full-target runs, replay test 3 runs: all labels equal). Only the `crash_inproc` target ran, not all of `cargo test -p slicefs-cli` (no other target includes these files).

## Known Stubs

None.

## Threat Flags

None. T-46-04 mitigated (strict parse, usage panic). T-46-05 mitigated (class `i % 6`, coverage test on the run count, "stop target not reached" fails the round). T-46-06 mitigated (4 workers, fds 4 after 50 rounds). T-46-SC: no new dependency.

## Self-Check: PASSED

seeds.rs, main.rs, ops.rs, oracle.rs are on `origin/feature/46-02-crash-suite-seeds`; commits da768ee6, 3578249e, d0599b47, d6a5e687 are ancestors of the pushed head; PR #479 is open.
