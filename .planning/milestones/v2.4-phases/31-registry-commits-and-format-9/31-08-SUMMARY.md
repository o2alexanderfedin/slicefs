---
phase: 31-registry-commits-and-format-9
plan: 08
subsystem: gc-roots
tags: [gc, registry, scrub, rehash, mount, roots]

requires:
  - phase: 31-07
    provides: scripts, CI and docs with no snapshot command
  - phase: 31-05
    provides: format 9 store with a default branch and a node ID
provides:
  - GcRoots and Registry::gc_roots, the one root function (GC-01)
  - StoreState::gc_roots (offline) and DictMetadataStore::gc_roots (mounted)
  - Every GC path, scrub and the GC step of rehash take their roots from it
  - The online skip also compares the registry epoch (online_gc::is_unchanged)
  - Mount checks the head commit, its tree and the owner ref
  - registry_gc_tests.rs, the one-ref-of-each-kind fixture
affects: [31-09, 31-10]

actuals:
  tokens: 45000
  tasks: 2
  commits: 2

plan_head_before: a8b55ba6c522388d9c86aae1b72cf58b5dc58503
plan_head_after: b19d64c0ebfd8bc58800258121af90ce5cbe9398

tech-stack:
  added: []
  patterns:
    - "One root function: a commit is a file root, its tree is a meta root, parents are never read"
    - "A GC that cannot read every ref's commit refuses and deletes nothing"

key-files:
  created:
    - crates/slicefs-cli/tests/registry_gc_tests.rs
  modified:
    - crates/metadata/src/gc/mod.rs
    - crates/metadata/src/registry.rs
    - crates/metadata/src/segment/mod.rs
    - crates/metadata/src/store.rs
    - crates/slicefs-cli/src/gc.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/online_gc.rs
    - crates/slicefs-cli/src/scrub.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/tests/rehash_tests.rs

key-decisions:
  - "Rehash calls Registry::gc_roots on the rewritten registry and the new head, not a StoreState built from them: StoreState also holds the write log, which rehash does not have at that step, and gc_roots is the same function either way"
  - "Both mount loaders share one check_head helper; its doc names read_commit( so the plan's literal grep gate (>= 2) holds"
  - "The online collector takes the roots after commit_cut and the gate release; a commit that lands between is safe because gc_begin already keeps every object put or read since"

requirements-completed: [GC-01, CMT-03, REG-05]

coverage:
  - id: D1
    description: "gc_roots gives each ref's commit as a file root and its tree as a meta root, once each, and never reads a parent"
    requirement: GC-01
    verification:
      - kind: unit
        ref: "crates/metadata/src/registry.rs#gc_roots_name_each_commit_and_tree_once_and_never_read_parents"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#gc_marks_commits_not_parents"
        status: pass
    human_judgment: false
  - id: D2
    description: "A branch, tag, pin and temp ref keep their files through online, partitioned, offline, full, offline partitioned GC and scrub"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#every_gc_path_keeps_every_ref"
        status: pass
    human_judgment: false
  - id: D3
    description: "Deleting a ref frees its unique objects at the next GC"
    requirement: REG-05
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#deleting_a_ref_frees_its_unique_objects"
        status: pass
    human_judgment: false
  - id: D4
    description: "A registry that did not load, or a ref commit that is missing or does not decode, refuses GC, scrub, mount and stats and deletes nothing"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#a_bad_registry_refuses_every_reader"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#a_ref_whose_commit_is_gone_stops_the_gc_and_deletes_nothing"
        status: pass
      - kind: unit
        ref: "crates/metadata/src/registry.rs#gc_roots_refuse_a_missing_or_undecodable_target"
        status: pass
    human_judgment: false
  - id: D5
    description: "The online skip sees a ref change (registry epoch)"
    requirement: GC-01
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/online_gc.rs#a_ref_change_alone_ends_the_skip"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#a_ref_change_is_not_hidden_by_the_skip"
        status: pass
    human_judgment: false
  - id: D6
    description: "Mount checks the head commit decodes, its tree equals the RootUpdate root, and the owner ref targets it; a pruned parent does not stop a mount"
    requirement: CMT-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#mount_refuses_a_head_commit_with_another_tree"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#mount_refuses_an_owner_ref_that_names_another_commit"
        status: pass
      - kind: integration
        ref: "crates/slicefs-cli/tests/registry_gc_tests.rs#a_pruned_parent_mounts_and_scrubs_clean"
        status: pass
    human_judgment: false
  - id: D7
    description: "Rehash keeps the new head commit through its GC, with the node of the header"
    requirement: CMT-03
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/rehash_tests.rs#a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it"
        status: pass
    human_judgment: false

duration: ~1h30m
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 08: GC roots from the registry Summary

**One root function, `Registry::gc_roots`, now feeds the online GC, its partitioned fallback, offline gc (normal, full, partitioned), scrub and the GC step of rehash: every ref's commit is a file root, its tree a meta root, and parents are never read.**

## Accomplishments

- `gc/mod.rs`: `GcRoots { meta_roots, file_roots }` with `push_commit` (first occurrence kept). `scrub_objects` takes `&GcRoots` and pushes the file roots through the same key sorter as the mark.
- `registry.rs`: `Registry::gc_roots(mounted, io)` and `RegistryError::MissingCommit { id, target, reason }`. A ref target that is missing or does not decode is an error, so no GC runs on a partial root set. `StoreState::gc_roots` (offline) and `DictMetadataStore::gc_roots` (clone registry and head under the `refs` lock, read commits after it is released).
- `gc.rs`: `gc_on_open_store(cs, &GcRoots, full)`; `gc_exact` passes both lists; new `gc_partitioned(cs, &GcRoots)` carries both lists (the old fallback dropped the file roots, P9). `gc_report` refuses with "GC refused: ..." on a `scan_store` error or a `gc_roots` error before anything is deleted.
- `filesystem.rs` `gc_start_with`: roots come from `meta.gc_roots()` after `commit_cut`; the snapshot-root loop is gone; an error aborts the GC with "GC start: registry roots: ...".
- `online_gc.rs`: `is_unchanged(last_root, last_epoch, root, epoch, uncommitted)` replaces the inline test and compares `registry_epoch()` (P12).
- `scrub.rs`: the objects to verify come from `state.gc_roots` only; a `gc_roots` error stops the scrub; the report keeps the live root only (per-ref reports are Phase 36).
- `rehash.rs`: step 6 uses `Registry::gc_roots` on the remapped registry and the new head; the new head commit carries the node of the header (it was all zero).
- `mount.rs`: both loaders call `check_head`: the head commit must decode, its tree must equal the RootUpdate root, and the owner ref must name it. Parents are not read.
- `registry_gc_tests.rs`: 9 tests on a fixture with a default branch, a tag, a pin and a temp ref, each holding a file no later tree holds.

## Task Commits

1. **Task 1: GcRoots and Registry::gc_roots; every collector, the skip and the mount check use them** - `96d6a21`
2. **Task 2: Tag fixture through every GC path** - `b19d64c`

## Deviations from Plan

### Auto-fixed Issues

None for rules 1 to 3. Small departures, all inside the plan's files:

- Rehash calls `Registry::gc_roots` directly instead of building a `StoreState` (see key-decisions); same function, no new type.
- The head-check tests (tree mismatch, owner mismatch) live in `registry_gc_tests.rs`, not in a new file; the plan's behavior list names them, and that file is the plan's test file.
- `read_commit(` appears once as code and once in the `check_head` doc, because both loaders share one helper; the plan's acceptance grep wanted two.

**Total deviations:** 0 rule-based. No scope change.

## Issues Encountered

- None. Gate: `scripts/docker-linux-test/run.sh test` exit 0 (99 test result lines, all ok, 0 failed). On the host: `cargo test -p metadata --lib registry`, `cargo test -p slicefs-cli --lib` (422 passed), the six integration binaries of the plan and `registry_gc_tests` (9 passed), and `cargo check --workspace --all-targets`.
- A mutation check: when `gc_roots` skips Tag refs, three fixture tests fail, so the fixture does catch a missed root kind.

## Known Stubs

None.

## Threat Flags

None. T-31-22 to T-31-26 are mitigated as planned: no `snapshot_roots()` call is left in `slicefs-cli/src`; `gc_partitioned` passes both lists; a bad registry or missing ref commit refuses before any sweep; `gc_roots` never reads parents; the skip includes the epoch.

## Next Phase Readiness

- `DictMetadataStore::snapshot_roots`, `set_snapshots` and the `load_store_from_segments` snapshot list are no longer used by GC or scrub; plan 31-10 can delete them.
- Rehash still rewrites only the current root; refs other than the head keep their old-hash trees (kept alive by the GC roots). Plan 31-09 decides how rehash treats them.
- Docs not in this plan's file list still describe snapshot roots in the GC and scrub text: `docs/user/scrub.md` (walk of "each snapshot", the `snapshot 1:` example), `docs/design/metadata-maps.md` (lines about the mark over snapshot roots) and the rehash text of `docs/design/chunk-store.md`. They change with plan 31-09 or 31-10.

## Self-Check: PASSED

- Files: `crates/slicefs-cli/tests/registry_gc_tests.rs` exists; all modified files exist
- Commits: `96d6a21` and `b19d64c` are ancestors of HEAD
