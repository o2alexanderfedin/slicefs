---
phase: 56-virtual-time-leftovers
plan: 01
subsystem: tests
tags: [virtual-time, storage-s3, pool, drain]
status: complete
requires: []
provides:
  - "a_server_with_tls on paused tokio time with a tokio-time assertion (VT-02, #632)"
  - "destroy_drains_before_shutdown ordered by the drain event of the pool clock (VT-03, #466)"
affects: [scripts/time-inventory.sh inventory rows of fuse_callbacks.rs]
tech-stack:
  added: []
  patterns:
    - "Pool::with_clock(n, ManualClock) + next_deadline() poll to see the drain wait (as in pool_tests.rs)"
    - "common::paused_store + common::tokio_now to prove that back-off ran on tokio time"
key-files:
  created: []
  modified:
    - crates/storage-s3/tests/tls.rs
    - crates/slicefs/src/fuse_callbacks.rs
decisions:
  - "#466: the Pool::with_clock form, not a #[cfg(test)] hook on Pool; no production change"
  - "MountedFs is Send, so destroy runs on the scoped thread and the test thread polls next_deadline (the main form of the plan)"
requirements: [VT-02, VT-03]
metrics:
  duration: "about 25 min"
  completed: 2026-12-15
actuals:
  tokens: 1070
  tasks: 2
  commits: 2
plan_head_before: 8bcf41b31f8e68d53758f071e8c88d4d3eb0ea82
plan_head_after: 9b0f65de8213e485bc8759be6b096a7d9049dc7c
---

# Phase 56 Plan 01: TLS test on paused tokio time, drain test on the drain event Summary

The storage-s3 TLS test now makes both stores with `common::paused_store`, so its 420 ms retry back-off runs on paused tokio time, and an assertion proves it. `destroy_drains_before_shutdown` releases its pool job only when `ManualClock::next_deadline()` of the pool clock shows that the drain of `destroy` waits. Its fixed 100 ms sleep is gone.

## Tasks

| Task | Name | Commit | Files |
|------|------|--------|-------|
| 1 (tracer) | The TLS test of storage-s3 on paused tokio time (#632, VT-02) | 56928c1d | crates/storage-s3/tests/tls.rs |
| 2 | destroy_drains_before_shutdown waits for the drain event (#466, VT-03) | 9b0f65de | crates/slicefs/src/fuse_callbacks.rs |

## Measurements

- `cargo test -p storage-s3 --test tls`, "finished in": **before 0.83 s**, **after 0.40 s** (on two runs after the change, both 0.40 s). The rest of the time is the TLS handshake and the stub server, not back-off.
- `cargo test -p slicefs --lib -- --exact fuse_callbacks::tests::destroy_drains_before_shutdown`: `1 passed` (finished in 0.72-0.84 s; most of it is the start and stop of the file system and its flusher, not a wait of the test).

## Mutation checks (not committed)

1. **TLS (#632):** the second store made with `storage_s3::S3Store::connect(c)` again, and the assertion read on a separate `common::paused()` handle. Result: `test a_server_with_tls ... FAILED` with `the backoff did not wait on tokio time: 0ns is less than 420ms` (finished in 0.82 s: the real back-off came back). Restored; the test passes again.
2. **Drain (#466):** in `destroy`, `let ok = self.shutdown();` moved to before the pool drain. Result: `FAILED`, `left: [(true, false)]`, `right: [(false, true)]` ("the job ran once, before the shutdown"). Restored; the test passes again.

## Verification

- `cargo test -p storage-s3 --test tls`: `test a_server_with_tls ... ok`, `1 passed`.
- `cargo test -p slicefs --lib -- --exact fuse_callbacks::tests::destroy_drains_before_shutdown`: `1 passed`.
- `cargo clippy -p storage-s3 --tests -- -D warnings`: clean. `cargo clippy -p slicefs --all-targets -- -D warnings`: exit 0; the only warnings are the existing ones of the vendored `fuser`, none for `fuse_callbacks.rs`.
- `bash scripts/time-inventory.sh --self-test`: `TIME INVENTORY self-test ok`. `--gate`: exit 0.
- Inventory: no `test-fixed-wait` hit and no `fixed` record for `crates/slicefs/src/fuse_callbacks.rs` (count 0; was 1). The only test hit left in the file is the existing event poll of the flusher start (`test-event-poll`).
- Acceptance greps: `tls.rs` has 0 `S3Store::connect(`, 2 `paused_store(`, 2 `tokio_now(`; `fuse_callbacks.rs` has 1 `Pool::with_clock(` and 1 `next_deadline()`.
- `git diff --stat -- crates/slicefs/src` lists only `fuse_callbacks.rs`, and all its hunks are after line 1278 (`#[cfg(test)]` of the test module).

## Deviations from Plan

**1. [Rule 3 - Blocking] Removed the unused `use storage_s3::S3Store;` of tls.rs**
- **Found during:** Task 1
- **Issue:** with both stores made through `paused_store`, the import became unused (a warning).
- **Fix:** removed the line. The mutation check used the full path `storage_s3::S3Store::connect`.
- **Commit:** 56928c1d

Otherwise the plan ran as written. STATE.md and ROADMAP.md were not updated by this plan: another agent edits ROADMAP.md in this worktree, and the orchestrator asked that only the SUMMARY and the PLAN file are committed.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/storage-s3/tests/tls.rs, crates/slicefs/src/fuse_callbacks.rs
- FOUND: 56928c1d, 9b0f65de (both ancestors of HEAD)
