---
phase: 57-branch-open-at-scale
plan: 10
subsystem: slicefs-tests
tags: [store-index, bopen-01, bopen-02, bopen-03, fixture, rehash, counting-backend, old-writer]

requires:
  - "57-04: CountingStore, the counting user backend through App, the fixture write test"
  - "57-08: slicefs gc builds the index (gc_report, the store index: line)"
  - "57-09: deltas at commit; Tuning::store_index (off = the seam of an old writer)"
  - "develop merge e5b873b7: the badcopy/ key space and Counts::badcopy_lists"
provides:
  - "slicefs-level BOPEN-01 counts with and without gc (branch_open_gets.rs)"
  - "slicefs-level BOPEN-03 test: a duplicate file after a lazy mount stores no old ID again"
  - "BOPEN-02 on the v2.6.0 fixture: first gc, lazy open, write, delta; old writer with store_index off"
  - "rehash and --dry-run on 9 store states with a complete index, and on 2 states with a partial and a damaged index"
  - "store-state builders in rehash_tests.rs: new_empty_store, pins_only_store, other_hosts_store, mixed_no_host_store, kept_temp_store, mixed_host_store"
affects: [57-11]

estimate:
  tokens: 130000
  tasks: 3
actuals:
  tokens: 9900
  tasks: 3
  commits: 4

plan_head_before: b01bc588447c5428f904f955bc924889c976d1a1
plan_head_after: c7defebf9dae0a817bbd5611b4cfba796696b1c9

tech-stack:
  added: []
  patterns:
    - "a counting user backend (Backend::connect wraps the parts of the directory backend in one CountingStore) for slicefs-level request counts"
    - "BOPEN-03 by IDs: the IDs in the tables of the packs that a write added must not be in any old pack"
    - "store states of the rehash rule run in parallel threads of one test (std::thread::scope), each in its own temp dir"

key-files:
  created: []
  modified:
    - crates/slicefs/tests/branch_open_gets.rs
    - crates/slicefs/tests/store_v11_fixture.rs
    - crates/slicefs-cli/tests/rehash_tests.rs

key-decisions:
  - "BOPEN-01 is not marked complete: the branch open is equal field by field at about 100 and about 5,000 packs, but root create is not equal (its snapshot GETs and, above 64 KiB tables, its table reads change with the store). Owner decision needed."
  - "BOPEN-03 is checked by IDs, not by the pack count: a commit adds packs for its tree nodes and commit object."
  - "The complete index state of the rehash matrix is one collector round (collect_now), not the whole slicefs gc: the expiry pass of gc removes the expired temporary branch of one store state."

requirements-completed: [BOPEN-02, BOPEN-03]
duration: 30min
completed: 2026-12-19
status: complete
---

# Phase 57 Plan 10: slicefs-level proofs of the branch open at scale Summary

Through `App`, the branch open of `mount --branch` costs 6 requests after one `slicefs gc` at every size (3 value GETs, 3 value LISTs, of which 1 is the LIST of the records of bad copies), against 109 and 5,010 with no index. `root create` drops from 117 / 5,018 requests to 19 / 22-24, but it is not exactly flat. A v2.6.0 fixture copy gets its index from the first gc of this build, opens its branch with no table read, writes, and writes a delta. A writer with the index off loses no data. `rehash` and `--dry-run` work on 9 store states with a complete index, and with a partial and a damaged index. All three plan files are test code only. No product code changed.

## Counts at slicefs level (Task 1)

Counting user backend through `App` (`VirtualClock`), files of 5,000 bytes, one pack each (`large_object_min` 4 KiB). `requests` = pack GETs + snapshot GETs + value GETs + pack LISTs + snapshot LISTs + value LISTs. The LIST of the records of bad copies (`badcopy_lists`) is part of `value_lists`; it is shown on its own, not added on top.

| Path | Index | Packs | pack GETs | table reads | snap GETs | value GETs | pack LISTs | packs listed | value LISTs (of which badcopy) | requests |
|---|---|---|---|---|---|---|---|---|---|---|
| `root create` | none | 103 | 106 | 104 | 1 | 5 | 1 | 103 | 4 (1) | 117 |
| `root create` | none | 5,003 | 5,007 | 5,005 | 1 | 5 | 1 | 5,003 | 4 (1) | 5,018 |
| `BranchLog::open_with` | none | 103 | 104 | 104 | 0 | 2 | 1 | 104 | 2 (1) | 109 |
| `BranchLog::open_with` | none | 5,003 | 5,005 | 5,005 | 0 | 2 | 1 | 5,004 | 2 (1) | 5,010 |
| `root create` | after `slicefs gc` | 103 | 4 | 2 | 4 | 6 | 0 | 0 | 5 (1) | 19 |
| `root create` | after `slicefs gc` | 5,003 | 4 | 2 | 7 to 9 | 6 | 0 | 0 | 5 (1) | 22 to 24 |
| `BranchLog::open_with` | after `slicefs gc` | 103 | 0 | 0 | 0 | 3 | 0 | 0 | 3 (1) | 6 |
| `BranchLog::open_with` | after `slicefs gc` | 5,003 | 0 | 0 | 0 | 3 | 0 | 0 | 3 (1) | 6 |

The first gc line in both stores: `store index: built 1 shards, merged 0 deltas, deleted 0 old index objects`.

Extra rows, measured once by hand with a temporary edit of the sizes (not in the committed test):

| Path | Packs | pack GETs | table reads | snap GETs | snap bytes | requests |
|---|---|---|---|---|---|---|
| `root create` after gc | 20,005 | 4 | 2 | 9 | 107,815 | 24 |
| `root create` after gc | 40,007 | 5 | 3 | 10 | 111,848 | 26 |
| `BranchLog::open_with` after gc | 20,005 and 40,007 | 0 | 0 | 0 | 0 | 6 |

What the committed test asserts (`root_create_and_branch_open_are_flat_after_gc`):

- The branch open: equal counts at about 100 and about 5,000 packs, field by field, with 0 table reads and 0 snapshot GETs.
- `root create`: equal counts at both sizes in every field except the two snapshot fields; no pack LIST; one badcopy LIST; snapshot GETs at most `4 + 4 x puts` (16 for 3 puts).
- `root_create_and_branch_open_grow_with_packs_today` (57-04) is unchanged and still passes.

### What `root create` reads (trace, temporary edit of `CountingStore::read`, reverted)

`root create` reads two small objects that older commits stored, each in its own pack. For each, the index gives the place, and a read of the pack table proves it (research C2). Then the object is read.

| Packs | Pack 1 | Pack 2 |
|---|---|---|
| 103 | 253 bytes: 1 table read (the whole pack), 1 read of 151 bytes | 1,138 bytes: 1 table read (the whole pack), 1 read of 10 bytes |
| 5,003 | the same | 131,071 bytes: 1 table read of 64 KiB, 1 read of 10 bytes |
| 40,007 | 250 bytes: the same | 1,062,178 bytes: 2 table reads (64 KiB, then 96,932 bytes), 1 read of 10 bytes |

Pack 2 holds the tree nodes of the seed. Its table grows with the files of the seed, not with the number of packs. Above 64 KiB a table takes two reads. The snapshot GETs change because a run of 64 KiB or less is read whole at its open (about 100 packs) and a longer run is read by pages, and because the page of a lookup depends on where the ID falls. A false "maybe" of the filter adds a page read.

## Duplicate write after a lazy open (Task 1, BOPEN-03)

`a_duplicate_file_after_a_lazy_open_adds_no_pack`, store of 5,003 packs after one gc:

- A writable mount of the branch `dup` (a clone of `base`) writes `dup.bin` with the bytes of the seed file `d43/f04321` and commits at its shutdown.
- The counts of the whole mount (start, write, commit): pack GETs 26, table reads 8, snapshot GETs 19, value GETs 12, pack LISTs 0, value LISTs 5 (badcopy 1), requests 62.
- The chunk ID of the file is in an old pack (checked before the write).
- The commit adds packs (tree nodes and commit). No ID in their tables is in any old pack, so no object is stored again.
- Control: a file of new bytes adds a pack that holds its chunk.

## v2.6.0 fixture (Task 2, BOPEN-02)

`the_first_gc_indexes_a_copy_of_the_fixture`:

- The copy has no `sindex/`. The first `slicefs gc` prints `store index: built 1 shards, merged 0 deltas, deleted 0 old index objects` and makes 1 manifest key and 0 delta keys.
- `BranchLog::open_with` of the branch of MANIFEST through a counting backend: pack GETs 0, table reads 0, pack LISTs 0, value GETs 3, value LISTs 3 (badcopy 1), requests 6.
- The write (new file `written.bin`, 16 bytes changed in `data/random.bin`) commits. After it: 1 manifest key, 1 delta key. The branch reads back with the new and changed files and every other entry of MANIFEST, every tag reads back, and no pack or snapshot file of the copy changed.
- A writable (lazy) mount of the branch then lists the whole tree with the right sha256 values, with 0 pack LISTs (the delta names the new objects): pack GETs 56, table reads 7, snapshot GETs 9, requests 82.

`an_old_writer_on_an_indexed_copy_loses_no_data`:

- After the first gc, a mount through an `App` with `Tuning::store_index` off writes `old-writer.bin` and commits. No delta key is written (still 1 manifest, 0 deltas).
- A writable mount with the index on lists the branch right, the new file too. It makes 1 pack LIST (6 packs listed): the fallback to the full read (research C1). Requests 86, badcopy LISTs 2 (the open and the full refresh).
- The second `slicefs gc` works. Its line is `store index: no build, the index is up to date`.
- After it, a writable mount still makes 1 pack LIST (the same counts). A read-only mount and every tag read back.

The existing write test (`a_copy_of_the_fixture_takes_a_branch_write`, no gc) now calls the helper `write_and_check`, with the same steps and checks. `sha256sums_match_the_fixture` and the read-only check are unchanged. `CHECKED_DIRS` is unchanged. The guard `git diff --quiet HEAD -- crates/slicefs/tests/fixtures/store-v11` prints `present`. `git status --short` of that folder is empty.

## Rehash matrix (Task 3)

Index states (`with_index`):

- `complete`: one collector round (`collect_now`) builds the index. Checks: `IndexBuild::Built`, 1 manifest key, 0 delta keys, 2 new files in `snap/` (a run and a filter).
- `partial`: `complete`, then a write and commit on the branch of this host by an `App` with `store_index` off. Checks: no delta key, more packs.
- `damaged`: `complete`, then 8 bytes in the middle of the run object are changed. The run is the new `snap/` object with no `slfsfilt` tail.
- Each state keeps the kept refs and the head of the store (asserted).

Each run (`rehash_with_index`) does these steps and checks:

1. `record` before the dry run.
2. `rehash --dry-run`.
3. `same_store` (this also runs scrub on the source).
4. The tree of the source files is unchanged, byte for byte (`tree()` lists folders and files, so a new index key or folder fails it). In this matrix `sindex/` exists before the dry run; that a read-only open of a store with no index makes no `sindex/` folder is shown by the existing dry-run tests on stores with no gc (for example `dry_run_changes_nothing_and_reports_an_estimate`).
5. `copy_and_compare(store, &[])` runs the dry run and the real run, and checks that the source is unchanged, that the copy is done, that the kept refs are the same, that no holder branch is left, that every live ID has the SHA-256 tag, that each kept ref has the same files through its own commit, and that scrub of the copy passes.
6. The copy has no `sindex/` folder.

| Test | States | Time alone |
|---|---|---|
| `rehash_works_with_a_complete_index_on_each_store_state` | new-empty, tags-only, pins-only (name in grace), other-hosts, mixed-no-host (expired temp branch, name in grace), kept-temp, mixed-host, many-refs, rich | 32.9 s |
| `rehash_works_with_a_partial_or_damaged_index` | rich x partial, many-refs x partial, rich x damaged, many-refs x damaged | 25.5 s |

Both are under 60 s, so no builder was cut. Together: 43-46 s. The whole `rehash_tests` binary: 69 passed, 199 s.

Scrub of the source passes with the damaged run object in `snap/`. Scrub does not report a damaged index object.

## Tasks

| Task | Commit | What |
|---|---|---|
| 1 (tracer) | 3e1f93ca | `root_create_and_branch_open_are_flat_after_gc`, `a_duplicate_file_after_a_lazy_open_adds_no_pack`; tracer gate: the verify ran again after the commit (3 passed) before Task 2 |
| 2 | a0013839 | `the_first_gc_indexes_a_copy_of_the_fixture`, `an_old_writer_on_an_indexed_copy_loses_no_data`; helper `write_and_check` |
| 3 | 352ad249 | builders taken out of 6 test bodies; `with_index`, `rehash_with_index`, `each_state`; the two matrix tests |
| follow-up | c7defebf | the counted mount after the second gc; the doc comment of the flat test corrected after the trace |

## Checks run

- `cargo test -q -p slicefs --test branch_open_gets`: 3 passed (12-15 s).
- `cargo test -q -p slicefs --test store_v11_fixture`: 8 passed (4.4 s).
- `cargo test -q -p slicefs-cli --test rehash_tests`: 69 passed (199 s).
- `cargo test ... -- rehash_works_with`: 2 passed (43.5 s, after the clippy fix).
- `cargo clippy -q -p slicefs -p slicefs-cli --tests`: no warning in the three files. The first run had 3 `type_complexity` warnings; they were fixed with `type State`.
- No `cargo fmt`. No Docker run (test code only).

## Deviations from Plan

**1. [Plan assertion relaxed] `root create` is not equal field by field.** The plan asserts equal `Counts` and 0 table reads. Measured: 2 table reads at both sizes (the proof of the place of two objects that older commits stored), and snapshot GETs 4 at 103 packs and 7 to 9 at 5,003 packs. The test compares all fields except the two snapshot fields and bounds the snapshot GETs by `4 + 4 x puts`. The branch open keeps the full equality and 0 table reads. BOPEN-01 is not marked (see the owner decisions).

**2. [Plan wording] BOPEN-03 is checked by IDs.** The plan allows this ("compare the ids of the new packs with the ids of the file"). The test reads the tables of all packs before the write, and of the added packs after it. It also asserts that the whole mount makes no pack LIST, so the old copy was found through the index and not through a full read.

**3. [Choice] The mount writes through `slicefs::mount::start`** (the library flow of `mount --branch`). A bare `BranchLog::open_with` writer cannot write a file: chunking is in the chunk store.

**4. [Choice] `with_index` uses `collect_now`, not `slicefs gc`.** `gc_report` runs the expiry pass on real time, and that pass would remove the expired temporary branch of the mixed-no-host state. `collect_now` is one round with the options of `slicefs gc` (grace 0, name grace 24 h, index build on), with no expiry pass. The state is asserted unchanged after `with_index`.

**5. [Choice] `each_state` runs the store states in threads** of one test (one temp dir each), so the 9-state test takes 33 s and not about 2 minutes. A failure names its state.

**6. [Refactor, test code] Builders taken out of test bodies.** The plan names six "builders" that were inline in test bodies. They are now functions (`new_empty_store`, `pins_only_store`, `other_hosts_store`, `mixed_no_host_store`, `kept_temp_store`, `mixed_host_store`), and the old tests call them. The full binary passes (69).

**7. [Rule 3 - Blocking] Close of the counted writer in the fixture test.** The first run hung for 60 s in `ManualClock::sleep`: the counted `BranchLog::open_with` writer was dropped with no close, and the next mount of the branch waited for its lease. The helper now calls `Writer::close`.

**8. [Scope] The flat test asserts `badcopy_lists == 1`** for each counted step, as the launch note asked (the badcopy LIST counted on its own).

## Findings (not fixed: product behavior and owner-accepted rules)

**F1. An old writer's packs stay out of the index after a gc.** After a commit with no delta (a v2.6.0 or v2.7.0 writer, or `store_index` off), the next `slicefs gc` prints `store index: no build, the index is up to date`. By D7 a round rebuilds only for a doomed pack, for no base, or for enough deltas. The index then does not name the new packs, and each lazy open that needs their objects is a full read (1 pack LIST each time) until a later rebuild. The data is safe; the cost is a full read. Measured here only on the fixture (1 pack LIST of 6 packs, the same counts before and after the second gc); the cost at 5,000 packs is not measured here (engine row of 57-05: 203 table reads at 203 packs). After one commit by a v2.6.0 or v2.7.0 writer, a `mount --branch` of that branch is a full read again until a rebuild, while gc prints "up to date". The old-binaries run of 57-11 will meet this. A round lists all packs already, so a possible fix is to rebuild when the pack list has a pack that neither the base nor a delta names. This is a change of the D7 rule and is for the owner or for 57-11.

**F2. The proof read of an index hit reads the whole table of the pack (observed in the trace; the calling code was not traced).** For `root create` this is one GET of a 253-byte pack and one of a 64 KiB table, and two GETs (161 KiB) at about 40,000 seed files, for a 10-byte object. The read path could check the object by its hash (`pack::verified` already does this check) and skip the table read for a read. A put that dedups still needs a proof. This changes rule C2 of the research; it is a question for the owner, not a measured fix.

**F3. Scrub does not report a damaged index object.** With a run object changed in `snap/`, scrub of the source passes. The index is advisory, so this is not data loss, but an operator does not see the damage.

## Owner decisions needed

1. **BOPEN-01 for `root create`.** The branch open of `mount --branch` is flat: 6 requests at 103, 5,003, 20,005 and 40,007 packs. `root create` is 19, 22 to 24, 24 and 26 requests. It stays bounded (the snapshot reads have a bound that does not depend on the packs; the table reads depend on the size of one pack, not on the number of packs), but it is not equal. Choose one: accept "bounded, does not grow with N" and mark BOPEN-01, or ask for F2 (and a fixed read size) first.
2. **F1:** rebuild the index when a round sees packs that the index does not name, or keep D7 as it is.

## Known Stubs

None.

## Threat Flags

None. Test code only. T-57-30 (old-writer test), T-57-31 (`record`, `same_store` and `tree()` around each dry run, with each index state; no index folder made by a read-only open is shown by the existing dry-run tests on stores with no index) and T-57-32 (temp copies only, the fixture guard) are covered as the plan says.

## Self-Check: PASSED

- FOUND commits (ancestors of HEAD): 3e1f93ca, a0013839, 352ad249, c7defebf; `git rev-list --count b01bc588..HEAD` = 4 before the SUMMARY commit.
- FOUND files: crates/slicefs/tests/branch_open_gets.rs, crates/slicefs/tests/store_v11_fixture.rs, crates/slicefs-cli/tests/rehash_tests.rs.
- Acceptance greps: each of the 7 test names prints 1; the fixture guard prints `present`.
- `docs-check summary 57-10-SUMMARY.md b01bc588 HEAD`: ok (no docs page changed).

## Owner answer (2026-12-20)

1. BOPEN-01 is complete. The branch open is flat at 6 requests. `root create` grows only from 19 to 26 requests between 103 and 40,007 packs. F2 (check an object by its hash, not by its pack's whole table) and F3 (scrub reports a damaged index object) are in issue #730.
2. F1: yes. GC also rebuilds the index when it finds a pack that neither the index nor a delta covers, for example packs of a v2.6.0 or v2.7.0 writer. This changes the rebuild rule D7. The work is in plan 57-11, or a small step before it.
