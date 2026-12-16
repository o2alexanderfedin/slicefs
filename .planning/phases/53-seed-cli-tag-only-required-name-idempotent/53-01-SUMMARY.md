---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 01
subsystem: chunk-store, metadata
status: complete
tags: [seed, hash-only, tag-lookup, idempotent, "#623"]

requires: []
provides:
  - "ChunkStore::hash_only(opts, keep) and ChunkStore::is_hash_only: object IDs of a writer front, no writer, no lease, no store write"
  - "chunk_store::Keep { All, Nodes, Nothing }: which objects a hash-only front keeps readable (files on host scratch, gone on drop)"
  - "metadata::names::TagLook { Free, Tag(Box<RefInfo>, Box<Commit>), Taken } and RefMap::look_tag"
  - "a host-local RULES row for crates/chunk-store/src/hash_only.rs in scripts/storage-inventory.sh"
affects: [53-03 seed tracer, seed pre-pass, tag name rules]

actuals:
  tokens: 9570
  tasks: 3
  commits: 8
plan_head_before: 6b998c53df53f31fc6bbbcbc4939599b3e2d977d
plan_head_after: be199c4c83041988e4691e7924ddc2fc7ebf1f57

tech-stack:
  added: []
  patterns:
    - "hash-only Engine arm: put/read/contains short-circuit; every writer-only call fails in with_writer with one text that names the hash-only front"
    - "kept objects: one file per object, temp name then rename, no index in RAM"

key-files:
  created:
    - crates/chunk-store/src/hash_only.rs
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/src/lib.rs
    - crates/metadata/src/names.rs
    - crates/metadata/tests/snapshot_tags_tests.rs
    - scripts/storage-inventory.sh

key-decisions:
  - "The kept-object fan-out uses the first digest byte, not the first ID byte: the first ID byte is the hash tag, the same for every object of a store"
  - "renew on a hash-only front is a no-op Ok (no lease and no hold), like sync, close and wait_for_upload_slots"
  - "look_tag maps a missing or corrupt commit object and a decode failure to Taken; a backend I/O error stays an error"
  - "taken_tag now goes through look_tag: a tag whose commit object does not read gives NameTaken (before: a Failed error)"

requirements-completed: [CLI-02, CLI-04]

coverage:
  - id: D1
    description: "Kept-object store of the hash-only front: written once, safe for 8 threads, unique dir gone on drop, not-kept is Missing"
    requirement: CLI-04
    verification:
      - kind: unit
        ref: "cargo test -p chunk-store --lib hash_only (hash_only_kept_*, hash_only_object_that_was_not_kept_is_missing)"
        status: pass
  - id: D2
    description: "ChunkStore::hash_only gives the IDs of a writer front (put, put_kind, whole file key) for blake3-256 and sha256, with no store write"
    requirement: CLI-04
    verification:
      - kind: unit
        ref: "cargo test -p chunk-store --lib hash_only (13 passed)"
        status: pass
  - id: D3
    description: "RefMap::look_tag gives Free, Tag with the decoded commit, or Taken; taken_tag agrees"
    requirement: CLI-02
    verification:
      - kind: integration
        ref: "cargo test -p metadata --test snapshot_tags_tests look_tag (4 passed)"
        status: pass

duration: 9min
completed: 2026-12-16
---

# Phase 53 Plan 01: Hash-only chunk store front and tag lookup Summary

A hash-only `ChunkStore` front that gives the same object IDs as a writer front and writes nothing to the store, and `RefMap::look_tag`, which tells with one commit-object read whether a tag name is free, held by a live tag (with its tree and view), or taken.

## What was built

- `crates/chunk-store/src/hash_only.rs` (new):
  - `pub enum Keep { All, Nodes, Nothing }`, re-exported as `chunk_store::Keep`.
  - `HashOnly` holds the `Keep` policy and a `Kept` store.
  - `Kept` keeps one file per object in `<scratch>/slicefs-hash-only-<pid>-<n>/<digest byte>/<hex>`. It writes a temp file and renames it, so many threads can put the same ID. A put of an ID that is already kept writes nothing. A read checks the hash. There is no index in RAM. `Drop` removes the directory.
- `crates/chunk-store/src/engine.rs`:
  - New `Engine::HashOnly` arm, `ChunkStore::hash_only(opts, keep)` and `ChunkStore::is_hash_only()`.
  - The ID of a put is `store.object_id(data)`. This is the hasher call that a writer makes.
  - `TooLarge` uses the same `max_object` that `prepare` sizes from the profile.
  - The scratch directory of the store is the directory of the front. The inert `MemShared` store gets no object.
  - `sync`, `close`, `renew` and `wait_for_upload_slots` do nothing and return Ok.
  - `with_writer` gives "a hash-only chunk store has no writer: ..." for every publish and commit call. Because of this, `base_counts` is `None`.
  - If `opts.scratch` is not given, the call fails with `InvalidInput`.
- `crates/metadata/src/names.rs`: `TagLook` and `RefMap::look_tag`. `taken_tag` now goes through `look_tag`.
- `scripts/storage-inventory.sh`: one `host-local` row for `hash_only.rs`. All `std::fs` calls of the front are in that file, so `engine.rs` needs no new row.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 RED | cd21e021 | test(53-01): RED tests of the kept-object store of the hash-only front |
| 1 GREEN | 1be0511d | feat(53-01): kept-object store of the hash-only front |
| 2 RED | f52728ec | test(53-01): RED tests of ChunkStore::hash_only |
| 2 GREEN | 7a9b35d8 | feat(53-01): ChunkStore::hash_only, writer IDs with no store write |
| 3 RED | 8ff46c0b | test(53-01): RED tests of RefMap::look_tag |
| 3 GREEN | 0fb2ecca | feat(53-01): RefMap::look_tag tells free, a live tag, or taken |
| docs | f562ee66 | docs(53-01): summary of the hash-only front and look_tag plan |
| follow-up | be199c4c | test(53-01): a kept object with changed bytes reads as Corrupt |

## Verification

- `cargo test -p chunk-store --lib hash_only`: 13 passed. This includes `hash_only_ids_equal_a_writer_front_for_blake3_256` and `..._for_sha256` (the second test uses a 16/32/128 KiB profile).
- `cargo test -p chunk-store --lib`: 68 passed (before the follow-up test).
- `cargo check --workspace --all-targets`: clean, except for older warnings in the vendored fuser and one slicefs-cli test.
- Coverage (floor 95.00) was not measured. These arms have no test: the directory-name retry of `Kept::new` and its error when all names are used, the clean-up of the temp file after a failed write, a read error other than NotFound, and in `look_tag` the NotFound-after-look, Missing/Corrupt and both Failed arms.
- `cargo test -p metadata --test snapshot_tags_tests`: 11 passed, 4 of them `look_tag` tests.
- `cargo test -p metadata` (all targets): exit 0, 319 passed, 0 failed.
- `cargo clippy -p chunk-store -p metadata --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: clean.
- `bash scripts/storage-inventory.sh --gate`: exit 0.

## TDD Gate Compliance

Each task has a `test(53-01)` RED commit, then a `feat(53-01)` GREEN commit. The RED commits compile: they contain stubs with `todo!()` bodies, and the new tests fail with "not yet implemented".

## Deviations from Plan

1. **[Clarification] The fan-out uses the digest byte.** The plan says "256-way fan-out by the first ID byte". The first byte of an `ObjectId` is the hash tag, which is the same for every object of a store. The fan-out uses `digest()[0]`, so the 256 directories really share the objects.
2. **[Decision] `renew` on a hash-only front is a no-op Ok.** The plan does not specify it. The front has no lease and no hold, and a caller that renews on a timer must not fail.
3. **[Rule 1 - behavior change, intended] `taken_tag` now agrees with `look_tag`.** If a tag's commit object is missing, corrupt or not a commit, `tag` and `clone_ref` now give `NameTaken`. Before, they gave a `Failed` error. A backend I/O error still gives an error.
4. **[Process] Branch.** The commits are on `feature/53-seed-tag-only`, as the launch message says. The executor's agent-branch allow-list does not match this name. The protected-branch check passed.

## Notes for plan 53-03

- The caller must give `opts.scratch`, and it must be outside the store. `hash_only` makes that base directory if it is not there. It removes only its own `slicefs-hash-only-<pid>-<n>` directory.
- A tombstoned tag name (a deleted tag in its grace time) is `Free` for `look_tag` until `Store::name_held` is added (53-03 Task 2).
- `renew` on a hash-only front does nothing.
- `seed.rs` calls `same_tree_tag`. For a tag whose commit object does not read, it now gets `None` and no error. The later publish then gives `NameTaken`.

## Known Stubs

None.

## Threat Flags

None. The new file access is host scratch only (T-53-03, T-53-04 in the plan).

## Self-Check: PASSED

All 5 key files exist, and all task commits are ancestors of HEAD.
