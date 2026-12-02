---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 01
subsystem: cli
tags: [mount, write-log, switch-record, refs, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "Registry::resolve selectors, RootLock, check_default, write_switch_segment (rehash)"
provides:
  - "slicefs mount --root <branch> and StartArgs.root: the branch is mounted writable, the default branch without --root"
  - "mount_target.rs: Target, resolve_target, refuse_foreign_log, switch_head"
  - "The switch RootUpdate{owner=target} is written before create_wal, so the write log of the mount belongs to the mounted ref"
  - "A pending write log of another ref is refused before any write"
  - "load_store_with split into lock_for_write, scan_for_mount, open_node_store, open_at_head (same behavior)"
affects: [34-02, 34-03, 34-05, 34-06]

actuals:
  tokens: 21000
  tasks: 2
  commits: 2

plan_head_before: a549a31f360cc0bd1dc73f3492843062ca7302bc
plan_head_after: e5eba7c249f6b4407970e50d6a84ce42d72b7874

tech-stack:
  added: []
  patterns:
    - "A mount start refuses before it writes: lock, scan, check_default, resolve, log guard; only then the hash record, the node store, the switch and the load"
    - "Crash test in one process: flush_wal, then Started::stop with no shutdown (A5)"

key-files:
  created:
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
  modified:
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/lib.rs
    - crates/slicefs-cli/src/header.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/write-log.md
    - docs/design/store-format.md

key-decisions:
  - "The record of --hash (select_hash) moved after the log guard, so a refused mount writes no header either"
  - "--root on a ro_compat store is refused with message M21, not ignored (a read-only mount opens the head only until 34-05)"
  - "A pending log of a head that no ref names (owner NIL) gets its own refusal text; until 34-03 no mount replays it"

requirements-completed: []

status: complete
---

# Phase 34 Plan 01: Mount a branch with the switch record Summary

`slicefs mount --root <branch>` mounts that branch writable through the real start path. The mount writes one `RootUpdate{owner=target}` before it creates its write log, so a crash after the first request scans as owner = the mounted ref with a non-empty log. A pending log of another ref is refused before any write.

## What was built

- **A5, first:** `stop_without_shutdown_leaves_the_write_log` passed at HEAD (commit `a549a31`, no code change). `Started::stop()` with no `shutdown()` leaves the log of a `kill -9`: the scan shows a non-empty log, the same head owner and commit, `mount.lock` gone, and the next start replays the file back. So every crash test of the phase can use `flush_wal` and `stop`.
- **`mount_target.rs` (new):** `Target`, `resolve_target` (branches only; `--root` through `Registry::resolve`, error `cannot mount <sel>: <e>`; no `--root` gives the default branch; a store with no refs gives the head), `refuse_foreign_log`, `switch_head` (own empty-log check; reads the target commit; `write_switch_segment`).
- **`mount.rs`:** `load_store_with` is now the composition of `lock_for_write`, `scan_for_mount`, `check_default`, `open_node_store` and `open_at_head` (no switch, head owner, as before). The read-write arm of `start` runs: `lock_for_write`; `scan_for_mount`; `check_default`; `resolve_target`; `refuse_foreign_log`; `open_node_store` (hash record, `LOG_SYNCS`, node store with the cache cap); `switch_head` and a new scan when it wrote; `open_at_head`; the line `Ref: {id} ({name or -}), branch, writable.` The root lock, the replay, the expiry pass and the threads are unchanged. `StartArgs.root`, `run_mount(.., root)`.
- **`cli.rs`, `main.rs`:** `Cmd::Mount.root` (`--root <REF>`), `test_mount_root_parse`.
- **`header.rs`:** `msg_ro_root` (M21 in `docs/design/store-format.md`).
- **Docs:** `docs/user/roots.md` (new section `Mount a branch: slicefs mount --root <ref>` with the exact messages; the "After a crash" sentence), `docs/user/limits.md`, `docs/design/write-log.md` (the owner of the log), `docs/design/store-format.md` (M21).

## Tests

`tests/mount_roots_tests.rs`, 7 tests, all green: `stop_without_shutdown_leaves_the_write_log` (A5), `mounts_the_named_branch`, `the_log_after_a_switch_belongs_to_the_new_owner`, `a_pending_log_of_another_ref_refuses_the_switch`, `mounts_the_default_branch`, `a_second_mount_of_another_ref_is_refused`, `root_selector_errors_write_nothing`. Unit: `cli::tests::test_mount_root_parse`, `mount::tests::ro_compat_refuses_root`.

RED (recorded): the six tests after A5 and `test_mount_root_parse` did not compile (`StartArgs` has no field `root`; `Cmd::Mount` has no field `root`). `ro_compat_refuses_root` ran RED on its own (`a ro_compat mount must refuse --root`) before `msg_ro_root`.

Mutation checks (each restored; source `shasum` equal after each restore):

| Mutation | Result |
|---|---|
| A5: `shutdown()` before `stop` in `crash` | A5 fails: `the stop with no shutdown must leave the write log` |
| No `write_switch_segment` call | 4 tests fail (`mounts_the_named_branch`, `the_log_after_a_switch_belongs_to_the_new_owner`, `a_pending_log_of_another_ref_refuses_the_switch`, `mounts_the_default_branch`) |
| No `refuse_foreign_log` call | `a_pending_log_of_another_ref_refuses_the_switch` fails: the `switch_head` check still refuses, but its text names the target, not the ref of the log, and has no `--root` hint |
| No `refuse_foreign_log` call and no check in `switch_head` | the same test fails (the switch would remove the log) |
| Head owner instead of the default branch | `mounts_the_default_branch` fails |

Gates: `scripts/safety/clippy.sh` EXIT=0 (`CLIPPY result=ok`, `UNSAFE result=ok`). Quick runs green: `mount_roots_tests` (7), `--lib cli` (36), `--lib mount` (67 + `ro_compat_refuses_root`), `root_commands_tests` (35), `pin_expiry_tests` (28), `commit_object_tests` (7), `store_header_tests` (12), `mount_lifecycle_tests` (43), `write_log_replay_tests` (36). Host `cargo test --workspace` (background, `target/34-01-gate-workspace.log`): EXIT=0, 103 `test result: ok`, 0 FAILED. Clippy log: EXIT=0.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical functionality] `--root` on a ro_compat store**
- **Found during:** the review before the first commit; the read-only arm of `start` would have ignored `--root` and mounted the head with no sign.
- **Fix:** `start` refuses it with `header::msg_ro_root` (text M21). 34-05 may change this when a tag or pin mount of such a store exists.
- **Files modified:** `crates/slicefs-cli/src/header.rs`, `crates/slicefs-cli/src/mount.rs`, `docs/design/store-format.md`, `docs/user/roots.md`
- **Commit:** `feat(34-01)` commit

**2. [Rule 1 - Data safety] `select_hash` after the log guard**
- **Issue:** the plan puts `select_hash` before the scan. With `--hash` it rewrites the `FORMAT` header, so a refused mount would have written a file.
- **Fix:** `open_node_store` (hash record, `LOG_SYNCS`, node store) runs after `refuse_foreign_log`. A refused mount writes nothing, also no header.
- **Files modified:** `crates/slicefs-cli/src/mount.rs`

**3. [Rule 2] Separate refusal text for a log of a head that no ref names (owner NIL)**
- **Issue:** the plan text would print `--root 00000000-0000-...`, which cannot work.
- **Fix:** `refuse_foreign_log` has its own text for owner NIL (see `docs/user/roots.md`). This state needs a crash of a mount of a head that no ref names; no test reaches it (the store does not make it in this plan). No test of its text was added.
- **Files modified:** `crates/slicefs-cli/src/mount_target.rs`, `docs/user/roots.md`

**4. [Test expectation made stronger]** `a_pending_log_of_another_ref_refuses_the_switch` also checks that the refused start made no `roots/<main>.lock` and that the log of `dev` still replays on the next start of `dev` (the plan asked for the listing and `mount.lock` only).

**5. [Docs beyond the file list]** `docs/design/store-format.md` got the row M21 (the file lists every header message).

## Known window (plan check W5, unchanged)

Between this plan and 34-02, a mount with a default branch switches away from a head that no ref names (the WR-02 state), and that head is freed by the next GC. 34-02 closes it. The same state with a pending write log is refused (deviation 3) until 34-03 adds the replay.

`docs/user/roots.md` says this as it is now; 34-02 rewrites that paragraph.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. The new surface is `--root` text, resolved against the registry; the lock path uses the parsed `RefId` only (T-34-04).

## Requirements

MNT-01 and MNT-03 are not marked complete: tags (34-05), the replay onto the owner (34-03) and the rest of the phase are still open.

## Self-Check: PASSED
