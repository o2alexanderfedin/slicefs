---
phase: 61-several-mounts-2
plan: 05
subsystem: unmount, ctl lock rule, help, Linux check, docs
tags: [several-mounts, MULTI-06, E3, unmount, af:plain]
status: complete
requires:
  - phase: 61-04
    provides: the multi-mount.sh steps 1-6 that step 7 follows
provides:
  - slicefs unmount <mountpoint> with no --store waits for the one mount at the mount point (also the first mount point of a store process)
  - ctl::is_lock_of, ctl::is_mount_lock_name, ctl::mount_lock_body (one rule for a mount lock)
  - multi-mount.sh step 7 (the first mount point unmounts alone with no --store)
  - the --store help, commands.md, troubleshooting.md, limits.md and README.md without the "give --store" advice
  - the unsafe review entry of unmount::runs (a gap of Phase 60)
affects: [61-06, 61-10, 61-13]
actuals:
  tokens: 9088
  tasks: 2
  commits: 3
plan_head_before: 5418a5000e07527809a845dc47570245cc19ffc5
plan_head_after: 35378f68bf04c82f80269c8d496fbfe927552214
tech-stack:
  added: []
  patterns:
    - "The open files of another process: /proc/<pid>/fd on Linux, lsof -p <pid> -Fn on macOS; no new unsafe code"
key-files:
  created: []
  modified:
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - scripts/storage-inventory.sh
    - docs/design/unsafe-review.md
    - scripts/docker-linux-test/multi-mount.sh
    - docs/user/troubleshooting.md
    - docs/user/limits.md
    - docs/user/README.md
decisions:
  - "With no --store, the store process is not waited for only while it holds ctl/mounted.lock AND has another held mount lock of that folder open; a store process whose last mount ended is still waited for until it exits"
metrics:
  duration: 35 min (wall time, the Docker runs included)
  completed: 2026-12-21
---

# Phase 61 Plan 05: Unmount of one mount point with no --store Summary

`slicefs unmount <mountpoint>` with no `--store` now finds the lock of the mount at that mount point in the open files of the daemon and waits for that one mount, also for the first mount point of a store process. On Linux FUSE the unmount of the first mount point returned in 0 s (before: 30 s and an error); the store process lived on, B kept working, and the store process ended with status 0 after the last unmount.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | Wait for one mount with no --store, through the open files of the daemon | 52ae12a2 | unmount.rs, ctl.rs, cli.rs, commands.md, storage-inventory.sh |
| fix | Review entry and count for the unsafe code of runs | 1d790c5f | docs/design/unsafe-review.md |
| 2 | The first mount point unmounts alone on Linux; the docs | 35378f68 | multi-mount.sh, troubleshooting.md, limits.md, README.md |
| fix | With no --store, a held mount lock gives the daemon message | 87ecfe1e | unmount.rs |

## What changed

- unmount.rs: `waits` with no store looks at the open files of each daemon that `daemons` found (`open_files`: Linux `read_dir("/proc/<pid>/fd")` and `read_link`; macOS `lsof -n -P -w -p <pid> -Fn`, parsed by `lsof_names`). `lock_in` keeps only names `mount-<32 hex>.lock` in a folder named `ctl` that a process holds and whose content is the canonical mount point. The pid that has it open is `Waits::host`.
- `wait_daemon` waits for that lock (with no store, a lock still held after 30 s gives the F34 message with the pid that holds it; see deviation 5). Then it does not wait for the daemon while `serves_others`: `ctl/mounted.lock` of that folder is held and the daemon has another held mount lock of that folder open. With `--store` the behavior is as before.
- ctl.rs: `mount_lock_body`, `is_mount_lock_name` and `is_lock_of` (O_NOFOLLOW and O_NONBLOCK, regular file, 4 KiB cap, content); `mount_lock_of` uses `is_lock_of`.

## Tests

| Test | Result |
|---|---|
| `the_lsof_parser_keeps_the_name_lines` | pass |
| `only_a_mount_lock_name_in_a_ctl_folder_counts` | pass (other folder, `.json`, 31 hex, upper case, `mounted.lock`, `server.lock`, no folder) |
| `the_lock_of_a_mount_needs_its_content_and_a_regular_file` | pass (symlink, file over the cap, other content, FIFO: refused) |
| `the_lock_of_a_mount_is_found_in_the_open_files_of_its_daemon` | pass on macOS (lsof form); a free lock and another mount point give none |
| `without_a_store_the_wait_is_for_the_one_mount` | pass: the wait ends with the lock (under 10 s) while the daemon serves mount b; with b's lock released, `serves_others` is false; no daemon gives no lock |

`cargo test -p slicefs --lib -- unmount:: ctl::`: 59 passed (macOS). `run.sh test` (the /proc form on Linux, at commit 35378f68 from a separate worktree): see the Linux part. `unsafe-count.sh`: `UNSAFE files=37 tokens=178 result=ok` (no new unsafe; see deviation 2). `docs-check.py commands`: ok; the old help sentence ("first mount of the store waits for the end of the store process") is gone (count 0).

## Linux FUSE

`run.sh multi-mount`: `RESULT multi-mount: PASS`. Step 7:

```text
  unmount-first-no-store: ok (0 s)
  store-process-lives: ok
  b-works-after-a: ok
  store-process-ends-after-last: ok
  u-ctl-clean: ok
  ctl: mounted.lock server.lock
  u-a-kept: ok
  u-b-kept: ok
```

`run.sh test` (from a separate worktree at 35378f68, the /proc form of the new unmount tests): the first run ended with rc 101 at an unrelated storage-engine test, `store_index_writer::first_commit_after_a_lazy_open_is_bounded_by_the_node` (`puts: 9`, bound 8; the count changes from run to run: 6, 6, 5, 7, 6, 5 in six runs on macOS). Issue #744 is filed for it (same day). The slicefs lib suite had passed in that run (657 passed). The second full run: rc 0, 212 test result lines, no failure.

`storage-inventory.sh --gate`, `time-inventory.sh --gate`: ok. Docs: `pages` on troubleshooting.md, limits.md, README.md; both facts checks; `inbound`; `index`: ok. `grep -c 'needs \`--store\` while other' docs/user/limits.md`: 0.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the --store help of `unmount` in cli.rs) | yes | ok |
| docs/user/troubleshooting.md | changed (the first mount point paragraph) | yes | ok |
| docs/user/limits.md | changed (the --store bullet removed) | yes | ok |
| docs/user/README.md | changed (unmount step 4 and the --store paragraph) | yes | ok |
| docs/design/unsafe-review.md | changed (entry for `runs`, count 5) | yes | ok |

limits.md lost only a bullet (no new text); its neighbours were in the af:plain pass of 61-04.

## Deviations from Plan

**1. [Rule 2] `serves_others` needs a second fact.** The plan says: do not wait for the daemon while `mounted.lock` of the same `ctl/` folder is live. A store process frees the lock of its last mount before it frees `mounted.lock` (`run_mount`: `started.stop()`, `lock.release()`, then `host.wait_end()` and the exit). With the plan rule alone, the unmount of a single mount with no `--store` could return before the process exits, and a new mount right after could meet the ending process. So the daemon is also checked for another held mount lock of that folder in its open files. A single mount is waited for until its process exits, as before.

**2. [Rule 3] The unsafe count failed before this plan.** CR-01 of the Phase 60 review added four `unsafe` blocks to unmount.rs (`runs`, macOS `zombie`, the `waitid` test) with no review entry; the count line said 1, the code has 5. Commit 1d790c5f adds the entry (af:plain) and the count 5. This plan adds no unsafe code.

**3. [Rule 3] storage-inventory.sh:** a `not-storage` class for the `/proc/<pid>/fd` reads of `open_files` (the class of the `/proc/<pid>/stat` read of `zombie`).

**4. `run.sh test` ran from a separate git worktree at 35378f68,** so the 61-06 edits in the main tree could not enter that build.

**5. [Rule 1] Fix commit 87ecfe1e (after the plan range).** The first form gave the F22 message ("still in use 30 s later") with the lock path also with no `--store`, but troubleshooting.md says that this message comes only with `--store`. Now, with no `--store`, a lock that is still held after 30 s gives the F34 message (the daemon still runs) with the pid that holds the lock. Both literals are unchanged and occur one time. `unmount::` 26 tests, clippy and both inventory gates: ok after the fix.

**6. A flake of another plan seen once:** issue #744 (see the Linux part).

## Known Stubs

None.

## Threat Flags

None. T-61-09 (a planted file or symlink in the fd list) is mitigated: only regular files with the mount lock name in a `ctl` folder, O_NOFOLLOW, O_NONBLOCK, the size cap and the content check; tests for a symlink, a FIFO, a bad name and a big file. T-61-10 (another user) is accepted as planned.

## Self-Check: PASSED

- Files: the ten modified files exist.
- Commits: 52ae12a2, 1d790c5f, 35378f68, 87ecfe1e are ancestors of HEAD.
