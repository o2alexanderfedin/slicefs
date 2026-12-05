---
phase: 41-mount-slicefs-on-the-new-store
plan: 29
subsystem: metadata, slicefs-cli, storage, storage-engine, scripts
tags: [head, branch, write-log, journal, crash-matrix, offline-writers, INT-05, INT-03, INT-04, part-2-of-2]
requires: [41-17, 41-16]
provides:
  - "no segment layer: crates/metadata/src/segment/ and the segment code of wal/ are deleted"
  - "every offline writer (seed, root and pin commands, gc expiry, the owner-NIL commit, rehash, switch_head, --commit --temp, the rescue of a head that no ref names) commits through BranchLog on the branch"
  - "global --branch NAME and --local-dir PATH on every command (host::select); crate::branch_read: a read of a branch with no lease and no journal lock"
  - "metadata::registry::MAX_CHECKPOINT_BYTES = 1 MiB (interim until 41-19), CHECKPOINT_MARGIN 4096, MAX_REFS 12,288"
  - "ledger rows 10 and 11 filled: a_failed_commit_swap_keeps_the_old_head"
affects: [41-18, 41-19, 41-20, 41-23, 41-24, 41-27]
key-files:
  created:
    - crates/slicefs-cli/src/branch_read.rs
    - crates/metadata/tests/registry_store_tests.rs
    - crates/metadata/tests/support/branch.rs
  modified:
    - crates/metadata/src/{lib,registry,store,store_io}.rs
    - crates/metadata/tests/{commit_crash_tests,commit_tests,wal_tests,write_log_tests}.rs
    - crates/slicefs-cli/src/{cli,main,host,roots,mount,mount_target,content,scrub,stats,gc,expiry,rehash,seed,filesystem}.rs
    - crates/slicefs-cli/tests/ (28 files, common/mod.rs)
    - crates/storage/src/{journal,lib}.rs, crates/storage-engine/src/branch_log.rs
    - benchmarks/prolly-bench/src/main.rs
    - scripts/{docker-linux-test/verify-phases.sh,docker-linux-test/crash-host.sh,safety/miri.sh,safety/tsan.sh,fault-ledger.tsv}
    - docs/design/{chunk-store,store-format,unsafe-review}.md
  deleted:
    - crates/metadata/src/segment/ (4 files)
    - crates/metadata/tests/{segment_frame,segment_registry,segment_store,segment,wal_write_behind}_tests.rs
status: complete
actuals:
  tokens: 108600
  tasks: 3
  commits: 9
plan_head_before: a3da3a3
plan_head_after: aaeb3a6a8d7d63d610d0e5654866b3d1cb4fbd26
---

# Phase 41 Plan 29: Segments gone; the crash matrix, the writers and the tests on the engine branch (part 2 of 2)

The head and the write log of a store are the commit and the journal of an engine branch. The segment layer is deleted. Every writer that ran offline now opens the branch with `BranchLog`, and every reader reads the head record of the branch. One PR holds plans 41-17 and 41-29.

## What was done

1. **Task 1 (tracer, crash matrix).** `commit_crash_tests` now runs every crash point on a `Rig`: the objects are a `MemShared`, the journal is a `MemHome`, and a power loss is `MemShared::crash()` plus `MemStore::crash(true)` of the journal. After each crash the head of the branch must be the commit whose root the last good `commit()` returned, and that root must load to five consistent trees (`random_cuts_replay_to_consistent_trees`, `cut_then_crash`, the xattr and flush cases: 10 pass). `commit_tests`, `write_log_tests` and `wal_tests` run on the journal; the live-registry tests of `segment_registry_tests` are `registry_store_tests` (18 pass, names kept). `crates/metadata/src/segment/` and five test files are deleted, each test listed in `41-DELETED-TESTS.md` (rows `41-29`). `node_crash_tests` is unchanged: it tests node durability with no journal and no head.
2. **Task 2 (writers, cap, ledger).** `roots::open_offline` = `open_branch_io` + `read_branch_state` + `open_meta(NoWal)`; `run_locked` reads the branch with no lease (`branch_read`), decides, and only then opens it, so a refused command writes nothing. `recover_pending_log` opens the branch and calls the recovery of the mount (`mount::recover_pending`). `rescue_detached_head` and `make_temp_ref` write one synced `RefPut` record to the journal; `--commit --temp` and the end of a temp mount (`finish_temp`) use `switch_head`. `rehash` writes the copy on the branch: the head record is the last write before the `sys/rehash-done` tag. `scrub`, `stats`, `gc`, `pins`, `expiry`, `ctl`, `content::require_store` and `prolly-bench` read through `branch_read`. `MAX_CHECKPOINT_BYTES` is `1 << 20`. Tests: `a_failed_commit_swap_keeps_the_old_head`, `a_commit_swap_that_fails_after_the_skip_keeps_the_old_head` (ledger rows 10 and 11), `a_registry_above_the_cap_is_refused`, `an_offline_root_commit_uses_the_branch_journal`. Ledger: `LEDGER ok rows=22 kept=20 retired=2 pending=1`.
3. **Task 3 (scripts, gates, PR).** `verify-phases.sh` tears the journal of the branch; `miri.sh` names `wal::tests::`; `tsan.sh` runs `branch_wal_tests` of crate metadata; `crash-host.sh` gives every round one host name. The 18 test targets that did not compile and the 112 tests that failed are green (below).

## Crash model (what `std::mem::forget(fs)` became)

`common::crash(fs)` is `drop(fs)`. `forget` leaks the journal lock and the lease, so the next open is `BranchBusy`. A drop keeps the meaning of a crash for what the tests check: the memory is gone (the records that a buffered log held in RAM, the dirty bytes of open files), nothing is committed or flushed, and the journal file keeps what was written to it. It also gives the lease back and syncs the objects of the front (`Writer::close`); no state that a real crash would keep is lost by that, because an object that no commit names is never read. A real `kill -9`, a reopen and a replay run in `verify-phases.sh` (phases 05 to 05e: PASS). The records of the journal hold bytes (`Write { data }`) and no object keys, so a record cannot name a chunk that was lost; the state "head names an object that is not durable" is what the engine prevents by `flush` before the commit, and `commit_crash_tests` cuts the commit at each step with `MemShared::crash()`, which keeps only what was synced. Mutation check (not committed): a `flush_wal` before the drop makes `a_rename_with_no_sync_after_it_is_lost_with_a_buffered_log` fail, so the model does lose what it must lose. The cut-window tests drop the prepared commit (`Window::AfterCut`) instead of leaking it. The windows `RootTorn`, `RootHeaderOnly` and `RootEmpty` are gone (a head is one compare-and-swap, never half written): torn tails are tested on the journal file (`a_torn_last_record_does_not_stop_the_mount`, `branch_wal_tests`).

## Tests

| Run | Result |
|---|---|
| `cargo test --workspace` (macOS host, debug) | 2261 passed, 0 failed, 29 ignored (131 test targets) |
| Docker `run.sh all` (Linux; includes `mt-linux`, `dedup-probe`, `roots-smoke`) | 2376 passed, 0 failed, 29 ignored; exit 0 |
| `rehash_tests` / `hash_change_tests` / `chunk_profile_tests` (must-keep) | 38 / 5 / pass: ported, none deleted |
| clippy (`scripts/safety/clippy.sh` with `--keep-going`, `-D warnings`) | clean; `unsafe-count.sh` ok (34 files, 135 tokens) |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok` |
| `scripts/fault-ledger.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=1` |
| Coverage (Docker `run.sh coverage`, `COVERAGE_FLOOR=95.00`) | `COVERAGE floor=95.00 result=ok`, workspace 95.34 (was 95.43) |
| 8 writers, 16 MiB chunks (`front_16mib_chunks_8_writers_stay_below_512mib`, Docker, debug) | `BIGCHUNK peak_rss_mib=463` of 512; no per-writer buffer was added |
| Docker `run.sh verify` | PASS (`RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`), with the torn journal check (phase 05d) and a real `kill -9` then remount with replay in phases 05, 05b, 05c, 05c2, 05d, 05e |
| Docker `run.sh pjdfstest` | PASS: 237 files, 8792 tests |

## Deviations from Plan

### Auto-fixed and decided

1. **[Rule 2] `--branch` and `--local-dir` are global options of the command line (`host::select`, set once by `main`), not options of each offline command.** The plan says "on the offline writers"; one global pair covers `seed`, `gc`, `root`, `pin`, `rehash`, `stats`, `scrub` and `mount` with no change of the signatures that the tests call. The fields of `Cmd::Mount` moved to `Cli`. A process-wide value means an in-process test uses the default branch; a test of `--branch` runs the binary. `rehash` puts the journal of the copy in `<local-dir>/rehash-copy` so it does not meet the journal of the source.
2. **[Rule 3] Files outside the plan list moved too:** `stats.rs`, `gc.rs`, `pins.rs` (through `roots`), `expiry.rs`, `ctl.rs` (through `roots`), `content::require_store`, `filesystem.rs` (the `unpaced` call of the old writer), `benchmarks/prolly-bench`, `store_io.rs` (`StoreIo::open_on(root, branch)`), `docs/design/{chunk-store,store-format,unsafe-review}.md`.
3. **[Rule 1] `MAX_REFS` is 12,288 (was 16,384) and `CHECKPOINT_MARGIN` is 4096.** With the cap of 1 MiB, 16,384 refs of the smallest size (1.06 MB) cannot be reached; and a checkpoint at the cap plus the fixed fields of the head record and the owner entry would not fit one engine object. `put_ref` refuses past `MAX_CHECKPOINT_BYTES - CHECKPOINT_MARGIN`. A test commits a registry at that limit.
4. **[Rule 1] A journal lock and a branch lock are tried for at most 200 ms (`storage::try_lock_brief`)** in `FileJournal::open` and `DirHome::lock` (files outside the plan list: `crates/storage`, `crates/storage-engine`). On Linux a process that starts a child copies its open files into the child until the child runs its program, so a lock that a parallel test just gave back is still held for a moment: `pin_expiry_tests` failed 1 run in 3 with "the journal is in use". 12 runs after the fix pass. A branch that a live writer holds is still refused, 200 ms later.
5. **The write-behind of the log (issue #170) is not ported.** The segment writer kept the dirty pages of the log near `BEHIND_CAP`; the engine journal has no such step. `the_write_log_keeps_few_unsynced_bytes` is deleted (row in `41-DELETED-TESTS.md`) and the gap is in `deferred-items.md` for plan 41-27.
6. **Readers beside a live mount see the last commit.** A journal that a mount holds open cannot be read, so `branch_read::read` gives the head record only then (`root list` asks the mount first). Tests that look at a live mount read its registry in memory.
7. **`BranchState`, `branch_read` and `gc_roots` are `pub`** (the integration tests read them through `common::scan_store`).
8. Tests that counted segment files count commits and uncovered journal records instead (`common::branch_listing`); tests that compared pack files after a command allow the new head record (`only_head_records_added`). The plan test `an_offline_root_commit_uses_the_branch_journal` is in `root_commands_tests.rs`.
9. **The A/B speed lines were not run.** The owner marked them indicative only; plan 41-27 measures the journal (`FileJournal::sync` holds its lock across the fsync, `get_many` scans the open pack under the `open` lock: both are as 41-17 left them, not worse).

### Tests deleted

Listed with their replacement or reason in `41-DELETED-TESTS.md` (rows `41-29`): the five segment test files (`segment_frame`, `segment`, `segment_store`, the record-replay part of `segment_registry`, `wal_write_behind`), nine tests of `mount_lifecycle_tests`/`mount.rs` (stray and truncated segment files, `next_segment_id`), `crash_with_a_stale_seg_tmp_then_rerun`, `a_torn_switch_leaves_the_old_head`, the two torn-cut tests and three torn-root windows of `write_log_replay_tests`, the two-pass read tests of `write_log_tests`. **No SHA-256, BLAKE3, chunk profile or rehash test was deleted.**

## Known gaps (for plan 41-18 and later)

- **The remount after a real `kill -9` takes about 32 s and says nothing** (issue #313). The engine takes the branch of a writer of this host and journal after it has watched the lease for one renew (`renew` 30 s + `poll`). Measured in Docker: `seed`, `mount`, a write, `kill -9`, `mount` again: mounted after 32 s, "Replayed 4 request(s) from the write log", the written file is there. `verify-phases.sh` and `panic-replay.sh` call `MNT_TRIES=240 mnt` for these remounts (the helper waited 10 s before). Plan 41-18 makes the takeover quick, with a progress message, and edits the same script.
- Docker crash rounds (`run.sh crash kill`, by hand) were not run. They need one host name per container: `crash-host.sh` now passes `--hostname slicefs-crash`.
- `scripts/docker-linux-test/two-machine.sh` was not checked against branch names (not a gate).
- `tsan.sh` and `miri.sh` were edited and checked with `bash -n` only (the nightly jobs run in CI on release).
- `run.sh all` ran at commit `592e1ff` (the lock wait); the later commits change the `seed` branch choice (`84d8830`), scripts and tests; `run.sh verify`, `coverage`, `pjdfstest` and the memory test ran at later heads, the CI of the PR runs everything on the final head.

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-29: `a_failed_commit_swap_keeps_the_old_head` (old head and journal stay after a failed swap). T-41-54: the crash matrix of `commit_crash_tests` reopens every crash point from the head of the branch.

## Self-Check

- `test ! -e crates/metadata/src/segment/mod.rs`: ok. `grep -c 'MAX_CHECKPOINT_BYTES: usize = 1 << 20' crates/metadata/src/registry.rs`: 1. `grep -c 'fn a_failed_commit_swap_keeps_the_old_head' crates/metadata/tests/commit_crash_tests.rs`: 1. `grep -c 'segments/segment' scripts/docker-linux-test/verify-phases.sh`: 0. `grep -c '| 41-29 |' 41-DELETED-TESTS.md`: 20.

## Self-Check: PASSED
