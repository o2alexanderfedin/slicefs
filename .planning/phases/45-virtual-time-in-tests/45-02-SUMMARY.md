---
phase: 45-virtual-time-in-tests
plan: 02
subsystem: storage-s3
tags: [virtual-time, tokio, paused-time, clock]
requires: []
provides:
  - "S3Store::connect_with_timer: the waits between tries run on a caller-given runtime"
  - "storage_s3::TokioClock: storage_engine::Clock on a tokio runtime"
affects: [storage-s3]
key-files:
  created:
    - crates/storage-s3/src/clock.rs
    - crates/storage-s3/tests/clock_adapter.rs
  modified:
    - crates/storage-s3/Cargo.toml
    - crates/storage-s3/src/lib.rs
    - crates/storage-s3/src/shared.rs
    - crates/storage-s3/tests/common/mod.rs
    - crates/storage-s3/tests/stub.rs
    - crates/storage-s3/tests/emulator.rs
status: complete
requirements: [VT-02]
estimate:
  tokens: 80000
  tasks: 3
actuals:
  tokens: 6200
  tasks: 3
  commits: 8
plan_head_before: ade20ff1
plan_head_after: 36d13fd3dd2e408c42fee7b38245ca96c13ca578
pr: 415
---

# Phase 45 Plan 02: storage-s3 on paused tokio time Summary

The backoff of `storage-s3` is now a tokio sleep on a caller-given paused `current_thread` runtime (arrangement B). The stub tests run with no real backoff wait. `TokioClock` is a `Clock` that paused tokio time drives. PR #415 into `develop`. Arrangement A of the spike failed; B passed. The VT-02 wording is unchanged: the spike did not hit the stop rule.

## Spike result

| Arrangement | Description | Runs of busy-server test | Passed | Spurious timeouts | Time per run |
|---|---|---|---|---|---|
| A | whole store on one paused `current_thread` runtime (`connect_on`) | 200 | 0 | 200 | not applicable (fails) |
| B | S3 calls on the multi-thread runtime of the store (real time); backoff on a caller-given paused `current_thread` runtime (`connect_with_timer`) | 200 | 200 | 0 | 0.37 s |
| before | `connect`, thread sleep | 3 | 3 | 0 | 7.31 s |

A, first failing output (debug print of each failed try, one run):

```
SPIKE try 0: Unknown { timed_out: true } request has timed out: operation timeout (all attempts including retries) occurred after 120s (...)
```

Cause (RESEARCH Pitfall 7 confirmed): while the store waits for the reply of the real-socket stub, the paused runtime has no work and auto-advances to the next timer, the 120 s `operation_timeout`. Result seen by the test: `Ambiguous: too many tries` instead of `Transient` in 200 of 200 runs (196 at stub.rs:347, 4 at 349). Even before any backoff wait, a plain call can fail this way. A is not fixable by the backoff change, so B was used as the plan allows. The A commits are kept in the local-only branch `spike/45-02-arrangement-a` (not pushed).

B: the timer runtime has no socket, so auto-advance only skips the backoff sleeps. 200 of 200 passes, 0 error with "the body takes too long" or a timed-out kind.

Other stability counts: all 18 stub tests together (whole test binary), at the final head 36d13fd3: 200 of 200 runs, 0 failures (conformance and shared conformance included, on paused timers). Adapter test: 50 of 50 (test binary run directly in a loop, not `cargo test` per run).

## Times

- `cargo test -p storage-s3 --test stub` wall time (test binary, "finished in"): before (origin/develop, 16 tests) 7.35 s and 7.38 s; after (18 tests) 2.91 s and 2.95 s. The rest is real socket work of the conformance runs.
- `a_busy_server_gets_more_tries_and_then_nothing_has_changed`: 7.31 s before, 0.37 s after.

## Red evidence

1. `a_busy_server_waits_on_paused_time` on the old backoff (arrangement B constructor, thread sleep), commit 4301e1b5:
```
thread 'a_busy_server_waits_on_paused_time' panicked at crates/storage-s3/tests/stub.rs:384:5:
the backoff did not wait on tokio time: 0ns is less than 6.9s
test result: FAILED. 0 passed; 1 failed; ... finished in 7.35s
```
2. `a_busy_swap_waits_on_paused_time` on the old `remove_if` thread sleep, commit 8ef4ac92:
```
thread 'a_busy_swap_waits_on_paused_time' panicked at crates/storage-s3/tests/stub.rs:410:5:
0ns is less than 100ms
```
3. `clock_adapter.rs`: new type, no old behavior. Red is a compile error:
```
error[E0432]: unresolved import `storage_s3::TokioClock`
 --> crates/storage-s3/tests/clock_adapter.rs:8:5
```
(The first red of arrangement A, on the arrangement A constructor, failed with the false 120 s timeout, not with the elapsed-time assert. That is spike evidence; its commit is in the spike branch only.)

## Commits (PR #415, head 36d13fd3)

- 4301e1b5 test(45-02): the backoff of a busy server waits on tokio time
- b2b9c246 feat(45-02): the backoff of a store waits on the tokio clock
- 8ef4ac92 test(45-02): the swap retry of a shared store waits on tokio time
- 34c0f53d feat(45-02): the swap retry backoff waits on the tokio clock
- 8581969c test(45-02): the stub tests run on paused tokio time
- 4e9aa445 test(45-02): paused tokio time drives the tokio clock adapter
- 1637fa4e feat(45-02): TokioClock, a Clock on a tokio runtime
- 36d13fd3 test(45-02): only the stub tests use paused timers (follow-up after review)

## Public API additions of storage-s3

- `S3Store::connect_with_timer(c: S3Config, timer: Arc<tokio::runtime::Runtime>) -> Result<S3Store>`
- `storage_s3::clock` module, `storage_s3::TokioClock` (`new(Handle)`, `impl storage_engine::Clock`; `sleep` panics on a tokio worker)
- new normal dependency on path crate `storage-engine`; new dev-dependency feature set of the locked `tokio` (`rt`, `time`, `test-util`). `Cargo.lock` is unchanged.

## Deviations from Plan

1. **[Arrangement] A replaced by B.** The plan's spike allowed this. `connect_on` (A) was never kept; only `connect_with_timer` is in the PR.
2. **[Rule 3 - package] No `macros` feature.** The plan listed `macros` for the tokio dev-dependency. It adds a new package (`tokio-macros`) to `Cargo.lock`; the tests use the runtime builder, so it is not needed. Dropped; `Cargo.lock` has no change.
3. **[Design] `again`, `settle`, `pause` stay free functions** with a `&S3Store` first argument (smaller diff than the plan's "or become methods"). `shared.rs` uses the same `pause`.
4. **[Test] Adapter test poll uses `std::thread::yield_now()` in a bounded loop, not a thread sleep.** The plan's acceptance criterion (`git grep thread::sleep -- crates/storage-s3` finds nothing) conflicts with a real 1 ms sleep poll; the yield poll satisfies both. Bound: real 10 s. The `// real time: event poll:` comment is kept above it.
5. The plan said run the adapter test 50 times with `cargo test`; I ran the test binary directly 50 times (same test, faster). 50 of 50.
6. **[Test] Emulator comment:** `// real time: event poll: renew until the rounds end; a real S3 server` above the `recv_timeout` of the ignored test (the wait is a `recv_timeout` in a loop, not a sleep).
7. **[Rule 1 - Bug] `handle`/`shared` stay on real time.** Task 2 step 3 says `handle` and `shared` build paused stores. Those helpers are also used by the ignored emulator tests, which would then lose their real backoff against a real server. Added `paused_handle` and `paused_shared` for `stub.rs` only; `emulator.rs` and `emulator_memory.rs` use `connect` (real time). Commit 36d13fd3.
8. History was rebuilt once locally before the push (free-function form of the helpers) so every commit compiles and the red commits stay red. Checked: two intermediate commits build.

## Not done / notes

- No crash gate (plan: not needed).
- Conformance cases of the stub tests all pass on paused timers; none had to stay on `connect`.
- `tests/tls.rs` still uses `connect` (0.81 s); not changed (out of scope). Whether it includes real backoff was not checked.
- `rustfmt` is not installed for the toolchain, and `cargo fmt` was not run (rule); new code was kept within 100 columns by hand.
- Clippy: no warning in `storage-s3`. One old warning in `storage-engine` (`collect.rs:863 type_complexity`) and old `fuser` warnings are not from this change. `cargo clippy -p slicefs -p storage-cli --features slicefs/s3` shows the same old warnings only.
- Gates before push: `storage-inventory.sh --self-test` and `--gate` exit 0; `check-daemon.sh` exit 0.
- Plan 45-01 adds defaulted methods to `Clock`; `TokioClock` implements only `now` and `sleep`.

## Self-Check: PASSED
