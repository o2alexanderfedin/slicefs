---
phase: 44-engine-correctness
plan: 03
subsystem: request-pool
tags: [pool, deadline, flush_wal, busy-store, loom, "#174"]
requires: [44-01]
provides:
  - request::RequestScope, REQUEST_MAX, deadline fns (one deadline per request job)
  - SliceFsFilesystem::gate_shared_bounded, hold_shared_until
  - handlers::Fails, busy_retrying, flush_once, fsync_wal (pub(crate))
  - pool::Progress, Watch, tick, uninterruptible, with_current_progress, WORKERS_LIMIT
affects: [44-04]
key-files:
  created: [crates/slicefs/src/request.rs]
  modified:
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/pool.rs
    - crates/chunk-store/src/lib.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/reply_after_locks.rs
requirements: [CORR-03, CORR-05]
status: complete
commits: 4
plan_head_before: 529214ae276d4d2a12216f0142dc1e49dbf63cdc
plan_head_after: d59f172543a99389015a859e3fd2b9a5247925f9
actuals:
  tokens: 16000
  tasks: 3
  commits: 4
pr: 408
crash_run: 48438624213
crash_run_head_sha: d59f172543a99389015a859e3fd2b9a5247925f9
---

# Phase 44 Plan 03: Request deadline and a no-progress pool watchdog Summary

Each FUSE request job now runs under one 120 s deadline that `wait_step`, both busy-store retries and the commit-gate read lock obey, and `submit`/drain abort the daemon only after 200 s with no progress (job end, store put/read on a worker, step progress, `flush_wal` in flight); `--workers` above 65,536 is refused and `Pool::new` no longer overflows.

## Commits

| Task | Commit | Subject |
|------|--------|---------|
| 1 (tracer) | c11a3ed0 | feat(44-03): one deadline per request job, read by wait_step (#174) |
| 2 | fa0f0a97 | fix(44-03): retries and the gate wait end at the request deadline; flush pauses outside the gate (#174) |
| 3 | 0cfc7af3 | fix(44-03): the pool aborts only with no progress; --workers limit (#174) |
| owner decision | d59f1725 | fix(44-03): release and releasedir finish after a passed deadline (#174) |

PR: #408 into `develop` (head d59f172543a99389015a859e3fd2b9a5247925f9).
Crash gate: `crash.yml`, mode both, 50 rounds, run id 48438624213 on head SHA d59f172543a99389015a859e3fd2b9a5247925f9 (dispatched after the last push, not waited for). The earlier run 48438023771 (head 0cfc7af3) is stale.

## Sum stated in the pool docs

REQUEST_MAX 120 s + one store wait 10 s + 0.2 s throttle = 130.2 s (margin 69.8 s to the unchanged 200 s limits). Store work and `flush_wal` count as progress.

## Types with a `Fails` impl

`AttrResult`, `EntryResult`, `ReaddirResult`, `DataResult`, `OpenResult`, `EmptyResult`, `WriteResult`, `CreateResult`, `XattrResult`, `Result<T, i32>`, `()`, `(WriteResult, Duration)`.
`StatfsResult` and `LockResult` have no `Error` variant: `statfs`, `getlk` and `opendir` call `serve` with `Ok(..)` wrapped in `Result<_, i32>`; readdir already returned `Result<(), i32>`.

## Red-test evidence

- `wait_step_ends_at_the_request_deadline`: with the old `wait_step` (slice = 1 h, no deadline read) the test was still running after 2:10 min and was killed by hand (hang = red). With the fix: passes at once.
- `a_busy_retry_stops_at_the_request_deadline`: with the old retry loops: `assertion left == right failed: busy_retrying made one attempt; left: 64, right: 1`, 60.58 s. With the fix: 1 attempt.
- `a_busy_flush_pauses_with_no_gate_held`: with attempt and pause in one `serve`: panic `a flush pause with a lock held: [(Gate, 0)]`. With the fix: passes.
- `nested_with_progress_adds_to_both_counts`: with the old `with_progress`: `the outer count sees all three notes; left: 2, right: 3`. With the fix: passes.
- `pool_new_with_a_count_that_overflows_is_an_error`: old `(2 * n)` overflows (debug panic); by reading, not run on old code.
- `watch_*`, `workers_above_the_limit_is_refused`, `the_gate_wait_ends_at_the_request_deadline`: new fns/behavior; red = does not compile before the change (not run separately).

## Verification (on HEAD 0cfc7af3)

- `cargo test -p slicefs --lib` 494 ok; `-p chunk-store --lib` 50 ok; `-p slicefs-cli --lib` 65 ok.
- `pool_tests`, `pool_panic_tests`, `reply_after_locks`, `store_busy_tests`, `fsync_tests`, `write_path_tests`, `rebase_step_tests`, `streaming_tests`, `flusher_tests`, `no_take_out`, `lock_free_io`, `lock_wait_rows`, `lock_stats_report`, `config_file_tests`, `cli_error_tests`, `dirty_budget_tests`, `clock_contract`, `library_commit`, `backend_conformance`: all ok.
- clippy on slicefs, chunk-store, slicefs-cli: no warning in changed code.
- Loom (`MODEL_CRATES="chunk-store slicefs" RUST_STABLE=stable scripts/safety/model.sh`), last lines (log copied to `$TMPDIR/model-44-03.log`):

```
test filesystem::loom_tests::loom_throttle_stop_wakes_two_writers ... ok

test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 492 filtered out; finished in 7.58s

MODEL crate=slicefs passed=7
MODEL ok
```

## Deviations from Plan

1. [Rule 3 - Blocking] `crates/slicefs-cli/tests/reply_after_locks.rs` (not in `files_modified`) edited: the textual scan matched `gate_shared(` and `_job` helpers only, so it failed after `serve` took `gate_shared_bounded(` and flush/fsync moved to `flush_request`/`fsync_request`. The plan's claim that the scan follows free fns was wrong. Scan now matches both gate calls and follows helpers ending in `_request`, one call level deep.
2. [Rule 3] `StatfsResult` and `LockResult` have no `Error` variant; wrapped in `Result<_, i32>` at the callbacks instead of adding variants. `Fails` is also implemented for `Result<T, i32>`, `()` and `(WriteResult, Duration)`. `opendir` now replies with an error at the deadline.
3. `request::passed(deadline)` added so `hold_shared_until` reads time only through `request.rs` (one `Instant::now()` in the module).
4. `Progress` counts are plain std atomics (not `chunk_store::sync::raw`): the first loom run of `loom_pool_one_worker_full_queue_all_orders` did not finish (over 4 min, killed) because the modeled atomics added switch points; with std atomics all 7 models pass. Bounds not changed. `with_current_progress`/`current()` do nothing under `cfg(loom)` (thread-locals are shared between loom threads).
5. `hold_shared_until` with `deadline = None` is the blocking `hold_shared`, so unscoped code is unchanged.
6. `flush_attempts` helper split from `flush_request` so the flush test can inject a busy first attempt.
7. Pre-commit allow-list for `agent-*` worktree branches skipped: the orchestrator prescribed branch `feature/44-03-request-deadline`; the protected-branch check was run and passed.
8. Task 1 `wait_step` test uses a 1 h step slice so only the deadline can end the wait (not a progress-moving helper thread).

## Known Stubs

None.

## Decision applied after the first report

`release` and `releasedir` run with no request deadline (`request::without_deadline`, helpers `release_request` and `releasedir_request`): they wait for the gate as `gate_shared` does, so they never skip their finalize or leak a handle. Test `a_release_after_a_passed_deadline_still_frees_its_handle`: red on the earlier code (`release finished: Error(5)`, handle left open), green now. `access`/`setlk`/`fallocate` keep no-op bodies. Lib tests 496 ok; `reply_after_locks` ok; clippy clean in changed files. The loom run was not repeated (no change to loom-covered code).

## Open questions

- No test shows that a store put on a worker reaches `Progress::store_ticks` (it needs a real store call in a pool job).
- Task 1 red evidence is a hang killed by hand.

## Phase 45 follow-up

- `a_busy_flush_pauses_with_no_gate_held` has one real 50 ms pause (`BUSY_PAUSE_MIN`), and `a_release_after_a_passed_deadline_still_frees_its_handle` waits up to 200 ms on a channel; both need the virtual clock (`request::pause` and `request.rs` time reads are the one seam).

## Threat Flags

None.

## Self-Check: PASSED

- request.rs exists; commits c11a3ed0, fa0f0a97, 0cfc7af3, d59f1725 are ancestors of HEAD; PR #408 exists; crash run recorded.
