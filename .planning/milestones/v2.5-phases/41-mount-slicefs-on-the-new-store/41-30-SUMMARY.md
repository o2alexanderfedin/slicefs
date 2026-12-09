---
phase: 41-mount-slicefs-on-the-new-store
plan: 30
subsystem: storage-engine
tags: [hash, sha256, blake3, object-id, check]
requires: ["41-11"]
provides:
  - "Store::hasher (pub field, default BLAKE3) and Store::object_id: one hash per engine store"
  - "pack::check(hasher, id, loc, stored): None when the tag is not the hash of the store or the bytes do not hash to the id"
  - "Writer::hasher; conformance: root_of_with, Sim::set_hasher, Host::hasher, model::random_run_with, model::rates_of"
affects: [41-16]
tech-stack:
  added: []
  patterns: ["the tag byte of an object id names the hash of its store; every read checks with the hasher of the store"]
key-files:
  created:
    - crates/storage-engine/tests/hashes.rs
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/pack.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/src/conformance/sim.rs
    - crates/storage-engine/tests/model.rs
    - docs/design/storage-many-writers.md
decisions:
  - "The hasher is a pub field of Store (as the plan fixes), set after Store::new and before the first writer or reader opens; Store::new gives BLAKE3"
  - "storage_engine::object_id, pack::object_id and conformance::root_of keep the default BLAKE3 form, so no caller in tests/*.rs changes"
  - "The simulated store takes its hash from the Sim (Sim::set_hasher), so every host of a model run makes a Store with the same hash"
  - "The seeded fault rates of tests/model.rs moved to conformance::model::rates_of so the SHA-256 model run reuses them (no copy)"
metrics:
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: 9f47f41
plan_head_after: d12b34b
actuals:
  tokens: 14000
  tasks: 3
  commits: 3
---

# Phase 41 Plan 30: One hash per engine store Summary

An engine store has one hash, SHA-256 or BLAKE3 (default BLAKE3). Writers make ids with it, so the first byte of an id names it (0x12 or 0x1e). Every read checks the object with the same hash, and an id with another tag is damage. This follows the owner order of 2026-12-04.

## What was built

- **Task 1 (tracer).** `Store::hasher` and `Store::object_id`. `pack::check` takes the hasher and returns `None` when `id.tag() != hasher.tag()` or the bytes do not hash to the id. All callers pass `store.hasher`: `Writer::put`, the in-flight and sealed reads (`from_buffer`), `read_pack` in the reader, and the three checks in the collector (`Nodes::get`, `read_stored`). `Writer::put_node` refuses a ref of another hash with `BadInput`. `pack::object_id` is `DEFAULT_HASHER.id`; `pack::short_hash` (a table checksum) is unchanged. Test `a_sha256_store_round_trip`.
- **Task 2.** The tests of the plan: `an_id_of_another_hash_is_refused` (both directions), `a_wrong_hash_in_a_pack_is_corrupt`, `tree_put_commit_read_collect_on_both_hashes` (with `check_end`: only live objects are left), `fork_and_adopt_on_a_sha256_store`. One more: `an_object_of_another_hash_in_a_pack_is_corrupt` (the packs of a BLAKE3 store read as a SHA-256 store give `Corrupt`). The conformance helpers got hasher forms (`root_of_with`, `Sim::set_hasher`).
- **Task 3.** `the_model_holds_on_a_sha256_store` (`HASH_MODEL_RUNS`, default 5, the fault rates of `tests/model.rs`). The design doc has the paragraph "A store has one hash...".

## Deviations from Plan

- [Rule 3 - Blocking] The plan says to reuse the model code. The model builds its stores inside each actor from a `Host`, so the hash had to reach the host: `Sim::set_hasher`, `Host::hasher`, `random_run_with` (and `random_run` keeps its form). `Writer::hasher` was added so `same_root` can compare with the right hash. `CALM` and `rates_of` moved from `tests/model.rs` to `conformance::model`.
- `rustfmt` is not installed for 1.100.0; the files were formatted with the 1.100.1 binary. It also changed `tests/seal.rs`, which is not part of this plan; that change was dropped.
- Coverage is measured by the CI job (Docker); it was not run locally.

## Verification

- `cargo test -p storage-engine`: all test binaries pass, `hashes.rs` 8 tests.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.

## Threat Flags

None. T-41-55 (ids of another hash in a store) is mitigated by the tag check in `pack::check` and the ref check in `put_node`.

## Known Stubs

None.
