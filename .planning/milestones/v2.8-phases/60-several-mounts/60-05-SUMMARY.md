---
phase: 60-several-mounts
plan: 05
subsystem: store process / collector / gc
tags: [several-mounts, MULTI-02, GC guard, D4b, B1]
status: complete
requires:
  - phase: 60-04
    provides: registry with writable flag, mount points, commit routing
provides:
  - MULTI-02 shown on the manual clock (two tests)
  - ctl::roots_here (one count for both guards), ctl::refuse_more_roots, ctl::live_mount_locks, ctl::ensure_dir
  - collector::run_rounds_checked (run_rounds keeps its signature)
  - the collector check of each root (guard_of) with the host count (StoreHost::root_count)
  - the lock and record of a --read-only mount alone (count_read_only_alone, AloneMark)
  - ctl::NoMoreMounts: a --read-only mount beside the private host of an embedding program runs alone
affects: [60-06, 60-07, 60-08, 61]
actuals:
  tokens: 21000
  tasks: 3
  commits: 4
plan_head_before: 45c686febda2eca4a4cb7817f6fd5b2ff106b478
plan_head_after: 16374fe6
tech-stack:
  added: []
  patterns:
    - "One count of roots on this machine (live per-mount flocks, records while mounted.lock is live) for the timer guard and the request guard; an unreadable ctl/ refuses (fails closed)"
key-files:
  created: []
  modified:
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs/src/gc.rs
    - scripts/docker-linux-test/multi-mount.sh
    - scripts/storage-inventory.sh
    - docs/user/reporting-bugs.facts
    - .planning/phases/60-several-mounts/deferred-items.md
key-decisions:
  - "roots_here returns io::Result; both guards refuse when ctl/ cannot be listed (fail closed); a missing ctl/ is 0"
  - "gc.rs reaches roots_here through ctl::refuse_more_roots (the request check before the first round and inside run_rounds_checked before each round); the grep of the plan for roots_here in gc.rs matches the comment at that call"
  - "Each entry of the registry keeps its mount ID, so StoreHost::root_count counts a root once (its entry, not also its own lock file)"
  - "A --read-only mount alone makes ctl/ with mode 0700 and checks its owner (ctl::ensure_dir), with no prepare: it takes no server.lock or mounted.lock and cleans nothing"
requirements-completed: [MULTI-02]
duration: 75min
completed: 2026-12-21
---

# Phase 60 Plan 05: MULTI-02 proof and the interim GC guard Summary

A commit of root A that is held after its cut does not stop root B: a create, 1 MiB of writes, an fsync and a commit of B all end meanwhile, on the manual clock. While more than one root of a store is mounted on this machine, no GC runs: the collector thread of each root skips its round with one line, and `slicefs gc` is refused, also when a record is missing and when the roots are read-only mounts alone.

## Guard texts (at 16374fe6)

| Text | Where |
|---|---|
| `more than one root is mounted; GC waits until one root is left (#92)` (`MORE_ROOTS_SKIP`; the collector says `gc: this round is skipped: <text>` once for each stop) | crates/slicefs/src/store_host.rs:183 |
| `{} has more than one root mounted on this machine; slicefs gc waits until one root is left (#92)` (`slicefs gc`, PD-20) | crates/slicefs/src/ctl.rs:1345 |
| `the mounts of {} on this machine cannot be counted ({e}); slicefs gc waits until they can (#92)` (fail closed) | crates/slicefs/src/ctl.rs:1354 |
| `note: this read-only mount is not counted by the GC guard of this machine: {e}` (PD-19c) | crates/slicefs/src/mount.rs:2087 |

Code points: `ctl::roots_here` ctl.rs:1279; `ctl::refuse_more_roots` called at gc.rs:180 (before the first round) and gc.rs:206 (`run_rounds_checked`, before each round); `collector::run_rounds_checked` collector.rs:209; `guard_of` mount.rs:1030.

## PD-21: what is shared below the gate

MULTI-02 is about the gate, the head lock and the commit lock, and each root has its own. Below the gate, `SharedDir.packs` (one pack write at a time per process and store folder), the `WINDOW` buffer of chunk-store and `BIG_OUT` of the engine codecs are process-wide short locks. A write of B can wait for one pack write of A; it never waits for the whole commit of A. The tests park A outside a pack write (after its cut, and before its gate), so they show the per-root locks, not these short ones.

## Tests

- store_host.rs (manual clock): `commit_of_a_does_not_stop_b`, `the_gate_of_a_is_not_the_gate_of_b` (MULTI-02); `gc_is_refused_while_two_roots_are_mounted` (also with one record removed), `gc_is_refused_beside_two_read_only_mounts_alone`; `no_gc_with_two_roots` (each root says the skip once over two rounds; no round; after the end of b the round of a runs); `a_tag_root_beside_a_writable_root_stops_gc` (D4(b)); `read_only_first_then_writable` (B1: prepare keeps the lock, the collector skips, `gc_report` is refused, the round runs after the end of the read-only mount); `a_read_only_mount_alone_with_no_ctl_gets_a_note`; `a_join_of_a_private_host_gives_no_more_mounts`.
- ctl.rs: `roots_here_counts_live_locks_and_live_records` (no files 0; two live locks 2; a free lock not counted; two records with mounted.lock free 0; one live lock and two records with mounted.lock live 2; one record and the record of a killed read-only mount whose lock is free 1).
- collector.rs: `a_failed_check_stops_the_rounds_before_the_next_one` (and `run_rounds` as before).

## run.sh multi-mount (Linux FUSE, Docker), on the tree of f456ff3a

```
  gc-refused-two-roots: ok
  gc-runs-one-root: ok
  ro-alone-lock-kept: ok
  ctl: mount-7000….json mount-7000….lock mount-864d….json mount-864d….lock mounted.lock server.lock
  gc-refused-ro-then-writable: ok
  b-after-ro-unmount: ok / b-after-ro-exit: ok / b-after-ro-status: ok
  ro-alone-unmount: ok / ro-alone-exit: ok / ro-alone-status: ok
  gc-refused-two-read-only: ok
  ro-1-unmount: ok … ro-2-status: ok
  gc-runs-no-mount: ok
  (all steps of 60-02, 60-03 and 60-04 ok)
RESULT multi-mount: PASS
```

## Checks run

- `cargo test -p slicefs --lib`: 638 passed (whole lib, before the fix commit); `store_host:: ctl::` 52 passed after it.
- `cargo test -p slicefs-cli --test gc_cli_tests --test gc_clock_tests --test collector_tests --test collector_wiring_tests --test collector_service_tests --test ctl_spool_tests`: all passed.
- `cargo +1.100.0 clippy --locked --workspace --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- Both inventory gates: exit 0 (new rule: `count_read_only_alone` mount point). Unsafe count: ok. Both facts checks: ok (R12 moved).
- `run.sh multi-mount`: PASS.
- On the final tree (16374fe6): `cargo test -p slicefs-cli` (every test file, host): exit 0; `run.sh cli-test fuse_mount_tests`: 5 passed; `run.sh cli-test sigterm_mount_tests`: 1 passed (both drive `run_mount`, whose single-mount path changed in this phase); `run.sh smoke`: exit 0 (mt-linux, dedup-probe, roots-smoke, multi-mount PASS, tag-cache, raw-names, tar-view, fixture-v11, quick-start).
- Facts: R12 moved again with the fix commit (1724 -> 1729), fixed in the docs commit of this plan.
- `SCHEMA: u32 = 1` and `FORMAT_NUMBER: u32 = 11` unchanged.

## Deviations from Plan

**1. [Rule 2] `roots_here` returns `io::Result<usize>`, not `usize`.** A `ctl/` that cannot be listed makes both guards refuse (fail closed); a missing `ctl/` is 0.

**2. [Rule 1, found in the review of the 60-03 change] A `--read-only` mount beside a program that embeds SliceFS was refused** (`this mount of <store> does not add mounts`): the private host of `start()` holds `server.lock`, so the role choice gave JOIN. `ctl::join` now gives the typed `NoMoreMounts` for that answer, and `run_mount` runs a `--read-only` mount alone then, as before Phase 60. Test `a_join_of_a_private_host_gives_no_more_mounts`. Commit 16374fe6.

**3. [Rule 1] A test loop is bounded.** `the_gate_of_a_is_not_the_gate_of_b` first waited for the gate queue on a detached thread with no end; it now polls on the test thread and fails when the advance ended (its settle cap). Commit 16374fe6.

**4. `live_mount_locks` moved from the commit of Task 2 to Task 3** (its only caller is the host count of Task 3; clippy refused dead code).

## Known Stubs

None.

## Threat Flags

None new: T-60-14, T-60-16 and T-60-26 are mitigated as the plan says; T-60-15 (a collector on another machine) stays accepted, for plan 60-08 to document.

## Self-Check: PASSED

- cc70e332, 5da63c2b, f456ff3a, 16374fe6: FOUND
- `fn commit_of_a_does_not_stop_b` and `more than one root is mounted` in crates/slicefs/src/store_host.rs: FOUND
