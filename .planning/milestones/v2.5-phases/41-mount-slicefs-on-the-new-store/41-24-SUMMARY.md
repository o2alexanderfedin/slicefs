---
phase: 41-mount-slicefs-on-the-new-store
plan: 24
subsystem: slicefs-cli, chunk-store
tags: [follow, read-only, hold, view, INT-05]
requires: [41-23, 41-35]
provides:
  - "mount --read-only [--branch NAME] --follow-interval SECS (default 10, 0 = off)"
  - "slicefs_cli::follow: View, Following, Follower, Source"
  - "RenewThread::start_views: renews the hold of every live view"
  - "chunk-store: a read through a lost hold says so (Io), not damage"
affects: [41-26]
key-files:
  created:
    - crates/slicefs-cli/src/follow.rs
    - crates/slicefs-cli/tests/follow_tests.rs
  modified:
    - crates/slicefs-cli/src/{filesystem,mount,cli,main,content,lease,handlers,fuse_callbacks,lib}.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/front_parity.rs
    - scripts/docker-linux-test/verify-phases.sh
    - docs/user/roots.md
status: complete
actuals:
  tokens: 24500   # chars/4 over git diff plan_head_before..plan_head_after
  tasks: 3
  commits: 5      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: ebd447386b41b241e8849e1c59fb7105ee7eb5b8
plan_head_after: 9765456563498fc59ed82b2fcd08e0948bfc282d
---

# Phase 41 Plan 24: Read-only mounts follow another branch; handles keep their commit

A read-only mount of a branch shows the new commits of that branch. It reads the branch head every `--follow-interval` seconds (default 10, chosen because one poll is one small read and a person who waits for another machine does not wait long). A file or directory handle that is open keeps the commit that it was opened on. Branch `feature/41-24`, worktree `slicefs-41-24`. The PR is not merged here.

## What was built

1. **Task 1 (tracer).** `--read-only` and `--follow-interval` (clap and `StartArgs`). `follow.rs`: `View` (one per commit: a read-only `SliceFsFilesystem` over the tree of that commit, on a front over `Reader::open_branch(.., hold = true)`), `Following` (current view and the list of live views), `Follower` (poll thread; one `Store::branch` read, a new `Commit.mark` opens a new view and swaps it in), `Source`. The file system of the mount (entry of the FUSE session) holds no data of its own (a placeholder in-memory store) and serves each read path from the current view: `test_getattr`, `test_lookup`, `readdir_entries`/`readdir_handle`, `test_read`, `simulate_readlink`, `getxattr_reply`, `listxattr_reply`, `compute_statfs`. `a_follower_sees_the_next_commit` also changes a link target and an xattr between the two commits, so a path that is not routed would fail.
2. **Task 2.** `HandleTable` keeps `Arc<View>` for each open file handle and each open directory handle. `handle_read_fh` and the FUSE `read` use the handle (the FUSE callback passed `fh` away before). A view ends when the follower moved on and the last user is gone; `Drop for View` gives the hold back at once. `RenewThread::start_views` renews each live view; a lost hold is told once and the loop goes on. `fs.ttl()` is `TTL` and at most the interval. Open files of a following mount use `FOPEN_DIRECT_IO` (the kernel page cache belongs to the inode, not to the handle). `chunk-store`: a lost hold reads as `Io` with its own text.
3. **Task 3.** `verify-phases.sh` step `follow`: one container, writer mount of branch `w` and `--read-only --branch w --follow-interval 2` mount; a new commit shows within 10 s; a descriptor opened before the commit reads the old bytes at a block that it never read.

## Measured results

- **Host (macOS)**: `cargo test --workspace`: 2237 passed, 0 failed, 29 ignored. `follow_tests`: 15 passed.
- **Docker** (`run.sh all`): 2351 passed, 0 failed, 29 ignored, then the FUSE smoke scripts: exit 0. `run.sh verify`: `ok follow`, `RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`.
- **Peak daemon RSS** (verify, `daemon VmHWM`): 103 MiB at the end (cap 512 MiB).
- **Coverage** (Docker, `COVERAGE_FLOOR=95.00`): `COVERAGE tests workspace=95.24`, `floor=95.00 result=ok` (merged 95.25).
- **Clippy** (`scripts/safety/clippy.sh`): `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok`. `fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`. `check-daemon.sh`: `DAEMON ok`.

## Mutation checks (each reverted with `git checkout -- <file>`)

| Mutation | Test that failed |
|---|---|
| `read_handle` reads the current view, not the view of the handle | `an_open_handle_keeps_its_commit` |
| `release` keeps the view in the handle table | `a_view_ends_with_its_last_handle` |
| the read of a reader maps `LeaseLost` with `map_err` | `a_lost_hold_reads_as_io_not_corrupt` (front_parity) |

## Deviations from Plan

**1. [Rule 3 - Blocking] `--read-only` did not exist.** The plan and `docs/user/roots.md` assumed or said the opposite ("A mount has no `--read-only` flag"). Added `--read-only` (conflicts with `--root`, `--commit`, `--temp`, `--force-takeover`; the branch is `--branch NAME`, else the host branch) and `--follow-interval` (`Option<u64>`, so a writable mount can refuse it). `roots.md` corrected and the new section written through `af:plain`.

**2. [Rule 3 - Blocking] One mount per store per machine.** 41-23 made `ctl/mounted.lock` refuse a second mount of a store. The plan needs a writer and a follower on one store (tests and the Docker step). A read-only branch mount writes nothing and serves no request, so it takes no `ctl/` lock and starts no server (as the mount of a store that this release can only read). `unmount` and `stats` do not see such a mount.

**3. View shape.** The plan names `View { reader, front, meta, mark }`. `ChunkStore::on_reader` takes the `Reader`, so a view is a read-only file system (front with the reader, metadata store, mark). The "manifest key at open" is not stored: a view is immutable, so reading the inode through the handle's view gives the same manifest.

**4. Placeholder entry file system.** The file system that the FUSE session holds has no data of its own (an in-memory store), because a first-commit store held by it would keep one reader index for the whole mount and the hold of the first commit could not end with its last handle.

**5. Task order.** The wiring of Task 2 (handle views, renew of every view) is in the Task 1 commit, because the swap needs it. The Task 2 commit has the tests; the mutation checks above show that they fail without the code.

**6. Lost-hold test at the mount level.** On a local directory store the follower's front keeps the pack files that it opened for the tables, and a deleted file that is open stays readable, so a read through the old handle gives the old bytes (never other bytes). The typed `Io` (not `Corrupt`) result is tested on the front (`front_parity::a_lost_hold_reads_as_io_not_corrupt`, MemShared) and at the handle (EIO or the bytes of the commit). The text of the `LeaseLost` error of a reader changed (`engine.rs`, `read_err`).

**7. Docker step.** The plan said "in one container"; the step seeds branch `w` first (a live `root commit` needs a ref that exists) and commits through the live mount.

## Known Stubs

None.

## Not done

- No `--read-only` follow on a store that this release can only read (refused, as the plan says).
- A read of data that the collector freed through a front whose pack files are not open is not tested at the mount level (see deviation 6).

## Self-Check: PASSED
