---
phase: 44-engine-correctness
plan: 04
subsystem: request-retry
tags: [retry-park, busy-store, workers-1, loom, "#174"]
requires: [44-02, 44-03]
provides:
  - retry::RetryPark (per-inode FIFO, retry thread slicefs-retry-0, 8 MiB bound, close_and_drain)
  - retry::retry_or_park, Retry, Parked, Item, Step
  - MountedFs::with_park
affects: [44-05]
key-files:
  created: [crates/slicefs/src/retry.rs]
  modified:
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/pool.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - docs/user/limits.md
requirements: [CORR-04, CORR-05]
status: complete
commits: 3
plan_head_before: ade20ff1f64c0aa93917d58cabfb354d4ea78383
plan_head_after: e618a496067edd139dee2b349f46ae84419dc491
actuals:
  tokens: 30000
  tasks: 3
  commits: 3
pr: 411
crash_run: 48462605597
crash_run_head_sha: e618a496067edd139dee2b349f46ae84419dc491
---

# Phase 44 Plan 04: Busy-store retry off the request thread Summary

A write, flush or fsync whose first attempt meets a busy store is parked; the request thread (the fuser reader with `--workers 1`) goes on, and one retry thread (`slicefs-retry-0`) retries it with per-inode FIFO order, an 8 MiB payload bound, the request deadline and the 60 s busy limit.

## Commits

| Commit | Subject |
|--------|---------|
| 71e0e4d2 | feat(44-04): park a write, flush or fsync that meets a busy store; the thread goes on (#174) (retry.rs, callbacks, mount, REQUEST_THREADS prefix, destroy drain, IN-01/02/04, loom models, tests) |
| c77faf58 | refactor(44-04): one source for the busy-retry pause values (#174) |
| e618a496 | docs(44-04): a parked request does not keep its thread (#174) |

PR #411 into `develop`, head e618a496067edd139dee2b349f46ae84419dc491.
Crash gate: `crash.yml`, mode both, 50 rounds, run id 48462605597, head SHA e618a496067edd139dee2b349f46ae84419dc491 (dispatched after the last push, not waited for).

## Residual limit (for the #174 close-out in 44-05)

The first attempt of a request still runs on the request thread and can wait one store slot wait (`slot_wait`, 10 s in a mount) before it parks.

## Choices

- `limit_at` (store-busy limit) counts from the start of the request for the inline first attempt, and from the moment of the park call for an item that queues behind a head (it makes at least one attempt, then gives up if a limit has passed).
- `BTreeMap` instead of `HashMap` for the per-inode queues: loom needs a deterministic scan order.
- Retry attempts run the throttle (`throttle_write`) on the retry thread; it can delay other parked items by up to the throttle wait (0.2 s).

## Red-test evidence

Honest statement: **71e0e4d2 has no red test before it.** The tests were written together with the code in one commit (the plan has the same shape: tracer task with tests inside), and no test was run against the old code first.
A red check was done after the fact on the criterion test: `retry_or_park` was changed temporarily (not committed, file restored from a saved copy) to retry inline on the request thread, as the old code did. `a_parked_write_lets_other_requests_run` then did not finish: the 60 s watchdog of the test file aborted the process (`signal: 6, SIGABRT`; log kept in the scratch folder). With the park it passes in about 1 s.
Not run red: `two_parked_writes_to_one_file_keep_their_order`, the `retry::tests` unit tests, `destroy_drains_the_park`, the loom models (all new code, no old behavior to compare).

## Verification (HEAD e618a496)

- `cargo test -p slicefs --lib`: 509 ok.
- `store_busy_tests` (6), `reply_after_locks`, `pool_tests`, `pool_panic_tests`, `write_path_tests`, `fsync_tests`, `flusher_tests`: ok.
- `scripts/storage-inventory.sh --gate` exit 0, `--self-test` exit 0.
- clippy `-p slicefs --all-targets` and `-p slicefs-cli --all-targets`: no warning in changed files.
- Loom (`PATH=...:$PATH MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`), last lines:

```
test retry::loom_tests::loom_retry_one_inode_keeps_order ... ok
test retry::loom_tests::loom_retry_park_races_close_and_drain ... ok
test retry::loom_tests::loom_retry_two_parkers_two_inodes ... ok
MODEL crate=slicefs passed=10
MODEL ok
```

(The first loom start failed with `rustup: command not found` because cargo was not on PATH; rerun with PATH set.)

## Deviations from Plan

1. No step of 44-04 repeated work of 44-03; nothing skipped for that reason. 44-04 builds on the merged `request.rs`, `Progress`, `with_current_progress`, `Watch`, `Fails`, `flush_once`, `fsync_wal` (44-03 commits c11a3ed0, fa0f0a97, 0cfc7af3, d59f1725).
2. [Plan shape] Tasks 1 and 2 are in one commit (71e0e4d2), and the loom models of Task 3 are in that commit too, because the callback code for write, flush and fsync is one change in `fuse_callbacks.rs` and `git add -p` is not available. Task 3's separate `test(44-04)` commit does not exist. The pause-value change is its own commit; the docs change is its own commit.
3. `retry_or_park` has an extra argument `what` (log name: write, flush, fsync).
4. Per-inode queues use `BTreeMap` (see Choices).
5. `flush_request` and `fsync_request` are kept as free fns (now taking the park and the reply) instead of inline closures in the callbacks; the `reply_after_locks` scan accepts them (`*_request` helper that reaches `serve(`).
6. The log line `[slow-<what>] ino=.. busy_wait_ms=..` is printed in `retry.rs` (`Req::finish`), for write, flush and fsync alike. `fuse_callbacks.rs` only names `busy_wait_ms` in a doc comment (the plan's grep).
7. `Progress::read`, `Watch::left`, `Watch::check_now` and `REQUEST_THREADS` in `pool.rs` became `pub(crate)` (needed by `retry.rs`).
8. The check `fs.is_shut_down()` of the old blocking loops is not in the park: `destroy` drains the park before `shutdown()`, so the flag is never set while items run.
9. Not in the plan: `docs/user/limits.md` known-issue text corrected (it said the mount gives no answer for about 70 s with 1 worker); paragraph written through the plain-text skill.
10. Pre-commit allow-list for `agent-*` worktree branches skipped (the branch is `feature/44-04-retry-park`); the protected-branch check was run and passed.
11. `a_busy_flush_pauses_with_no_gate_held` of 44-03 (and `flush_attempts`) removed; replaced by `retry::tests::a_parked_flush_completes_once` (no ranked lock held between attempts, completes once). The unit test uses zero pauses.

## Known Stubs

None.

## Open questions

- `done` of a parked fsync runs `flush_wal` on the retry thread; a slow `flush_wal` delays the other parked items. Accepted by the plan; no test measures it.
- The retry thread runs the throttle for each write attempt; a long throttle delays other parked items by up to 0.2 s each.
- The store-level progress count (`store_ticks`) for puts on the retry thread is not tested (as in 44-03).
- `store_busy_tests` use real 2 ms sleeps inside the existing `slow_disk` helper (Phase 45 virtual clock).
- The crash run 48462605597 was not waited for.

## Threat Flags

None. (T-44-09, T-44-10, T-44-11 mitigations are in code and tests: byte bound on both paths, FIFO per inode, drain at destroy and request-thread prefix.)

## Self-Check: PASSED

- retry.rs exists; commits 71e0e4d2, c77faf58, e618a496 are ancestors of HEAD; PR #411 exists; crash run recorded.
