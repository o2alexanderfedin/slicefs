---
phase: 31-registry-commits-and-format-9
plan: 10
subsystem: metadata-segments
tags: [snapshots-removed, tags, gc, format-9, docs]

requires:
  - phase: 31-09
    provides: rehash and scrub over every ref; the switch segment with no snapshot records
provides:
  - No snapshot code in the workspace; record type 0x03 retired (a hard error)
  - Loaders that return the Registry as second element
  - Tag GC tests and the 1000-commit chain test (weak parents)
  - Docs that describe the refs/commits model for GC, scrub, rehash and the segment records
affects: [phase-36]

actuals:
  tokens: 60000
  tasks: 2
  commits: 3

plan_head_before: 7bbf27e65d96cb245fd48153ab63e38a7d6ed27d
plan_head_after: 7ce0d8c11b026a5fe29fb2ef1e5290845951dc05

tech-stack:
  added: []
  patterns:
    - "Tag fixtures use put_ref + commit_head + gc_roots; a chain test uses a MemIo chunk store with a gc_tmp_dir in a temp dir"

key-files:
  created: []
  modified:
    - crates/metadata/src/segment/mod.rs
    - crates/metadata/src/segment/reader.rs
    - crates/metadata/src/segment/switch.rs
    - crates/metadata/src/wal/mod.rs
    - crates/metadata/src/wal/per_op.rs
    - crates/metadata/src/wal/buffered.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/lib.rs
    - crates/metadata/tests/gc_prolly_tests.rs
    - crates/metadata/tests/gc_tests.rs
    - crates/metadata/tests/segment_registry_tests.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - docs/design/write-log.md
    - docs/design/metadata-maps.md
    - docs/design/chunk-store.md
    - docs/user/scrub.md

key-decisions:
  - "The chain test uses 1000 commits (the plan's count); with the GC it takes about 1.9 s on the Mac, so no reduction was needed"
  - "The planted flat-map root of store_header_tests is now written with a commit object and write_switch_segment (one RootUpdate), not a SegmentWriter helper: the switch is the same one-record segment and it also removes the older segments, as the old rotation did"
  - "Scrub JSON and the FileUse root labels are untouched (per-ref labels are Phase 36); the user doc says the path pass and the root labels cover the live root only"

requirements-completed: [REG-05, CMT-03]

coverage:
  - id: D1
    description: "The snapshot code, snapshot.rs, WalEntry::Snapshot and the store snapshot maps are gone; the workspace compiles"
    requirement: REG-05
    verification:
      - kind: build
        ref: "cargo check --workspace --all-targets"
        status: pass
      - kind: grep
        ref: "grep of the removed identifiers in crates/ gives 0 lines (baseline 244)"
        status: pass
    human_judgment: false
  - id: D2
    description: "A CRC-valid 0x03 record is a hard error like any unknown type"
    requirement: REG-05
    verification:
      - kind: integration
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_record_that_does_not_decode_is_a_hard_error"
        status: pass
    human_judgment: false
  - id: D3
    description: "A node shared with a tag survives GC; tag-only nodes go when the tag is deleted; 50 tags on one commit give one root"
    requirement: REG-05
    verification:
      - kind: integration
        ref: "crates/metadata/tests/gc_prolly_tests.rs#a_node_shared_with_a_tag_survives_gc"
        status: pass
      - kind: integration
        ref: "crates/metadata/tests/gc_prolly_tests.rs#tag_roots_cost_one_walk_each"
        status: pass
    human_judgment: false
  - id: D4
    description: "Blocks that only a tag reaches survive GC; gc_roots lists the target of a branch, a tag, a pin, a temp ref and the head"
    requirement: REG-05
    verification:
      - kind: integration
        ref: "crates/metadata/tests/gc_tests.rs#test_gc_preserves_tag_blocks"
        status: pass
      - kind: integration
        ref: "crates/metadata/tests/gc_tests.rs#test_gc_roots_includes_every_ref_kind"
        status: pass
    human_judgment: false
  - id: D5
    description: "1000 commits with one tag in the middle: after GC exactly the tag target and the head remain (GC never walks parents)"
    requirement: CMT-03
    verification:
      - kind: integration
        ref: "crates/metadata/tests/gc_prolly_tests.rs#commit_chain_gc_keeps_only_ref_commits"
        status: pass
    human_judgment: false
  - id: D6
    description: "The full suite is green in Docker"
    requirement: REG-05
    verification:
      - kind: integration
        ref: "scripts/docker-linux-test/run.sh test (2039 tests passed, 0 failed)"
        status: pass
    human_judgment: false

duration: ~1.5h
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 10: Delete the snapshot code and finish the tag tests Summary

**The metadata snapshot code, the snapshot record type 0x03 and the store snapshot maps are deleted; the segment loaders now return the Registry; tag tests replace the snapshot GC tests, and a 1000-commit chain shows that GC keeps only the commits that a ref names.**

## Accomplishments

- Deleted `crates/metadata/src/snapshot.rs`, the snapshot constants, parser and entry of `segment/mod.rs`, `WalEntry::Snapshot` and its mapping, and in `store.rs` the snapshot maps, `PreparedCommit.snapshots`, `rotate_wal`, `set_snapshots`, `create_snapshot`, `list_snapshots`, `find_snapshot`, `snapshot_roots`, `commit_root` and about 20 unit tests. The seed of a commit is now one `RootUpdate`.
- `load_store_from_segments`, `scan_store_with_log` and `load_store_with_log` keep their names; the second element is the `Registry`. `write_switch_segment(dir, &RootState)` writes one record. Record type 0x03 is an unknown type; a test case in `segment_registry_tests.rs` shows the hard error.
- The `rehash` switch, `mount.rs` (two loaders), and the CLI tests lost their snapshot calls. `store_header_tests.rs` plants its flat-map root with a commit object and `write_switch_segment`, so the head check of plan 31-08 passes and the test still reaches M19.
- Tag tests: `a_node_shared_with_a_tag_survives_gc`, `tag_roots_cost_one_walk_each`, `test_gc_preserves_tag_blocks`, `test_gc_roots_includes_every_ref_kind`, and `commit_chain_gc_keeps_only_ref_commits` (1000 commits, a tag on commit 500, a MemIo-backed chunk store; about 1.9 s).
- Docs: `write-log.md` has the format 9 record table and says 0x03 is retired and the compactor is gone; `metadata-maps.md` says the root is logged with its commit and the mark walks every ref tree; the separate REG-05 docs commit changed `scrub.md` and `chunk-store.md` (GC roots, rehash over every ref-target commit, one-RootUpdate switch, a missing parent reads as pruned). Scrub JSON fields and the example shapes are unchanged except that snapshot roots are removed from them.

## Task Commits

1. **Task 1 and the test part of Task 2: delete the snapshot code, tag tests** - `af4e40d` (the two tasks share test files, so the tag tests landed with the deletion that made room for them)
2. **Task 2 docs: segment records and the GC mark** - `8704b41`
3. **REG-05 docs: scrub.md and chunk-store.md** - `7ce0d8c`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The chain test needs a GC temp directory**
- **Found during:** Task 2
- **Issue:** a MemIo-backed `ChunkStore` with default options has no `gc_tmp_dir`, so the GC mark fails with "a GC needs Options::gc_tmp_dir".
- **Fix:** the test passes a `gc_tmp_dir` below a `TempDir`; the objects stay in memory, only the sorter files are real.
- **Files modified:** crates/metadata/tests/gc_prolly_tests.rs
- **Commit:** af4e40d

**2. [Rule 2 - Missing] Help text and comments that still said snapshot**
- **Found during:** Task 1
- **Issue:** the `rehash` and `scrub` help text in `cli.rs`, a `mount.rs` doc comment and a `rehash_tests.rs` comment described snapshot roots.
- **Fix:** reworded to heads and refs. No behavior change.
- **Files modified:** crates/slicefs-cli/src/cli.rs, crates/slicefs-cli/src/mount.rs, crates/slicefs-cli/tests/rehash_tests.rs
- **Commit:** af4e40d

**3. [Plan note] A helper in store_header_tests.rs**
- The plan asked for a `SegmentWriter` helper. `write_switch_segment` writes the same one-record segment and removes the older segments, so no new helper was written.

## Known Stubs

None.

## Threat Flags

None. The retired 0x03 record is covered by T-31-31 (hard error test); T-31-30 and T-31-32 are covered by the compile, the identifier grep (0 lines) and the chain test.

## Verification

- `cargo check --workspace --all-targets`: clean.
- Identifier gate over `crates/` (removed snapshot identifiers): 0 lines (baseline 244); `snapshot.rs` is gone; `WalEntry::Snapshot` count in `store.rs`: 0.
- `cargo test -p metadata` lib and the plan's test files, `cargo test -p slicefs-cli` lib and the four named test files: pass.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2039 tests passed, 0 failed.
- Not run here (by the plan's own rule): `run.sh verify` and `run.sh crash kill` (release gate and by-hand).

## Self-Check: PASSED

- crates/metadata/src/snapshot.rs: absent (expected).
- Commits `af4e40d`, `8704b41`, `7ce0d8c` are ancestors of HEAD.
- The five new test functions exist in `gc_prolly_tests.rs` and `gc_tests.rs`.
