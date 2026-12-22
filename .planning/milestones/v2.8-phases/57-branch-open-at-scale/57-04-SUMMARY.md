---
phase: 57-branch-open-at-scale
plan: 04
subsystem: storage-engine-tests
tags: [counting-store, characterization, branch-open, fixture, bopen-01, bopen-02]

requires: []
provides:
  - "storage_engine::conformance::counting::{CountingStore, Counts, Packed, store_with_packs, one_entry_tuning}: one counting backend for the packs and the values of a store"
  - "tests/branch_open_gets.rs (storage-engine): GETs, table reads and LISTs of `root create` and `mount --branch` opens at 101 and 5,001 packs"
  - "tests/branch_open_gets.rs (slicefs): the same flows through App with a user Backend"
  - "a_copy_of_the_fixture_takes_a_branch_write: the v2.6.0 fixture takes a write and a commit on a temp copy"
affects: [57-05, 57-08, 57-09, 57-10]

actuals:
  tokens: 7200
  tasks: 3
  commits: 4

plan_head_before: 07f3c738e6d93494922fa3c477d9ed41bfee6d78
plan_head_after: 995f2eae20d8472243f4d6f722ff3dfb71b79c20

tech-stack:
  added: []
  patterns: ["a counting wrapper that overrides snap_copy so one copy is one GET", "a user Backend that wraps the parts of DirBackend (FileSync::Skip) in one shared CountingStore"]

key-files:
  created:
    - crates/storage-engine/src/conformance/counting.rs
    - crates/storage-engine/tests/branch_open_gets.rs
    - crates/slicefs/tests/branch_open_gets.rs
  modified:
    - crates/storage-engine/src/conformance/mod.rs
    - crates/slicefs/tests/store_v11_fixture.rs

key-decisions:
  - "The engine-level tag is made with publish_with_snapshot, so the same helper serves the later GC and index plans; its snapshot object is not a pack, so the store has n + 1 packs for n blobs (the node has the extra one)."
  - "The slicefs-level store is a directory with FileSync::Skip behind the user Backend, not memory: content::require_store needs pack/, name/ or branch/ on disk, so a memory-only store is refused before any open."
  - "The slicefs store gets its one-entry packs from 5,000-byte files and Tuning::large_object_min = 4 KiB (one chunk each, no compression), not from a data volume: 25 MB of data for 5,000 packs."
  - "No requirement is marked complete: BOPEN-01 needs the index (the counts must stop growing), BOPEN-02 needs the indexed store too."

requirements-completed: []

status: complete
---

# Phase 57 Plan 04: CountingStore and open-count characterization Summary

A shared `CountingStore` now counts pack GETs, table reads, snapshot GETs (a `snap_copy` is 1), value GETs, and LIST calls with their listed items. Two test files use it to show, with numbers, that a branch open on today's code reads one pack table for each pack, on both open paths and at both levels. A copy of the v2.6.0 fixture takes a branch write, a final commit, and reads back.

Test code and the conformance module only. No product file changed (guard below).

Base before the first commit: `S=07f3c738e6d93494922fa3c477d9ed41bfee6d78`.

## Counts (today's code, no store index)

All counts are of the open step only (the counter is armed just before it). `packs` is the number of packs in the store before the open. Every open also does 2 value GETs (`gc/state` and the branch record) and 2 value swaps (the lease marker and the branch).

### Engine level (memory backend, `ManualClock`)

| Path | packs | pack GETs | table reads | packs listed | pack LISTs | value GETs | snapshot GETs | requests |
|---|---|---|---|---|---|---|---|---|
| `root create` (`open_branch_new`) | 101 | 101 | 101 | 101 | 1 | 2 | 0 | 104 |
| `root create` (`open_branch_new`) | 5,001 | 5,001 | 5,001 | 5,001 | 1 | 2 | 0 | 5,004 |
| `mount --branch` (`open_branch_with`) | 101 | 101 | 101 | 101 | 1 | 2 | 0 | 104 |
| `mount --branch` (`open_branch_with`) | 5,001 | 5,001 | 5,001 | 5,001 | 1 | 2 | 0 | 5,004 |

### App level (`root create` is `slicefs::roots::create`; the open is `BranchLog::open_with`)

| Path | packs | pack GETs | table reads | packs listed | pack LISTs | value GETs | value LISTs | snapshot GETs | requests |
|---|---|---|---|---|---|---|---|---|---|
| `root create` | 103 | 106 | 104 | 103 | 1 | 5 | 2 | 1 | 115 |
| `root create` | 5,003 | 5,007 | 5,005 | 5,003 | 1 | 5 | 2 | 1 | 5,016 |
| `BranchLog::open_with` | 103 | 104 | 104 | 104 | 1 | 2 | 0 | 0 | 107 |
| `BranchLog::open_with` | 5,003 | 5,005 | 5,005 | 5,004 | 1 | 2 | 0 | 0 | 5,008 |

`requests` = pack GETs + snapshot GETs + value GETs + the three LIST call counts. At the App level, the root create and the open each add one pack to the store, so the open sees one more pack than `packs`; a table read can be 1 or 2 per pack, and each table here is read once.

The cost of the pack tables is linear: the table reads match the pack count, at 100 and at 5,000. The other requests stay the same (a few value GETs and one LIST). This is the number that plans 57-05 and 57-10 must bring down for a store with an index.

## Time of the new test files (this machine, debug build, warm build)

| Test file | Test time | `cargo test` wall time |
|---|---|---|
| `storage-engine/tests/branch_open_gets.rs` | 0.3 s | 0.9 s |
| `slicefs/tests/branch_open_gets.rs` | 12.7 s | 15.0 s |
| `slicefs/tests/store_v11_fixture.rs` (5 tests, 1 new) | 1.2 s | 6.9 s |

## Tasks

| Task | Commit | What |
|---|---|---|
| 1 (tracer) | f4809fe3 | `conformance/counting.rs`, `pub mod counting`, `tests/branch_open_gets.rs` (engine) |
| 2 | 3558347d | `crates/slicefs/tests/branch_open_gets.rs` |
| 3 | 0f5cc116 | `a_copy_of_the_fixture_takes_a_branch_write` |
| fix | 995f2eae | clippy `clone_on_copy` in the engine test |

The tracer gate: the test of Task 1 ran end to end (a store, a tag, both opens, the counts) before the App-level work, and passed.

## What the fixture test does

`a_copy_of_the_fixture_takes_a_branch_write` copies the fixture to a temp dir, mounts the branch `fixture` writable through `mount::start` with this build (no FUSE), patches 16 bytes at offset 1,000 of `data/random.bin`, creates `written.bin` (30,000 bytes), and runs a clean `shutdown` (the final commit). A read-only mount of the branch then shows the new file, the changed file, and every other entry of the MANIFEST block. `v1` and `fixture-clone` read back as MANIFEST says. Every pack and snapshot object of the fixture has the same SHA-256 after the write, and the write added packs. `data/random-copy.bin` (same bytes as the old `random.bin`) is unchanged, which also covers copy on write over a shared chunk.

The committed fixture was never opened: `git diff --quiet HEAD -- crates/slicefs/tests/fixtures/store-v11` prints present, and `sha256sums_match_the_fixture` passes.

## Product guard

`git diff --name-only 07f3c738 HEAD -- crates`, minus the five allowed paths, has 0 lines. `git rev-list --count 07f3c738..HEAD` is 4, the value of `commits:` above.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The App-level store is a directory, not memory**
- **Found during:** Task 2
- **Issue:** The plan says a `MemShared` for each connect. `content::require_store` (used by `roots::create`, `ref_map`) checks for `pack/`, `name/` or `branch/` on disk, so a memory-only store would be refused as "store not found".
- **Fix:** The user Backend wraps the parts of `DirBackend::connect_with(.., FileSync::Skip)` in one `CountingStore`. 5,000 packs with no file sync ran in 12.7 s in total, inside the 30 s budget. The engine-level test stays on memory.
- **Files modified:** `crates/slicefs/tests/branch_open_gets.rs`
- **Commit:** 3558347d

**2. [Plan wording] `root create` at engine level opens an empty branch**
- **Issue:** The plan lists `open_branch_new` for `root create` and `open_branch_with` for `mount --branch`, with no step to make the branch first. The test makes the mount branch with `open_branch_from` over a held reader of the tag, then counts only the later `open_branch_with`.
- **Impact:** None on the numbers; both paths pay the same `refresh`.

## Known Stubs

None.

## Threat Flags

None. Test code only; no endpoint, auth path or schema change.

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/conformance/counting.rs (one `fn snap_copy`)
- FOUND: crates/storage-engine/tests/branch_open_gets.rs (one `fn full_read_open_reads_one_table_for_each_pack`)
- FOUND: crates/slicefs/tests/branch_open_gets.rs (one `fn root_create_and_branch_open_grow_with_packs_today`)
- FOUND: `fn a_copy_of_the_fixture_takes_a_branch_write` in crates/slicefs/tests/store_v11_fixture.rs
- FOUND commits: f4809fe3, 3558347d, 0f5cc116, 995f2eae
- All three test targets pass.
