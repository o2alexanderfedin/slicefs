---
phase: 33-offline-root-and-pin-commands
plan: 02
subsystem: cli
tags: [roots, registry, offline-commit, flock, write-log, clap, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-01: RootLock, read_registry, print_refs, validate_name, RefId::parse"
provides:
  - "slicefs root create <store> [--name N] [--json]: a branch at a new empty-tree commit, UUIDv7 ID printed"
  - "roots.rs: Now, View, Offline (open_offline, finish, abort), with_offline_store (the one changing-command driver), run_create"
  - "mount::check_head and mount::node_of as pub(crate)"
affects: [33-05, 33-06, 33-08, 33-09, 33-10]

actuals:
  tokens: 9000
  tasks: 2
  commits: 2

plan_head_before: d65d9c0f948287145d8dac71f30811bb90679245
plan_head_after: f2b6db00562d432ec1f042f85b3ed75fd642ce39

tech-stack:
  added: []
  patterns:
    - "One driver for every changing command: store lock, scan, decide (a refusal writes nothing), NoWal open, act, commit only with an empty write log"
    - "An offline commit leaves two segments: the root segment and a segment that holds only the Cut record of the next log"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs

key-decisions:
  - "The unread fields of Offline and View carry a lint allow with a reason, because the plan fixes the struct and later plans read them"
  - "Spike A1 passed; the plan's expected segment count (exactly 1) was wrong and is replaced by a stronger check (see Deviations)"

requirements-completed: []

status: complete
---

# Phase 33 Plan 02: root create and the offline driver Summary

`slicefs root create` makes a durable empty branch through the real binary: clap, `with_offline_store` (offline store lock, scan, decide, writable open with a `NoWal` log), an empty-tree commit on a scratch store, a synced `put_ref`, and a commit only when the scanned write log is empty.

## Spike result (research assumption A1): PASSED

An offline `commit()` after `attach_refs` with a `NoWal` log works. After `root create` on a store with an empty log (run twice in the test):

- the owner, head commit and head tree root are the same as before;
- the older segments are deleted (the commit really ran);
- the scan shows an empty log and both refs;
- `mount::start` returns Ok on the store and `stop()` runs.

No stop rule fired: the commit did not fail, the owner and head did not change, the mount did not refuse the store, and the replay of a pending log lost no record.

## What was built

- **`roots.rs`:** `Now` (clock read once per command), `Offline` with `open_offline` (the steps of `mount::load_store_with` after its locks, with `WalConfig::NoWal`, the directory sync, no `mount.lock`, no write hash change), `Offline::finish` (commit only when the log is empty, then `shutdown_wal`, then close the chunk store) and `abort`, `View`, `with_offline_store`, `run_create`.
- **Lock message:** a held store fails with "{store} is in use: ... changes on a mounted store come in a later release."
- **`root create`:** validates `--name` with `validate_name` in `decide` (a refusal writes nothing), builds the empty commit on a scratch `DictMetadataStore` that shares the open chunk store (owner NIL, no parent), then `put_ref` of a `RefKind::Branch` with a UUIDv7 ID. Prints the hyphenated ID, or `{"id", "target"}` with `--json`.
- **`cli.rs`:** `RootCmd::Create { store, --name }` with `allow_hyphen_values`, so `--name -x` reaches the name check; parse test `test_root_create_parse`.
- **`mount.rs`:** `check_head` and `node_of` are `pub(crate)`. Nothing else changed.

## Tests

- `root_commands_tests`: 10 passed (5 of 33-01, plus `create_prints_a_v7_id_and_list_shows_the_branch`, `an_offline_commit_keeps_the_owner_and_the_store_mounts`, `a_pending_write_log_is_kept_and_replays`, `mutating_commands_are_refused_while_the_store_is_in_use`, `bad_names_are_refused_and_write_nothing`).
- `--lib cli`: 30 passed. `cargo check --workspace --all-targets`: no errors.
- Mutation check by hand: with the commit forced on a non-empty log, `a_pending_write_log_is_kept_and_replays` fails ("segment-000001.seg was deleted by an offline command"). The mutation was reverted.
- `scripts/safety/clippy.sh` (pinned toolchain, `-D warnings`): clean. The unsafe count gate: ok.
- `cargo test --workspace` (host): 1998 passed, 0 failed, 16 ignored.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2107 passed, 0 failed, 16 ignored.
- Task 1 grep gates: `pub(crate) fn check_head` 1, `fn with_offline_store` 1, `WalConfig::NoWal` in code 1, `load_store` in `roots.rs` code 0, test name 1.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug in the plan's test] The offline commit leaves 2 segments, not 1**
- **Found during:** Task 2, spike test.
- **Plan text:** "after `root create` on a store with an empty log, `segments/` holds exactly 1 segment file".
- **Listing seen:** `segment-000003.seg` (293 bytes) and `segment-000004.seg` (49 bytes). Seed made 1; the command's `NoWal` log made 2 (the `RefPut`); the commit made a root segment (3) and a new log segment (4), two ids on, as the `cut` / `install_root` design says ("the id between is kept for the root segment"). A commit through a mount leaves the same shape.
- **Fix:** the test now asserts what the count was meant to prove, and more: exactly 2 segments, none of the segments from before the command still exists (so the commit ran), the first holds one `RootUpdate`, the second holds only a `Cut` record, the scan shows the same owner and head and an empty log, and a second `root create` ends with 2 segments again (no build-up). The test is stronger than the plan text, not weaker. This is not a spike failure: owner, head and mount all passed.
- **For plans 33-05, 33-06 and 33-09:** expect a root segment plus one Cut-only segment after an offline commit, not a single segment.
- **Files modified:** crates/slicefs-cli/tests/root_commands_tests.rs
- **Commit:** f2b6db0

**2. [Rule 3 - Blocking] Crash fixture must go through the handlers**
- **Found during:** Task 2, `a_pending_write_log_is_kept_and_replays`.
- **Issue:** `fs.test_create` / `test_write` / `test_release` do not log requests, so the "crash" left no write log (the scan showed 0 records). The plan names `registry_gc_tests.rs` helpers, which use `test_*`.
- **Fix:** the test creates and writes `pending.txt` with `handlers::handle_create`, `handle_write`, `handle_release` (as `write_log_replay_tests.rs` does) and asserts that the crash left a non-empty log before the command runs.
- **Files modified:** crates/slicefs-cli/tests/root_commands_tests.rs

### Plan interpretation

- Unread fields (`Offline.owner`, `Offline.head`, `View.registry`, `View.owner`, `View.log_is_empty`) carry `#[allow(dead_code, reason = ...)]`, because the plan fixes these structs and later plans read them; `scripts/safety/clippy.sh` runs with `-D warnings`.
- Two instructions named different commit trailers (the task asked for `Claude Opus 5.5`, the harness reminder for `Claude Sonnet 5.5`). The task's trailer was used, as in the 33-01 commits: one trailer only.
- Requirements are not marked complete in REQUIREMENTS.md (the plan has no instruction to). ROOT-01 is delivered by this plan; REG-04 names rules are in, selectors come in 33-04.

## Known Stubs

None.

## Threat Flags

None. T-33-01 (commit deletes a pending write log) and T-33-02 (a command writes while a mount runs) are mitigated and tested as planned.

## Commits

- 3716e92 feat(33-02): slicefs root create through the one offline driver (Task 1: tracer, `roots.rs`, `cli.rs`, `mount.rs`, the create test)
- f2b6db0 test(33-02): offline root rules end to end - commit keeps owner and mounts, pending log kept, held store refuses, bad names write nothing (Task 2: the four offline-rule tests)

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/roots.rs (`fn with_offline_store`, `fn run_create`)
- FOUND: crates/slicefs-cli/tests/root_commands_tests.rs (10 tests)
- FOUND commits: 3716e92, f2b6db0
