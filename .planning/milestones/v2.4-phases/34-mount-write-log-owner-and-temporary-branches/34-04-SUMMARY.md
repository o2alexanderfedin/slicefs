---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 04
subsystem: cli
tags: [mount, read-only, erofs, handlers, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-03: recovery before the switch; the replay runs on a writable file system only"
provides:
  - "EROFS guard in the 12 mutating handlers and in handle_open (write access mode or O_TRUNC), before the clock freeze, note_write and the log record"
  - "read_only_refuses_every_change_with_erofs and read_only_still_reads (unit tests); ro_compat_mount_writes_nothing sends create and mkdir through the handlers"
affects: [34-05, 34-08]

actuals:
  tokens: 4100
  tasks: 2
  commits: 2

plan_head_before: ec407e5e04622cbc970e83c2c08e2e789bfeb3a5
plan_head_after: bd0261cd2d71eab7db79552ebb9e3a266df41b0f

tech-stack:
  added: []
  patterns:
    - "The read-only guard sits in the innermost handler form (`*_at`, `handle_write_admitted`), so the outer forms and the FUSE write job are covered"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/handlers.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/mount.rs
    - docs/design/store-format.md
    - docs/user/roots.md

key-decisions:
  - "The guards are inline (`if fs.is_read_only() { return X::Error(libc::EROFS); }`), not a helper, so each result type keeps its own variant and the plan's grep counts (13 and 13) hold"
  - "release, flush and fsync get no guard: they finish a handle that was opened before, and a read-only file system has no write handle"

requirements-completed: []

status: complete
---

# Phase 34 Plan 04: EROFS guard in the mutating handlers Summary

On a read-only file system, every request that changes the store gets `EROFS` from the handler. Nothing changes and nothing reaches the write log. The check does not depend on the kernel `RO` option.

## What was built

- **`handlers.rs`:** 13 guards. `handle_create_at`, `handle_mkdir_at`, `handle_mknod_at`, `handle_symlink_at`, `handle_write_admitted`, `handle_setxattr`, `handle_removexattr`, `handle_link`, `handle_unlink`, `handle_rmdir`, `handle_rename` and `handle_setattr` return the error variant of their result type with `libc::EROFS`. `handle_open` returns `EROFS` when the access mode (`flags & O_ACCMODE`) is not `O_RDONLY`, or `O_TRUNC` is set. The guard comes before `logged()` and before `fs.note_write()`. Reads, `fallocate` (`ENOSYS`) and the replay are unchanged.
- **`mount.rs` test:** `ro_compat_mount_writes_nothing` now calls `handle_create` and `handle_mkdir` on the started file system and expects `EROFS` from both. The store tree check after `destroy` and `stop` is unchanged.
- **Comments:** the `read_only` field and `test_destroy` in `filesystem.rs` said that the kernel stops writes and that a write fails in the read-only chunk store. They now say that each handler gives `EROFS`.

## Tests

- `handlers::tests::read_only_refuses_every_change_with_erofs`: a file `f` with 10 bytes and an open write handle, a directory `d`, a symlink `s` and an xattr, then `set_read_only(true)`. 16 requests get `EROFS` (create, mkdir, mknod, symlink, link, unlink, rmdir, rename, setattr by size, setattr by mode, setxattr, removexattr, write, open `O_WRONLY`, `O_RDWR`, `O_RDONLY|O_TRUNC`). Then `g e n t h r` give `ENOENT`, `f d s` exist, `f` reads back its 10 bytes and the xattr is unchanged.
- `handlers::tests::read_only_still_reads`: lookup, getattr, open `O_RDONLY`, read, readdir and getxattr work.
- `mount::tests::ro_compat` (4 tests) pass.

### RED (recorded)

At the unchanged code, the refusal test failed at `create` (a create on a read-only file system succeeded). `read_only_still_reads` passed at once, as expected: reads were never guarded. It is the control for the guard, not a test of new code.

### Mutations (each restored; the file equals the saved copy after each)

| Mutation | Result |
|---|---|
| Guard of `handle_mkdir_at` removed | `read_only_refuses_every_change_with_erofs` fails |
| `O_TRUNC` part of the open guard removed | the same test fails at `open O_RDONLY\|O_TRUNC` |
| Guard of `handle_create_at` removed | `ro_compat_mount_writes_nothing` fails at `create on a ro_compat mount gives EROFS` |

## Gates

Run once on the final code tree, before the two commits:

- `scripts/safety/clippy.sh`: `target/34-04-gate-clippy.log`, EXIT=0.
- `cargo test --workspace` (host): `target/34-04-gate-workspace.log`, EXIT=0, 104 `test result: ok`, 0 `FAILED`.
- No Docker run (the plan has none; the Linux job of the PR runs the FUSE tests that write through the kernel on writable mounts, and the guard must not change them).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Docs] Two comments in `filesystem.rs` were false after the guard.** The `read_only` field doc and the `test_destroy` comment said that the kernel stops the writes and that a write fails in the read-only chunk store. Both now name the handler guard. Commit `962fbf2`.

**2. [Test expectation made stronger]** The plan lists 15 requests for the refusal test. The test also checks `setattr` by mode (not only by size), the `f` bytes and the xattr value after all refusals, and that release of the earlier write handle still works on a read-only file system.

**3. Commits before the gate.** The user's rule is to commit only when the gates pass. The gate ran on the tree with both tasks and the docs, then the two commits were made. No code changed between the gate and the commits.

**4. Requirements.** The plan frontmatter lists MNT-01. It is not marked complete: 34-05 (tag and pin mounts) and 34-08 list it too, and a tag mount does not exist yet.

## Doc changes

- `docs/design/store-format.md`, read-only mode: the paragraph "The daemon has no EROFS check for each request. ... A metadata change would stay in RAM and is not committed." is replaced by a paragraph that names the guarded requests, the `open` rule, the order (before any change or log record), reads, and the `fallocate` `ENOSYS` reply.
- `docs/user/roots.md`, after the read-only mount paragraph: "A change in a read-only mount fails with `EROFS` (read-only file system)."

## Notes

- **Memory:** no change; the guard is one flag test.
- **Store format:** no change, no migration.
- **Not guarded on purpose:** `release`, `flush`, `fsync`, `fsyncdir`, `statfs`, `getlk`, `fallocate`.
- **Trailer:** both commits carry `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (owner rule), checked with `git log -1 --format=%B`.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. T-34-11 (a change on a read-only mount that reaches the daemon) is mitigated and tested.

## Self-Check: PASSED

The five changed files exist, the commits `962fbf2` and `bd0261c` are ancestors of HEAD, each carries one Opus trailer, and the tree was clean before this file.
