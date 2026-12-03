---
phase: 31-registry-commits-and-format-9
plan: 04
subsystem: metadata
tags: [registry, wal, durability, no-wal, owner-ref, crash-tests, rust]

requires:
  - phase: 31-03
    provides: RefPut / RefDel records, strict replay, scan_store registry
provides:
  - WalStrategy::log_durable (append, write out, flush and sync), WalEntry::RefPut / RefDel
  - PerOpWal::without_ops; --wal no-wal writes roots and ref records, drops Op records
  - DictMetadataStore::put_ref, del_ref, registry, registry_epoch
  - Owner ref target moves to the new commit inside the RootUpdate checkpoint of each changing commit
  - CommitFault::AfterCommitObject and a six-point fault matrix with the registry
affects: [31-05, 31-08 GC skip uses registry_epoch, Phase 33 ref CLI]

actuals:
  tokens: 10000
  tasks: 2
  commits: 2

plan_head_before: 41f40a670b89b52c2cc90a9308ce48a5bbf0d68b
plan_head_after: 2b44a414ea28d2557a11f95cfeafde5cd13910e1

tech-stack:
  added: []
  patterns:
    - "A registry change takes commit_lock, logs with log_durable, then applies in memory; a failed write marks the log failed and changes nothing"
    - "finish_inner builds the registry copy for the seed under commit_lock and the live registry becomes that copy after the root is logged"

key-files:
  created: []
  modified:
    - crates/metadata/src/wal/mod.rs
    - crates/metadata/src/wal/per_op.rs
    - crates/metadata/src/wal/no_wal.rs
    - crates/metadata/src/wal/flush_on_fsync.rs
    - crates/metadata/src/wal/periodic.rs
    - crates/metadata/src/store.rs
    - crates/metadata/tests/wal_tests.rs
    - crates/metadata/tests/segment_registry_tests.rs
    - crates/metadata/tests/commit_crash_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/mount.rs
    - docs/user/limits.md

key-decisions:
  - "A failed log_durable in put_ref / del_ref calls note_wal_failure: the tail may be unreadable, so later fsync and ref changes fail until the next commit"
  - "RefEntry::validate runs in put_ref before anything is logged, so an entry the checkpoint cannot hold is refused"
  - "An unchanged-tree commit leaves the owner ref target as it is"

requirements-completed: [REG-02]

coverage:
  - id: D1
    description: "put_ref and del_ref return only after their record is written and synced, under per-op, flush-on-fsync, periodic and no-wal"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/wal_tests.rs#log_durable_reaches_the_file_under_every_config"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#put_ref_is_on_disk_when_it_returns"
        status: pass
      - kind: unit
        ref: "crates/metadata/src/wal/per_op.rs#log_durable_syncs_a_ref_put"
        status: pass
    human_judgment: false
  - id: D2
    description: "no-wal drops Op records and still writes roots and ref records; help text and limits page say so"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/src/wal/per_op.rs#without_ops_drops_ops_and_keeps_ref_records_and_roots"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_commit_under_no_wal_is_found_by_a_scan"
        status: pass
    human_judgment: false
  - id: D3
    description: "A registry change waits for a running commit; it is refused after a failed log write and changes nothing"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_ref_change_waits_for_a_running_commit"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_failed_write_log_refuses_ref_changes"
        status: pass
    human_judgment: false
  - id: D4
    description: "The owner ref follows the head; at every CommitFault point head, registry and owner ref read back together"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#the_owner_ref_follows_the_head"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_commit_stopped_at_any_point_keeps_head_and_registry_together"
        status: pass
      - kind: integration
        ref: "crates/metadata/tests/commit_crash_tests.rs"
        status: pass
    human_judgment: false
  - id: D5
    description: "registry_epoch grows by 1 on every put_ref and del_ref"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#registry_epoch_grows_on_every_change"
        status: pass
    human_judgment: false

duration: ~40min
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 04: Live registry changes and crash atomicity Summary

**put_ref and del_ref are synced to disk before they return under all four `--wal` strategies, no-wal now keeps roots and ref records, and the owner ref moves to the new commit inside the same RootUpdate checkpoint as the head, so head and registry read back together at every commit fault point.**

## Accomplishments

- `WalStrategy::log_durable` (default body, no overrides): `append`, `write_out` of that record, then `flush_and_sync`; the first error is returned. `WalEntry::RefPut(Vec<u8>)` and `RefDel(RefId)` map to the segment records.
- `PerOpWal::without_ops`: `append` of an Op record queues nothing, everything else is as PerOp. `create_wal(NoWal)` returns it, so a no-wal store writes cuts, root segments and ref records. The `NoWal` unit struct stays for in-memory tests. Help text, `docs/user/limits.md` and the module docs state the rule.
- `load_store_with` syncs the `segments/` directory once after `create_wal`.
- `put_ref`, `del_ref`, `registry`, `registry_epoch` in `store.rs`. The change takes `commit_lock`, refuses while the log is failed, logs with `log_durable`, then applies and bumps the epoch.
- `finish_inner` copies the registry under `commit_lock`, upserts the owner ref (target = commit key; a new owner entry is a Branch with `created_at` = commit time), writes that copy in the seed, and makes it the live registry after the root is logged.
- `CommitFault::AfterCommitObject = 6`, in the crash matrix (six points, random schedule over seven choices).

## Task Commits

1. **Task 1: log_durable and a no-wal strategy that keeps roots and ref records** - `620fa6c`
2. **Task 2: put_ref / del_ref under commit_lock, owner ref follows the head, crash atomicity** - `2b44a41`

## Deviations from Plan

### Auto-fixed Issues

None needed for the code paths. Notes:

**1. [Scope note] No existing no-wal test needed a fix**
- Step 5 of Task 1 expected `mount_lifecycle_tests.rs` and `fsync_tests.rs` to break on the new segment file. Both passed unchanged (43 and 7 tests), so they were not edited. `record_len` in `buffered.rs` already measures any non-Op entry through `wal_entry_to_segment`, so it was not edited either.

**2. [Scope note] Sync unit tests live in each strategy's module**
- The plan placed the `disk_syncs()` assertions in the `wal/mod.rs` tests module. `disk_syncs` is reachable only through each strategy's private writer field, so those tests are in `per_op.rs`, `flush_on_fsync.rs` and `periodic.rs`; `mod.rs` holds the failing-append test and `wal_tests.rs` covers all four configs through `create_wal`.

**3. [Scope note] Acceptance grep `log_durable(` count**
- The plan wanted at least 2 matches in `store.rs`; put_ref and del_ref share one helper, `log_registry_change`, so there is 1. Both calls go through it.

**4. [Process] RED not recorded separately**
- Both tasks are `tdd="true"`. The code and tests were written in one pass and committed together (dispatch: commit only when tests pass), so RED was not observed. The plan is `type: execute`.

**5. [Process] Stray `run.sh` call**
- A call of `run.sh` with no argument started the `all` mode by mistake. The container was stopped with `docker stop` after a few seconds. No effect on the tree.

**Total deviations:** 0 code fixes, 5 notes. No scope change.

## Issues Encountered

- None. Gate: `scripts/docker-linux-test/run.sh test` exit 0, 99 test binaries, 2068 passed, 0 failed. The by-hand `run.sh crash kill` was not run (the plan lists it as manual).

## Known Stubs

None.

## Threat Flags

None. T-31-12 (log_durable syncs and returns errors, per-strategy tests), T-31-13 (commit_lock, blocking test), T-31-14 (refuse while `wal_fail_seq != wal_fail_cleared`, test with a failing strategy) and T-31-15 (owner target in the same checkpoint, six-point matrix) are mitigated as planned.

## Next Phase Readiness

- Plan 31-08 can read `registry_epoch()` for the GC "unchanged" skip.
- `commit_root` (snapshot switch) still writes the registry unchanged and does not move the owner ref; plan 31-10 removes snapshot switching.

## Self-Check: PASSED

- Files found: all 12 modified files present; SUMMARY written
- Commits found: `620fa6c`, `2b44a41` (ancestors of HEAD)
