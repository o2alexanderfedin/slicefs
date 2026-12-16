---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 09
subsystem: test-scripts
status: complete
tags: [docker, linux-fuse, seed, store-create, root-clone, "#622", "#623"]

requires:
  - "53-05: seed and import refuse a path with no store; seed makes no branch"
  - "53-04: store create --format-line (hidden)"
provides:
  - "scripts/docker-linux-test/seed-flow.sh: seed_flow BIN STORE SRC NAME BRANCH [store create options]"
  - "14 Docker test scripts on the flow store create -> seed --name -> root clone"
affects: [53-10 (its scripts source seed-flow.sh)]

tech-stack:
  added: []
  patterns:
    - "a sourced shell helper beside the scripts (/dk in Docker), BIN may be a shell function (global options, timeout)"
    - "export SLICEFS_BRANCH=main so mounts and commands with no --branch use the cloned branch"

key-files:
  created:
    - scripts/docker-linux-test/seed-flow.sh
  modified:
    - scripts/docker-linux-test/mt-linux.sh
    - scripts/docker-linux-test/dedup-probe.sh
    - scripts/docker-linux-test/roots-smoke.sh
    - scripts/docker-linux-test/tag-cache.sh
    - scripts/docker-linux-test/raw-names.sh
    - scripts/docker-linux-test/tar-view.sh
    - scripts/docker-linux-test/pjdfstest.sh
    - scripts/docker-linux-test/verify-phases.sh
    - scripts/docker-linux-test/panic-replay.sh
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh
    - scripts/docker-linux-test/two-machine.sh
    - scripts/docker-linux-test/limits.sh
    - scripts/docker-linux-test/bigwrite.sh
    - scripts/docker-linux-test/read-bench.sh

key-decisions:
  - "The scripts use the branch main (SLICEFS_BRANCH=main), not the random host name of the container; two-machine keeps m1 (its fixed host name)"
  - "FMT-02 in verify-phases: the ro_compat store has only its header, because this build refuses a seed into it; the read-only mount steps are removed, a seed-refused step is added"
  - "crash-host.sh code hash covers seed-flow.sh, because crash.sh sources it"

metrics:
  duration: "about 75 min"
  completed: 2026-12-15
actuals:
  tokens: 8600
  tasks: 3
  commits: 10
plan_head_before: 3892f50c5698a29dcaa8a5923e722c83196a389b
plan_head_after: beb3ae6d33b07da5fd194c9c296caee4d48d3ee7
---

# Phase 53 Plan 09: Docker test scripts on the new seed flow Summary

The Docker test scripts make each store with `slicefs store create`, the tag `base` with `slicefs seed --name base`, and the branch they mount with `slicefs root clone`, through the new helper `seed_flow` in `scripts/docker-linux-test/seed-flow.sh`. `run.sh smoke`, `verify`, `pjdfstest` and one crash round pass.

## What was built

- `seed-flow.sh`: the function `seed_flow BIN STORE SRC NAME BRANCH [STORE-CREATE-OPTION...]`. It runs `store create` (with the options), `seed --name NAME` and, when BRANCH is not `-`, `root clone STORE NAME --name BRANCH`. It stops at the first failure and returns its status. BIN can be a shell function, so `crash.sh` keeps its `timeout 120` on each command (`sb`), and `two-machine.sh` and `limits.sh` give the S3 options `"${G[@]}"` to each command (`sl`).
- The scripts export `SLICEFS_BRANCH=main` before the first slicefs call, so every mount and command with no `--branch` uses the cloned branch. In `crash.sh` this also holds for every container of a run.
- `tar-view.sh`: `store create` once, then the two named seeds (it mounts tags only).
- `verify-phases.sh`: 11 plain seeds use `seed_flow`. The follow step clones the branch `w` (with `--local-dir $R/lfw` on each command through `blfw`). The torn-record step takes the journal path from `SLICEFS_BRANCH` and fails when the journal is not there (before, it used `hostname`). FMT-02: see the deviations.
- `limits.sh`: the chunk profile and the hash go to `store create`.
- `two-machine.sh`: `store create`, `seed` and `root clone --name m1` with the S3 options. The mounts on m1 use the host name m1 as before.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 5c3b1628 | test(53-09): seed-flow.sh helper; smoke scripts use store create, seed --name, root clone |
| 2 | 080b8474 | test(53-09): raw-names, tar-view, pjdfstest, verify-phases and panic-replay use the seed flow |
| - | 73902d1a | Merge feature/53-07 into feature/53-seed-tag-only (orchestrator request) |
| 3 | beb3ae6d | test(53-09): crash, two-machine, limits, bigwrite and read-bench use the seed flow |

The commit count of 10 is `git rev-list --count` from the base. It includes the merge of 53-07 and its 5 commits. The first-parent count is 4.

## Verification

All Docker runs used `SLICEFS_TARGET_VOL=slicefs-target-53c` and ran in the background with `timeout`.

| Run | Result | Time |
|-----|--------|------|
| `run.sh roots-smoke` | pass, no FAIL step | 69 s |
| `run.sh tag-cache` (1st) | FAIL `round2-no-read` (6 reads in round 2) | 71 s |
| `run.sh tag-cache` (2nd, same code) | no FAIL line, round 2 read=0; exit code not captured (empty `PIPESTATUS` in the log line) | 69 s |
| `run.sh smoke` | exit 0, no FAIL line (includes tag-cache) | 66 s |
| `run.sh verify` (1st) | FAIL `ro-store-unchanged` (see deviation 2) | 154 s |
| `run.sh verify` (after the fix) | exit 0, `RESULT verify-phases: PASS` | 146 s |
| `run.sh pjdfstest` | exit 0, `Files=237, Tests=8792`, `Result: PASS`; open/25.t PASS | 243 s |
| `CRASH_ROUNDS=1 run.sh crash kill` | exit 0, `RESULT crash-kill: PASS rounds=1`, live=yes, refs-check pass | 61 s |

The crash run used `CRASH_WORK_VOL=slicefs-crash-work-53` and ran before the Task 3 commit (`dirty=yes` in its log).

- `bash -n` passes for all 16 scripts.
- The plan's seed regex finds 0 seed calls without `--name` in the 14 scripts (HEAD: 4, 17, 5).
- `grep -cE 'seed[^|]*--format-line' verify-phases.sh` = 0; `grep -c 'store create' tar-view.sh` = 2.
- On the host (no FUSE): `seed_flow` with a function as BIN and a store-create option makes the tag and the branch; it stops at the first failed command with its status.
- `scripts/fault-ledger.sh --strict`, `scripts/storage-inventory.sh --gate` and `scripts/time-inventory.sh --gate`: exit 0, after Task 3.
- two-machine, limits, bigwrite and read-bench were checked only by syntax, the regex and review. They run by hand or in the S3 lane.

## Deviations from Plan

1. **[Rule 3 - Blocking] FMT-02 in verify-phases has no read-only mount now.** This build refuses `seed` into a store with the unknown ro_compat flag (`header::decide_flags`, `Want::Write`): "ro/sf uses the feature test-ro-feature ... This SliceFS can only read it". The old `seed --format-line` made the header and wrote the tree in one step. No CLI path can make such a store with data now. A read-only mount of a store with no branch has no head commit, and `load_read_only_at` (`crates/slicefs/src/mount.rs:447`) refuses it with "no committed state found on the branch of P" (read in the code; this mount was not run live). So the steps `ro-no-writer`, `ro-cat`, `ro-touch-erofs` and `ro-line` are removed. The step `ro-seed-refused` is new. `tree-check-sees-a-change`, `ro-stats`, `ro-gc-refused`, `ro-store-unchanged` and `incompat-refused` stay. The incompat store is made only by `store create --format-line`.
   **Lost coverage:** the kernel-level checks of a read-only mount of an ro_compat store: EROFS on a write, no writer lease, and the "Mounting read-only" line. The Rust tests (`fixed_commit_mount_tests`, `scrub_report_tests`, the `mount.rs` tests) still make such a store with an `App` that knows the flag. **Follow-up:** a hidden debug-only option that makes the binary know a flag (as `--test-panic-create` is debug-only) would bring the live steps back. That is a product change outside this plan.
2. **[Product finding; warm-up in the script] `ro-store-unchanged` saw a new empty `lock-branch` file.** `store create` makes `lock-lease`, `lock-name`, `lock-pack` and `lock-snap`, but not `lock-branch`. The first command that reads the branch names (`stats`) makes this empty lock file. The old seed made a branch, so the file was there before the snapshot. The script now runs `stats` once before the snapshot (with a comment). The second `stats`, `gc` and the refused seed are still checked. This is a product finding, not only a fixture change: `stats` writes a file into a store that this build can only read, and the warm-up hides that write from CI. The fix belongs in `store create` (make `lock-branch` too), outside the files of this plan. The owner must decide.
3. **[Rule 2] `crash-host.sh` changed (not in files_modified).** Its code hash (`CODE_PATHS`) now covers `seed-flow.sh`, because `crash.sh` sources it. Its comment about the host-named branch now names `SLICEFS_BRANCH=main`.
4. **[Orchestrator] Merge of feature/53-07** after the Task 2 commit, as requested. Only test files and the 53-07 summary changed. The 53-07 note about `verify-phases.sh` lines 51 and 72 is resolved by deviation 1.
5. **[Process]** No ROADMAP, STATE or REQUIREMENTS update, as the launch message says. The commits are on `feature/53-seed-tag-only`, and the protected-branch check passed.

## Issues found

- **Flake (seen once, OPEN, needs an issue today): `tag-cache.sh` `round2-no-read`.** In the first run, round 2 sent the same 6 read requests as round 1 (open=2, getattr, lookup and readdir 0). The second run of the same code (no FAIL line, exit code not captured) and `run.sh smoke` (which runs `tag-cache.sh`, exit 0) passed with 0 reads. The trace of the failed run is gone, so the cause is not known: the kernel can have dropped the pages, or an open reply can have not kept the cache. A rerun that passed does not close it. This plan did not change the cache steps, only the store setup (the tag `v1` is now cloned from `main`, which is a clone of `base`). No issue was opened from this worktree (no public action); the orchestrator should open one.

## Known Stubs

None.

## Threat Flags

None. T-53-18: `seed_flow` quotes every argument and stops at the first failed step (host check: a failed seed returns 1 and the clone does not run). T-53-19: no new wait loop. Every Docker run had a `timeout`.

## Self-Check: PASSED

- FOUND: scripts/docker-linux-test/seed-flow.sh (contains `seed_flow`)
- FOUND: commits 5c3b1628, 080b8474, 73902d1a and beb3ae6d are ancestors of HEAD

## Follow-up

The `lock-branch` product finding (deviation 2) is fixed (orchestrator task, no plan file).

- **Cause.** `SharedDir::list` takes the lock of its space. `lock()` made a missing lock file with `File::create`. `store create` made `lock-name`, `lock-lease`, `lock-pack` and `lock-snap` only through its own writes. So every reader of the branch names (`stats`, `root list`, `root log`, `root tar`, `pin list`, `scrub`) made an empty `lock-branch`. No other file changed.
- **Cure (273b6297).** `SharedDir::open` makes `lock-<d>` for `pack`, `snap` and the five spaces when it makes the directory `d`. So a new store has every lock file, and a read writes nothing. An existing store gets no new files from an open (a read of an older store does not start to write); `lock()` still makes a missing file on demand for such a store or after a crash. `lock()` no longer truncates the file. Format 11 already names these lock files, so this is no format change. The rehash crash check (`only_engine_leftovers`) now takes the lock files as engine entries (`only_engine_entries`); `only_store_dirs` is gone.
- **Test.** `store_create_tests::read_only_commands_leave_the_store_unchanged`: each read-only command gets its own store (just made, and made with one seed) and the test compares every path and byte, `local/` too. No lease record or other exception is needed. It fails on the old code (`lock-branch`).
- **Script (89974dff).** `verify-phases.sh` has no warm-up `stats` before the "before" copy now. `ro-store-unchanged` covers `stats`, `gc` and the refused seed.
- **Checks.** The new test; `store_create_tests`, `store_header_tests`, `rehash_tests`, `store_busy_tests`, `v3_store_tests`; the lib tests of `storage`, `storage-engine` and `slicefs`; clippy of the three crates; `storage-inventory.sh --self-test` and `--gate`, `time-inventory.sh --gate`, `fault-ledger.sh --strict`; `run.sh verify` in Docker (PASS, `ro-store-unchanged: ok`).
