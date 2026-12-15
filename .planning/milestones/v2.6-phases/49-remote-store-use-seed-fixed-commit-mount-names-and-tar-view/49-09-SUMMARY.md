---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 09
subsystem: slicefs, slicefs-cli, docker-linux-test
tags: [OBJ-05, D-7, R-7, R-8, CORR-02, kernel-cache]
status: complete
requires: [49-01, 49-03]
provides:
  - "slicefs::filesystem::FIXED_TTL (365 days, pub)"
  - "SliceFsFilesystem::{set_fixed, is_fixed, open_flags, opendir_flags}"
  - "Stub::seen_with_class (S3 stub test helper)"
  - "scripts/docker-linux-test/tag-cache.sh; run.sh tag-cache (also in smoke and all)"
affects: [49-20]
key-files:
  created:
    - crates/slicefs-cli/tests/fixed_commit_mount_tests.rs
    - scripts/docker-linux-test/tag-cache.sh
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/mount.rs
    - crates/storage-s3/tests/common/stub.rs
    - scripts/docker-linux-test/run.sh
    - .github/workflows/ci.yml
decisions:
  - "FIXED_TTL = 365 days (planner choice, not Duration::MAX)"
  - "opendir of a fixed mount replies FOPEN_KEEP_CACHE | FOPEN_CACHE_DIR (KEEP_CACHE keeps the listing over opens)"
  - "The S3 test counts the GETs of the pack of the store header object as header requests (owner question: D-7 'no pack-table read' vs the header object in a pack)"
  - "No mount.rs change for R-8: a tag mount takes no store lock and writes only its hold lease"
metrics:
  completed: 2026-12-12
actuals:
  tokens: 10400   # 41667 chars / 4 of git diff origin/develop...ac1f8cd1
  tasks: 3
  commits: 13     # git rev-list --count 594f7401..HEAD; 6 own (5 + 1 merge), 7 come from the merge of develop (#548)
plan_head_before: 594f7401384d4a8a2d17c1d2a1fb76a2c34a4921
plan_head_after: ac1f8cd1b0e1d817e21f753fc696816278fd99d1
---

# Phase 49 Plan 09: Kernel cache with no expiry for a fixed-commit mount Summary

A tag or pin mount replies with a 365-day TTL, `FOPEN_KEEP_CACHE` on open and `FOPEN_KEEP_CACHE | FOPEN_CACHE_DIR` on opendir; on the S3 stub its open makes one snapshot GET and no pack-table GET of the commit; it takes no store lock and writes only its hold lease; Linux FUSE shows a second cat/stat/ls with no read, getattr, lookup or readdir request.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/550 (head ac1f8cd1b0e1d817e21f753fc696816278fd99d1, base develop, contains origin/develop bcd309df; not merged; CI pending at the last look). Part of #281.
- Crash run (optional, mode both, rounds 50, not waited for, on b957c066; later: one test commit and a develop merge): https://github.com/o2alexanderfedin/slicefs/actions/runs/49058779637

## Commits

| Hash | Message |
|------|---------|
| 319263bb | test(49-09): fixed-commit mount open and cache flags (RED) |
| 5a7022c0 | feat(49-09): kernel cache with no expiry for a fixed-commit mount (OBJ-05) |
| 8308fdd9 | test(49-09): no store lock for a fixed-commit mount; ro_compat refusal (R-8, CORR-02) |
| b957c066 | test(49-09): Linux FUSE check of the tag mount cache |
| 52b51531 | test(49-09): the header pack GETs of the open are header reads only (D-7) |
| ac1f8cd1 | Merge remote-tracking branch 'origin/develop' (#548) |

## Request counts (S3 stub, `a_tag_mount_opens_with_one_snapshot_get`, real `mount::start --root v1`)

```
requests of one header read: header=2 lease=0 other=0 pack_data_get=1 pack_table_get=1 snap_get=0 value=0
requests of the open of the mount: header=20 lease=1 other=3 pack_data_get=0 pack_table_get=0 snap_get=1 value=4 (header reads: 5)
requests of the listing and the reads: header=0 lease=0 other=0 pack_data_get=29 pack_table_get=0 snap_get=0 value=0
```

The first measurement (stub classes only) showed `pack_table_get=5` at open: all 5 are reads of the store header object (tag `sys/format` points to an object in pack `49/1e49...`), one per header read. The test now takes the header pack key from one isolated `header::check` and counts its GETs as `header`. Owner question (D-7 says "no pack-table read"; the header object is in a pack): stated in the PR. The test also asserts that the header-pack GETs of the open equal header reads x pack GETs of one header read (10 = 5 x 2), so no commit read hides in `header`. The 5 header reads per open are issue #547 (callers: start, check_writable, open::ref_map via mount_target::resolve, store_io_read_held, load_read_only_at; traced).

## Docker output (Linux FUSE, `run.sh tag-cache`, round 2 is 3 s after round 1)

```
  tag-clone: ok
  round1-cat: ok
  round1-cat-big: ok
  round1-stat: ok
  round1-ls: ok
  round1 requests: read=6 getattr=1 lookup=2 readdir=2 open=2
  round1-read-seen: ok
  round1-readdir-seen: ok
  round2-cat: ok
  round2-cat-big: ok
  round2-stat: ok
  round2-ls: ok
  round2 requests: read=0 getattr=0 lookup=0 readdir=0 open=2
  round2-no-read: ok
  round2-no-getattr: ok
  round2-no-lookup: ok
  round2-no-readdir: ok
  gc-beside-mount: ok
  after-gc-read: ok
  unmount: ok
  daemon-exit: ok
```

`run.sh smoke`: exit 0, 69 steps ok, 0 FAIL (mt-linux, dedup-probe, roots-smoke, tag-cache; same round counts). Docker runs used their own target volume (`SLICEFS_TARGET_VOL=slicefs-target-49-09`).

macOS FUSE-T: not tested with the new TTL and flags (exec rules: FUSE only in Docker; research pitfall 8). No CI job mounts a tag on FUSE-T (macos-mounts.yml and fuse-t-smoke.yml use no --root).

## R-8 / CORR-02 results

- Writable store, tag mount: `store_lock_held` false, `lock_read_mount` succeeds, `refuse_beside_readers` ok, `gc_report` of a second App on the same ManualClock runs; the open adds exactly one store record, under `lease/` (host-local `local/` and `ctl/` left out). Tag deleted during the mount: two collector rounds more than `expire` apart free 0 packs, `big.bin` reads; control after stop: the collector frees the pack.
- The host-local `ctl/server.lock` and `ctl/mounted.lock` stay for a tag mount (not the store lock), so a second mount of one store on one host stays refused.
- ro_compat store: `--root v1` refused with today's exact text, store records unchanged; the read-only branch mount holds the shared store lock (freed at stop) and adds one `lease/` record.
- No mount.rs change was needed for Task 2.

## Tests run

- `cargo test -p slicefs-cli --features s3 --test fixed_commit_mount_tests`: 4 passed. RED (319263bb, src reverted): build failure, 16 errors (`FIXED_TTL`, `is_fixed`, `open_flags`, `opendir_flags` missing). The one-GET part was not RED by itself (49-03 already gave one GET).
- `cargo test -p slicefs-cli --test fixed_commit_mount_tests --test mount_roots_tests`: 3 and 11 passed.
- `cargo test --workspace --no-fail-fast`: 2069 passed, 1 failed (`stress_harness::crash_replay_matches_apply`, issue #549; 3/3 alone), then the 1800 s limit cut the run in `write_log_replay_tests`. Rest by crate: `write_log_replay_tests` 34, `write_path_tests` 23, `-p storage-s3`, `-p storage-engine`, `-p storage`, `-p slicefs-traits` ok; `-p storage-cli` `processes::a_directory` failed once (known #538, comment added), passed alone.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`. Clippy with `--features s3` on the test file: no warning.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.

## Deviations from Plan

1. [Rule 1 - test design] The first S3 count showed `pack_table_get=5`; these are store header reads, not commit reads. The test classifies the header pack GETs as `header` (key taken from an isolated header read). Owner question in the PR; 5 header reads filed as #547 (fix needs signature changes in open.rs, content.rs, mount_target.rs, so not in this PR).
2. The test uses the real `mount::start` (no kernel) instead of re-assembling `store_io_read_tag` + `load_read_only_at`, and an in-process test `Backend` with `Login::Keys` for the stub (the main S3 backend uses the process-wide AWS login chain).
3. Files outside `files_modified`: `crates/storage-s3/tests/common/stub.rs` (`seen_with_class`), `.github/workflows/ci.yml` (the `--features s3` step runs the new test file; no CI job ran it before).
4. `run.sh`: tag-cache added to `all` too (CI runs `all`), not only to `smoke`.
5. tag-cache.sh: round 2 waits 3 s (longer than the 1 s TTL) and also checks `lookup`, so getattr/lookup = 0 proves the long TTL; positive control that round 1 has read and readdir requests.
6. Task 1 and Task 2 tests are in the RED commit; the Task 2 commit only adds a listing check (no mount.rs change needed).
7. macOS FUSE-T step skipped (FUSE only in Docker).
8. Crash run with 50 rounds (exec rules), plan said 10.
9. STATE.md, ROADMAP.md, REQUIREMENTS.md not touched; this SUMMARY is not committed.

## Issues filed

- #547 A mount open on S3 reads the store header 5 times (enhancement).
- #549 Flaky test: stress_harness crash_replay_matches_apply, the log after the last cut is empty (bug).
- #538 (existing): comment that it was seen again.

## Known Stubs

None.

## Self-Check: PASSED

`git merge-base --is-ancestor` FOUND for 319263bb, 5a7022c0, 8308fdd9, b957c066 (and 52b51531, ac1f8cd1 is HEAD); both created files FOUND. After the develop merge: fixed_commit_mount_tests (s3: 4 passed; no feature: 3 passed), mount_roots_tests 11 passed, inventory gate 0.
