---
phase: 67-evidence-counters-and-red-tests
plan: 05
subsystem: observability
tags: [evid-02, s7, busy-counters, commit-timing, eio-under-load]

requires:
  - phase: 67-01
    provides: BusyCounters, SliceFsFilesystem::busy_counters
  - phase: 67-04
    provides: count sites of all seven busy sources
provides:
  - S7 prints the seven busy counters and one line per commit, with LOG_SYNCS on
  - "[commit-finish] and [commit-head] timing lines (print only with LOG_SYNCS on)"
  - one S7 run on current code (4 x 2048 MiB, flusher on, Docker Linux), logs kept
  - the EVID-02 record appended to .planning/debug/170-eio-under-load.md
affects: [68, 69, 72, COND-01]

actuals:
  tokens: 3500
  tasks: 3
  commits: 3

plan_head_before: 0ccfbb8795d3a4eb008018cfb12f7012ba8da8d6
plan_head_after: 56124ed066f7708aecc65e4e1697c0d2c2307a4d
commits: 3

key-files:
  created:
    - .planning/phases/67-evidence-counters-and-red-tests/runs/s7-warmup.log
    - .planning/phases/67-evidence-counters-and-red-tests/runs/s7-evid02.log
  modified:
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/wal/journal.rs
    - .planning/debug/170-eio-under-load.md

key-decisions:
  - "Two new stderr tags, [commit-finish] and [commit-head], gated on chunk_store::LOG_SYNCS, so offline commands print nothing new"
  - "The run was not changed to force an EIO; no EIO is a valid result"

requirements-completed: [EVID-02]
status: complete
completed: 2026-12-24
---

# Phase 67 Plan 05: EVID-02 S7 run and record Summary

**One S7 run on current code (seed 1795492903707110156, 4 x 2048 MiB, flusher on) saw no EIO and no flusher error. All seven busy counters are 0. The slowest commit (9815.8 ms) spent 9050 ms in `commit_branch` and 456 ms in the journal sync.**

## What was done

1. Harness and metadata prints (commit d052f63d). `s7_budget_baseline` turns `LOG_SYNCS` on, prints the seven `busy_*` keys at the end of the S7 line, and prints one `S7 commit n=.. t=.. gate_wait_ms=.. hold_ms=.. total_ms=..` line per commit (`commit_loop_every` got a `log_each` parameter; `commit_loop` passes `false`). `finish_inner` (store.rs) prints `[commit-finish] presync_ms object_sync_ms content_sync_ms head_ms`. `JournalLog::commit_head` (journal.rs) prints `[commit-head] drain_ms journal_sync_ms|skipped commit_branch_ms`. Both lines print only with `LOG_SYNCS` on (the mount daemon and S7).
2. Runs (commit 326dbd3b). A warm-up (1 thread, 64 MiB) showed every new line. Then the real run on the clean, committed tree: start 2026-12-24T23:02:36Z, end 23:04:41Z, test time 122.42 s, exit 0. Logs: `runs/s7-warmup.log`, `runs/s7-evid02.log` (98 KB).
3. Record (commit 56124ed0). A section `## EVID-02 run on current code (Phase 67, 2026-12-24)` was appended to `.planning/debug/170-eio-under-load.md`. The diff against the phase base `e09bfb4f` adds 79 lines and deletes 0. The front matter is unchanged.

## Findings (from the record)

- No EIO and no flusher error. `flusher_errors=0`, `flusher_busy=0`, `write_busy_retries=0`; no `fails with EIO`, `content store error:`, `[FLUSH] step ... failed` or mismatch line.
- All seven busy counters are 0. `request_deadline`, `gate_deadline` and `parked_queue_space` are 0 by construction in S7; `busy_limit` is not, and is 0 here.
- Per-commit totals: 9815.8, 1758.2, 930.2 and 47.0 ms. The slowest (n=1): gate 25.0 ms, cut 166.9 ms (162 ms relog of 59.6 MB), finish 9623.9 ms. Inside finish: `object_sync_ms=96`, `content_sync_ms=19`, `head_ms=9507` = journal sync 456 ms + `commit_branch` 9050 ms. In all four commits `commit_branch_ms` is the largest part of finish.
- Memory for COND-01: `peak_rss_mib=247`, `vmhwm_mib=247`, `cap_mib=320`, `within_cap=true`.
- Issue #830 (not on this branch): no sign of it in this run (no EIO, no mismatch). The run does not prove it cannot happen.
- Not shown: what `commit_branch` waits for during its 9050 ms. The two new lines time it as one part.

## Verification

- `cargo test -p metadata --lib`: 178 passed. `cargo test -p slicefs --lib`: 728 passed. `the_commit_cut_line_names_the_commit_and_its_parent` passed. `cargo test -p slicefs-cli --test stress_harness --no-run` builds.
- `scripts/safety/clippy.sh`: result ok. `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0).
- `Cargo.lock` unchanged against `e09bfb4f`. No package was added.

## Deviations from Plan

None - plan executed exactly as written.

## Known Stubs

None.

## Threat Flags

None. The two new stderr lines carry times only and print only with `LOG_SYNCS` on (T-67-16, accepted).

## Self-Check: PASSED

- FOUND: d052f63d, 326dbd3b, 56124ed0 (ancestors of HEAD)
- FOUND: runs/s7-warmup.log, runs/s7-evid02.log, 67-05-SUMMARY.md
- `grep -c "^## EVID-02 run on current code"` is 1; the record diff deletes 0 lines.
