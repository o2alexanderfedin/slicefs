---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 03
subsystem: storage-engine, storage, storage-s3
status: complete
tags: [OBJ-05, D-7, R-6, "#524", snapshot-object]
requires: []
provides:
  - "storage_engine::snap_file::{SnapFile, PageCache} (crate-private)"
  - "SharedPacks::snap_copy (default: 1 MiB ranges of snap_read; S3: one streamed GET)"
  - "SnapshotReader is Sync; SnapshotReader::{open_with, with_cache, cache_bytes}"
  - "Tuning::{snapshot_whole_max (64 MiB), snapshot_cache (64 MiB)}"
  - "Stub::seen_by_class (S3 stub test helper)"
  - "pool-bench POOL_BENCH_SNAP=1 mode (read-only mount of a seeded snapshot commit)"
affects: [49-06]
key-files:
  created:
    - crates/storage-engine/src/snap_file.rs
    - crates/storage-s3/tests/fixed_commit_requests.rs
  modified:
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/tests/snapshot.rs
    - crates/storage/src/shared.rs
    - crates/storage-s3/src/lib.rs
    - crates/storage-s3/src/shared.rs
    - crates/storage-s3/tests/common/stub.rs
    - crates/storage-s3/tests/emulator.rs
    - scripts/docker-linux-test/pool-bench.sh
    - scripts/docker-linux-test/run.sh
    - scripts/storage-inventory.sh
key-decisions:
  - "Whole copy of an object <= 64 MiB into a TempScratch file via the new SharedPacks::snap_copy (fixed buffer, one GET on S3)"
  - "Page cache of checked, unpacked pages (FIFO, byte limit) inside SnapshotReader; lock covers only the map"
  - "Default snapshot_cache 64 MiB: 8 MiB thrashed (37-83 MB/s, 8 workers slower than 4); 64 MiB gave 129-1,070 MB/s scaling 1->8"
  - "Ranged open skips the head read (head bytes follow from the tail; tail hash uses the expected head)"
  - "Ranged first read = len/32 (max 4 MiB) so roots > 64 KiB are in the one read"
  - "Snap.packs removed: the pack of a place comes from the dictionary page (SnapshotReader::pack)"
pr: 539
metrics:
  completed: 2026-12-12
actuals:
  tokens: 16543   # 66170 chars / 4 of git diff f86baf2a..fdaac43b -- crates scripts
  tasks: 3
  commits: 24     # git rev-list --count f86baf2a..HEAD; 9 are own (8 + 1 merge), 15 come from the merge of origin/develop
plan_head_before: f86baf2ad6758dd3036fad97f03dd8518130f9bf
plan_head_after: 82eebaabc1bbe77be09afd1301ec66ae63acca7c
---

# Phase 49 Plan 03: One GET for a snapshot commit, no lock over backend reads Summary

A reader of a snapshot commit copies a small snapshot object whole into a local scratch file with one GET (or opens a large one with one ranged GET), serves all lookups from a lock-free page cache, and finds packs from the dictionary pages; the pool bench of a read-only mount went from 6-9 MB/s to 129-1,070 MB/s.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/539 (head 82eebaab, base develop, contains origin/develop 20c35fb4; not merged)
- storage-s3.yml on 82eebaab: https://github.com/o2alexanderfedin/slicefs/actions/runs/49039601436 (success, all 4 jobs; FIXED-COMMIT snap_get=1 pack_table_get=0 on both servers); earlier run on f184773b green on both servers: https://github.com/o2alexanderfedin/slicefs/actions/runs/49035924017
- crash.yml (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49039637609 (mode both, rounds 50)
- `Snap.packs` no longer exists (for plan 49-06): `Snap::place` maps `Loc::pack` through `SnapshotReader::pack(index)`, one dictionary page; the count check against `Commit.packs` is gone. `Commit.packs` itself is unchanged (49-06 removes it).

## Commits

| Hash | Message |
|------|---------|
| 5b986e74 | test(49-03): one snap GET for a small tag (RED) |
| a27cfe49 | feat(49-03): read a small snapshot object whole into a local file |
| 60b4d36a | test(49-03): no lock over a snapshot page read (#524) |
| 256e3662 | test(49-03): one snapshot GET on the S3 servers |
| 56894dac | chore(49-03): pool bench mode for the read of a seeded snapshot commit |
| f184773b | chore(49-03): storage inventory rule for SnapFile::open |
| e73f24b3 | fix(49-03): long roots in the first read; no whole-body time limit |
| fdaac43b | perf(49-03): page cache of a snapshot object 64 MiB by default |
| 82eebaab | Merge origin/develop into feature/49-03-snapshot-reads |

## Request counts

Stub (`fixed_commit_requests`, tag of 2,000 objects + one of 1 MiB, object 152 KB, reader with hold; open + root + all objects):

- before (5b986e74): `header=0 lease=1 other=0 pack_data_get=5 pack_table_get=0 snap_get=4 value=2`
- after: `header=0 lease=1 other=0 pack_data_get=5 pack_table_get=0 snap_get=1 value=2`

Emulators (`fixed_commit_one_get`, run 49035924017 on f184773b): rustfs `FIXED-COMMIT object 150954 bytes: snap_get=1 pack_table_get=0 pack_data_get=4`; versitygw `FIXED-COMMIT object 151523 bytes: snap_get=1 pack_table_get=0 pack_data_get=4`. Counts are backend calls through a counting `SharedPacks` wrapper (the S3 client has no request counters); the HTTP count is from the stub.

## Pool bench (POOL_BENCH_SNAP=1, 16 clients, 16 x 64 MiB + 16 x 250 x 4 KiB, Docker, 32 CPUs; round 1 / round 2)

| workers | before large MB/s | before small reads/s | after large MB/s | after small reads/s |
|---|---|---|---|---|
| 1 | 6.2 / 8.7 | 576 / 501 | 129.4 / 183.1 | 6,525 / 8,734 |
| 4 | 8.0 / 8.0 | 512 / 412 | 620.6 / 878.2 | 11,299 / 12,618 |
| 8 | 7.9 / 6.4 | 489 / 582 | 799.4 / 1,070.0 | 12,780 / 15,038 |

VmHWM: before 14-23 MiB, after 24-27 MiB. Host load before 3-8, after 1-3. Intermediate run with an 8 MiB cache: 36.7/39.3 (1), 82.7/76.6 (4), 68.5/52.7 (8) MB/s; experiment with 64 MiB at 4 and 8 workers: 511.2 and 730.4 MB/s.

## Tests run

- `cargo test -p storage-s3 --test fixed_commit_requests`: RED on 5b986e74 (`snap_get` 4), green after.
- `cargo test -p storage-engine --test snapshot`: 9 passed. RED evidence for Task 2: the three Task 2 tests run on a copy of 5b986e74 (cache-limit part cut, the API did not exist) failed (slow page: timeout; big object: `(3, 0)`; place: 1 read). `long_roots_are_in_the_first_read` failed with `(3, 0)` when `first_read` returned 0.
- Final head before merge (fdaac43b): `cargo test -p storage` (4 binaries ok), `-p storage-engine` (31 ok), `-p storage-s3` (8 ok), `-p slicefs-cli --test seed_snapshot_tests` ok, `-p metadata --test snapshot_tags_tests` ok.
- `cargo test --workspace` (on f184773b): all passed except `storage-cli` `processes::a_directory` (0 reads in its real-time window on a busy host); passed alone; filed #538.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`. `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- After the merge of develop: `cargo build --workspace --all-targets` ok, inventory gate 0.

## Deviations from Plan

1. [Rule 3 - Blocking] `SharedPacks::snap_read` cannot give one GET through a fixed buffer. Added `SharedPacks::snap_copy` (default on `snap_read` in 1 MiB ranges) with an S3 override (one GET, pieces to the caller). Files outside `files_modified`: `crates/storage/src/shared.rs`, `crates/storage-s3/src/lib.rs`, `crates/storage-s3/src/shared.rs`.
2. [Rule 1 - Bug] The ranged open made 2-3 reads (tail, head, roots). The head read is skipped (expected head bytes hashed), and `SnapshotReader::open_with` takes a longer first read (len/32, max 4 MiB) so long roots are in it.
3. [Rule 2] S3 `copy_object` time limit applies per answer and per body piece, not to the whole body (a 64 MiB copy on a slow link would restart from 0 forever).
4. [Rule 1 - Perf] Default `snapshot_cache` raised from 8 MiB to 64 MiB after the bench showed thrash (plan: "if reads do not scale, fix before the PR").
5. Commit order: Task 1 and Task 2 implementation are one feat commit (a27cfe49); the Task 2 test commit follows it. RED evidence is from a copy of 5b986e74 (see Tests run).
6. `pool-bench.sh` had no read-only snapshot mode: added `POOL_BENCH_SNAP=1` (+ `run.sh` env pass-through). `scripts/storage-inventory.sh` got a rule because `SnapFile::open(` matched the `File::open` pattern.
7. Emulator count uses backend calls, not client counters or the server access log (neither available); recorded in the test doc and PR.
8. Crash run: exec-rules say 50 rounds (plan said 10); 50 used.
9. STATE.md, ROADMAP.md and REQUIREMENTS.md were not touched (plan execution rule 1); this SUMMARY is not committed.

## Threat model

T-49-05: local copy checked by the tail hash at open and by the index hash of each page at read; Corrupt opens the object again once (new copy). T-49-06: whole read only up to `snapshot_whole_max`; the copy streams to disk through the backend's pieces (S3) or 1 MiB buffer (default); the page cache has a byte limit.

## Issues filed

- #538 Flaky test: storage-cli processes a_directory has 0 reads on a busy host (label bug).

## Self-Check: PASSED

- crates/storage-engine/src/snap_file.rs, crates/storage-s3/tests/fixed_commit_requests.rs exist on 82eebaab; all commit hashes above are ancestors of 82eebaab.
