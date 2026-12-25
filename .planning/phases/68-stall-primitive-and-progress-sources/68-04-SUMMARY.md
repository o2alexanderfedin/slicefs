---
phase: 68-stall-primitive-and-progress-sources
plan: 04
subsystem: slicefs
tags: [stop-flag, signal-stop, destroy, STALL-04]
requires:
  - phase: 68-01
    provides: StopFlag, ChunkStore::stop_flag, App::stop_flag
provides:
  - SliceFsFilesystem::stop_flag
  - signal_stop sets the process stop flag first
  - FUSE destroy sets the own stop flag at its entry
affects: [phase 69, 70, 71, 72]
tech-stack:
  added: []
  patterns: ["process flag set on the signal-stop thread, not in the C handler", "own flag set at destroy entry, before the drains"]
key-files:
  created: []
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/fuse_callbacks.rs
decisions:
  - "signal_stop takes the flag as a parameter after `own`; the store-process on_stop passes started.fs.stop_flag(). The client-side on_stop (a joined mount) and the tar view destroy are not changed."
status: complete
actuals:
  tasks: 2
  commits: 2
plan_head_before: 188052e5d957a0d235845fe14c931664df539d42
plan_head_after: bdc616e9941d807d628fb7072d8e0fba62856f02
commits: 2
completed: 2026-12-24
---

# Phase 68 Plan 04: Stop flag set sites Summary

The first stop signal of a store process now sets the process stop flag of every mount of that process. The entry of `destroy` sets the own flag of that mount only. No wait reads the flag yet.

## What was done

| Task | Commit | Result |
| ---- | ------ | ------ |
| 1 | `bf16c819` | `SliceFsFilesystem::stop_flag()`; `signal_stop(host, own, stop_flag, ops, clock, times)` calls `stop_flag.stop_process()` first; `run_mount` passes `started.fs.stop_flag()` in `on_stop`. |
| 2 | `bdc616e9` | `destroy` calls `self.fs.stop_flag().stop_own()` right after the ENTRY line, before the pool drain and the park drain. |

## Tests

- `a_busy_joined_mount_is_stopped_after_the_limit` (extended): no flag is set before; `b.fs.stop_flag().stop_own()` sets `b` only; after `signal_stop` all of `a`, `b`, `c` are set. The halt rule (own stop of `b` reaching `a` or `c`) did not trip.
- `a_signal_after_the_first_root_ended_stops_the_others` (extended): the app flag, `a` and `b` are clear before and set after the signal.
- `destroy_sets_the_stop_flag_before_the_drain` (new): RED first (job in the drain saw `(false, false)`), then GREEN `(true, false)`. After `destroy` the file system is shut down and `for_store().is_set()` is false (process part clear).

## Verification

- `cargo test -p storage-engine`, `-p chunk-store --lib` (79), `-p slicefs --lib` (740), `-p slicefs-cli --lib` (87), `-p slicefs-cli --test store_busy_tests` (10): all pass.
- `cargo check --workspace --all-targets`: pass. `scripts/safety/clippy.sh`: result=ok.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0). The new test copies the watchdog wait with its `// real time:` comment.
- `docs-check.py commands target/debug/slicefs`: ok.
- `git diff 1c234c94 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/pool.rs`: empty.
- The Docker Linux phase gate (`scripts/docker-linux-test/run.sh test` and coverage) is for the verifier and was not run here.

## Deviations from Plan

None - plan executed as written.

## Known Stubs

None.

## Threat Flags

None. T-68-09: `destroy` sets the own part only (test shows process part clear; own stop of `b` leaves `a`, `c`). T-68-10: the flag is set in `signal_stop` on the signal-stop thread; the C handler is unchanged.

## Self-Check: PASSED

- Files modified: found. Commits `bf16c819`, `bdc616e9`: in HEAD.
