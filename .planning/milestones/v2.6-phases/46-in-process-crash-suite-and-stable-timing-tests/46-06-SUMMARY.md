---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 06
subsystem: testing
tags: [vt-06, virtual-clock, manual-clock, timing-tests, watchdog]
requires: []
provides:
  - "dead_leases.rs: four 'ends at once' tests on the VirtualClock of the store"
  - "seal.rs: put_passes_a_held_seal by event; the slot-wait Busy test on a ManualClock"
  - "front_faults.rs: three held-call tests by event (held count) with a watchdog"
  - "header.rs: the store-lock handle test by one try_lock"
affects: [VT-06, "#332"]
status: complete
actuals:
  tokens: 9500
  tasks: 3
  commits: 3
plan_head_before: 309d22cae7bb08f1564369a91510b23d4865bbf6
plan_head_after: 15f5b1c8683f8e8ac0f2cd76b90ba607eb620414
tech-stack:
  added: []
  patterns:
    - "held-count check right after the calls, before the release (event, D-17 form 2)"
    - "per-test watchdog as a hang guard (Phase 45 form), not a time check"
key-files:
  created: []
  modified:
    - crates/storage-engine/tests/dead_leases.rs
    - crates/storage-engine/tests/seal.rs
    - crates/chunk-store/tests/front_faults.rs
    - crates/slicefs/src/header.rs
key-decisions:
  - "The held-count assert is the load-bearing check of the event tests: MemShared releases a parked call by itself after HOLD_MAX (10 s), so a call that waits returns and the count is 0"
  - "Seal-test mutations are product mutations (Writer::store_new waits for in-flight uploads; slot deadline * 1000); the swap and cold-read mutations are test inputs, as the plan allows"
requirements-completed: [VT-06]
duration: ~95 min
completed: 2026-12-10
---

# Phase 46 Plan 06: Timing tests of storage-engine, chunk-store and the store lock Summary

Ten tests no longer compare a wall-clock sample with an upper bound: four dead-lease rounds check virtual time on a `VirtualClock`, the slot-wait test runs on a `ManualClock`, four held-call tests check the held count right after the calls (with a watchdog), and the store-lock test makes one `try_lock`.

PR: #459 (branch `feature/46-06-timing-engine-store`, head b2d41730 = the three task commits plus a merge of develop at 638454b6).

Note on the path: the task text named `crates/storage-cli/src/seal.rs`; that file does not exist. The real file is `crates/storage-engine/tests/seal.rs` (as in the plan frontmatter).

## Per test

| Test | Old bound | New check | D-17 form | Mutation-red line | Load |
|---|---|---|---|---|---|
| `the_hold_of_a_dead_reader_ends_at_once` | `t.elapsed() < FAST` (10 s) | `VirtualClock`; virtual time of the round `< EXPIRE` | (1) | `judge` SameKernel -> Unknown: `dead_leases.rs:160 assertion left == right failed, left: 0, right: 1` (c.expired; see deviation 1) | 200 of 200 under load |
| `the_lease_of_a_dead_tag_writer_ends_at_once` | same | same | (1) | same mutation: `the round waited 60s on the clock` | 200 of 200 under load |
| `a_dead_writer_in_the_middle_of_a_tag_gets_its_tag_at_once` | same | same | (1) | same mutation: `the round waited 60s on the clock` | 200 of 200 under load |
| `the_next_collector_takes_over_a_dead_one_at_once` | same | same | (1) | same mutation: `the round waited 120s on the clock` | 200 of 200 under load |
| `put_passes_a_held_seal` | `start.elapsed() < 2 s` | `held_writes() == 1` right after the put and gets; watchdog 60 s | (2) | `store_new` waits while `flight.packs` is not empty: `the calls returned while the upload is parked, left: 0, right: 1` | 200 of 200 under load |
| `a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` | `took >= wait && took < 5 s` | `ManualClock`, `drive(10 ms, slot_wait + 5 steps)`; `Busy(slot_wait)`; virtual delta `>= slot_wait`; watchdog | (1) | slot deadline `slot_wait * 1000`: `ManualClock::drive: the closure still waits after the limit of 150ms of virtual time (now 150ms)` | 200 of 200 under load |
| `put_and_read_pass_a_held_seal` | `start.elapsed() < 2 s` | `held_writes() == 1` after the calls; watchdog | (2) | `store_new` mutation: `the calls returned while the upload is parked, left: 0, right: 1` | 200 of 200 under load |
| `reads_pass_a_held_swap` | `start.elapsed() < 2 s` | `held_swaps() == 1` after the calls; watchdog | (2) | test input `s.renew()` on the test thread: `the calls returned while the swap is parked, left: 0, right: 1` | 200 of 200 under load |
| `a_cold_read_does_not_block_puts` | `start.elapsed() < 2 s` | `held_reads() == 1` after the puts; watchdog | (2) | test input `s.read(&cold)` on the test thread: `the puts returned while the cold read is parked, left: 0, right: 1` | 200 of 200 under load |
| `header::tests::a_copy_of_the_handle_does_not_keep_the_store_lock` | `t.elapsed() < 100 ms` | one `try_lock` on a new `lock_file` handle, then unlock; the `try_store_lock` check stays | (2) | `Drop for Flock` without unlock: `one try: the lock is free after the drop, while the copy lives: "WouldBlock"` | 200 of 200 under load |

All mutations were reverted (`git diff` showed none; commits hold test files only). Load: 200 runs in a row per test of a copy of the clean test binary, `--exact`, beside 32 `timeout 3700 yes` (hw.ncpu = 32), PIDs killed by a trap after the loop.

## Verify results

- `cargo test -p storage-engine --test dead_leases`: 11 passed
- `cargo test -p storage-engine --test seal`: 10 passed
- `cargo test -p chunk-store --test front_faults`: 8 passed
- `cargo test -p slicefs --lib -- header::tests::a_copy_of_the_handle_does_not_keep_the_store_lock --exact`: 1 passed
- wall-bound grep: 0 in each of the four files; `virtual_time(&mut` count in dead_leases.rs: 10
- header.rs diff: hunks at 1325-1338, all inside `mod tests` (starts at 1209)
- `cargo clippy -p storage-engine -p chunk-store -p slicefs --all-targets`: no warning in changed files (only vendor fuser warnings)
- `scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok
- `scripts/storage-inventory.sh --gate`: exit 0; `scripts/time-inventory.sh` is not on the branch (checked again after the merge of develop); clippy re-run on the merged head: no new warning
- crate runs: `cargo test -p storage-engine` 214 passed, `cargo test -p chunk-store` 141 passed, `cargo test -p slicefs --lib -- header::` 44 passed; 0 failed. After the merge of develop: dead_leases 11, seal 10, front_faults 8, header test 1, all passed

## Deviations from Plan

1. **Mutation red of `the_hold_of_a_dead_reader_ends_at_once` is on the count, not on virtual time.** A round never waits for a hold (#356): with no proof, the hold counts live and the round returns at once, so the clock does not move; the test fails on `c.expired` (0 vs 1). Rule 3 allows failure "by its condition". The virtual-time assert still rules out a wait if one comes back.
2. **The event tests fail on the held-count assert, not on the watchdog.** `MemShared` (`crates/storage/src/mem_shared.rs`, `HOLD_MAX` = 10 s) lets a parked call go by itself after 10 s. A checked call that waits for the parked call thus returns after about 10 s, and the held count is then 0. The plan expected the watchdog to fire; the watchdog stays as the guard for a hang that is not on the parked call. Note: the event check depends on the test thread reaching the assert within 10 s of real time after `wait_held`; this is a hang guard of the backend, not a bound on the checked call, and 200 of 200 runs passed under a 32-process CPU load.
3. **Watchdog also on the ManualClock slot-wait test** (plan step 2 named no watchdog). A drive failure panics inside `thread::scope` while two uploads are parked; the watchdog guards that path.
4. The seal and swap/cold-read mutations: product lines for the two seal tests and the slot test; test inputs for the swap and cold-read tests (the plan allows both).

## Issues filed

None. No flake seen.

## Known Stubs

None.

plan_head_after is the last task commit (15f5b1c8); the PR head b2d41730 adds a merge of develop.

## Self-Check: PASSED

- Files: the four modified files exist on the branch.
- Commits: 1647722f, c0751885, 15f5b1c8 are ancestors of the PR head b2d41730.
