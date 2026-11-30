---
phase: 31-registry-commits-and-format-9
plan: 02
subsystem: metadata
tags: [registry, refs, uuidv7, root-update, checkpoint, rust]

requires:
  - phase: 31-01
    provides: RefId, RootState v2 with registry bytes, scan_store, attach_refs, commit objects
provides:
  - Registry data model (registry.rs): RefId::new_v7, RefKind, RefEntry, Registry, RegistryError
  - Total, bounded checkpoint codec (encode_checkpoint / decode_checkpoint)
  - Registry checkpoint in every RootUpdate writer (commit seed, commit_root, rehash switch, snapshot delete)
  - scan_store decodes the checkpoint (StoreState.registry); a bad one is SegmentError::Corrupt and refuses the load
  - Mount attaches the scanned registry (RefsInit.registry)
affects: [31-03, 31-05, 31-08 GC roots, 31-09 rehash, 31-10 snapshot removal, Phase 33 ref CLI]

actuals:
  tokens: 26000
  tasks: 2
  commits: 2

plan_head_before: 45f1c16bc8712b4616592a19b6852102eea2d06e
plan_head_after: 5272b0646d0255025466fc9245a525dfa258b1f9

tech-stack:
  added: []
  patterns:
    - "Every RootUpdate holds the whole registry; scan_store replaces the registry wholesale with the last one"
    - "Decoders use a checking Cursor: no indexing without a length check, no allocation from an untrusted count before it is compared with the bytes left"

key-files:
  created: []
  modified:
    - crates/metadata/src/registry.rs
    - crates/metadata/src/segment/mod.rs
    - crates/metadata/src/store.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/src/snapshot.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs

key-decisions:
  - "No expiry field in RefEntry yet (no work before needed); Phase 33 can add it with a flag bit"
  - "remap_targets changes ref targets only, not the weak parent hint"
  - "RefEntry::validate is public so a caller can refuse an entry the checkpoint could not hold; encode only debug_asserts it"

patterns-established:
  - "A new RootUpdate writer must build RootState with the registry checkpoint, not empty_registry, unless the store has no refs (seed)"

requirements-completed: [REG-01, REG-02]

coverage:
  - id: D1
    description: "Ref model: UUIDv7 matching RFC 9562, four kinds, optional parent, string properties; entries round trip and every malformed field is refused"
    requirement: REG-01
    verification:
      - kind: unit
        ref: "crates/metadata/src/registry.rs#new_v7_matches_the_rfc_9562_example"
        status: pass
      - kind: unit
        ref: "crates/metadata/src/registry.rs#an_entry_decoder_refuses_bad_fields"
        status: pass
    human_judgment: false
  - id: D2
    description: "Checkpoint codec is total: truncation, bad order, bad default, oversize counts refused; random bytes never panic; random registries round trip"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/src/registry.rs#a_checkpoint_decoder_refuses_bad_records"
        status: pass
      - kind: unit
        ref: "crates/metadata/src/registry.rs#random_bytes_never_panic"
        status: pass
    human_judgment: false
  - id: D3
    description: "The registry survives commits and a reload; the head and the registry move together"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#the_registry_survives_a_commit_and_a_reload"
        status: pass
    human_judgment: false
  - id: D4
    description: "A checkpoint that does not decode fails scan_store and refuses load_store, leaving segments/ unchanged"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/commit_tests.rs#a_bad_checkpoint_fails_the_scan"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/commit_object_tests.rs#a_bad_checkpoint_refuses_the_load"
        status: pass
    human_judgment: false
  - id: D5
    description: "Rehash keeps the registry and moves refs on the old head commit to the new head commit"
    requirement: REG-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/rehash_tests.rs#a_rehash_moves_a_ref_to_the_new_head_commit"
        status: pass
    human_judgment: false

duration: ~45min
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 02: Registry model and checkpoint in every RootUpdate Summary

**A pure `registry.rs` (UUIDv7 ids, four ref kinds, total bounded codec) whose whole checkpoint rides in every RootUpdate; scan_store decodes it or refuses the store, mount attaches it, and rehash keeps refs on the head.**

## Accomplishments

- `registry.rs`: `RefId::new_v7` (bit exact against the RFC 9562 example), `RefKind`, `RefEntry`, `Registry` (`apply_put`, `apply_del` that clears the default, `remap_targets`), `RegistryError`. Entry and checkpoint decoders go through one checking cursor and check `n_refs * (4 + MIN_ENTRY)` against the bytes left before any per-ref work. 15 unit and proptest cases.
- `RootState::empty_registry` now writes the empty checkpoint (6 bytes), so the seed and every test helper write a decodable record without edits.
- `scan_store` returns `StoreState.registry`; a RootUpdate whose checkpoint fails to decode returns the new `SegmentError::Corrupt`, naming the segment file. `load_store` refuses with that text.
- `finish_inner` and `commit_root` copy `refs.registry` into the seed under the commit lock; `RefState` and `RefsInit` carry the registry; both mount loaders attach it.
- Rehash writes the scanned registry into the switch record and remaps refs whose target was the old head commit to the new one.

## Task Commits

1. **Task 1: Registry model and checkpoint codec (REG-01)** - `18cce0e`
2. **Task 2: The checkpoint rides in every RootUpdate (REG-02)** - `5272b06`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical functionality] `snapshot delete` dropped the registry**
- **Found during:** Task 2, reviewing every `RootState` construction
- **Issue:** `crates/slicefs-cli/src/snapshot.rs` built its seed with `RootState::empty_registry`, which would replace the registry with an empty one and delete the older segments that held it (threat T-31-06).
- **Fix:** The seed carries `state.registry.encode_checkpoint()`.
- **Files modified:** `crates/slicefs-cli/src/snapshot.rs` (not in the plan's `files_modified`)
- **Commit:** `5272b06`

**2. [Rule 3 - Blocking] `rewrite_and_switch` signature**
- Adding the registry as an 8th argument would break clippy's argument limit, so the `segs` argument was removed (it is `store.join("segments")`, derived inside). No behavior change.

**3. [Process] RED not committed separately**
- Task 1 is `tdd="true"`. Tests and implementation were written in one pass and committed together (the dispatch says commit only when tests pass); the RED run was not recorded. The plan is `type: execute`.

**4. [Process] Added test** `a_rehash_moves_a_ref_to_the_new_head_commit` (in `rehash_tests.rs`, a listed file) to cover the plan's rehash remap step, which had no test in the plan.

**Commit trailer:** the dispatch's `Claude Opus 5.5` line is used, as the dispatch rule requires (plan 31-01 used the harness line).

**Total deviations:** 1 Rule 2 fix, 1 Rule 3 change, 2 process notes. No scope change.

## Issues Encountered

None. Gate: `scripts/docker-linux-test/run.sh test` exit 0, no failed results.

## Known Stubs

None.

## Threat Flags

None. T-31-04 (bounded total decoders), T-31-05 (decode failure refuses scan and load) and T-31-06 (registry copied into every seed, including snapshot delete and rehash) are mitigated as planned. Until plan 31-08, no GC path roots commit objects or ref targets.

## Next Phase Readiness

- Nothing creates refs yet; the registry is empty in every store until Phase 33 and plan 31-03 onward add writers. Plan 31-03 (seed makes the default branch) can call `Registry::apply_put` and `set_default`, then `encode_checkpoint`.
- `rehash` remaps only refs on the old head commit; older ref targets still need the Phase 36 mapping.

## Self-Check: PASSED

- Files found: registry.rs, segment/mod.rs, store.rs, mount.rs, rehash.rs, snapshot.rs, commit_tests.rs, commit_object_tests.rs, rehash_tests.rs
- Commits found: `18cce0e`, `5272b06` (ancestors of HEAD)
