---
phase: 41-mount-slicefs-on-the-new-store
plan: 04
subsystem: storage
tags: [storage-engine, writer, reader, read-your-writes, INT-01]
requires: [41-01, 41-02]
provides:
  - "storage_engine::Writer::get, get_many, contains (read-your-writes through the engine)"
  - "storage_engine::Reader::open_all (lease-free reader over every durable pack)"
  - "crate-private reader::read_located and the Places trait (one grouped-read path for both readers)"
affects: [41-06, 41-12, 41-13, 41-14, 41-15, 41-16]
tech-stack:
  added: []
  patterns: ["look-up under a short lock, backend read with no lock", "one shared read helper behind a small trait"]
key-files:
  created:
    - crates/storage-engine/tests/writer_get.rs
  modified:
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/writer.rs
key-decisions:
  - "Reader::read_many and read_pack moved into a free function read_located(store, &dyn Places, ids); Reader and Writer both implement Places"
  - "A writer that finds a pack gone calls refresh() (the same step as Writer::pin) instead of loading the moved record; a pack that is still gone then gives Missing"
  - "Writer::contains uses fresh plus the index only: no I/O and no note of a hit"
  - "Reader::open_all sets a flag so that its lost case is Missing, not Corrupt"
requirements-completed: []  # INT-01 is only partly done here; the orchestrator owns requirement state
status: complete
duration: 55min
completed: 2026-12-04
actuals:
  tokens: 9000
  tasks: 3
  commits: 1   # measured; the summary commit is the second
plan_head_before: 3e7926a
plan_head_after: 3daec5d4c5919efd87947062589d7b63c8d80883
---

# Phase 41 Plan 04: Writer reads and Reader::open_all Summary

The engine `Writer` now reads its own writes (from the open pack in RAM, from its sealed packs, and from packs of other writers that its index knows), and `Reader::open_all` reads every durable pack with no lease.

## What was built

- `Writer::get`, `Writer::get_many`, `Writer::contains`. `get_many` takes the `open` lock only to copy out the objects of the open pack, then looks up the rest in the index under the `state` lock only, then reads the backend with no writer lock held. An id that no known pack holds is `Missing(id)`.
- `reader::read_located`: the code of the old `Reader::read_many` and `read_pack` (grouping by `read_gap` and `read_bytes`, three tries per group, hash check, `NotFound` means a moved pack, eight looks) as a free function over a `Places` trait (`place`, `relocate`, `lost`). `Reader` keeps its rules; `get_many` still maps Corrupt to `LeaseLost` when the hold is gone.
- `Reader::open_all(store)`: lists the packs that are durable for sure (the listing `Writer::refresh` uses), makes a commit with those packs and no root, and opens it with no hold. Its lost case is `Missing`.
- `tests/writer_get.rs`: 11 tests.

## Verification

- `cargo +1.100.0 test -p storage-engine --test writer_get`: 11 passed, among them `get_reads_an_object_before_and_after_the_seal`, `contains_sees_open_sealed_and_hit_objects`, `get_reads_a_hit_of_another_writer`, `get_of_an_unknown_id_is_missing`, `a_read_error_stays_an_io_error`, `a_changed_byte_is_corrupt`, `put_passes_a_held_read`, `open_all_reads_every_flushed_object`.
- `cargo +1.100.0 test -p storage-engine`: every test binary passes (old Reader tests included, so the extraction kept the Reader path).
- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`.
- `scripts/safety/coverage.sh` (own target volume): `COVERAGE floor=95.00 result=ok`; `COVERAGE tests workspace=95.46 ... storage-engine=95.26 ...` (before this plan: 95.41 and 94.85).
- `scripts/storage-s3/check-daemon.sh`: `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate`.
- Failing-when-changed experiment (not committed): the `open` lock was held across the whole `get_many`, backend read included. `put_passes_a_held_read` failed with "a put waited for a backend read". The code was restored.

## Deviations from Plan

**1. [Rule 1 - Bug] The first form of `put_passes_a_held_read` could not catch the experiment.** It waited 10 s for the answer, and `MemShared` ends a hold after 10 s by itself, so a put that waited for the whole hold still arrived in time. The wait is now 3 s. File: `tests/writer_get.rs`.

**2. Moved packs of a writer use `refresh()`.** The plan says "same moved-pack rules". The loop (eight looks, `NotFound` means moved) is shared in `read_located`. For the step "load the new places", a `Reader` loads the `moved` record into its index, and a `Writer` calls `refresh()`, as `Writer::pin` already does. The reason: the writer's index also tracks the excluded packs and the own packs of the current round, and a plain add of a moved pack would skip that. The test `a_pack_that_is_gone_is_missing` covers the path; a test with a real collector that moves objects is not in this plan.

**3. Tasks 1 to 3 are one commit.** The helper, the writer reads and `open_all` touch the same two files, so they were committed together (3daec5d). Tests were written together with the code, not before it, so there was no separate RED commit; the experiment above is the failing check.

**4. rustfmt is not installed** for the toolchains on this host, so `cargo fmt --check` did not run. Clippy is clean.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path or file access. T-41-06 (changed bytes from a backend): every object of the writer read path goes through the hash check of `read_located`, and the open-pack path through `pack::check`; `a_changed_byte_is_corrupt` proves it.

## Self-Check: PASSED

- Files exist: `crates/storage-engine/tests/writer_get.rs`, `crates/storage-engine/src/reader.rs` (`pub fn open_all`, `fn read_located`), `crates/storage-engine/src/writer.rs` (`pub fn get_many`, `pub fn contains`).
- Commit 3daec5d is on `feature/41-04-writer-get`.
