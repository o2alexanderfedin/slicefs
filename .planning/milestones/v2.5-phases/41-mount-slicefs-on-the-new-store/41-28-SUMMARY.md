---
phase: 41-mount-slicefs-on-the-new-store
plan: 28
subsystem: chunk-store, storage-engine, metadata, prolly, slicefs-cli, scripts
tags: [switch, int-03, int-06, fault-ledger, memshared, pr]
requires:
  - phase: 41-12
    provides: the switch, part 1 (ChunkStore is the engine front, FORMAT 10, Rank::Apply)
  - phase: 41-10
    provides: the INT-06 check at every front entry
  - phase: 41-02
    provides: MemShared and the fault ledger
provides:
  - "every MemIo test of chunk-store (file, hash, profile), prolly, metadata and slicefs-cli runs on ChunkStore::on_mem(MemShared)"
  - "INT-06 checked over the whole workspace suite in debug: one violation (a test lock), no product change"
  - "front_faults.rs: the eight product tests of the ledger rows; scripts/fault-ledger.tsv filled; CI step Fault ledger"
  - "storage_engine::Tuning::slot_wait and Error::Busy: a put waits at most that long for an upload slot; the front maps it to the old busy error"
  - "ChunkStore::on_mem_tuned, MemShared::pack_bytes and pack_count (test helpers)"
  - "upgrade-copy.sh and the run.sh upgrade mode are gone; docs/user/upgrade.md says that older stores are refused and no migration tool exists"
affects: [41-13, 41-21, 41-27, 41-29]
tech-stack:
  added: []
  patterns:
    - "a test backend with a fault switch asserts fired(switch) > 0"
    - "the front does not tell a new object from a repeat: 'writes nothing new' is checked as 'the packs do not grow' (MemShared::pack_bytes) or 'no put' (put_counts)"
key-files:
  created:
    - crates/chunk-store/tests/front_faults.rs
    - crates/chunk-store/tests/file_writers_memory.rs
    - .planning/phases/41-mount-slicefs-on-the-new-store/deferred-items.md
  modified:
    - crates/storage-engine/src/{error,store,writer}.rs
    - crates/storage-engine/tests/seal.rs
    - crates/chunk-store/src/{engine,file,hash_tests}.rs
    - crates/chunk-store/tests/{file_tests,profile_tests}.rs
    - crates/chunk-store/examples/chunk_profile_bench.rs
    - crates/storage/src/mem_shared.rs
    - crates/prolly/src/{cache,tests}.rs
    - crates/metadata/src/{store,pmap,xattr,gc/mod,rehash/mod}.rs
    - crates/metadata/tests/{commit_crash_tests,node_crash_tests}.rs
    - crates/slicefs-cli/tests/{store_busy_tests,rehash_tests}.rs
    - scripts/fault-ledger.tsv
    - .github/workflows/ci.yml
    - Cargo.toml
    - docs/user/upgrade.md
  deleted:
    - scripts/docker-linux-test/upgrade-copy.sh
key-decisions:
  - "A busy store is a put that waits too long for an upload slot. The wait is in the engine (Tuning::slot_wait, 10 s as the old store wait), because the thread that fills a pack uploads it itself, so a timeout in the front alone cannot end a parked upload."
  - "The dev profile builds storage-engine, storage and blake3 at opt-level 3 (debug assertions stay on). A prolly lib test took 60 s, now 6 s."
  - "The 8-FileWriter memory test has its own file (its own process), so no other test adds to the peak."
status: complete
duration: one session
completed: 2026-12-05
commits: 7
plan_head_before: 52f4f71
plan_head_after: e6c7ce4
actuals:
  tokens: 45000
  tasks: 3
  commits: 7
---

# Phase 41 Plan 28: The switch, part 2 Summary

Every test that used `MemIo` now runs on `MemShared` through the engine front, the INT-06 lock check runs over the whole workspace suite (one violation found, in a test lock), the fault ledger has its product tests and a CI step, the upgrade copy is retired, and the one PR of plans 41-12 and 41-28 is PR 334.

`commits: 7` counts the code and doc commits from `52f4f71` to `e6c7ce4`; the commit of this summary follows.

## What was done

1. **Task 1 (tracer): the object-layer tests.** `file.rs` unit tests, `file_tests`, `profile_tests`, `hash_tests` (chunk-store), the lib tests of `prolly` (`cache.rs`, `tests.rs`) and of `metadata` (`store.rs`, `pmap.rs`, `xattr.rs`, `gc/mod.rs`, `rehash/mod.rs`), `commit_crash_tests` and `node_crash_tests` run on `ChunkStore::on_mem(MemShared)`. Crash is `MemShared::crash()` and a new front on the same `MemShared`. The rehash copy tests run on two `MemShared` stores. `profile_tests` runs the default and the 1/4/16 MiB profile. The example `chunk_profile_bench` builds on the front.
2. **Task 2: slicefs-cli, ledger, CI.** `store_busy_tests` on `MemShared` (see "The busy store" below). `rehash_tests`, `hash_change_tests` and `chunk_profile_tests` pass on the engine stores; new `a_copy_to_a_16mib_profile_rechunks` (1/4/16 MiB: the destination reads the same bytes, a 40 MiB file has chunks above 1 MiB, the keys are the keys of fresh writes). `front_faults.rs` has the eight tests of the plan. `scripts/fault-ledger.tsv` names product tests for every kept row; rows 10 and 11 stay `pending:41-29`, row 18 `pending:41-21`. CI step "Fault ledger" (`bash scripts/fault-ledger.sh`, not strict) in the Linux job.
3. **Task 3: the upgrade copy, the gates, the PR.** `git rm upgrade-copy.sh`; the `upgrade` mode and its usage line are out of `run.sh`; `docs/user/upgrade.md` is a short page; README says format 10. Gates: see the table. PR 334.

## The busy store

The plan says: map "every upload slot busy for the limit" to the same `StoreWaitTimeout`. The engine had no such limit: `wait_slot` waits on a condition with no end, and the thread that fills a pack uploads it itself, so a timeout in the front alone cannot work. Added to `storage-engine`: `Tuning::slot_wait` (default 10 s, the old `STORE_WAIT`) and `Error::Busy(Duration)`. Only the put path uses it (the first wait starts the clock; a later wait gets what is left); `flush` still waits until its packs are durable. The front maps `Busy` to `timed_out(..)`, so `is_store_busy` is true and the front is not failed. One engine test (`a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy`). No buffer is added, so the memory margin is untouched.

The four tests of `store_busy_tests` keep their names. The rig: packs of 4 MiB, `slot_wait` 150 ms. Two helper threads put noise until each has filled a pack and its upload is parked in `hold_writes`; so both slots wait, and the next put that fills a pack finds no slot. The file system meets the busy store, retries (`store_busy_retries >= 2`), and the disk is freed by that event. Each test asserts `fired(HoldWrites) > 0`. Eight runs in a row passed.

## Results

| Check | Result |
|---|---|
| `cargo test --workspace` (macOS host, debug, INT-06 check on) | 2535 passed, 0 failed, 28 ignored; no `lock rank violation` line |
| the verify line of Task 1 (`cargo test -p chunk-store -p prolly -p metadata`) | pass; `random_cuts_replay_to_consistent_trees ... ok` is in the log |
| `cargo check --workspace --all-targets` | clean |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=37 tokens=169 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| `bash scripts/fault-ledger.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=3` (and `--self-test` ok) |
| `run.sh all` (Docker, Linux) | all tests pass; first run failed one step (`roots-smoke` `pack-lines`, fixed, see Deviations); `run.sh roots-smoke` after the fix: pass |
| `run.sh verify` | `RESULT verify-phases: PASS` |
| `run.sh pjdfstest` | `Result: PASS` |
| coverage (`run.sh coverage`, floor 95.00) | `COVERAGE tests workspace=95.22 ... chunk-store=94.44 ... storage-engine=95.40 ...`, `COVERAGE floor=95.00 result=ok` |
| 8 FileWriters, 1/4/16 MiB, 64 MiB each, on Linux in Docker | peak RSS 462 MiB (limit 512); the bare `put` variant of plan 41-10: 455 MiB |

### A/B (indicative only; Docker, release, 3 runs each; medians of the 3 runs)

`origin/develop` (3eaa062, old store) against this branch:

| Measure | develop | branch |
|---|---|---|
| `commit_bench` one-change commit, 100,000 files, wall median (ms) | 4.119 | 4.933 |
| same, thread CPU median (ms) | 1.045 | 1.980 |
| `small_file_bench` flush per file (ms) | 0.017 | 0.056 |
| `small_file_bench` create, write, release per file (ms) | 0.002, 0.001, 0.000 | 0.003, 0.001, 0.001 |

The engine front is slower on a commit and on a flush of a small file in this in-process view. QUAL-02 (speed) is the work of plan 41-27. One cause is known and not fixed here: see `deferred-items.md` (every read on a writable front walks the entries of the open pack under the `open` lock).

## INT-06 findings

The check ran in debug over `chunk-store`, `prolly`, `metadata`, `slicefs-cli` and the rest of the workspace. One panic: the `apply_lock` that the `pmap` unit tests made had `Rank::Store`; the product lock has `Rank::Apply` since plan 41-12. The test lock is `Rank::Apply` now. No product code had to move; the regions that the research expected (`apply_lock` regions, the node cache fill path, pmap flush hooks) did not trip the check.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Engine: `Tuning::slot_wait` and `Error::Busy`.** Found in Task 2 (`store_busy_tests`). Not in the plan file list. See "The busy store". Files: `storage-engine/src/{error,store,writer}.rs`, `tests/seal.rs`, `chunk-store/src/engine.rs`. Commit 2621b76.

**2. [Rule 1 - Bug] The front printed no `[pack]` sync line.** `roots-smoke.sh` (in `run.sh all`) checks that a mount prints `[pack]` sync lines on stderr (#108); only the old store printed them, so the step failed in Docker and in CI. `ChunkStore::sync` now prints one line when `retry::LOG_SYNCS` is on: the bytes put since the last sync, and its duration. Plan 41-13 deletes `retry.rs`; it must move `LOG_SYNCS` and `log` first. Commit e6c7ce4.

**3. [Rule 3 - Blocking] Test helpers.** `ChunkStore::on_mem_tuned` (a small pack for a test), `MemShared::pack_bytes` and `pack_count`; `prolly`, `metadata` and `slicefs-cli` get `storage` as a dev-dependency (a path crate of the workspace, no new package; T-41-SC holds).

**4. [Rule 3 - Blocking] Debug profile.** `Cargo.toml`: `storage-engine`, `storage` and `blake3` build at opt-level 3 in the dev profile (as `sha2` and `zstd-sys` do). A `prolly` lib test took 60 s (the sample showed the time in `Writer::get_many`); now 6 s. Debug assertions stay on.

**5. [Rule 1 - Bug] The pmap test lock** had `Rank::Store` (see INT-06 findings).

**6. Files the plan did not list.** `hash_tests.rs` and the example `chunk_profile_bench` are ported (the 41-12 summary asked for it). `chunk_profile_bench` prints 0 for the index fields (the engine has no index runs); `scripts/chunk-profiles/README.md` says so. `gc_prolly_tests.rs` and `io_tests.rs`/`store_tests.rs` are in the file list but need no change: plan 41-07 removed the first; the other two test the old store only (`LegacyStore`), and plan 41-13 deletes them with it.

**7. The memory test of the plan** (`file_writers_with_16mib_chunks_stay_below_512mib`) is in its own file, `file_writers_memory.rs`, not in `profile_tests.rs`: the peak of the process (`VmHWM`) is the number, and the other tests of `profile_tests` run in the same process. It passes at 462 MiB; no buffer was added.

**8. Ports that changed their check.**
- "No new object" is checked as "the packs do not grow" or "no put" (the front does not tell a new object from a repeat): `prolly` tests, `rehash` tests, `zeros_are_stored_once`, `the_same_content_twice_adds_nothing`, `a_small_splice_reuses_old_nodes` (it walks the trees of the old and the new key).
- `hot_path_put_error_fails_the_next_commit_and_puts_are_synced`: packs of 2 objects, so a put of the store seals a pack; the write of that pack fails with no space.
- `a_write_error_in_the_copy_fails_and_a_rerun_finishes`: packs of 256 KiB for the same reason.
- `packs_that_seal_inside_a_commit`: 64 KiB packs with `max_object` 32 KiB (with the default `max_object` the engine refuses every put, and `empty_root` kept a zero root).
- `a_value_with_the_target_tag_is_written_to_the_copy` is ported as a copy of a KEYED store to a KEYED store (the old test built a store of two hashes).
- `gc/mod.rs` scrub tests: the sorters of the front have fixed sizes, so a test cannot make them spill; the damage helper flips a byte in a pack file of `pack/`.

**9. No `backend-only` token.** The plan said rows with no product user get `backend-only`; `fault-ledger.sh` has no such token, and every kept row has a product test, so none was needed. Ledger rows list the ported metadata and slicefs-cli tests too; each listed test asserts `fired(<switch of the row>) > 0` (asserts were added where a ported test had none).

**10. State files.** `STATE.md`, `ROADMAP.md` and `REQUIREMENTS.md` are not edited (plan rule 1, and the orchestrator's order).

### Tests deleted or renamed

All are in `41-DELETED-TESTS.md` (rows of plan 41-28): `hash_tests.rs` (`a_new_write_hash_keeps_old_objects_readable`, `gc_keeps_live_objects_of_both_hashes`, `an_older_pack_format_is_refused`; and the open-scan half of `an_unknown_hash_tag_is_an_error`), `gc/mod.rs` (`scrub_with_spilling_sorters_reads_each_object_once` renamed `scrub_reads_each_object_once`, `scrub_without_a_temp_folder_is_an_err_and_no_find`), `rehash/mod.rs` (`two_old_keys_of_one_content_merge_their_counts`), `commit_crash_tests.rs` (`a_failed_chunk_store_sync_stops_writes_until_a_remount`, renamed `a_failed_pack_write_fails_the_commit_and_a_root_that_follows_is_durable`: the engine writes the kept pack again, so the next commit returns a durable root). The list was made by comparing the test functions of every changed file with `52f4f71`. No hash, profile or rehash test was deleted without a replacement or a reason.

### Findings, not changed here

- **Read cost of a writable front** (`deferred-items.md`): `Writer::get_many` walks all entries of the open pack for each read, under the `open` lock. Release builds show it in the A/B numbers; plan 41-27 should fix it.
- **Known flake, issue 332:** `commit_timer::a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` failed once in the Linux CI job on a busy runner (see the PR for the re-run).
- **For plan 41-13:** `LOG_SYNCS` and `retry::log` are used by the front; move them before `retry.rs` goes. `io_tests.rs` and `store_tests.rs` still use `MemIo` through `LegacyStore` and go with the old store.

## Known Stubs

None.

## Threat Flags

None new. T-41-52: each ledger product test asserts `fired(switch) > 0`, and the CI ledger step fails on a missing test name. T-41-53: the workspace suite ran in debug with `assert_none_at_least(Rank::Store)`; the one violation is named above.

## Self-Check: PASSED

- `test ! -e scripts/docker-linux-test/upgrade-copy.sh`: true. `grep -c 'fault-ledger.sh' .github/workflows/ci.yml`: 1. `grep -rlI 'MemIo' crates/metadata crates/prolly crates/slicefs-cli | wc -l`: 0. `grep -lI 'MemIo' crates/chunk-store/src/file.rs crates/chunk-store/tests/file_tests.rs | wc -l`: 0.
- Commits c753675, a866894, 2621b76, c86aa8e, e3418d6, 5ab7fd7, e6c7ce4 are ancestors of HEAD.
