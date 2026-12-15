---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 03
subsystem: tests (slicefs-cli)
tags: [crash-suite, control-round, mutation-evidence, virtual-time, VT-04]
requires:
  - 46-02 (seeded rounds and replay; PR #479)
  - 46-14 (halts inside store calls; PR #474)
provides:
  - "control.rs: live_round(seed) -> Live, assert_kept(&Live)"
  - "test a_live_host_a_keeps_the_branch_busy_for_host_b (seed 4603000000000001)"
  - "mutation evidence M1 and M2 for #388 (D-10), below"
affects: [46-04, 46-13]
key-files:
  created:
    - crates/slicefs-cli/tests/crash_inproc/control.rs
  modified:
    - crates/slicefs-cli/tests/crash_inproc/main.rs
requirements: [VT-04]
status: complete
pr: 485
branch: feature/46-03-crash-suite-control
commits: 1
plan_head_before: 78ab200b1e5a9b4bb43cf4960b73f658220a810d
plan_head_after: b2c23b7e0e68162ead3be51d42e9e1aaf2453fba
actuals:
  tokens: 2700
  tasks: 2
  commits: 1
---

# Phase 46 Plan 03: In-process crash suite, control round and lease-bug evidence Summary

A live host A (fault with no stop target, default 24 h commit interval) renews its lease on the shared `ManualClock`; the open of host B ends with `busy_text("crash")` after 6 s of virtual time (less than `expire` 60 s), one renewal of A came in the try, and A then writes, fsyncs and commits one more file. The two lease mutations of D-10 each turn the suite red with a seed and a message; both were reverted and never committed.

PR **#485** into `develop`, head `b2c23b7e0e68162ead3be51d42e9e1aaf2453fba` (on `origin/develop` 78ab200b, up to date at push time). `commits` = `git rev-list --count 78ab200b..HEAD` = 1. `actuals.tokens` = chars/4 of the `crash_inproc` diff (10943 bytes). No crash run dispatched (test files only; optional per D-12).

## Commits

| Hash | Message |
| ---- | ------- |
| b2c23b7e | test(46-03): a live host keeps the branch busy for the other host |

Task 2 committed nothing (step 4 was not needed: both mutations were red).

## The control round

- Load: the first 8 ops of `plan(seed)` with the sync ops dropped, then create, write 64 KiB and fsync of `control-load.bin` (one fsync, valid for any seed). For seed 4603000000000001: 7 plan ops + 3.
- B: `mount::start` inside `clock.drive(POLL, EXPIRE * 3, ..)` on its own journal folder; the `Result` is kept (not `HostB::start`, which unwraps). On `Ok` (a mutation) B is torn down as a `HostB`.
- After the try: `clock.advance(RENEW)`, then `!content().is_failed()`, then create + write + fsync of `after-b.bin` and `meta().commit()` inside `clock.drive(POLL, EXPIRE, ..)`.
- Asserts (after the teardown): busy text equal; `open_used < EXPIRE`; renewals (`lease-renew:values.swap:Branch` count delta over the try) >= 1; A not failed; write and commit of A ok; fault label `None`; both stop helpers ended; no parked thread, no sleeper, no clock deadline. Each message has `seed=<16 hex>` and the `--exact` command.
- Real time: 2.7 s alone; 6.6 s in the full target.

## Base run

`test result: ok. 52 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 175.30s` (writer.rs unchanged). Final run on the pushed head: `ok. 52 passed ... finished in 170.84s`.

## M1: the takeover does not wait for expiry

Changed line (in words): in `take_branch` of `crates/storage-engine/src/writer.rs`, arm `Proven::Unknown`, the condition `!dead(store, Space::Branch, &key, v, most, ..)?` became `!(true || dead(..)?)`, so `dead` is never called and the branch is taken at once.

Result: `test result: FAILED. 45 passed; 7 failed` (27.2 s). Red tests:

- `a_live_host_a_keeps_the_branch_busy_for_host_b`: `control FAIL: B took the branch of a live host A after 0ns of virtual time (expire 60s); seed=4603000000000001; run it again: cargo test -p slicefs-cli --test crash_inproc -- --exact a_live_host_a_keeps_the_branch_busy_for_host_b --nocapture`
- `a_halted_host_a_is_taken_over_by_host_b` (seed 4601000000000001): `B took the branch after 0ns of virtual time (expire 60s); stop after-op:6`
- `a_halt_inside_a_store_call_is_taken_over` (seed 4601000000000002, renew round): `B took the branch after 0ns of virtual time (expire 60s); stop lease-renew:values.swap:Branch`
- `a_halted_host_settles_the_clock_and_ends` (round 1, seed 4601000000000101): `B took the branch after 0ns of virtual time (expire 60s); stop lease-renew:values.swap:Branch`
- `one_seed`: `crash round FAIL seed=4602000000000002 stop=commit-swap visit=1 label=slicefs-commit:values.swap:Branch: B took the branch after 0ns of virtual time (expire 60s); stop slicefs-commit:values.swap:Branch; run it again: SLICEFS_CRASH_SEED=4602000000000002 cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture`
- `a_seed_replays_the_same_round`: `crash round FAIL seed=4602000000000003 stop=renew-swap visit=2 label=lease-renew:values.swap:Branch: B took the branch after 0ns of virtual time (expire 60s); ...`
- `crash_rounds`: 6 of 6 failed, each `B took the branch after 0ns of virtual time (expire 60s)`: seed=3c2c394000076087 stop=pack-write visit=1; seed=07db2692351f68b0 stop=any visit=9; seed=22d98df916a6ce93 stop=renew-swap visit=3; seed=18f4401ae621e9e4 stop=commit-swap visit=4; seed=15c8fa80c6442da2 stop=after-op visit=22; seed=3f64fd4e95000b9b stop=end visit=0.

All halted-host reds come from the virtual-time assert `open_used >= EXPIRE` of `assert_taken_over`.

Reverted: `git checkout -- crates/storage-engine/src/writer.rs`; `git diff --quiet -- crates/storage-engine/src/writer.rs` exit 0.

## M2: the renew is skipped

Changed line (in words): `return Ok(());` as the first line of `pub fn renew(&self) -> Result<()>` of `Writer` in `crates/storage-engine/src/writer.rs` (the lease record never changes).

Result: `test result: FAILED. 47 passed; 5 failed` (33.8 s). Red tests:

- `a_live_host_a_keeps_the_branch_busy_for_host_b` (the lease evidence): `control FAIL: B took the branch of a live host A after 60s of virtual time (expire 60s); seed=4603000000000001; run it again: ...`. The facts line: renewals in the try 0; write of A `Err("commit: corrupted data: commit: head write failed: write log I/O error: chunk store I/O: the lease of the store is lost, so it writes no more; open the store again")`.
- Harness side effects (no renew swap occurs, so a `RenewSwap` stop cannot fire; not lease evidence):
  - `a_halt_inside_a_store_call_is_taken_over`: `stop target not reached (visits {"...:values.swap:Branch": 1, "...:values.swap:Lease": 1})`
  - `a_halted_host_settles_the_clock_and_ends`: same message (round 1)
  - `a_seed_replays_the_same_round`: `crash round FAIL seed=4602000000000003 stop=renew-swap visit=2 label=-: stop target not reached: class renew-swap n 2; ...`
  - `crash_rounds`: 1 of 6: `crash round FAIL seed=22d98df916a6ce93 stop=renew-swap visit=3 label=-: stop target not reached: class renew-swap n 3; ...`

Reverted: `git checkout -- crates/storage-engine/src/writer.rs`; `git diff --quiet -- crates/storage-engine/src/writer.rs` exit 0. On the PR head: `git diff --quiet origin/develop -- crates/storage-engine/src/writer.rs` exit 0.

## Asserts added in Task 2 step 4

None: both mutations were red without a new assert.

## Verification

- Task 1 verify (`--exact a_live_host_a_keeps_the_branch_busy_for_host_b --nocapture`): `ok. 1 passed` (2 runs, 2.7 s each).
- Acceptance greps: `fn a_live_host_a_keeps_the_branch_busy_for_host_b` in main.rs: 1; `fn live_round` in control.rs: 1.
- Full target: 52 passed (175.3 s base, 170.8 s on the pushed head).
- `cargo clippy -p slicefs-cli --all-targets`: exit 0, no warning in `crash_inproc`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh` is not on the branch.
- `gh pr list --head feature/46-03-crash-suite-control --base develop --json number --jq length`: 1 (PR #485).

## Deviations from Plan

1. **[Design] Load of the control round.** The plan said "a few ops of `plan(seed)` with one fsync". The first take (ops up to the first sync) gave only 2 ops for the seed; the load is now the first 8 plan ops without sync ops, plus a write and fsync of `control-load.bin`, so it always has exactly one fsync and is valid for any seed.
2. **[Design] Extra asserts:** a renewal count (>= 1 during the try) and `!is_failed()` after one more renew period; the write of A after the try also commits (`meta().commit()`), because an fsync alone makes no mutating store call. Facts are asserted after the teardown.
3. **[Design] B open inline** in `control.rs` (`try_b`), not via `HostB::start` (it unwraps); `hosts.rs` is unchanged.
4. **Process:** no STATE/ROADMAP/REQUIREMENTS edits and no docs commit (owner rules). This SUMMARY is in the main checkout and not committed. No crash run.

## Issues

None filed. No flake seen (control test 2/2 alone, full target 2/2 green, 2 mutated runs failed only in the expected tests).

## Known Stubs

None.

## Threat Flags

None. T-46-07 mitigated (writer.rs never staged; diff checks exit 0 after each revert and on the PR head). T-46-08 mitigated (M1 and M2 each red). T-46-SC: no new dependency.

## Self-Check: PASSED

control.rs and main.rs are on `origin/feature/46-03-crash-suite-control`; commit b2c23b7e is the pushed head; PR #485 is open.
