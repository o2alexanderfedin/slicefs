---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 14
subsystem: tests (slicefs-cli)
tags: [crash-suite, virtual-time, manual-clock, fault-injection, VT-04]
requires:
  - 46-01 (the tracer round; PR #461)
provides:
  - "StopAt::Visit { class, n } with Class::{Any, PackWrite, CommitSwap, RenewSwap}; a count of the mutating calls per label"
  - "HostFault::halt (op-boundary halt of the load thread), per_label(), threads(), stop_at()"
  - "HostA::start_with (commit interval), HostA::teardown_with (joins the load)"
  - "run_round / Round / Seen harness in main.rs; tests a_halt_inside_a_store_call_is_taken_over, a_halted_host_settles_the_clock_and_ends"
affects: [46-02, 46-03]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/crash_inproc/fault.rs
    - crates/slicefs-cli/tests/crash_inproc/hosts.rs
    - crates/slicefs-cli/tests/crash_inproc/main.rs
requirements: [VT-04]
status: complete
pr: 474
branch: feature/46-14-crash-suite-halts
commits: 13
plan_head_before: c09033561aeb6b2e4f6ea84dee589be4703acf1e
plan_head_after: 8a1d4b43243781f9c234c5277d40eaac6af4868b
actuals:
  tokens: 8100
  tasks: 2
  commits: 13
---

# Phase 46 Plan 14: In-process crash suite, halts inside store calls Summary

The fault of host A now stops at the n-th mutating store call of a class (any call, a pack write, a commit swap, a renew swap). The halted call parks in clock sleeps on whatever thread made it (the renew thread, the commit timer, the load), so `ManualClock` still settles; B takes over after `expire`, GC runs, and the `crash_load` check passes. 20 rounds leave no thread, no clock waiter and no file descriptor growth. Test files only.

PR **#474** into `develop`, head `8a1d4b43243781f9c234c5277d40eaac6af4868b` (contains `origin/develop` a25e951e, with 47-03 / PR #465). No crash run (test files only; optional, not needed per D-12).
`commits` = `git rev-list --count c0903356..HEAD` = 13 (the merge of develop brings the 8 commits of 47-03); first-parent 5. `actuals.tokens` = chars/4 of `git diff c0903356 HEAD -- crates/slicefs-cli/tests/crash_inproc` (32435 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| ca2d7cf6 | test(46-14): halts inside store calls (RED) |
| 32ad539f | test(46-14): the fault stops at the n-th call of a class |
| 48535d1f | test(46-14): rounds end with no thread and no open file left |
| 5a3bcce4 | test(46-14): clippy fixes in the crash suite |
| 8a1d4b43 | Merge develop into feature/46-14-crash-suite-halts |

## Signatures (for 46-02, 46-03)

```rust
// fault.rs
pub const RENEW_THREAD: &str = "lease-renew";
pub const COMMIT_THREAD: &str = "slicefs-commit";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class { Any, PackWrite, CommitSwap, RenewSwap }
impl Class { pub fn holds(self, thread: &str, call: &str, space: Option<Space>) -> bool; }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAt { AfterOp, Visit { class: Class, n: u64 } } // n counts from 1
impl HostFault {
    pub fn new(clock, poll) -> Arc<HostFault>;                    // StopAt::AfterOp (unchanged)
    pub fn with_stop(clock, poll, stop: StopAt) -> Arc<HostFault>;
    pub fn stop_at(&self) -> StopAt;
    pub fn per_label(&self) -> BTreeMap<String, u64>;           // mutating calls before the stop
    pub fn threads(&self) -> BTreeSet<String>;                  // names of threads that called the store
    pub fn halt(&self, label: &str);                            // park in clock sleeps until release
    // fire, label, visits, parked, halted, release, is_released: unchanged
}
// hosts.rs
impl HostA {
    pub fn start_with(clock, store, a_local, fault, commit_interval: Duration) -> HostA;
    pub fn teardown_with(self, clock: &ManualClock, load: Option<JoinHandle<()>>) -> bool;
}
// main.rs (private to the target)
struct Round { seed, ops, stop: StopAt, commit_interval, advance: Option<(u64 /*after op k*/, Duration)>, read_back: Option<usize> }
fn run_round(round: &Round) -> Seen; // Seen::{print, assert_taken_over, assert_ended}
```

Label form: `<thread>:<call>:<Space>`, `Pack` for a pack call; the stop label is the label of the n-th call itself (it halts before the inner store). The load halts at an op boundary with the label `host-a-load:op:<k+1>`. The class decides by call: `PackWrite` = `packs.write` | `packs.write_shared`; `CommitSwap` / `RenewSwap` = `values.swap` on `Space::Branch` on `slicefs-commit` / `lease-renew`. `Space::Lease` is swapped only by the open of A (test thread), not by the renew of a branch writer.

## Visits per label (mutating calls before the stop; plan 46-02 draws `n` from these)

| Round | Calls per label |
|---|---|
| tracer (after-op, 6 ops, no advance) | `<test>:values.swap:Lease` 1, `<test>:values.swap:Branch` 1 (the open of A); total 2 |
| renew (advance 6 s after op 5) | open 2 + `lease-renew:values.swap:Branch` 1; total 3 |
| commit (interval 3 s, advance 4 s after op 5) | open 2 + `slicefs-commit:packs.write_shared:Pack` 2 + `slicefs-commit:values.swap:Branch` 1; total 5 |
| pack (33 MiB write; no advance) | open 2 + `host-a-load:packs.write_shared:Pack` 1; total 3 |

Notes for 46-02: the open of A makes 2 mutating calls on the test thread before the load starts, so `Any` with `n <= 2` stops inside `HostA::start` (on the test thread, which would halt the test). A pack write is always `write_shared` in these rounds (no `packs.write` seen). The first pack write of a 33 MiB file is inside op 3 (the write), not the fsync. `RenewSwap` and `CommitSwap` reach `n > 1` only with more clock advances.

Halted calls: renew round `["lease-renew:values.swap:Branch", "host-a-load:op:6"]`; commit round `["slicefs-commit:values.swap:Branch", "host-a-load:op:6", "lease-renew:values.get:Gc"]`; pack round `["host-a-load:packs.write_shared:Pack", "lease-renew:values.get:Gc"]`.

Checks: renew `check p0: pass k=5 lo=5 hi=5 ops=5`; commit `pass k=5 lo=5 hi=5` (the halted commit is lost, the write log replay gives the data); pack `pass k=2 lo=0 hi=3 ops=3` (op 3 has S and no D, asserted).

## Thread names seen (any store call)

The test thread (named after the test), `host-a-load`, `lease-renew`, `slicefs-commit` (commit round only), and one thread with no name (reads only; it made no mutating call). `slicefs-flusher` made no store call in these rounds.

## Real time of one round

- Alone (`--exact a_halt_inside_a_store_call_is_taken_over`, 3 rounds): 7.8-9.5 s per round, 24-25 s for the test.
- Full target in parallel (machine load average 60-74 from other agents): 13-29 s per round. Whole target (42 tests): 319 s, 452 s, 410 s in three runs; the 20-round test dominates.
- 46-01 measured 17-20 s for the tracer alone; this plan saw 8 s alone. Cause not investigated (one `uptime` reading, load average 74, was taken only after the first full run).

## Open file descriptors (`/dev/fd` entries after each teardown)

| Run | round 1 | round 2 | round 3 | rounds 4-20 |
|---|---|---|---|---|
| 1 | 7 | 8 | 19 | 4 |
| 2 | 6 | 4 | 7 | 4 |
| 3 (merged head) | 4 | 7 | 15 | 4 |

The other tests of the target run in the same process during rounds 1-3; from round 4 on the count is 4 (stdin, stdout, stderr, the listing). No growth.

## Verification

- Task 1 verify (`--exact a_halt_inside_a_store_call_is_taken_over --nocapture`): RED run on ca2d7cf6 failed with `stop target not reached (visits {...})` in 11.8 s; GREEN on 32ad539f: `ok. 1 passed` (2 runs).
- Guard grep (`thread::sleep|static|thread_local!|lazy_static!` over the 5 files): 0.
- `grep -c "RenewSwap\|CommitSwap\|PackWrite" fault.rs`: 6. The three test fns: 3.
- `git diff --quiet origin/develop -- 'crates/*/src' 'crates/slicefs-cli/examples'`: exit 0.
- Task 2 verify (`cargo test -p slicefs-cli --test crash_inproc`): `running 42 tests ... ok. 42 passed` on 48535d1f, on 5a3bcce4 and on the merged head 8a1d4b43.
- `cargo clippy -p slicefs-cli --all-targets`: no warning in `crash_inproc` (4 fixed in 5a3bcce4); run on 5a3bcce4, not after the merge of develop.
- `RUST_STABLE=stable scripts/safety/clippy.sh` (on 5a3bcce4, not after the merge of develop): `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --gate`: exit 0 on 48535d1f, on 5a3bcce4 and on the merged head 8a1d4b43. `scripts/time-inventory.sh` is not on the branch.
- `gh pr list --head feature/46-14-crash-suite-halts --base develop`: 1 (PR #474).

## Deviations from Plan

1. **[Design] Round harness.** The tracer test now runs through the shared `run_round` (one code path for the tracer, the three halt rounds and the 20 rounds). Its asserts are the same (virtual time >= expire, waiting lines, `gc: freed`, read-back of the fsynced write, check, no thread left, `lo > 0`).
2. **[Design] Red commit.** The red commit has the `StopAt`/`Class` types and `with_stop`, but no firing code, so the test compiles and fails on "stop target not reached". The green commit adds the five firing lines.
3. **[Design] Wait for the load.** The test thread waits for the load with `recv_timeout(TEARDOWN_PACE)` (an event wait) until the load ends, sends at an op boundary, or a `host-a-load:` label is halted; bounded by `SLEEP_CAP / TEARDOWN_PACE` turns, then a panic.
4. **[Design] Watchdog per round** in the 20-round test (`WATCHDOG` 300 s per round, not for the whole test). Set before the first run; the round takes 8-29 s.
5. **[Design] Pack round size:** `OVER_A_PACK` = 33 MiB (default `pack_bytes` 32 MiB + 1 MiB), no change of `Tuning`. Set before the first run.
6. **[Rule 1] clippy** (`collapsible_if` x2, `unnecessary_map_or`, `type_complexity`) fixed in 5a3bcce4.
7. **Process:** develop (47-03) merged into the branch before the push; the full target ran again on the merged head (42 passed). This SUMMARY is in the main checkout and not committed. No STATE/ROADMAP/REQUIREMENTS edits.

Rule 2 (stop and report) did not trigger: each halt (renew swap with the `held` lock taken, commit swap, pack write) settled the clock.

## Issues

None filed. No flake seen (halt test 2/2 alone, full target 3/3).

## Known Stubs

None.

Notes:
- CI budget: `ci.yml` Linux job `timeout-minutes: 30`, slowest successful run 21.5 min (comment in ci.yml); macOS job `timeout-minutes: 30` runs `cargo test --workspace`. The `crash_inproc` target took 319-452 s here (debug, loaded machine); the 20-round test is nearly all of it. On an idle runner a round took about 8 s here, so about 3 min for 20 rounds, which may be tight on the Linux job. Not changed (`ROUNDS` is the plan's value); owner call. PR #474 checks were pending at the snapshot.
- `open_fds()` gives 0 when `/dev/fd` cannot be read, so the fd assert would then pass with no check; all runs here read real counts.
- The round-2 baseline of the fd assert moved between 4 and 8, because the other tests of the target share the process.

## Threat Flags

None. T-46-30 mitigated (each halt is a clock wait; settle cap and watchdog stay). T-46-31 mitigated (20-round test: no sleeper, no clock waiter, no `/dev/fd` growth). T-46-SC: no new dependency.

## Self-Check: PASSED

The 3 files are on `origin/feature/46-14-crash-suite-halts`; commits ca2d7cf6, 32ad539f, 48535d1f, 5a3bcce4, 8a1d4b43 are ancestors of the pushed head; PR #474 is open.
