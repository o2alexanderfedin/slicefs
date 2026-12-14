---
phase: 41-mount-slicefs-on-the-new-store
plan: 17
subsystem: metadata, slicefs-cli, chunk-store, storage-engine
tags: [head, branch, write-log, journal, INT-05, INT-04, INT-06, part-1-of-2]
requires: [41-16, 41-08]
provides:
  - "metadata::head: HeadRecord (K_HEAD) encode, decode, head_refs; SliceRefs follows it"
  - "ChunkStore::prepare, on_branch, on_reader, commit_branch, branch_head; BranchLog::commit takes &self"
  - "the WAL strategies on BranchLog: WalStrategy::cut, commit_head, replayed, branch_log; metadata::wal::replay and decode_record"
  - "slicefs_cli::host::default_branch; mount --branch and --local-dir; seed and mount on the branch of this host"
affects: [41-18, 41-19, 41-20, 41-23, 41-24, 41-27, 41-29]
key-files:
  created:
    - crates/metadata/src/head.rs
    - crates/metadata/src/wal/journal.rs
    - crates/metadata/tests/branch_wal_tests.rs
    - crates/slicefs-cli/src/host.rs
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/storage-engine/src/branch_log.rs
    - crates/metadata/src/{store,refs,kinds,lib,store_io}.rs
    - crates/metadata/src/wal/{mod,per_op,buffered,flush_on_fsync,periodic}.rs
    - crates/slicefs-cli/src/{mount,mount_target,content,seed,oplog,roots,cli,main,lib}.rs
    - crates/slicefs-cli/tests/{engine_layout_tests,common/mod}.rs
status: complete
actuals:
  tokens: 38600
  tasks: 2
  commits: 3
plan_head_before: 1f8d29eaf7ad376709641219e0937a62c534f936
plan_head_after: 8e8df8cc1c58e3278cfed49d9e28618fd02c4ccf
---

# Phase 41 Plan 17: The head and the write log on the engine branch of this host (part 1 of 2)

The head of a store is now the commit of an engine branch whose root is a `K_HEAD` object, the write log is the local journal of `BranchLog`, and a mount and a seed open the branch of this host. Plan 41-29 continues on the same branch (`feature/41-17-head-on-branch`) and opens the one PR. **No PR is opened here.**

`commits: 3` counts the three code commits (`a07ddfe`, `637c4d4`, `8e8df8c`); the commit of this summary follows. Worktree: `/Users/alexanderfedin/projects/slicefs-41-17`, pushed to `origin/feature/41-17-head-on-branch`.

**Must-keep (owner order 2026-12-04):** no SHA-256, BLAKE3, chunk profile or rehash test was deleted. A SHA-256 store with 16 MiB chunks round-trips on a branch (`a_sha256_store_with_16mib_chunks_round_trips`). The `rehash_tests`, `hash_change_tests` and `chunk_profile_tests` targets: `chunk_profile_tests` passes; `rehash_tests` and `hash_change_tests` do **not compile** yet (see "Red"), they are not changed in meaning.

## What was done

1. **Task 1 (tracer).** `HeadRecord { owner, commit: Option, root, checkpoint }` with `head_refs` (head commit, tree root, every commit that a ref of the checkpoint names, once each); `SliceRefs` K_HEAD gives them. `ChunkStore::prepare(store, &opts)` makes the engine `Store` with the hash, the profile-sized `max_object` and `pack_bytes` and the zstd level (it is the part of `ChunkStore::new` that must run before `BranchLog::open_with`); `on_branch(store, writer, opts)`; `commit_branch(log, root, kind, note, last)` (flush, then `BranchLog::commit`, with the INT-06 check); `branch_head()`. `set_zstd_level` does not open a second writer on a branch front. `host::default_branch()` (gethostname through libc, lower case, each other character `-`, at most 240 bytes, an error that asks for `--branch`). `seed` and `mount::start` open `BranchLog::open_with`, read the head record from `writer.head()` (or start empty), switch the owner ref with one head commit, replay and recover in-process, and commit through `commit_branch`. A read-only mount (a store with an unknown ro_compat flag) reads `Reader::open_branch`.
2. **Task 2.** The WAL strategies keep their queue, the 4 MiB buffer rule and LOCK-04 (`append` takes only the `pending` lock); the file layer is `BranchLog::append`/`sync`. One core (`wal/journal.rs`) serves PerOp, FlushOnFsync, Periodic and no-wal. `cut()` writes out the queue and gives the journal position of the last record written; `commit_head(cut, cs, head, note)` syncs the journal (the records after the cut are durable before the commit stops the replay of the records before it) and then calls `commit_branch(.., cut.last)`. `RefPut`/`RefDel` are journal records; a mount applies them to the registry when it reads the head. The six plan tests are in `branch_wal_tests.rs` with 11 more.

## Tests

| Target | Result |
|---|---|
| `cargo test -p slicefs-cli --test engine_layout_tests` (the verify line of task 1) | 14 passed, among them `a_mount_commits_to_the_branch_of_this_host` |
| `cargo test -p metadata --test branch_wal_tests` (the verify line of task 2) | 17 passed (the six of the plan: `a_synced_mutation_replays_after_a_crash`, `an_unsynced_mutation_is_lost_but_the_tree_is_consistent`, `a_commit_covers_the_log_up_to_the_cut`, `ref_put_and_ref_del_replay_above_the_covered_lsn`, `a_superseded_journal_is_set_aside_and_not_replayed`, `a_failed_journal_sync_stops_writes_until_a_remount`) |
| metadata lib and every metadata target that compiles (`slice_refs_tests` 12, `commit_crash_tests` 10, `node_crash_tests` 4, `gc_tests`, `ref_race_tests`, ...) | all pass |
| storage-engine, chunk-store | all pass (the engine change is `covered` as an atomic, and `DirHome::journal_path`, `read_records`) |
| slicefs-cli lib | 461 passed, 30 failed (offline readers, see "Red") |
| slicefs-cli targets that pass | `e2e_filesystem_tests` 74, `integration_tests` 53, `fsync_tests` 7, `multi_handle_posix` 13, `lock_free_io` 33, `stress_harness` 6 (5 ignored), `race_closed_size_tests` 3, `wal_durability_tests` 2, `chunk_profile_tests`, `dirty_budget_tests`, `memory_bound_tests`, `write_path_tests` and the other targets that do not read the old head |
| workspace total of the targets that compile (last run) | 1717 passed, 112 failed, 22 ignored |
| `scripts/safety/clippy.sh` parts | `cargo clippy` with `-D warnings -D clippy::allow_attributes_without_reason` is clean for the libs, bins and the targets above; `unsafe-count.sh` ok (35 files, 138 tokens; host.rs is the new one, the review entry is added); `fault-ledger.sh` `LEDGER ok rows=22 kept=20 retired=2 pending=3` (as before); `check-daemon.sh` `DAEMON ok` |
| Not run | `run.sh all`, coverage, `crash`, the 8-writer 16 MiB RSS test (Linux, Docker): plan 41-29 runs the gates. No per-writer buffer was added: the strategies keep one queue of at most `BUFFER_CAP_BYTES`, replay streams one record at a time, and no put or get path changed |

Mutation checks (not committed): `commit_head` passing `None` for the cut fails `a_commit_covers_the_log_up_to_the_cut`; a `sync` that does not sync the journal fails five tests; `head_refs` without the registry targets fails `a_head_keeps_its_commit_tree_and_ref_targets_through_collect`. A first run of `a_crash_is_replayed_once_and_the_commit_covers_the_log` found a real bug (a replay did not tell the log that it covered the replayed records, so they would replay twice); `oplog::replay_log` now calls `DictMetadataStore::note_replayed`.

## Deviations from Plan

### Auto-fixed and decided

1. **[Rule 3] `BranchLog::commit` takes `&self`** (`covered` is an `AtomicU64`). The plan names `commit_branch(&self, log: &BranchLog, ..)`, and the WAL threads append and sync while a commit runs, so a `&mut` or a mutex held across the swap would stall every append. Engine tests changed only by dropping `mut`.
2. **[Rule 2] A commit covers only the records that the log wrote itself, unless the caller says that it applied the older ones** (`WalStrategy::replayed`, `DictMetadataStore::note_replayed`). The recovery replays the journal and then commits; without this the replayed records stay above the covered position and replay again (found by a test). `replay_log` calls it; a mount with only ref records calls it after the registry was read.
3. **A read-only mount takes no hold.** The plan says `Reader::open_branch(store, branch, true)`; a hold writes a `lease/` record, and `ro_compat_mount_writes_nothing` must keep passing. `content::store_io_read_branch` uses `hold = false` until plans 41-21/41-24 (collector, follower) need one.
4. **Not ported, return an error that names plan 41-29:** `--commit --temp` mounts; the rescue of a detached head at a switch (WR-02); `roots::open_offline` (every offline `root`, `pin`, `gc` writer) and `mount_target::recover_pending_log` (offline `root commit`). The mount's own recovery and the switch of the owner ref are done in-process (`mount::recover_pending`, `mount::switch_head`).
5. **A seed or a mount of a store on another host reads another branch.** The default branch is the host name, so a store seeded on host A and mounted on host B shows an empty file system on B until `--branch A` is given. The scripts that seed in one container and mount in another (`run.sh`, `verify-phases.sh`) must give `--branch` or run on one host name (plan 41-29).
6. **The `StoreIo::open_on_branch` helper and `common::*` test helpers** (not in the plan list) give the tests a front on a branch. Files outside the plan list: `crates/metadata/src/{segment/mod,segment/switch,store_io}.rs` (`Head` moved to `metadata::head`, `remove_segments_before` moved), `crates/slicefs-cli/src/{oplog,roots,content,stats,scrub}.rs`, `crates/storage-engine/src/lib.rs` (`DirHome::journal_path`, `read_records` for the read-only refusal of a journal with requests), `docs/design/{write-log,unsafe-review}.md`.
7. **`on_reader` exists already.** Plan 41-20 plans `ChunkStore::on_reader(store, reader)`. Here it is `on_reader(store, reader, opts)` (the read-only front over a branch reader that the read-only mount uses). Plan 41-20 should reuse it (its `grep -c 'pub fn on_reader'` still prints 1).
8. `wait_for`, `is_write_wait` stay for the store test `a_write_out_wait_timeout_does_not_fail_later_fsyncs` (`wait_for` is `cfg(test)`); no strategy of the journal waits for another thread's write.

### Tests deleted

None of the must-keep kind. The segment-file tests inside `crates/metadata/src/wal/*.rs` (31 test functions) are deleted, each with its replacement or its reason, in `41-DELETED-TESTS.md` (rows `41-17`); the seed test `test_seed_creates_segment_with_root` is replaced by `test_seed_commits_a_head_record_to_the_branch`. Tests that were ported keep their names (`ram_stays_at_most_the_cap_with_no_fsync`, `log_durable_syncs_a_ref_put`, `timer_syncs_and_drop_stops_it`, `no_deadlock_between_append_cut_and_sync`, `switch_refuses_a_pending_log`). Not ported (they need a hook inside the old segment writer): `append_returns_while_the_writer_is_held`, `the_writer_lock_is_free_during_a_record_write`, `flush_and_sync_waits_for_a_parked_record_write`, `append_and_write_out_pass_a_parked_fsync`, `buffered_write_out_passes_a_parked_record_write`.

## Red at the end of this plan (for plan 41-29)

**Do not compile (18 targets)** (all `create_wal(cfg, store, id)`, `WalEntry::RootUpdate`, `install_root`, `WalCut::root_id`, `PerOpWal::new(path, id)` or a segment head read):
- metadata: `commit_tests`, `wal_tests`, `write_log_tests` (41-29 ports them), `segment_registry_tests`, `segment_store_tests` (41-29 deletes them).
- slicefs-cli: `rehash_tests`, `hash_change_tests`, `commit_object_tests`, `replay_memory_tests`, `root_commands_tests`, `root_commit_tests`, `mount_roots_tests`, `temp_branch_tests`, `pin_expiry_tests`, `registry_gc_tests`, `gc_cli_tests`, `scrub_report_tests`, `mount_lifecycle_tests`. The helper that they call is `common::load_attached` and `create_wal(.., store, n)` after a load; the pattern `let (io, log) = StoreIo::open_on_branch(dir)` then `create_wal(cfg, log)` is the port (done for 8 other targets).

**Compile and fail (112 tests):**
- slicefs-cli lib, 30: `scrub::tests::*` (15), `stats::tests::*` (7), `roots::tests::{a_reply_of_the_wrong_kind_is_refused, recheck_in_reads_the_registry_again, the_driver_decides_again_after_a_removal}`, `pins::tests::a_reply_of_the_wrong_kind_is_refused`, `expiry::tests::{a_clock_behind_gives_one_note, notes_are_returned_not_printed}`, `mount::tests::{a_tag_mount_starts_only_the_request_thread, offline_commands_see_a_ro_compat_mount, ro_compat_mount_of_a_named_ref}`. Cause: `scrub`, `stats`, `gc`, `roots`, `pins`, `expiry` and `ctl` read the head with `scan_store`/`load_store_from_segments` of `segments/`, and the offline writers (`plant_ref`) use `open_offline`. **`stats.rs`, `gc.rs`, `pins.rs`, `expiry.rs` and `ctl.rs` are not on the file list of plan 41-29** (and `content::require_store` still tests `segments/`); they need the same move to `Reader::open_branch` / `BranchLog`.
- `ctl_spool_tests` 31, `store_header_tests` 11 (`stats`, `scrub`, `gc` of a branch store), `boundary_salt_tests` 2 (`stats_lists_the_boundary_salt_flag`, `a_rehash_keeps_salted_trees`): the same cause.
- `write_log_replay_tests` 32 and `crash_recovery_tests` 6: they model a crash with `std::mem::forget(fs)`, which now leaks the journal lock and the branch lease (the next open is `BranchBusy`); and they read the head or the log from `segments/`. A drop of the file system is the crash model that works here (`drop(fs)` was used in 5 other targets; it commits nothing); a crash with open handles that must not run `Drop` needs a test hook that releases the lock and keeps the lease, or a short `Tuning::renew` for the same-host takeover.

## Findings for later plans

- **41-27 (speed), not measured:** `FileJournal::sync` holds the journal state lock across `sync_data`, so an append waits for a running fsync (the old log let requests log meanwhile); the journal write runs under the strategy `writer` lock (Rank::Short) with one `append` (two `pwrite`s) for each record, no batching; `BranchLog::commit` ends with `drop_before`, which copies the records that stay to a new file under the journal lock. `Writer::get_many` still scans the open pack under the `open` lock (not changed).
- **41-18:** no renew thread exists yet; a writable mount renews its lease only at each commit. A mount with no change for more than `expire` can lose its branch to another machine.
- **41-23:** the store flock and `mount.lock` are still taken before the branch is opened, so `a_second_writer_of_a_branch_is_refused` holds the BranchBusy text through `content::store_io_on_branch` and the store lock text through `start`.
- The journal rule for plan 41-29's crash tests: the commit covers the records up to `WalCut::last` (the journal position of the last record that this process wrote) and up to what `note_replayed` said.
- `scripts/safety/{miri,tsan}.sh` name `wal::` and `wal::per_op::` targets whose tests are gone; `verify-phases.sh:186` still tears `segments/segment-*.seg`; `docs/design/store-format.md` describes `segments/`.

## Known Stubs

None. The three explicit errors above (temp mount, detached-head rescue, offline writers) are refusals with the plan name in the text, not placeholder code.

## Threat Flags

None beyond the register. T-41-28: `a_superseded_journal_is_set_aside_and_not_replayed` and `a_journal_that_another_machine_superseded_is_set_aside_at_the_mount` (the message `the write log of branch <B> was set aside at <path>: another machine wrote the branch since; the records are not replayed` is printed by `open_branch_io`; the records read back with `storage_engine::read_aside`). T-41-30: `a_journal_call_under_a_store_lock_panics`, and the debug check runs before each `BranchLog` call in `wal/journal.rs`.

## Self-Check: PASSED

- `grep -c 'pub struct HeadRecord' crates/metadata/src/head.rs`: 1; `grep -c 'pub fn default_branch' crates/slicefs-cli/src/host.rs`: 1; `grep -c 'pub fn commit_branch' crates/chunk-store/src/engine.rs`: 1; `grep -c 'BranchLog' crates/metadata/src/wal/mod.rs`: more than 1.
- `git ls-remote --heads origin feature/41-17-head-on-branch` prints one line.
- Commits a07ddfe, 637c4d4 and 8e8df8c are ancestors of HEAD.
