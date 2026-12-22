---
phase: 61-several-mounts-2
plan: 03
subsystem: store process, collector thread, help, design docs
tags: [several-mounts, MULTI-03, R3, E1, collector, af:plain]
status: complete
requires:
  - phase: 61-01
    provides: the readers check of the collector thread, the Rounds stub and the GC-runs tests
  - phase: 61-02
    provides: the engine proof with the shared writer set
provides:
  - one collector thread per store process (StoreHost::use_collector, CollectorUse)
  - the in-process proof of MULTI-03 on the ManualClock with the real collector
  - the --gc-interval help, commands.md and the collector row of request-handling.md
affects: [61-04, 61-06, 61-12, 61-13]
actuals:
  tokens: 5600
  tasks: 2
  commits: 2
plan_head_before: 9f717d6f9e9d48fb670b04695ca08910b3526e8b
plan_head_after: 070c8519b6050c7526982e3f82814c3b85572f76
tech-stack:
  added: []
  patterns:
    - "A shared thread of the host is held by an RAII use (CollectorUse); the drop of the last use stops it outside all locks"
key-files:
  created: []
  modified:
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/design/request-handling.md
decisions:
  - "R3: the collector slot is a leaf lock of its own in the host, not the registry lock; the first writable root with --gc-interval starts the thread, later ones only count"
  - "A writable root with no host (none today) keeps a thread of its own (RootCollector::Own)"
metrics:
  duration: 12 min (wall time; the code was drafted during the waits of 61-02)
  completed: 2026-12-21
---

# Phase 61 Plan 03: One collector per store process, GC beside writing roots Summary

A store process now runs one collector thread for all its writable roots: the first writable root with `--gc-interval` starts it through the host, later roots only count, and the drop of the last root's `CollectorUse` stops it before that root's renew thread. On the ManualClock with the real collector, a round beside writing roots a and b and a tag root freed 10 packs and copied 1,234,583 bytes, and every file of every root read back with a clean scrub.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | One collector per store process (R3) | c49ef650 | store_host.rs, mount.rs |
| 2 | GC beside two writing roots and a tag root; the --gc-interval help | 070c8519 | store_host.rs, cli.rs, commands.md, request-handling.md |

## What changed

- store_host.rs: `Inner::collector: Mutex<CollectorSlot>` (`users`, `thread`). `StoreHost::use_collector(start)` starts the thread when the slot is empty and counts the root; it returns a `CollectorUse`. The drop of `CollectorUse` lowers the count; the last one takes the thread out of the slot and stops it after the lock is let go.
- mount.rs: `start_in` opens the collector store as before (a refusal leaves no thread), and then asks its host (own or joined) for the collector; a later root drops its unused store. `Started::collector` is a `RootCollector` (`Host(CollectorUse)` or `Own(CollectorThread)` for a writable root with no host). `Started::stop` drops it where the thread was stopped before: before the follower and the renew thread.
- A bare `start()` of a writable root has its private host, so it gets the same slot with one user.

## Lock-order note

The module doc of store_host.rs now says: the collector slot has its own lock, a leaf. No other lock is taken while it is held, and it is never taken while the registry lock is held. The thread starts under the slot lock (a spawn, no wait), and it is never stopped or joined while any lock of the host is held. The order `reg -> thread` of IN-04 is unchanged.

## Tests

| Test | Result |
|---|---|
| `one_collector_per_store_process` | pass: three writable roots, one round per interval (1, then 2), no busy note |
| `the_collector_runs_on_when_the_first_root_ends` | pass: one round per interval after the end of the first root |
| `the_collector_stops_with_the_last_writable_root` | pass: with a tag root left, no round after the end of a; the stop returned |
| `a_bare_start_keeps_its_own_collector` | pass: one round per interval |
| `gc_beside_two_roots_frees_nothing_they_use` | pass: "a round freed 10 packs and copied 1234583 bytes"; files of a, b and the tag root read back; scrub `clean`, 0 bad objects, 0 corrupted roots; no busy note |
| `writes_go_on_while_a_round_runs` | pass: the writes and commits of a and b ended while the first round was parked in the collector |

Control (by hand, not committed): with each root starting its own thread again, `one_collector_per_store_process` fails with 3 rounds in the first interval and `the_collector_runs_on_when_the_first_root_ends` with 2. So the tests see R3.

Other suites: `cargo test -p slicefs --lib -- store_host:: mount:: collector::` pass (29 and 72 tests); `cargo test -p slicefs-cli --test collector_tests --test collector_wiring_tests --test collector_service_tests --test gc_clock_tests` pass (3, 12, 5, 1); `cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings` ok; both inventory gates ok (no new production hit).

## Linux FUSE

`run.sh multi-mount`: `RESULT multi-mount: PASS`. gc beside two roots 7 s (`gc: freed 11 packs, 8458746 bytes; copied 3527 bytes; ... damaged 0; missing 0`), `writes-during-gc`, `files-after-gc`, `scrub-after-gc`, `gc-beside-ro-then-writable` (7 s) and `gc-beside-two-read-only` (0 s): ok.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the --gc-interval help of cli.rs) | yes | ok |
| docs/design/request-handling.md | changed (collector row) | yes | ok |

One af:plain pass (writing-plainly rules) over the help text and the table row; `same-facts` draft to final: ok for both. `docs-check.py commands --write target/debug/slicefs`, then `commands` without `--write`: ok. `pages` on both pages, both facts checks: ok.

## Deviations from Plan

**1. Task 2 uses the collector timer of the store process with the default options of the mount.** The default `CollectOptions` already has grace 0, so the real collector frees inside the test; no options change was needed. The bound is 120 clock steps of 1 s.

**2. The tests of Task 1 and the slot were written in one pass; the RED is the control run above** (3 rounds with one thread per root), not a commit of failing tests.

**3. Requirement MULTI-03 is not marked complete.** It is also the requirement of 61-11 and 61-12 (the named proof test R7, `s3://` stores); 61-12 or 61-13 marks it.

## Known Stubs

None.

## Threat Flags

None. T-61-04 (several collectors of one process contend) and T-61-05 (the last root stops its renew thread first) are mitigated by the slot and its tests.

## Self-Check: PASSED

- Files: the five modified files exist.
- Commits: c49ef650 and 070c8519 are ancestors of HEAD.
