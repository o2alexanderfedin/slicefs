---
phase: 41-mount-slicefs-on-the-new-store
plan: 31
subsystem: storage-engine
tags: [tuning, big-objects, memory, pack-size]
requires: ["41-30"]
provides:
  - "Tuning::MAX_OBJECT_LIMIT (16 MiB) and Tuning::for_chunk_max(max_chunk)"
  - "Writer::put refuses a Tuning that cannot hold its largest object (BadInput with the numbers)"
  - "tests/big_objects.rs and the long test big_objects_memory_1gib (LONG-TESTS.md)"
affects: [41-16]
tech-stack:
  added: []
  patterns: ["pack size follows the chunk profile: pack_bytes = max(32 MiB, 4 x max_chunk), at most 64 MiB"]
key-files:
  created:
    - crates/storage-engine/tests/big_objects.rs
    - crates/storage-engine/LONG-TESTS.md
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/build.rs
    - docs/design/storage-many-writers.md
    - Cargo.toml
decisions:
  - "The Tuning check runs in every Writer::put (three integer compares), not only the first: the result is the same and it needs no state"
  - "for_chunk_max clamps pack_bytes to 64 MiB but not max_object, so a chunk above 16 MiB reaches the check and gives BadInput"
  - "The memory tests run themselves again in a child process, because VmHWM is the peak of the whole process and other tests of the binary would count"
metrics:
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: 549cdec6cea34b5842eeab287ede08615cc5bfd4
plan_head_after: 1fdcf0049f2c231eb4a2023dcda03597b56dfc4f
actuals:
  tokens: 6000
  tasks: 3
  commits: 5
---

# Phase 41 Plan 31: Objects up to 16 MiB Summary

The engine holds objects up to 16 MiB and sizes its packs by the chunk profile (owner order of 2026-12-04). With 16 MiB chunks a pack is 64 MiB, `seals_in_flight` stays 2, and a memory test shows a peak growth of 160 MiB on Linux (the bound is 256 MiB; the owner's bound is 512 MiB).

## What was built

- **Task 1 (tracer).** `Tuning::MAX_OBJECT_LIMIT` and `Tuning::for_chunk_max`. `Writer::put` calls `check_tuning`: `max_object <= MAX_OBJECT_LIMIT`, `pack_bytes <= max_pack` of the backend, and `max_object + ENTRY + TAIL <= pack_bytes`; else `Error::BadInput` with the values. Test `a_16mib_object_round_trip` (one for BLAKE3, one for SHA-256): six objects of 16 MiB read from the open pack, from a pack that waits for its upload (a held backend write), after the flush, and from a fresh reader. No other code assumed a 1 MiB `max_object`.
- **Task 2.** `a_tuning_that_cannot_hold_its_object_is_refused` (three cases and the two edges that pass), `for_chunk_max_follows_the_chunk`, `an_object_larger_than_read_bytes_reads_whole` (alone and in `get_many` in three orders; `read_pack` already makes a read of one object when it is above `read_bytes`, so no code change), `a_collect_copies_big_objects` (a pack with a dead and two live 16 MiB objects is copied; the live ones read back, the dead one is gone).
- **Task 3.** `big_objects_memory_256mib` (the gate; runs in a child process; on Linux it asserts that the growth is below 256 MiB and that the whole peak is below 512 MiB; elsewhere only the bytes) and `big_objects_memory_1gib` (ignored; `LONG-TESTS.md`). One Docker run (Linux, release): `BIGMEM total_mib=1024 grew_mib=160` and `BIGMEM total_mib=256 grew_mib=160`. On macOS the gate printed `grew_mib=131`. The design doc has a paragraph on the sizes.

## Deviations from Plan

- [Rule 1 - Bug] The new check refused the `Tuning` of existing tests: the model `tuning()` (`pack_bytes: 700`) and `tests/build.rs` (`pack_bytes: 1 MiB`) kept the default `max_object` of 1 MiB. I gave them a `max_object` that fits (400 bytes and 512 KiB). Their objects are small; all tests pass unchanged.
- [Rule 3 - Blocking] Debug builds hashed and compressed 16 MiB objects too slowly (the SHA-256 round trip took 80 s). `Cargo.toml` has `[profile.dev.package.sha2]` and `[profile.dev.package.zstd-sys]` with `opt-level = 3`. The SHA-256 test now takes about 3 s.
- Task 2 is `tdd="true"`, but there are no separate RED and GREEN commits. The `check_tuning` code was written with the tracer, and the tests of tasks 1 and 2 are in one commit with it. The tests do fail without the check (the refusal test) and without `for_chunk_max` (they do not compile). Pushed history is not rewritten.
- Tasks 1 and 2 are in one commit: the test file holds the tests of both and the code of task 2 is the check of task 1.
- `rustfmt` is not installed for 1.100.0; the files were formatted with the 1.100.1 binary. It also changed `tests/seal.rs`, which is not part of this plan; that change was dropped.
- The memory test uses a `SharedDir` store in a temporary directory (not `MemShared`, which keeps all packs in RAM) and its own `resident()` (the `storage` conformance module is not a dependency of the engine tests).
- The dead-object read after a collect gives `Corrupt` ("is in no pack"), not `Missing`: a reader of a tag has no entry for an id that its index does not know. The test pins `Corrupt` or `Missing`.
- Test scope: the memory test puts from one thread, so a put uploads its full pack itself and at most one pack is in flight. The bound `(1 + seals_in_flight) x 64 MiB + 64 MiB` is checked, but the case of two packs in flight at the same time is not measured.
- Coverage is measured by the CI job (Docker); it was not run locally.

## Verification

- `cargo test -p storage-engine`: all test binaries pass (`big_objects.rs`: 7 tests and 1 ignored).
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- Docker, `--release`, Linux: `big_objects_memory_1gib` and `big_objects_memory_256mib` pass; peak growth 160 MiB.

## Threat Flags

None. T-41-56 (memory with big objects) is mitigated: packs are at most 64 MiB, `seals_in_flight` is 2, the limits are checked in `put`, and the two memory tests pass.

## Known Stubs

None.

## Self-Check: PASSED

- Files exist: `crates/storage-engine/tests/big_objects.rs`, `crates/storage-engine/LONG-TESTS.md`, this summary.
- Commits are in the history of `feature/41-31-big-objects`: 803b842, bcdc79b, 1fdcf00 and the docs commits.
