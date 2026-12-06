---
phase: 41-mount-slicefs-on-the-new-store
plan: 22
subsystem: metadata, slicefs-cli, storage-engine
tags: [scrub, stats, statfs, engine, bounded-memory, INT-02, INT-07]
requires: [41-21]
provides:
  - "metadata::scrub_walk: scrub_commit, scrub_with, Finding, Problem, ScrubCounts, Limits, MAX_VISITED"
  - "slicefs scrub on the engine: one reader (with a hold) for each distinct commit; Damaged.via names the refs that reach a bad object"
  - "storage_engine::Reader::len_of (length of an object from the pack table, no read)"
  - "stats, gc and rehash size the store from SharedPacks::each (gc::store_usage, gc::StoreSize)"
  - "filesystem::StoreSpace (statfs of a directory store)"
  - "metadata::gc deleted; verify_closure moved to metadata::closure"
affects: [41-23, 41-25, 41-27]
key-files:
  created:
    - crates/metadata/src/scrub_walk.rs
    - crates/metadata/src/closure.rs
    - crates/metadata/tests/scrub_walk_tests.rs
    - crates/metadata/tests/scrub_walk_tree_tests.rs
    - crates/metadata/tests/scrub_walk_memory_tests.rs
  modified:
    - crates/slicefs-cli/src/{scrub,stats,gc,rehash,filesystem,cli}.rs
    - crates/metadata/src/{lib,names,store}.rs
    - crates/storage-engine/src/reader.rs
    - crates/slicefs-cli/tests/{scrub_report_tests,gc_cli_tests,statfs_tests}.rs
    - crates/storage-engine/tests/writer_get.rs
    - scripts/fault-ledger.tsv
    - docs/user/scrub.md
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
  deleted:
    - crates/metadata/src/gc/mod.rs
status: complete
actuals:
  tokens: 33000   # chars/4 over the realized diff of crates, scripts, docs and 41-DELETED-TESTS.md (about 133,000 chars including the deleted file)
  tasks: 3
  commits: 6      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: ef93e992edc985cdfb83086713b7442b7a3f56e8
plan_head_after: c0a53c30fbdbfdda8cfeb996a4d689ac54d9324d
---

# Phase 41 Plan 22: Scrub, stats and store size on the engine; delete `metadata::gc`

`slicefs scrub` now walks the commit of each ref with the links of `SliceRefs` and a bounded memory. `stats`, the store size of `gc` and `rehash`, and `statfs` use the engine. The old metadata mark module is gone. Branch `feature/41-22`, worktree `slicefs-41-22`. The PR is not merged here.

## What was built

1. **Task 1 (tracer): scrub names the ref.** `metadata::scrub_walk::scrub_commit(reader, refs, scratch, f)` walks one commit depth first. Node objects (commit, root record, the five map trees, manifest pages, SFM1 nodes) are read in batches that a byte budget bounds (`Reader::len_of` gives the length before the read). A set of visited node IDs (at most 1,000,000; when full it is emptied and a node seen again is walked again) keeps shared nodes from being read twice. Chunk IDs never enter that set: they go to an `object_core::extsort` sorter in `<store>/local/scratch/scrub` (4 MiB of RAM), and the unique chunks are then read in sorted batches. The walk renews the hold every 10 s. A lost hold stops the scrub with an error and is never a finding. A batch that fails is read again object by object, so one bad object does not hide its neighbours. `slicefs scrub` opens one reader for each distinct commit (the head of the branch, then each ref), with a hold only when the store can be written. `Damaged.via` (JSON list, and a `via <label>` line in the text) names the refs that reach the object. Test: `scrub_names_the_ref_of_a_damaged_object` (red first, then green).
2. **Task 2: bounded memory, `metadata::gc` deleted.** The file `gc/mod.rs` is removed. `verify_closure` (used by `RefMap` before it names an older commit) moved unchanged to `metadata::closure` with its two tests. Dead code that only the old scrub used (`for_each_referenced_lenient`) is removed. Ledger rows follow the move. New tests: `scrub_reads_each_shared_chunk_once` (64 shared 64 KiB chunks under 200 nodes: bytes read below 2 times the pack bytes), `a_missing_object_is_missing_not_damaged`, `an_io_error_is_io` (all reads fail, and one read fails at each point), `a_damaged_chunk_is_damaged_and_the_others_are_read`, `a_lost_hold_stops_the_scrub_and_is_no_finding`, `the_walk_renews_the_hold`, `a_small_visited_set_walks_a_node_again_and_misses_nothing`; on real SliceFS trees, `the_walk_reads_the_same_objects_as_the_engine_walk` (against `storage_engine::walk`) and damage in a chunk, a map node, a manifest page and an SFM node; `scrub_memory_does_not_grow_with_the_object_count`; and `scrub_checks_a_sha256_store_with_16mib_chunks` (SHA-256, 1/4/16 MiB chunks, clean and with one damaged chunk).
3. **Task 3: stats, size and statfs.** `gc::store_usage` returns `StoreSize { bytes, packs }` from `SharedPacks::each`; `stats` uses it (no `read_dir` left in `stats.rs`); `stats` keeps its `Store format` line. `filesystem::StoreSpace::Dir` holds the `statvfs`/`statfs(2)` code for a directory store (plan 41-25 adds the S3 case).

## Deviations and decisions

1. **[Rule 3] `Reader::len_of`** (storage-engine, public, with `a_reader_tells_the_length_of_an_object_without_a_read`). A commit reader returns `Error::Corrupt` for an object in no pack, a pack that is gone, and a hash mismatch, so Missing and Damaged cannot come from the error variant. `len_of` tells "no pack has it" (Missing) from "a pack has it and the bytes are wrong" (Damaged), and gives the length for the byte budget of a batch. A pack file that is gone shows as Damaged with the engine text ("pack ... is gone"), not as Missing.
2. **`Finding.via` is the commit object (hex)**, filled by `scrub_commit`; `slicefs scrub` maps it to the ref labels. The plan only named the field. `Finding` also has `detail` (the engine text).
3. **`ScrubCounts { nodes, chunks }`** (method `objects()`) replaces `{ values, objects }`: after the visited set is emptied a node can count twice, so the count is "objects read", not "unique objects".
4. **`objects_verified` and the cost of many refs.** Refs on the same commit are walked once. Two different commits that share objects read them once for each commit, so a store with N distinct commits costs N walks (the old scrub de-duplicated all roots in one pair of sorters). The plan chose this design (per-ref reader). The JSON field `objects_verified` is now a sum over commits.
5. **Report shape.** Kept: text, JSON fields, kinds `missing`, `damaged`, `I/O`, `unreadable metadata`, the `live` label, the path pass. Added: `damaged[].via` (and a `via` line). Removed: the kind `unknown hash` (an ID of another hash cannot be in a pack of this store, so it is `missing` or `damaged`). A damaged map node is now a bad object with its ID and `via` (before, it was an error line); the error-line cap test moved to `the_error_lines_have_a_cap_and_a_last_line_with_the_count` (row in `41-DELETED-TESTS.md`).
6. **stats fields removed.** `physical_disk_bytes` and `host_disk_bytes` (allocated blocks of the folder) are gone: the engine pack list has lengths, not blocks, and an S3 store has no blocks. `packs` (the pack count) is added. The `CAS bytes` line keeps its text up to the byte count; scripts that parse it still work (the byte count in parentheses comes first). The line `store disk usage:` of `gc` and `rehash` now says `(N packs)` where it said `(N allocated)`; `gc_cli_tests` was changed for it.
7. **Files outside the plan list:** `names.rs`, `store.rs`, `cli.rs` (the exit help of scrub named the old `gc-tmp` folder), `rehash.rs` (uses the new `store_usage`), `scripts/fault-ledger.tsv` (two rows named `gc/mod.rs`), `docs/user/scrub.md`, `storage-engine` (deviation 1). Plan files that do not exist at this HEAD and were not touched: `gc_tests.rs`, `gc_prolly_tests.rs`, `gc_prolly_memory_tests.rs`, `ref_race_tests.rs`, `ref_scale_bench.rs`, `pin_expiry_tests.rs` (no reference to `metadata::gc`). `scripts/docker-linux-test/verify-phases.sh` needed no edit: its scrub steps check only exit status.
8. **Branch and trailer.** The plan names the branch `feature/41-22-scrub-stats-on-engine`; the order gave `feature/41-22`. The PR is not merged (order). Trailer is `Claude Opus 5.5` (owner rule). The `agent-*` branch-name check of the commit protocol was skipped (as in plans 41-21 and 41-35).
9. **TDD.** The tracer test was written and seen red first. The engine test and the walk tests were written after `scrub_walk.rs` (they passed at the first run; I checked the shared-chunk, memory and damage tests catch a missing dedup or set by reading them against the code, not by a mutation run). The stats and statfs tests: the pack-list stats test and the `gc_cli_tests` line were red first; the statfs test is a characterization test of the existing behaviour (it passed before the move).

## Tests

| Run | Result |
|---|---|
| Host `cargo test --workspace --no-fail-fast` (head `6f409f1`) | 2221 passed, 0 failed, 29 ignored, exit 0 |
| Docker `run.sh all` (workspace, vendored fuser, `mt-linux`, `dedup-probe`, `roots-smoke`), head `c0a53c3` | exit 0: 2335 passed, 0 failed, 29 ignored |
| Docker `run.sh verify` | `RESULT verify-phases: PASS`; all four scrub steps ok; `ok kill-remount 61 ms`; daemon VmHWM 104 MiB (cap 512) |
| Docker `COVERAGE_FLOOR=95.00 run.sh coverage` | `COVERAGE tests workspace=95.28` (metadata 96.16, storage-engine 96.01, slicefs-cli 94.04), `COVERAGE floor=95.00 result=ok`, merged 95.28 |
| `scripts/safety/clippy.sh` (1.100.0) | `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok` |
| `check-daemon.sh`, `fault-ledger.sh --strict`, `--self-test` | `DAEMON ok`, `LEDGER ok rows=22 kept=20 retired=2 pending=0`, `LEDGER self-test ok` |

Memory (Docker, Linux): `SCRUB_MEMORY objects=2000000 grew_kib=8292` (the process grew by 8 MiB during the scrub of 2,000,000 objects; bound 64 MiB, measured with `VmHWM` after a reset through `clear_refs`). `slicefs scrub` of a store with 40 files of 8 MB and 3,000 small files: peak 16.4 MiB, `Objects verified : 38591`. Peak RSS of the mount in `verify`: 104 MiB, below the 512 MiB gate. The two Boost mount runs were not made (by hand or on main).

The known flaky test `a_remount_after_a_kill_needs_no_machine_id` did not fail in any run here (host and Docker); `ok kill-remount 61 ms` in `verify`.

## Tests deleted

Rows `41-22` of `41-DELETED-TESTS.md`: the five unit tests of `metadata::gc` (`scrub_objects`) and the error-line half of `scrub_reports_a_damaged_directory_tree_as_unreadable_metadata`. No SHA-256, BLAKE3, chunk-profile or rehash test was deleted. The two `verify_closure` tests were moved, not deleted.

## Docs (owner rule: through the plain-writing skill)

`docs/user/scrub.md` (the check pass, temp files, memory, the `via` line and field, the kinds) and the exit help in `cli.rs`. I invoked `af:plain`; its output was a rewrite of the instruction text I passed, not of the page, so I wrote the page text by hand to the same rules (short sentences, no `-ing` forms, no idioms). The other sections of the page (for example "What to do after damage") still describe the old GC model and stay as they were.

## Not done, and why

- **Boost runs on real Boost data** (hours, by hand or main).
- **`crash kill|stop`, `two-machine.sh`** were not run: this plan changes only the offline report commands.
- **Scrub of a store with very many distinct commits** costs one walk for each commit (deviation 4). A shared-object de-duplication across commits would need one sorter for all commits and a reader that reads any commit's packs.
- **A pack file that is gone** shows as `damaged`, not `missing` (deviation 1).
- **`docs/design/*` mentions of `metadata::gc`** (historic design text) are not changed.

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-40: `scrub_memory_does_not_grow_with_the_object_count` (8 MiB for 2,000,000 objects). T-41-41: `an_io_error_is_io` and `a_missing_object_is_missing_not_damaged`; each finding names its refs (`via`). A lost hold is no finding (`a_lost_hold_stops_the_scrub_and_is_no_finding`). New surface: a scrub of a writable store now writes one lease record for each commit (the hold); it removes it at the end.

## Self-Check

- Files exist: `crates/metadata/src/scrub_walk.rs`, `crates/metadata/src/closure.rs`, the three `scrub_walk*_tests.rs`; `crates/metadata/src/gc/mod.rs` does not; `grep -c 'pub fn scrub_commit' crates/metadata/src/scrub_walk.rs` is 1; `grep -c 'scrub_commit' crates/slicefs-cli/src/scrub.rs` is at least 1; `grep -c 'pub mod gc' crates/metadata/src/lib.rs` is 0; `grep -c read_dir crates/slicefs-cli/src/stats.rs` is 0.
- Commits `85d19cd`, `7494e96`, `46b234c`, and the three after them are in `git log`.

## Self-Check: PASSED
