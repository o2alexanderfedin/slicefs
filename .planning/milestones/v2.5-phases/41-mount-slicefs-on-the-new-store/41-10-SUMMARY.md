---
phase: 41-mount-slicefs-on-the-new-store
plan: 10
subsystem: chunk-store
tags: [engine-front, lock-rank, bounded-memory, 16mib, limits, int-06, int-07]
requires: ["41-32"]
provides:
  - "chunk_store::sync::assert_none_at_least(rank): a debug check, a no-op in release and loom builds"
  - "Every EngineStore entry calls assert_none_at_least(Rank::Store) (INT-06)"
  - "tests/front_bounded_memory.rs: 64 MiB gate twin, 1 GiB long test, 8 writers with 16 MiB chunks below 512 MiB (INT-07)"
  - "tests/front_limits.rs: open of a 10 GB store in a child process, LIMITS line"
  - "41-LIMITS.md section Engine front (plan 41-10) and crates/chunk-store/LONG-TESTS.md"
  - "storage-engine pack::compress: objects above 1 MiB compress into one shared buffer"
affects: [41-12, 41-16, 41-27, 41-28]
tech-stack:
  added: []
  patterns: ["a test file of memory checks runs its tests one after the other and sets VmHWM to the size of the process first (clear_refs 5), and panics when the reset did not work"]
key-files:
  created:
    - crates/chunk-store/tests/common/mod.rs
    - crates/chunk-store/tests/front_bounded_memory.rs
    - crates/chunk-store/tests/front_limits.rs
    - crates/chunk-store/LONG-TESTS.md
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-LIMITS.md
  modified:
    - crates/chunk-store/src/sync.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/front_parity.rs
    - crates/storage-engine/src/pack.rs
decisions:
  - "Big objects (above 1 MiB) compress one at a time into one shared output buffer; only a result that is worth it is copied out. Objects up to 1 MiB use the same path as before."
  - "The gate bound of the 64 MiB test is (1 + seals_in_flight) x pack + 16 MiB, not +24 MiB: with +24 MiB the data (64 MiB) is not more than twice the bound (72 MiB)."
metrics:
  tasks: 3
  completed: 2026-12-04
status: complete
plan_head_before: f865946647512576a9b13c06347c2e294d8e45ea
plan_head_after: 4dee0a1ce024929dc2acc007d6463aa8c8117170
actuals:
  tokens: 8300
  tasks: 3
  commits: 4
---

# Phase 41 Plan 10: INT-06 check, bounded memory of the front, early limits Summary

The front panics in debug when a thread calls it under a Store-rank lock, the memory of the front does not depend on the data size (also with 8 writers and 16 MiB chunks, after a fix in the engine), and the owner's two limits have a first measured answer.

## What was built

- **Task 1 (tracer).** `sync::assert_none_at_least(rank)` panics with `lock rank violation: store call while holding <Rank>/<key>` when the thread holds a lock of that rank or higher. It is a no-op in release and loom builds. All 11 `EngineStore` entries that can reach the engine call it (`put`, `read`, `get`, `try_contains`, `contains`, `stored_len`, `sync`, `renew`, `close`, `set_zstd_level`, `gc_sorter`). Tests: `a_front_call_under_a_store_lock_panics` (debug), `a_front_call_with_no_lock_works`, `a_front_call_under_a_lower_rank_lock_works`. The RED run showed the test did not panic before the check. 61 tests pass in debug and 60 in release.
- **Task 2.** `front_bounded_memory.rs`: `front_streams_64mib_with_bounded_memory` (gate, 4 MiB packs), `front_streams_1gib_with_bounded_memory` (long, default tuning) and `front_16mib_chunks_8_writers_stay_below_512mib`. The 1 GiB run in Docker (release, Linux): the peak RSS is 113 MiB and does not grow after the warm-up (bound 160 MiB). `LONG-TESTS.md` holds the rows.
- **Task 3.** `front_limits.rs` builds a 10 GiB store in four sessions of four threads, and opens it in a child process. `41-LIMITS.md` has the numbers and the verdicts.

## LIMITS

```text
LIMITS store_gib=10 profile=default open_s=2.58 write_peak_rss_mib=130 open_peak_rss_mib=27
LIMITS store_gib=10 profile=1M/4M/16M open_s=0.03 write_peak_rss_mib=342 open_peak_rss_mib=12
```

All four verdicts are PASS (open below 10 s, peak RSS below 512 MiB). The open is with a warm page cache and on a local directory; plan 41-27 measures the real mount. The 8-writer check with 16 MiB chunks: peak RSS 459, 462 and 464 MiB in three runs (limit 512 MiB), so there are about 48 MiB of room.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical functionality] Peak RSS of 8 writers with 16 MiB chunks was 529 MiB**
- **Found during:** Task 2 (first run of `front_16mib_chunks_8_writers_stay_below_512mib` on Linux, release).
- **Issue:** `pack::compress` made a new output buffer of the size of the object for each put, and random data fills it. Eight 16 MiB puts at the same time held about 80 MiB more (up to 128 MiB), above the owner's 512 MiB limit. A test with every window at 2 x 16 MiB and 64 MiB packs with 2 seals in flight has 448 MiB before the engine copies anything. A run with compression off above 1 MiB gave 449 MiB, so the compression buffers were the whole excess.
- **Fix:** objects above 1 MiB compress into one buffer that all threads share, under a lock; only a result that is worth it (shorter than 15/16 of the object) is copied out. Objects up to 1 MiB are unchanged. The cost: big objects compress one at a time (about 30 ms for 16 MiB at level 1), and the shared buffer (about 16 MiB) stays resident after the first big object. The test parameters (8 writers, windows, 64 MiB packs, seals_in_flight 2, random data) are the owner's and were not changed. Three engine tests in `pack.rs` (same bytes as the one-shot path, noise stays raw, 8 threads at the same time); `cargo test -p storage-engine` passes.
- **Files modified:** `crates/storage-engine/src/pack.rs` (outside `files_modified` of the plan).
- **Commit:** c463061

**2. [Rule 1 - Bug in the plan numbers] Gate bound of the 64 MiB test**
- The plan says bound `(1 + seals_in_flight) x pack_bytes + 24 MiB` and also that the data is more than twice the bound. With 4 MiB packs that is 36 MiB and 72 MiB, more than 64 MiB. The bound is `+ 16 MiB` (28 MiB), so the data is more than twice the bound. The test passes with a growth of 0 to 1 MiB.

### Other notes

- The plan lists the branch `feature/41-10-front-checks`; the orchestrator gave `feature/41-10-bounded-memory-test`.
- The peak of the process is one number, so the tests of `front_bounded_memory.rs` run one after the other (a mutex), and each one sets `VmHWM` to the size of the process first with `clear_refs`. The reset panics when it did not work: without that check a failed reset and a growth of 0 look the same. `tests/common/mod.rs` holds the helpers (a second small module, not in the plan list).
- `front_limits.rs` has two env switches (`SLICEFS_LIMITS_PROFILE`, `SLICEFS_LIMITS_GIB`) so a run of 1 GiB is possible for a check of the test itself.
- The 8-writer test asserts on Linux only. On macOS (debug) the peak was 884 MiB because the system keeps freed blocks; the test checks the bytes there.
- Coverage is measured by the CI job; it was not run locally.

## Verification

- `cargo test -p chunk-store --test front_parity`: 61 passed (debug), 60 passed (release).
- `cargo test -p chunk-store --test front_bounded_memory` on the host (debug): 2 passed, 1 ignored. In Docker (Linux), debug and release: pass. Release with `--include-ignored`: 3 passed.
- `cargo test -p storage-engine`: pass.
- `scripts/safety/clippy.sh`: see the PR.

## Threat Flags

None. T-41-16 is mitigated: the debug check at each front entry, and the bounded-memory tests at 64 MiB (gate), 1 GiB (Docker) and with 8 writers and 16 MiB chunks. The shared compression buffer is a process-wide static with a lock; a poisoned lock is taken as is.

## Known Stubs

None.

## Self-Check: PASSED

- Files exist: `crates/chunk-store/tests/front_bounded_memory.rs`, `crates/chunk-store/tests/front_limits.rs`, `crates/chunk-store/tests/common/mod.rs`, `crates/chunk-store/LONG-TESTS.md`, `41-LIMITS.md`.
- Commits e73d3b0, c463061, 272f116, 4dee0a1 are in the history of `feature/41-10-bounded-memory-test`.
