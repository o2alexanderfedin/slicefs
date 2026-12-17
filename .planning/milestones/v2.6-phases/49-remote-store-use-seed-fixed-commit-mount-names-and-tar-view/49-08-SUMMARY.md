---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 08
subsystem: tar view
status: complete
tags: [tar, canonical-walk, spill-map, hard-links, D-3, D-4, Q-49-2, OBJ-07]
requires:
  - "49-02: slicefs::tar::canon (TarEntry, EntryKind, header_bytes, padding, END_BLOCKS)"
  - "49-05: DictMetadataStore::for_each_dir_entry_after_name, link_name, create_directory_name"
provides:
  - "slicefs::tar::tree: walk_tree, walk_tree_with, WalkOptions, WalkStats, WalkError, TarSink, StreamSink, rdev_numbers"
  - "slicefs::spill_map: SpillMap<K, V>, SpillStats, MAX_RUNS"
affects: [49-11, 49-17]
tech-stack:
  added: []
  patterns: ["stack walk with one resume name per level; listing resumes after the child directory", "level-merged sorted runs with an in-RAM key range per run"]
key-files:
  created:
    - crates/slicefs/src/tar/tree.rs
    - crates/slicefs/src/spill_map.rs
    - crates/slicefs/tests/tar_tree_tests.rs
  modified:
    - crates/slicefs/src/tar/mod.rs
    - crates/slicefs/src/lib.rs
    - scripts/storage-inventory.sh
decisions:
  - "SpillMap merges by level: more than 8 runs of one level make one run of the next level (merge-all at more than 8 is quadratic)"
  - "walk_tree_with takes WalkOptions { scratch, link_budget }; walk_tree uses std::env::temp_dir() and 64 MiB"
  - "rdev decode = Linux new_decode_dev: major = (rdev & 0xfff00) >> 8, minor = (rdev & 0xff) | ((rdev >> 12) & 0xfff00)"
metrics:
  duration: "about 2 h 40 min"
  completed: 2026-12-12
actuals:
  tokens: 15150   # chars/4 of the diff of the plan files (src, tests, script)
  tasks: 3
  commits: 18     # git rev-list --count plan_head_before..HEAD; 8 are first-parent commits of this plan (7 + 1 merge), 10 came in with the merge of develop (#539)
plan_head_before: 20c35fb4d7d462649590ebebacebb3d936812571
plan_head_after: 63eaf6143b5c09417303c1be4594a6e9e087c12f
pr: 545
crash_run: none
---

# Phase 49 Plan 08: Canonical tar walk of a stored tree Summary

A stack walk of a stored tree gives the canonical tar v1 bytes to a `TarSink` (depth first, names in byte order, one resume name per level), with hard links through a bounded-RAM `SpillMap`, raw byte names, FIFOs, skipped sockets, and devices by the Linux `new_encode_dev` rule (Q-49-2).

- PR: #545 (https://github.com/o2alexanderfedin/slicefs/pull/545), base develop, head `63eaf614`, branch `feature/49-08-tar-tree-walk`. It contains `develop` at `817024a4`. Not merged.
- Crash run: not dispatched. It is optional (owner, 2026-12-10); the exec rules name it for lease/GC/journal/commit/shutdown/store wiring/mount/pool code, and this plan touches none of it.
- Task 3: done (Q-49-2 answered in 49-OWNER-DECISIONS).

## Commits (first parent)

| Task | Commit | Message |
|---|---|---|
| 1 RED | c666f49c | test(49-08): stored tree to canonical tar (RED) |
| 1 GREEN | dcdeddf1 | feat(49-08): canonical tar walker of a stored tree |
| 2 RED | 0c7df1e6 | test(49-08): hard links, symlinks, FIFOs, raw names; SpillMap (RED) |
| 2 GREEN | 2569a15f | feat(49-08): hard links, symlinks and FIFOs in the canonical walk; SpillMap |
| 3 RED | 51e48e2e | test(49-08): devices by the rdev rule of Q-49-2 (RED) |
| 3 GREEN | 8a0476f1 | feat(49-08): devices in the canonical walk (Q-49-2) |
| T-49-18 | 94c75129 | test(49-08): a stored size that differs from the content is an error |
| merge | 63eaf614 | Merge origin/develop into feature/49-08-tar-tree-walk |

## API for plans 49-11 and 49-17

`slicefs::spill_map::SpillMap<const K: usize, const V: usize>`:
- `new(scratch: impl Into<PathBuf>, budget: usize) -> Self`: at most `budget` bytes of records in RAM (at least one record); run files are anonymous temp files in `scratch` (folder made at the first spill).
- `insert(key: [u8; K], value: [u8; V]) -> io::Result<bool>`: `true` when added; `false` when the key is there (the first value stays).
- `get(&[u8; K]) -> io::Result<Option<[u8; V]>>`.
- `len() -> u64`, `is_empty()`, `runs() -> usize`, `stats() -> SpillStats { records, spills, merges, ram_high_water, most_runs }`.
- A level with more than `MAX_RUNS` (8) runs merges into one run of the next level. RAM keeps the lowest and highest key of each run; a lookup binary-searches (positional reads) each run whose range holds the key. Keys in about increasing order (inodes of a seed made in walk order) give non-overlapping runs: at most one run is read per lookup.

`slicefs::tar::tree`:
- `pub trait TarSink { fn literal(&mut self, &[u8]) -> Result<(), TarError>; fn file_data(&mut self, &ObjectKey, size: u64) -> Result<(), TarError>; }` (two methods only; 49-17 adds the view sink).
- `StreamSink::new(out: W, cs: &ChunkStore)`, `into_inner() -> Result<W, TarError>`. `file_data` checks `FileReader::len() == size` before any data byte, then copies in 64 KiB reads.
- `walk_tree(meta, content, sink) -> Result<WalkStats, WalkError>`; `walk_tree_with(.., &WalkOptions { scratch, link_budget })`. File data goes to the sink only when the size is above 0; a size-0 file may have no manifest.
- Plan 49-17: pass the scratch folder of the store (`local/scratch`); the chunk store has no public accessor for it, so the default is `std::env::temp_dir()`, which is tmpfs on some Linux hosts.
- `rdev_numbers(rdev: u32) -> (u32, u32)`: the decode of the Linux `new_encode_dev` form. Plan 49-11 (seed) stores the host numbers in this form.

## Tests

- `cargo test -p slicefs --test tar_tree_tests` (macOS, bsdtar, after the merge of develop): `test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.23s`.
- Linux Docker, image slicefs-fusetest, GNU tar 1.34: `test result: ok. 9 passed; 0 failed ... finished in 59.94s` (raw names extracted with their bytes); `spill_map`: `ok. 3 passed`; `tar::tree`: `ok. 1 passed`.
- `cargo test -p slicefs --lib spill_map`: `ok. 3 passed` (3.90 s). `cargo test -p slicefs --lib tar::tree`: `ok. 1 passed`.
- `cargo test -p slicefs` (before the merge of develop): exit 0, 10 binaries, 558 passed, 0 failed.
- `cargo test --workspace` (after the merge): 147 binaries, 2,453 passed, 1 failed, 25 ignored. The failure is `storage-engine` `snapshot_publish::a_moved_pack_is_found_through_its_record` ("pack ... is gone"): 2 of 5 single runs failed on this head. It is the open issue #542 (flaky after #539, found by plan 49-01); this plan does not touch `storage-engine`. An earlier workspace run before the T-49-18 test hit the 1,800 s timeout (cold build) after 96 binaries with 0 failures.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0 (after the merge).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.

## TDD Gate Compliance

- Task 1: RED c666f49c (stub `walk_tree` writes only the end blocks): 3 tests fail on assertions (`stats.dirs` 0 vs 3, `max_depth` 0 vs 200, `one.len() > 70_000`). GREEN dcdeddf1.
- Task 2: RED 0c7df1e6 (stub SpillMap keeps nothing; walker has no hard-link/symlink code): hard-link tests fail on assertions (`(files, hard_links)` (3, 0) vs (1, 2)); symlink/raw tests fail with `UnknownType` (the missing type); 3 SpillMap tests fail on assertions. GREEN 2569a15f.
- Task 3: RED 51e48e2e (`rdev_numbers` stub gives (0, 0)): unit test fails at `rdev 0xff`; integration test fails with `UnknownType` for the device. GREEN 8a0476f1 also fixes one test line (the fixture name check compared 9 bytes with an 8-byte literal).
- T-49-18 test 94c75129 passed at once (the length check was part of the Task 1 GREEN), so it is a `test(...)` commit only.

## Deviations from Plan

1. **[Design] SpillMap merges by level**, not "merge all runs when more than 8 exist": the literal rule rewrites all records every 8 spills (quadratic). With levels, the run count grows with log(records); the test bounds `most_runs <= 4 * (MAX_RUNS + 1)`.
2. **[Rule 3] `walk_tree_with` + `WalkOptions`**: the tiny-budget tests need a scratch folder and a budget; `walk_tree(meta, content, sink)` keeps the plan signature with defaults.
3. **[Rule 3] `scripts/storage-inventory.sh`** (not in `files_modified`): two host-local rules (spill map runs; the path log functions of `tree.rs`), else the gate fails.
4. **Block device fixture**: `links.tar` dev-block has minor 0o7777777 (21 bits); no stored `rdev` (20-bit minor) gives it. dev-char (1, 3) is compared byte for byte with the fixture; the block headers are compared with `header_bytes` at the largest major (4095) and minor (1048575).
5. **"No list of the 5,000 names"** is the structural counter `max_names_held` (resume names of held levels + one visited name), not a heap measure (no `static` counting allocator, plan rule 3). `max_depth` counts levels below the root (200 for 200 nested directories).
6. **Extra test** `a_size_that_differs_from_the_content_is_an_error` (T-49-18).
7. **`hard_links_past_the_budget` extracts 5 pairs only** with the system tar (named members): a full extract of 20,000 files took 7 s on APFS; the whole stream is checked by a test-side header reader and `tar -tf`.
8. **Process**: branch `feature/49-08-tar-tree-walk` (owner rules, not the executor `agent-*` allow-list); STATE.md, ROADMAP.md, REQUIREMENTS.md not updated (plan rule 1); crash run not dispatched (optional; no lease/GC/mount code); this SUMMARY is written in the main checkout and not committed (owner rules).

## Known Stubs

None.

## Issues filed

None new. The flaky `a_moved_pack_is_found_through_its_record` is already open as #542.

## Threat Flags

None beyond the plan: the scratch files (spill runs, path log) are host scratch, anonymous temp files, registered in the storage inventory. T-49-17 and T-49-18 are mitigated and tested.

## Self-Check: PASSED

- FOUND in the worktree: crates/slicefs/src/tar/tree.rs (`pub trait TarSink`: 1), crates/slicefs/src/spill_map.rs (`pub struct SpillMap`), crates/slicefs/tests/tar_tree_tests.rs (`fn a_stored_tree_streams_as_canonical_tar`, `fn hard_links_past_the_budget`, `fn devices_follow_the_rdev_rule`: 1 each), `^pub mod spill_map;` in lib.rs: 1.
- FOUND commits c666f49c, dcdeddf1, 0c7df1e6, 2569a15f, 51e48e2e, 8a0476f1, 94c75129, 63eaf614 on the PR head.
