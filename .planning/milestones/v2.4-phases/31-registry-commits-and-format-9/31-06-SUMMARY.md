---
phase: 31-registry-commits-and-format-9
plan: 06
subsystem: cli
tags: [snapshots, cli, removal, mount, stats, rust]

requires:
  - phase: 31-05
    provides: store format 9, seed makes a registry with one default branch
provides:
  - The CLI without `slicefs snapshot`, `mount --snapshot` and `mount --auto-snapshot` (clap rejects them as unknown; no alias)
  - No slicefs-cli code path that makes or mounts a snapshot
  - stats output and JSON without a snapshot section
affects: [31-07, 31-08, 31-09, 31-10]

actuals:
  tokens: 15000
  tasks: 1
  commits: 1

plan_head_before: 46b81aa7522695874e06c8194efda36b7e785199
plan_head_after: dd1dfcf066be5a1fead3d3e4edcaf9bb9ff696d7

tech-stack:
  added: []
  patterns:
    - "A removed command is deleted with no alias; a CLI unit test asserts that clap rejects it"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/lib.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/fuse_callbacks.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/stats.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/e2e_filesystem_tests.rs
    - crates/slicefs-cli/tests/integration_tests.rs
    - crates/slicefs-cli/tests/coverage_boost_tests.rs
    - crates/slicefs-cli/tests/gc_sweep_tests.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
  deleted:
    - crates/slicefs-cli/src/snapshot.rs
    - crates/slicefs-cli/tests/snapshot_switch_gc_tests.rs

key-decisions:
  - "The stats `snapshot_count` field is removed too, not only the `snapshots` list and the text section: a count of a thing the CLI cannot make has no use; refs in stats are Phase 36"
  - "gc.rs, scrub.rs, rehash.rs and the filesystem GC mark still read snapshot roots from the loader and the metadata store; they are plan 31-08 and 31-09 work and plan 31-10 deletes the metadata side, so they stay as they are"

requirements-completed: [REG-05]

coverage:
  - id: D1
    description: "The snapshot command group, mount --snapshot and mount --auto-snapshot are gone and rejected by the CLI parser"
    requirement: REG-05
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/cli.rs#test_snapshot_command_and_mount_flags_are_rejected"
        status: pass
    human_judgment: false
  - id: D2
    description: "No slicefs-cli code or test calls create_snapshot or the removed snapshot module; the workspace compiles with all targets"
    requirement: REG-05
    verification:
      - kind: other
        ref: "cargo check --workspace --all-targets; grep -rnE 'create_snapshot|slicefs_cli::snapshot|run_snapshot_' crates/slicefs-cli --include='*.rs' gives 0 lines"
        status: pass
    human_judgment: false
  - id: D3
    description: "stats text and JSON have no snapshot section or snapshot_count"
    requirement: REG-05
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/stats.rs#test_store_stats_serializes_to_json"
        status: pass
    human_judgment: false

duration: ~45m
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 06: Remove the snapshot commands and mount flags Summary

**`slicefs snapshot ...`, `mount --snapshot` and `mount --auto-snapshot` are deleted with no alias; the CLI, mount, file system and stats code no longer make, mount or report a snapshot.**

## Accomplishments

- `cli.rs`: removed the `Snapshot` subcommand, `SnapshotAction`, the two mount flags and their tests; added one test that `snapshot list`, `--snapshot 3` and `--auto-snapshot` fail to parse. `main.rs` lost its arms and `lib.rs` the `snapshot` module; `snapshot.rs` is deleted.
- `mount.rs`: `StartArgs.snapshot_ref` and `auto_snapshot`, the second load from a snapshot root with the read-only option, the matching `run_mount` arguments and the read-only refusal of `--auto-snapshot` are gone. `writable` is now `access.is_read_write()`. `filesystem.rs`: the `auto_snapshot` field, its setter, the destroy step and their tests are gone; `fuse_callbacks.rs` debug prints and the `content.rs` comment follow.
- `header.rs`: `msg_ro_auto_snapshot` (M12) is deleted; M13 to M15 name "gc, seed or rehash" only.
- `stats.rs`: the `snapshots` list, `snapshot_count`, `SnapshotStats`, `build_snapshot_stats`, the text and JSON lines and their tests are gone.
- Tests: deleted `snapshot_switch_gc_tests.rs` and the snapshot cases of `e2e_filesystem_tests.rs`, `integration_tests.rs`, `coverage_boost_tests.rs` and `scrub_report_tests.rs` (`shared_chunk_damage_lists_the_paths_of_each_snapshot`). `rehash_tests.rs` uses `seeded_store` (the same seed, no snapshot, one file written by a mount), `rich_store` and the mixed-hash test make no snapshot, and `Recorded` holds only the tree dumps. `store_header_tests.rs` drops the snapshot commands and the auto-snapshot half of the read-only refusal test (now `ro_compat_mount_refuses_hash`). `gc_sweep_tests.rs` keeps the sweep checks of the current root (`gc_frees_deleted_files_and_keeps_live_data`).

## Task Commits

1. **Task 1: Delete the snapshot commands, mount flags and CLI-side snapshot makers; adjust CLI tests** - `dd1dfcf`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Dead helper after the test removal**
- **Found during:** Task 1 (`cargo check --all-targets`)
- **Issue:** `fresh_fs_with_wal` in `integration_tests.rs` was only used by the deleted snapshot tests, so it warned as dead code.
- **Fix:** deleted the helper. The rehash progress test now expects the single line `rewrite: root 1 of 1` (it expected two roots when a snapshot existed).
- **Files modified:** crates/slicefs-cli/tests/integration_tests.rs, crates/slicefs-cli/tests/rehash_tests.rs
- **Commit:** dd1dfcf

### Notes

- `snapshot_count` is removed from stats as well (see key-decisions); the plan named the list, the struct and the lines.
- Not in the plan list: nothing; all edited files are in the plan's `files_modified`.
- The plan has one task and `type: execute`; no TDD cycle.

**Total deviations:** 1 blocking (a dead helper). No scope change.

## Issues Encountered

- None open. Gate: `scripts/docker-linux-test/run.sh test` exit 0, 98 test binaries, 2043 passed, 0 failed. On the host: `cargo check --workspace --all-targets` is clean, `cargo test -p slicefs-cli --lib` (421 passed) and the seven listed test binaries pass. The scripts and docs still use the removed commands until plan 31-07, so `run.sh verify` is not run here.

## Known Stubs

None.

## Threat Flags

None. T-31-20 is mitigated: no slicefs-cli snapshot maker is left (grep gate: 0 lines for `create_snapshot`, `slicefs_cli::snapshot`, `run_snapshot_`), so plan 31-08 can switch the collectors to the registry. T-31-SC is accepted: no package added.

## Next Phase Readiness

- Plan 31-07 can remove the scripts, CI step and docs that call the removed commands.
- Plan 31-08 and 31-09: `gc.rs`, `scrub.rs` and `rehash.rs` still read snapshot roots from the segment loader (the list is now always empty for a new store); `filesystem.rs` still marks `meta.snapshot_roots()`. The tag version of the deleted GC scenario goes into `registry_gc_tests.rs` (31-08); the tag rehash assertions come back in 31-09.

## Self-Check: PASSED

- Files: `snapshot.rs` and `snapshot_switch_gc_tests.rs` are gone; all other edited files exist
- Commits: `dd1dfcf` is an ancestor of HEAD
