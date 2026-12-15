---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 14
subsystem: slicefs (seed), slicefs-cli, storage-engine (writer slot wait), chunk-store (front)
tags: [seed, OBJ-04, parallel, reorder-buffer, backpressure, upload-slots]
status: complete
requires:
  - "49-11: SeedOptions { scratch, name_budget, link_budget }, SeedStats, bounded D-4 walk"
provides:
  - "seed::SeedOptions::jobs (None: seed::default_jobs() = CPU count, at most MAX_DEFAULT_JOBS = 8)"
  - "seed::SeedStats { workers, jobs_in_flight_high_water, reorder_high_water }"
  - "seed::SeedHooks { before_open, walk_full, thread_end } (seed::OpenHook)"
  - "slicefs seed --jobs N (u16, at least 1)"
  - "storage_engine::Writer::wait_for_slots(), Writer::slot_waits()"
  - "chunk_store::ChunkStore::wait_for_upload_slots()"
affects: [49-16, 49-17, 566]
tech-stack:
  added: []
  patterns: ["walk thread -> bounded op channel -> apply thread (this thread) in walk order; N workers over a shared job receiver; a window of 2N slots (sync_channel) from dispatch to apply; reorder buffer of (seq -> key, size)", "seen-set SpillMap<16, 0> in the walk + key -> stored inode SpillMap<16, 8> in apply (budget 2/5 and 3/5)", "writer backpressure: untimed slot wait (as flush) for batch writers"]
key-files:
  created:
    - crates/slicefs-cli/tests/seed_parallel_tests.rs
  modified:
    - crates/slicefs/src/seed.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/tests/seed_existing_tests.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/seal.rs
    - crates/chunk-store/src/engine.rs
    - docs/user/README.md
    - scripts/storage-inventory.sh
decisions:
  - "Default --jobs = CPU count, at most 8 (planner choice, reversible)"
  - "Window = 2 * jobs files from dispatch to apply (slot tokens in a sync_channel); ops channel 2 * jobs + 64; job and result channels unbounded but held to the window by the slots"
  - "A seed's writers wait for a free upload slot with no time limit (Writer::wait_for_slots, as flush); the mount keeps slot_wait + Busy. Replaces a 60-try busy retry (coordinator: cure the cause)"
  - "Hard-link maps split the link budget: walk seen-set 2/5, apply map 3/5; SeedStats::links reports the apply map"
  - "Scratch default not changed (temp_dir()/slicefs-seed): the new walk map writes anonymous temp files (tempfile_in), so it leaves nothing after a crash; the 49-11 costs (shared host, tmpfs, sorter leftovers) stay open"
  - "A worker panic becomes an error of that file (catch_unwind), so the apply thread never waits for a result that never comes"
metrics:
  duration: "about 1 h 45 min (first commit 20:51 local, PR 22:30)"
  completed: 2026-12-12
estimate:
  tokens: 110000
  tasks: 3
actuals:
  tokens: 14952   # chars/4 of git diff 4ff7f329..bc4447a5 (own commits, before the develop merge)
  tasks: 3
  commits: 28     # git rev-list --count 4ff7f329..HEAD; 8 first-parent (7 own + 1 merge), 20 came with the merge of develop
plan_head_before: 4ff7f3292f42a317d01fbb6a652308e44991d179
plan_head_after: af31d0f0c388ebd6997054dda90c54a034185289
pr: 568
issue_filed: 566
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49077335981
---

# Phase 49 Plan 14: seed --jobs N parallel chunking Summary

`slicefs seed --jobs N` chunks and stores N files at the same time: one walk thread lists the tree in order, N std-thread workers stream files through `content::put_reader`, and the apply thread makes every metadata change in walk order through a reorder buffer (`apply_in_order`), so the root ID is the same at any N; at most 2 * N files are in flight, a file error stops the seed with its path and joins every thread, and the seed's writers now wait for upload slots (backpressure) instead of failing with Busy.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/568 (base develop, head `af31d0f0c388ebd6997054dda90c54a034185289`, contains origin/develop `633950df`). Part of #281. Not merged.
- Issue filed: #566 (performance): each put makes a new zstd context; owner prefers a bounded object pool (section "Proposed fix" in the issue).
- Crash run (optional, dispatched once, not waited for): run 49077335981, `mode=both rounds=50`.

## Commits (first parent)

| Task | Commit | Message |
|---|---|---|
| 1 RED | 78ea6eaa | test(49-14): same root at 1 and 8 jobs (RED) |
| 1 GREEN | 105a72b6 | feat(49-14): parallel chunking in seed (OBJ-04) |
| 2 RED | 24edf8da | test(49-14): a held file and a file error in parallel seed (RED) |
| 2 GREEN | 05aa2c55 | feat(49-14): bounded jobs and a clean stop in parallel seed |
| clippy | 699f0f97 | style(49-14): clippy: a type for the open hook, is_multiple_of |
| docs | 27a6fc6d | docs(49-14): seed --jobs in the user guide and the seed module text |
| cure | bc4447a5 | fix(49-14): a seed waits for a free upload slot; no busy retry |
| merge | af31d0f0 | Merge remote-tracking branch 'origin/develop' |

## Timing (Task 3; release build; 1 GiB = 2,000 files of 512 KiB random bytes; Intel Xeon W-3245, 16 cores / 32 threads)

Root IDs equal: a second seed of the same tree with `--name t` at the other job count printed "note: the tag t exists with the same tree; nothing was made" (macOS both ways, Linux disk once).

| Place | `--jobs 1` (s) | `--jobs 8` (s) |
|---|---|---|
| macOS, APFS (host load average about 20) | 9.3, 12.5, 19.3 | 6.8, 6.3, 21.0 |
| Linux Docker, store on VM disk | 14.8, 14.8, 14.7, 12.6, 13.0 | 13.0, 13.9, 12.1, 12.2, 11.4 |
| Linux Docker, store on tmpfs | 13.9, 12.0, 10.9 | 10.9, 11.1, 10.2 |

Bottleneck (measured with temporary counters, not committed; Linux tmpfs): at 1 job zstd compress was 6.8-7.1 s of 12.1-12.3 s; at 8 jobs compress summed 52-56 s over the threads (7-8x slower per call; system time 5.5 s -> 12 s); upload of packs 1.2-2.1 s; hash 0.5-0.7 s; upload-slot wait 0 s. A larger window (64 * N) gave no change. A thread-local zstd Compressor sketch gave 6.2-7.6 s at 1 job and 2.9-3.1 s at 8 jobs. The fix is in storage-engine `pack::compress` and outside this plan: #566 (owner: bounded pool, not thread-local).

## Tests

- `cargo test -p slicefs-cli --test seed_parallel_tests --test seed_facts_tests --test seed_existing_tests` (Task 1 verify): 3 passed; 5 passed, 1 ignored (needs root); 8 passed.
- `cargo test -p slicefs-cli --test seed_parallel_tests` (Task 2 verify): `test result: ok. 3 passed; 0 failed`.
- `cargo test -p storage-engine --test seal`: 14 passed (new `a_writer_that_waits_for_slots_gives_no_busy`).
- At the merged head (develop 633950df merged): `cargo test -p storage-engine --no-fail-fast` 289 passed, 0 failed, 2 ignored; `-p chunk-store` 146 passed, 0 failed, 3 ignored; `-p slicefs` 582 passed, 0 failed; `-p slicefs-cli` 1129 passed, 0 failed, 14 ignored (77 results).
- `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests`: 4 + 0 (5 ignored) + 5 passed.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok` (at the merged head).
- `scripts/storage-inventory.sh --self-test` / `--gate`: exit 0; `scripts/time-inventory.sh --gate`: exit 0.
- `cargo test --workspace` was not run as one command (Task 3 verify): the four changed crates were run in full; the other crates are unchanged by this plan.
- The `seed-root` Docker run was not repeated: the raw-name case of the tracer is skipped on APFS with a NOTE line; the Linux timing runs seeded raw-name-free trees.

## TDD Gate Compliance

- Task 1: RED 78ea6eaa failed on `(workers) (0, 0) != (1, 8)` (stub fields). GREEN 105a72b6.
- Task 2: RED 24edf8da failed on "the first file was held: 0 != 1" and on the missing error (stub hooks). GREEN 05aa2c55.
- Slot cure: with the busy retry removed, `a_long_first_seed_keeps_its_packs` and `a_long_seed_into_a_store_with_data_keeps_its_packs` failed with "waited 10 s for a free upload slot" (2 of 2 runs); with `wait_for_slots` they pass (3 runs). The engine test fails with `Busy(10s)` without `w.wait_for_slots()` (3 of 3 runs) and passes with it.

## Deviations from Plan

1. **[Rule 1 - Bug] Busy store with 8 workers.** Found in Task 1: 8 workers share 2 upload slots (`seals_in_flight: 2`); a put gave Busy after `slot_wait` (10 s), and the long-seed tests (the `after_file` hook moves a ManualClock while workers wait) failed. First cure was a 60-try retry of the file (in 105a72b6); on coordinator direction it was replaced in bc4447a5 by an untimed slot wait for the seed's writers (`Writer::wait_for_slots`, `ChunkStore::wait_for_upload_slots`; as `flush`). Files outside `files_modified`: storage-engine writer.rs and tests/seal.rs, chunk-store engine.rs.
2. **[Rule 3] `seed_existing_tests.rs`**: its `SeedHooks { .. }` literal needs `..SeedHooks::default()` for the new hook fields.
3. **[Rule 3] `scripts/storage-inventory.sh`**: `store_file` replaces `seed_file`/`seed_symlink` in the not-storage list of seed.rs.
4. **[Rule 2] Paths in errors**: `symlink_metadata` and `read_link` errors of the walk now name the path, as the file errors do.
5. **Tracer tree sizes**: 2,000 files of 0 to 300 KiB with most files small (every 50th is large), so the debug test runs in about 5 s; plus nested dirs, two hard links, a symlink and a raw name (skipped on APFS with a NOTE).
6. **Timing tree**: 2,000 files of 512 KiB (1 GiB) as the plan says; extra Linux Docker timings and the bottleneck measurement were added (coordinator request).
7. **Crash run**: `rounds=50` (owner exec rules), not 10 (plan text).
8. **Process**: branch `feature/49-14-seed-jobs` (owner rules, not the `agent-*` allow-list); STATE.md, ROADMAP.md and REQUIREMENTS.md not updated (plan rule 1); this SUMMARY is in the main checkout and not committed.

## Known Stubs

None.

## Issues filed

- #566 (label performance): storage-engine: each put makes a new zstd context; this uses most of the seed time and prevents faster `seed --jobs`. No flaky test was seen.

## Threat Flags

None beyond the plan. T-49-32 (order) is mitigated by `apply_in_order` and the 1-vs-8 root test; T-49-33 (unbounded queues) by the 2N slot window, the bounded op channel and the held-worker high-water test; T-49-SC: no package added.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/seed_parallel_tests.rs (`fn the_root_id_does_not_depend_on_jobs`: 1, `fn a_file_error_stops_the_seed`: 1), crates/slicefs/src/seed.rs (`fn apply_in_order`: 1).
- FOUND commits 78ea6eaa, 105a72b6, 24edf8da, 05aa2c55, 699f0f97, 27a6fc6d, bc4447a5, af31d0f0 on the PR head.
