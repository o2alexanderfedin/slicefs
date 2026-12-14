---
phase: 41-mount-slicefs-on-the-new-store
plan: 32
subsystem: chunk-store
tags: [engine-front, hash, chunk-profile, 16mib, parity]
requires: ["41-31", "41-09"]
provides:
  - "FrontOptions::hasher and FrontOptions::profile; EngineStore::hasher(), profile(), zero_chunk() and tuning() follow them"
  - "ChunkProfile::MAX_LIMIT = 16 MiB (fastcdc v2020 maximum)"
  - "front_parity.rs: every parity body runs for (BLAKE3, default), (SHA-256, default) on both stores and (BLAKE3, 1/4/16 MiB) on the front"
affects: [41-16, 41-28]
tech-stack:
  added: []
  patterns: ["the front sets store.hasher and the Tuning (for_chunk_max) from its options; a size that the caller changed from the default stays"]
key-files:
  created: []
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/front_parity.rs
    - crates/chunk-store/tests/profile_tests.rs
    - crates/object-core/src/lib.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/header.rs
    - docs/design/chunk-store.md
    - docs/design/store-format.md
decisions:
  - "EngineStore::new keeps a max_object or pack_bytes that differs from Tuning::default (the caller set it) and replaces the default values with Tuning::for_chunk_max(profile.max()); so tests that set a small Tuning still work, and the engine refuses a put that does not fit"
  - "read_only takes the hasher and profile as arguments (it has no FrontOptions of its own)"
  - "tuning() is a public getter so a test can check the pack size of the front"
metrics:
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: 1931b45a01f84ff302a65a41ea7ec18a98c066aa
plan_head_after: 59b0e58f11527e3cfebbe7a7506fd06102143ade
actuals:
  tokens: 12000
  tasks: 3
  commits: 3
---

# Phase 41 Plan 32: Front hash and chunk profile Summary

The engine front no longer assumes BLAKE3 and the 4/8/32 KiB profile. It takes the hash and the chunk profile of the store in `FrontOptions`, and chunk profiles with a max up to 16 MiB work end to end (owner order of 2026-12-04).

## What was built

- **Task 1 (tracer).** `FrontOptions { hasher, profile }` (defaults `DEFAULT_HASHER`, `ChunkProfile::DEFAULT`). `EngineStore::new` (and so `open_dir` and `in_memory`) sets `store.hasher` and sizes the Tuning with `Tuning::for_chunk_max`. `hasher()`, `profile()` and `zero_chunk()` come from the options. Test `engine_store_round_trip_on_sha256`: 1,000 objects, sync, close, reopen, read back; ids have tag 0x12.
- **Task 2.** `ChunkProfile::MAX_LIMIT` is 16 MiB; the refusal text names "16384 KiB (16 MiB)". Tests: `a_16mib_profile_is_accepted_and_a_32mib_one_refused`, `a_stream_cut_with_a_16mib_profile_round_trips_through_the_front` (100 MiB stream, 32 MiB window, chunks up to 16 MiB, 64 MiB packs), `zero_chunk_follows_the_profile_and_hash`, `put_limit_follows_the_profile`. Tests and docs that named the 1 MiB limit were changed (`profile_tests.rs`, `content.rs`, `header.rs`, `chunk-store.md`, `store-format.md`).
- **Task 3.** The parity macro has a hash argument. Cases: `old`, `old_sha256`, `engine`, `engine_sha256`, `engine_16mib_chunks`. `ENGINE_MAX_OBJECT` is gone; the limit of the front comes from `Tuning::for_chunk_max(profile.max())`. `both_stores_give_the_same_ids_for_the_same_bytes` loops over three (hash, profile) cases. 58 tests in `front_parity` pass.

## Deviations from Plan

- [Rule 1 - Bug] `slicefs-cli` had two tests that expected a 2 MiB max to be refused (`content.rs` `a_refused_profile_is_named_once_in_kib` and its list, `header.rs` `a_bad_chunks_line_is_refused`). They now use a 32 MiB / 64 MiB max.
- [Rule 2] `docs/design/store-format.md` and `docs/design/chunk-store.md` stated the 1 MiB limit; they now say 16 MiB, with the larger stream memory (under 32 MiB per stream).
- The plan names `chunk_profile_tests.rs` as a file to change; it needed no change (all 10 tests pass).
- Task 1 and Task 2 tests were written together with the code, not before it: the Task 1 test passes on first run, so there is no separate RED commit. Task 2 is marked `tdd` but has no separate RED and GREEN commits.
- `EngineStore::read_only(store)` is now `read_only(store, hasher, profile)`; the one caller is the test.
- The repository files are not formatted with the stock `rustfmt` settings, so I did not run `cargo fmt`; the new code follows the style of its file.
- Coverage is measured by the CI job; it was not run locally.

## Verification

- `cargo test -p object-core -p chunk-store`: pass (front_parity 58 tests, profile_tests, object-core units).
- `cargo test -p slicefs-cli --test chunk_profile_tests`: 10 passed. `cargo test -p slicefs-cli --lib`: pass after the two test fixes.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.

## Threat Flags

None. T-41-57 is mitigated: the front sets the hasher of the engine store from its options, and a read of an id with another tag fails (test `a_front_of_one_hash_refuses_the_ids_of_another_in_its_reads`).

## Known Stubs

None.

## Self-Check: PASSED

- Files exist: `crates/chunk-store/src/engine.rs`, `crates/chunk-store/tests/front_parity.rs`, this summary.
- Commits 6a81d59, c143c1b, 59b0e58 are in the history of `feature/41-32-front-hash-profile`.
