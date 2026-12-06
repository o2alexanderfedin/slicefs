---
phase: 41-mount-slicefs-on-the-new-store
plan: 35
subsystem: storage-engine, metadata, slicefs-cli
tags: [lease, liveness, takeover, machine-id, "#313", INT-05]
requires: [41-20]
provides:
  - "storage_engine::liveness: HostIds, Alive (kernel_file, kernel, machine), Verdict, judge (rows 1, 2, 3)"
  - "lease record version 2 (slfslse2, slfsbrn2) with the proof; Take::{alive, on_dead}, Take::plain()"
  - "BranchLog::end_dead_leases and RefMap::end_dead: one rule for the open, the expiry sweep, root keep and root delete"
  - "--machine-id-file and SLICEFS_MACHINE_ID_FILE (CLI only); docs/user/machine-id.md"
affects: [41-36, 41-23]
key-files:
  created:
    - crates/storage-engine/src/liveness.rs
    - docs/user/machine-id.md
  modified:
    - crates/storage-engine/src/{branch_log,writer,record,store,lib}.rs
    - crates/storage-engine/src/conformance/log_home.rs
    - crates/storage-engine/tests/{takeover,fork,hashes}.rs
    - crates/storage-engine/Cargo.toml
    - crates/metadata/src/{names,store_io}.rs
    - crates/slicefs-cli/src/{content,lease,host,cli,main,expiry,roots}.rs
    - crates/slicefs-cli/tests/{lease_tests,temp_branch_tests,mount_roots_tests,replay_memory_tests,commit_object_tests}.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - docs/design/{unsafe-review,storage-many-writers,write-log}.md
    - docs/user/limits.md
    - scripts/docker-linux-test/{verify-phases,panic-replay,crash}.sh
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
status: complete
actuals:
  tokens: 45753   # chars/4 over git diff plan_head_before..plan_head_after
  tasks: 4
  commits: 7      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: f5a3e7521af223d21c29f0d882e95e27b06ad37a
plan_head_after: 1b30bccfb6818d0e12d679b043cc03ff3245a72b
---

# Phase 41 Plan 35: Lease liveness proof (fixes #313)

A mount that was killed on this machine is taken over at once by the next open, with no wait and no machine id. After a restart of the machine, it is taken over after one renew and one poll (about 32 s with the defaults), when the machine has an id. The expiry sweep, `root keep` and `root delete` use the same rule. Every other case keeps the `expire` wait. Branch `feature/41-35-liveness`, worktree `slicefs-41-35`. The PR says "Fixes #313" and is not merged here.

## What was built

1. **Task 1 (tracer), row 1 end to end.** `liveness.rs` has `HostIds` (system sources with paths as arguments for tests, a redacted `Debug`), `Alive` (three keyed BLAKE3 `derive_key` digests, contexts `slicefs 2026 lease liveness v1 ...`) and `judge`. The lease record has the proof (flag byte 0, 1 or 2). `LogHome::lock` gives the lock file id from `fstat` of the held handle. `take_branch` takes at once on equal `kernel_file`. The journal host id file, the writer-list `own` rule and the old one-renew watch for own writers are gone. macOS ids use `kern.bootsessionuuid` and `gethostuuid` (two `unsafe` blocks, one review entry, one count line).
2. **Task 2, row 2 and the configured machine id.** `proven_dead` (one private function) judges a list of leases. All leases of row 2 share one watch of `renew + poll`; a changed record is `Live` (BranchBusy, never a takeover). The `Writer` keeps the journal lock token as long as it lives. `--machine-id-file` and `SLICEFS_MACHINE_ID_FILE` (read only in `host.rs`) give a machine id when the system has none. The file must hold 32 hex digits and must be outside the store and the journal folder (canonical paths, symlinks resolved), also when the system id wins. Errors name the path and never the content.
3. **Task 3, one rule for the delete paths.** `writer::end_dead` ends a lease that `proven_dead` judges dead (the committing tag first, then a compare-and-swap on the judged version). `BranchLog::end_dead_leases` takes the journal lock for each branch with a lease and ends them with one watch for the whole call. `RefMap::with_lease_home` and `RefMap::end_dead` carry it to the CLI. `expiry::sweep`, `root keep` and `root delete` call it. `root list` is unchanged (it reads the record). `a_crashed_temp_mount_is_removed_by_the_expiry_sweep` runs again (no ignore) and passes.
4. **Task 4, scripts.** `verify-phases.sh` checks that the container has no machine id, times the kill-remount in milliseconds, and times a forced remount as a baseline. No script remount after a kill uses `--force-takeover` now (`verify-phases.sh` phases 05, 05b, 05c, 05c2, 05d, 05e; `panic-replay.sh`; `crash.sh` for both crash modes).

## Measured results

- **kill-remount** (Docker, container with no machine id, no force): `ok kill-remount 120 ms`; forced baseline `forced remount 64 ms`. The mount log has the line "a process of this kernel that ended (same boot, same journal lock); taking it at once" and no `waiting up to` line. `RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`.
- **crash.sh lock file and boot id check** (a probe with two containers on one volume, as the work volume of `crash-host.sh`): device and inode of the lock file equal: yes; boot id equal: yes. So the option is removed for both modes. Proof by the runs: `CRASH_ROUNDS=5 run.sh crash kill` PASS (5 rounds, `remount_s=0` with no force), `CRASH_ROUNDS=2 run.sh crash stop` PASS (2 rounds, one container per round and `docker kill`, `remount_s=0` with no force).
- **Docker `run.sh all`** (workspace tests on Linux, then the FUSE smoke scripts): exit 0, 2310 tests passed, 0 failed, 29 ignored. A first run failed once in `a_copied_journal_folder_waits_for_expire` (see Deviations); the run after the fix is the one that counts.
- **Coverage** (`COVERAGE_FLOOR=95.00 run.sh coverage`): `COVERAGE floor=95.00 result=ok`, tests workspace=95.22, storage-engine=95.85 (2188 tests passed in that run).
- **Host (macOS) tests**: storage-engine 154, metadata 298, chunk-store 136, slicefs-cli 1386, other workspace members 222: 2196 passed, 0 failed, 29 ignored. `lease_tests` 16 passed (1 ignored child), `temp_branch_tests` 16 passed (1 ignored child), `takeover.rs` 25 passed.
- **Clippy** (`scripts/safety/clippy.sh`, toolchain 1.100.0): `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok`. `scripts/storage-s3/check-daemon.sh`: `DAEMON ok`. `scripts/fault-ledger.sh`: `LEDGER ok rows=22 kept=20 retired=2 pending=1`.

## Mutation checks (not committed; each on a clean tree, reverted with `git checkout -- <file>`, tree clean after)

| Mutation | Test that failed |
|---|---|
| the watch of row 2 removed (take at once on `Restarted`) | `a_live_clone_with_the_same_machine_id_is_not_evicted` |
| row 2 removed from `judge` | `a_restart_waits_one_renew_then_takes_over` |
| `judge` gives `SameKernel` on equal `kernel` alone | `a_copied_journal_folder_waits_for_expire` |
| the Writer does not hold the lock token | `the_journal_lock_lives_as_long_as_the_writer` |
| the place check of the configured file removed | `a_machine_id_file_in_the_store_is_refused` |
| the journal lock not taken (flock removed from `DirHome::lock`; stands for "a plain open and `fstat`") | `a_live_temp_mount_stays_after_its_end_time` |
| `run_keep` back on the record check (`is_leased`) | `root_keep_takes_a_killed_temp_mount` |
| one watch for each branch in `end_dead_leases` | `end_dead_leases_watches_once_for_many` |

## Docs (owner rule: STE English through the plain-writing skill)

The new and changed text of each page below was rewritten in ASD-STE100 after a call of the `af:plain` skill (it loads the `writing-plainly` skill). For the four pages other than the `unsafe-review.md` entry, the first draft was written in STE by hand, and the skill pass was done in a second step, in commit 1b30bcc.

- `docs/design/unsafe-review.md` (new entry, `af:plain: yes`)
- `docs/design/storage-many-writers.md` (`af:plain: yes`)
- `docs/design/write-log.md` (`af:plain: yes`)
- `docs/user/machine-id.md` (new page, `af:plain: yes`)
- `docs/user/limits.md` (`af:plain: yes`)

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Test helpers that open a branch with no store id**
- **Found during:** the first host run of the whole workspace after Task 1 (`pool_panic_tests` ran for more than 60 s).
- **Issue:** `BranchLog::open` has no store id, so it has no proof (row 3). A test that crashes a writer and opens the same journal folder again waited for `expire` (15 min with the default times).
- **Fix:** the helpers pass a fixed store id: `common::open_log` (`crates/slicefs-cli/tests/common/mod.rs`), `replay_memory_tests.rs`, `commit_object_tests.rs`, and `StoreIo::open_on` in `crates/metadata/src/store_io.rs` (a helper with no header). None of these files is in the plan's `files_modified`.
- **Commit:** bdc221a

**2. [Rule 1 - Bug] A timing assert in my own takeover tests**
- **Found during:** the first `run.sh all` in Docker (`a_copied_journal_folder_waits_for_expire` failed once). A live writer can renew before the first look of the open, so the open of a copy can end in BranchBusy with no progress call.
- **Fix:** the count of looks is no longer asserted for the live phase (BranchBusy is the proof). `end_dead_leases_ends_a_dead_lease_of_this_kernel` checks "no wait" with a printer that panics, not with a time.
- **Commit:** 7263133

**3. [Rule 3 - Blocking] Other call sites that the new fields broke**
- `LeaseSetup` has two new fields, so `mount_roots_tests.rs` builds it with `..LeaseSetup::default()` (file not in the plan list).
- `clippy::type_complexity`: a type alias `Locked` for the result of `LogHome::lock`, and `Told`/`Seen` in `takeover.rs`.

### Plan text that did not fit the code

- `the_journal_folder_gets_no_id_file` allows the folder `scratch` next to the `.lock` and `.journal` entries (the engine makes `scratch` in the journal folder; it holds no id).
- `a_stopped_writer_stays_busy` opens through `content::store_io_on_branch_with` (below the store lock), because `start` stops first on the store lock that the hung mount holds. The check is the same: BranchBusy at once and after `expire`.
- A committing tag of a dead lease cannot be made by the public API, so its test is a unit test in `writer.rs` (`a_tag_that_a_dead_writer_started_is_finished_before_its_lease_ends`), not in `takeover.rs`.
- The branch is `feature/41-35-liveness` (the task order of the coordinator), not `feature/41-35-lease-liveness`. The executor allow-list for `agent-*` branch names does not fit it, so the pre-commit check kept only the protected-branch and detached-HEAD tests.
- The Docker runs used a private target volume (`slicefs-target-4135`) and a private crash work volume, so they did not touch the volumes of other runs.

## Not done, and why

- **TDD order was not strict.** The row 2 code of `judge` and the watch of `proven_dead` were written in Task 1 (they are one function with row 1), so the row 2 tests of Task 2 passed on their first run. Only `the_journal_lock_lives_as_long_as_the_writer` was seen RED first. The Task 3 tests were written after the code. The mutation checks above are the evidence that these tests fail when the rule breaks.
- **`StoreIo::open_on` uses a fixed store id.** Only tests call it (the four callers in `slicefs-cli/src` are in `#[cfg(test)]` modules); a mount opens its branch through `content::open_branch_timed`, with the node id of the header. The doc comment of `open_on` says so.
- `another_home_waits_for_expire` was renamed `another_machine_waits_for_expire` (row in `41-DELETED-TESTS.md`).

## Known Stubs

None.

## Threat Flags

None beyond the plan's threat model. New surface: the global option `--machine-id-file` and the variable `SLICEFS_MACHINE_ID_FILE` (T-41-66, T-41-74); both are checked as the plan says.

## Not done (scope)

- No tag, no release, no merge, no change of ROADMAP.md or STATE.md.
- The `Dockerfile` has no change on purpose (the container must have no machine id).

## Self-Check: PASSED

Created files exist (`crates/storage-engine/src/liveness.rs`, `docs/user/machine-id.md`); the commits are in `git log` (0372afd, 13d9207, ac5b096, bdc221a, e8e7fdd, 7263133, 1b30bcc).
