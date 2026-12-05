---
phase: 41-mount-slicefs-on-the-new-store
plan: 18
subsystem: slicefs-cli, storage-engine, scripts
tags: [lease, renew, force-takeover, busy, wait-progress, issue-313, INT-05]
requires: [41-29, 41-17, 41-08]
provides:
  - "slicefs_cli::lease: RenewThread, LeaseSetup (printer of a wait, force line, test times), the texts (busy, wait, force, lost)"
  - "mount option --force-takeover; StartArgs { force_takeover, lease }"
  - "SliceFsFilesystem::refuses_changes: EROFS when read-only, EIO after the lease is lost"
  - "storage_engine: Take.on_force, OpenOptions.on_force, OnForce, WriterId re-export"
  - "verify-phases.sh step kill-remount; crash and panic scripts remount with --force-takeover"
affects: [41-19, 41-21, 41-23, 41-24, 41-26, 41-27]
key-files:
  created:
    - crates/slicefs-cli/src/lease.rs
    - crates/slicefs-cli/tests/lease_tests.rs
  modified:
    - crates/slicefs-cli/src/{mount,content,cli,main,lib,filesystem,handlers}.rs
    - crates/storage-engine/src/{writer,branch_log,lib}.rs
    - crates/storage-engine/tests/{takeover,fork,hashes}.rs
    - crates/slicefs-cli/tests/{engine_layout_tests,fuse_mount_tests}.rs
    - scripts/docker-linux-test/{verify-phases,panic-replay,crash}.sh
    - docs/design/{storage-many-writers,write-log}.md
status: complete
actuals:
  tokens: 60000
  tasks: 3
  commits: 7   # measured: git rev-list --count 47a2e16..plan_head_after (6 code and docs commits, and the first summary commit)
plan_head_before: 47a2e16
plan_head_after: ae293860ae3292c6cec81c4c072184fa6cd44403
---

# Phase 41 Plan 18: The lease lifecycle of a mount (renew, lost lease, busy, wait, force)

A writable mount now keeps its branch lease with a renew thread, fails safe when another writer takes the branch, tells the user why it waits or fails, and has `--force-takeover`. **Issue #313 is only part done:** the same-host remount after `kill -9` takes **33 s** (measured in Docker, `ok kill-remount 33`), not a few seconds, and it now prints its progress. Branch `feature/41-18-lease-renew-takeover`, worktree `/Users/alexanderfedin/projects/slicefs-41-18`.

## What was built

1. **Renew thread (Task 1, tracer).** `lease::RenewThread` renews every `Tuning::renew` from its own thread. It holds the `Arc<ChunkStore>` and no other lock (the INT-06 check runs in `ChunkStore::renew`; a test shows a renew under a store lock panics). An error from `renew` is a lost lease only when the front is failed (`is_failed`); another error prints one `cannot renew ... trying again` line and goes on. It starts in `mount::start` after the replay, for every `Access::ReadWrite` mount (a tag or pin mount holds the branch writer too; `a_tag_mount_keeps_its_lease`), and `Started::stop` joins it before the file system is dropped.
2. **Lost lease.** The renew gets `LeaseLost`, the front is failed, and the daemon prints `lease of branch B lost: another writer took it; new writes fail with EIO; unmount this mount` once. Data writes and commits already failed with EIO through the front. A test found that a create or mkdir (only the journal) still succeeded, so `SliceFsFilesystem::refuses_changes` (EROFS or EIO) is checked in the 13 handler guards that had `is_read_only`, and `ctl::change` (a `root create` or `pin add` through the mount is one journal record too) refuses with `lease::LOST_REFUSAL`. Reads of committed data go on.
3. **Busy, wait, force (Task 2).** `--force-takeover` (cli, `StartArgs`, `run_mount`). `LeaseSetup::open_options` gives the engine a progress printer (first line at once, then at most one per 10 s) and, with force, the line `--force-takeover: taking branch B from writer W; that writer loses the data that no commit has` (once for each holder: the swap can try again when the old writer renews at that moment). The BranchBusy text is `branch B is held by a live writer; use --branch to mount another branch, or stop that mount`. Offline commands (`root`, `pin`, `gc`, ...) print the wait progress too.
4. **Engine change (small).** The force line needs the holder id, which only `take_branch` knows: `Take.on_force` / `OpenOptions.on_force`, called when `force` takes a branch that has a lease; `storage_engine::WriterId` is re-exported (slicefs-cli has `storage` only as a dev dependency). Test `force_names_the_writer_that_it_took_the_branch_from`.
5. **Scripts (Task 3).** `verify-phases.sh` step `kill-remount` (20 files, fsync, `root commit`, `kill -9`, remount with no force, under 60 s, files read back, prints `ok kill-remount <seconds>` and the wait line). Every remount after a kill that a script did itself uses `--force-takeover` and the default try count (`verify-phases.sh` phases 05 to 05e, `panic-replay.sh`, `crash.sh` check_round). `crash.sh`, `crash-host.sh` and `crash_load` read no `segments/` any more (41-29), and the scratch copy `cp -a` keeps `<store>/local`; no edit was needed there.

## Tests

| Run | Result |
|---|---|
| `cargo test -p slicefs-cli --test lease_tests` | 10 passed, 1 ignored (`lease_child`, the killed child), 5 runs in a row with no failure |
| `cargo test -p slicefs-cli --lib lease::` | 4 passed (texts, time format, print rate, force line once for each holder) |
| `cargo test -p storage-engine --features conformance --test takeover` | 10 passed (1 new) |
| `cargo test --workspace` (macOS host, debug) | 2275 passed, 0 failed, 30 ignored (132 targets); before this plan: 2261 / 0 / 29 |
| Docker `run.sh all` (Linux, with FUSE smoke) | 2390 passed, 0 failed, 30 ignored (133 targets) |
| Docker `run.sh verify` | `RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`, **`ok kill-remount 33`** |
| Docker crash rounds, `CRASH_ROUNDS=5 run.sh crash kill` | `RESULT crash-kill: PASS rounds=5 time=200s` (1 round: PASS, 64 s) |
| Coverage (Docker, `COVERAGE_FLOOR=95.00`) | `COVERAGE tests workspace=95.34 ... slicefs-cli=94.13 ... storage-engine=95.49`, `COVERAGE floor=95.00 result=ok` |
| Memory, `front_16mib_chunks_8_writers_stay_below_512mib` (Docker, debug) | `BIGCHUNK peak_rss_mib=455` of 512 (41-29: 463). No per-writer buffer was added; the renew thread holds no buffer |
| clippy, workspace, all targets, `-D warnings -D clippy::allow_attributes_without_reason` | clean; `unsafe-count.sh` ok (34 files, 135 tokens); `check-daemon.sh` `DAEMON ok`; `fault-ledger.sh` `LEDGER ok rows=22 kept=20 retired=2 pending=1` |

The lease tests: `a_live_mount_keeps_its_lease`, `a_lost_lease_makes_writes_eio_and_keeps_reads`, `renew_runs_with_no_store_lock` (debug), `a_busy_branch_gives_the_busy_message_at_once`, `a_wait_for_a_dead_writer_prints_progress`, `force_takeover_prints_the_warning_and_mounts_at_once`, `force_takeover_of_a_free_branch_prints_nothing`, `a_same_host_remount_after_a_kill_is_fast`, `a_forced_takeover_on_the_same_home_replays_the_journal`, `a_tag_mount_keeps_its_lease`. The tests have no wall-clock upper bound on a whole `start()`: they check the progress line (`waiting up to 250 ms`), the busy error and the force line instead. The two kill tests run a real SIGKILL on a child process (this test binary again, `lease_child`, with `mount::start` and no FUSE), so the flock and the lease stay as a crash leaves them. Mutation checks (not committed): with the renew thread not started, `a_live_mount_keeps_its_lease` and `a_lost_lease_makes_writes_eio_and_keeps_reads` fail; with the lost-lease check of `ctl::change` off, the `root create` assertion of the second test fails.

## Measured: the same-host remount after `kill -9` (issue #313)

- Docker (Linux, default `Tuning`): **33 s** (`ok kill-remount 33`); the line `branch ... is held by writer ...; waiting up to 32 s for it to renew (waited 2 s); if that process is dead, use --force-takeover` appears in the mount log. Was 32 s and silent.
- In process, test times (renew 200 ms, poll 50 ms): the wait is `renew + poll` = 250 ms (`most` of the progress line), against `expire` 3 s for a writer of another home.
- The wait is one `renew` (30 s) by design (the fourth owner condition of plan 41-08: a copied journal of a live writer on another host must not be taken at once). I did not shorten the engine watch or the default `renew`; a shorter `renew` for mounts would cut the wait to about 12 s and is a decision for the owner. `--force-takeover` takes the branch at once.

## Deviations from Plan

### Auto-fixed and decided

1. **[Rule 2] Changes that only reach the journal get EIO after a lost lease.** The plan names the `failed` flag of the front. A create or mkdir does not reach the front, so it looked done and was never committed. `SliceFsFilesystem::refuses_changes` in `handlers.rs` and `filesystem.rs` (files outside the plan list) is checked where `is_read_only` was.
2. **[Rule 3] Engine: `on_force` and the `WriterId` re-export** (`writer.rs`, `branch_log.rs`, `lib.rs`; two test files that build `Take` by hand). The force warning must name the old writer; `on_wait` is not called on force.
3. **Tests run on a directory store through `mount::start`, not on a `MemShared` store.** `start` takes a store path. The second writer ("another machine") is `content::open_branch_timed` with another local directory, below the store lock of `start` (plan 41-23 owns the store lock). The test Tuning goes in through `StartArgs.lease` (`LeaseSetup`, doc-hidden), as the plan says "a test-only mount config field".
4. **The renew thread stops in `Started::stop`, before `drop(fs)`, and not before the final commit.** The final commit runs in `destroy`, earlier; the lease stays renewed through it, and the thread ends before the writer gives the lease back.
5. **The renew thread also runs for a tag or pin mount** (it holds the branch writer for the whole mount).
6. **PR title and body.** Plan rule 7 says "Fixes #313" and a title with "(fixes #313)". #313 stays open: the wait is 33 s, not quick. The title has no closing word, and the body says "Part of #313".
7. **`BranchBusy` text moved** from `content::branch_error` to `lease::busy_text`; `engine_layout_tests::a_second_writer_of_a_branch_is_refused` checks the new words (the assertion was changed, not removed).
8. The plan's `ChunkStore::renew` and its `grep -c 'pub fn renew'` were there since plan 41-17; no second `renew` was added.
9. The killed child of `lease_tests` sets `LLVM_PROFILE_FILE=/dev/null`: a SIGKILLed instrumented process leaves a profile file that `llvm-profdata merge` refuses (found in the first coverage run).

### Tests deleted

None. No SHA-256, BLAKE3, chunk profile or rehash test was changed or deleted. `41-DELETED-TESTS.md` has no new row.

## Known gaps / for later plans

- **#313:** the no-force remount is still about one `renew` (33 s). The owner can choose a shorter `renew` for mounts (reversible; about 12 s with 10 s) or accept it.
- **41-23:** the store flock and `mount.lock` come before the branch open, so a second mount of the same store directory still gets the store lock text ("in use"), not the BranchBusy text. The BranchBusy text shows for another local directory or when the open goes below `start`.
- **41-27 (speed), not made worse:** `get_many` still scans the open pack under the `open` lock; `FileJournal::sync` still holds its lock across the fsync. The renew thread takes the writer `held` lock for one record swap each `renew`.
- A long stall of more than `expire` that is not a takeover (a hung host) loses the lease the same way: the thread prints the lost line on the next successful look.
- `scripts/docker-linux-test/two-machine.sh` was not changed (not a gate).

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-31: `a_lost_lease_makes_writes_eio_and_keeps_reads` (writes, creates, mkdir, write-open and commit fail with EIO; reads work). T-41-32: `force_takeover_*` tests, `force_takes_over_at_once_and_the_old_writer_loses_its_lease` (engine, plan 41-08); `Tuning.expire` is never changed by the option.

## Self-Check: PASSED

- `grep -c 'pub struct RenewThread' crates/slicefs-cli/src/lease.rs`: 1. `grep -c 'pub fn renew' crates/chunk-store/src/engine.rs`: 1. `grep -c 'force_takeover' crates/slicefs-cli/src/cli.rs`: 1. `grep -c 'use --force-takeover' crates/slicefs-cli/src/lease.rs`: 2. `grep -c 'fn a_forced_takeover_on_the_same_home_replays_the_journal' crates/slicefs-cli/tests/lease_tests.rs`: 1. `grep -c 'kill-remount' scripts/docker-linux-test/verify-phases.sh`: more than 1.
- Commits 061ed1f, 8b76349, 5a3d575, a109afc, 2585e5a and ae29386 are ancestors of HEAD.
