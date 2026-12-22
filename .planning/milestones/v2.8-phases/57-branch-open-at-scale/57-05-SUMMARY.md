---
phase: 57-branch-open-at-scale
plan: 05
subsystem: storage-engine-store-index
tags: [store-index, tracer, one-way-door, lazy-writer, gc-build, fallback]

requires:
  - "57-01 owner answer: layout-b-changes (sindex/, bits in the manifest, D14 yes)"
  - "57-04 CountingStore and the open-count characterization"
provides:
  - "storage::Space::Index (folder sindex/): made by the first key write; a read of a store without it makes nothing"
  - "snapshot::ROLE_INDEX_RUN (3), SnapshotBuilder::with_role"
  - "storage_engine::store_index: key codec, manifest codec, RunWriter, StoreIndex (lookup, open_newer), IndexCfg"
  - "CollectOptions::index_build (off): the base build in both exits of Collector::run, manifest last"
  - "Writer lazy mode: a branch open with a manifest reads no pack table; put, pin, read, relocate and contains resolve through the index, then the full refresh"
affects: [57-06, 57-07, 57-08, 57-09, 57-10, 57-11]

actuals:
  tokens: 23600
  tasks: 3
  commits: 5

plan_head_before: faffd4eb5a6f105096d6d48a5bbaab75458f2037
plan_head_after: c64cc3ebd5ea37a05e7a51e74b97b8cbcb32c847

key-files:
  created:
    - crates/storage-engine/src/store_index.rs
    - crates/storage-engine/tests/store_index.rs
  modified:
    - crates/storage/src/shared.rs
    - crates/storage/src/shared_dir.rs
    - crates/slicefs/src/backend/dir.rs
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/conformance/counting.rs
    - crates/storage-engine/tests/branch_open_gets.rs

key-decisions:
  - "Owner answer 2026-12-18: manifest value = version byte (1), `bits` byte (limit 16), then 2^bits shards of 82 bytes (run name, filter name; 33-byte key and u64 length, little endian); zero name = none; an unknown version is no manifest for a reader and the collector keeps it and every run"
  - "Owner OK 2026-12-18: the number in `m-<u64::MAX - n:016x>` is a build number (newest listed number + 1, or gc.round for the first), not gc.round"
  - "A lost run marks its shard dead for that handle (later lookups miss with no request); only a newer manifest gives a new handle"
  - "A lazy writer ends its lazy mode at the first full refresh and then behaves as a full writer"
  - "PLACE (the sorted places record of a GC round) grew from 42 to 51 bytes so that the base build can read offset, raw length and kind; internal scratch format, no store format change"

requirements-completed: []
status: complete
---

# Phase 57 Plan 05: Thin end-to-end store index path (tracer) Summary

A GC round with `CollectOptions::index_build` writes one base run object and then the round manifest. A branch open on that store lists the manifest key, reads the manifest and nothing else: 4 requests at 100 packs and at 5,000 packs, no pack table read, no pack LIST. A put of a chunk of an old pack dedups through the index (one table read, no new pack). A read, a pin, a relocate or a `contains` that the index cannot answer lists the manifest keys once more and then runs the full refresh. The build switch is off by default and no store of today has a manifest, so the product does not change until plan 57-08.

## Owner answer on the manifest (2026-12-18, applied after the first report)

The owner answered the open decision. Both points are now code and tests.

1. **Manifest value: a version byte is added.** Byte 0 is the format version (1), byte 1 is `bits`, then `2^bits` shards of 82 bytes. The value length must be exactly `2 + 82 * 2^bits`. `bits` is at most 16, lengths are little endian, and a name of 33 zero bytes with length 0 means none. The owner note is "Mind conversion is necessary", so:
   - A reader that sees an unknown version does not fail the open and does not trust the value. The manifest is absent for it, and the open uses the full refresh of today.
   - The collector does not delete, overwrite or shadow a newest manifest of an unknown version. With such a manifest it builds no index (`index_foreign`), and it keeps every run object (`unnamed_snaps` skips role 3).
   - Any later change of the value needs a read path or a conversion for every older version (store rule since v2.6.0). This is a comment in `store_index.rs` and a paragraph in `docs/design/store-index.md` (status still "proposal").
2. **Manifest key number: the build number is kept.** The number in `m-<u64::MAX - n:016x>` is the newest listed number + 1 (`gc.round` for the first build), not `gc.round`. The owner agreed.

Tests: the version 1 round trip and the 1,314-byte size at 16 shards (unit); a wrong length, a wrong version and the old form with no version byte are refused (unit); a manifest of another version, a short value and a long value each give the full-read open with right data (`a_manifest_of_an_unknown_version_or_length_gives_the_full_read_open`); a round leaves a newest manifest of an unknown version and every run alone, and the test fails when the guard is removed (`a_round_leaves_a_manifest_of_an_unknown_version_and_every_run_alone`). A value that is damaged but has version 1 stays "absent", and a build may go on over it.

The first report said "no version byte" and "1 + 82 * 2^bits". Those were replaced by this answer. The STATE blocker is removed.

## Owner D values used

D1 role 3 · D2 `Space::Index`, folder `sindex/`, delta key and round manifest, written last by the collector · D3 full `Loc` with a dictionary (50 B + 41 B) · D4 `bits` in the manifest value (this plan builds `bits` 0, one shard; the reader and the builder handle any `bits` up to 16, with unit tests at 3) · D6 delta key codec only (no delta is written yet) · D8 the first GC with the switch builds the index · D9 page 16 KiB · D10 one lookup for each put · D12 the switch is `CollectOptions::index_build`, off · D14 not in this plan.

## Counts (engine level, memory backend, `ManualClock`)

The counter is armed for the open step only. `requests` = pack GETs + snapshot GETs + value GETs + the three LIST call counts.

| Path | Index | packs | pack GETs | table reads | pack LISTs | packs listed | value GETs | value LISTs | requests |
|---|---|---|---|---|---|---|---|---|---|
| `root create` (`open_branch_new`) | none | 101 | 101 | 101 | 1 | 101 | 2 | 1 | 105 |
| `root create` | none | 5,001 | 5,001 | 5,001 | 1 | 5,001 | 2 | 1 | 5,005 |
| `mount --branch` (`open_branch_with`) | none | 101 | 101 | 101 | 1 | 101 | 2 | 1 | 105 |
| `mount --branch` | none | 5,001 | 5,001 | 5,001 | 1 | 5,001 | 2 | 1 | 5,005 |
| `root create` | built by one GC round | 101 | 0 | 0 | 0 | 0 | 3 | 1 | 4 |
| `root create` | built by one GC round | 5,001 | 0 | 0 | 0 | 0 | 3 | 1 | 4 |
| `mount --branch` | built by one GC round | 101 | 0 | 0 | 0 | 0 | 3 | 1 | 4 |
| `mount --branch` | built by one GC round | 5,001 | 0 | 0 | 0 | 0 | 3 | 1 | 4 |

The indexed counts at 101 and 5,001 packs are equal field by field (`indexed_open_is_flat`). The 3 value GETs are the branch record, `gc/state` and the manifest; the LIST is the manifest key. The 57-04 numbers for no index were 104 and 5,004: every open now makes one more value LIST (the manifest key list that finds no key). That LIST is in the default path of every branch open of every store, with the switch off.

Other counts from the tests (`tests/store_index.rs`): the first put of an old chunk makes 1 table read and 1 run read (a whole copy of the run, 1 snapshot GET); the second put of the same chunk makes none; a read of an id that the index lacks lists the manifest keys once (1 value LIST) and then the packs once (1 pack LIST, 203 table reads at 203 packs).

## Tasks

| Task | Commit | What |
|---|---|---|
| 1 (tracer) | 285a95f1 | `Space::Index`, `ROLE_INDEX_RUN`, `store_index.rs`, the GC build, the lazy writer and the shared resolve step (place, pin, relocate, contains); the tracer test and 12 unit tests |
| 2 | a4fffc4c, 2f460514, c64cc3eb | tests of every read-path rule, damaged and lost runs, condemned packs, deleted packs, the moved/ chain; a fix commit for the review points below |
| 3 | 25d26594 | `indexed_open_is_flat` and `a_duplicate_after_a_lazy_open_adds_no_pack`; `full_read_open_reads_one_table_for_each_pack` is unchanged |

The tracer gate: the tracer test ran end to end (GC, indexed open, one dedup hit, one fallback read) and passed before Task 2; the verify of Task 1 was run again before the Task 2 tests.

## Deviations from Plan

**1. [Plan wording] No RED commit for Task 2.** The shared resolve step (`resolve`, `follow_moved`, `load_pack`, the lost-run handling) landed with the Task 1 commit, because `place`, `pin` and `map_hit` share it with the tracer path. The Task 2 tests passed when first run, so no RED commit exists. History is not rewritten. Review found two real gaps afterwards (item 3 below), fixed with their tests in c64cc3eb.

**2. [Rule 3 - Blocking] The sorted places record grew.** The plan builds the base "from the sorted places file", but that record had only (id, good, pack, stored). The base needs offset, raw length and kind (D3). `PLACE` is now 51 bytes (was 42) and `place()` takes the `Loc`. It is the scratch of a round, not a store format. Cost: every GC round sorts 9 more bytes for each object, also with the switch off.

**3. [Rule 1/2 - Review fixes, c64cc3eb]**
- A lost run was opened again, with a LIST and a GET, at every later lookup. Now the shard is dead for its handle (later lookups miss with no request) and only a newer manifest gives a new handle. Test: the second put after a loss makes 0 snapshot GETs and 0 value LISTs, and the loss count is exactly 1.
- A plain index miss went straight to the full refresh. Now `resolve`, `pin` and `relocate` list the manifest keys once more (a round after the open can have a newer manifest) and then refresh. Tests assert the one value LIST.
- A manifest key of the last number made `n + 1` overflow. Now the build stops with no error. Test added.
- `shared_dir`: a failed sync of the store folder at the first index write did not break the handle, and a retry found the folder and skipped the sync. Now the handle is broken, as after any failed sync. Test added.

**4. [Choice] `mapped` is not dropped when the handle is replaced.** The plan says to drop the caches and `mapped` at a new open of the index. `mapped` and the index of places go together (a table that was read stays in the index), so dropping one would load a table twice. Only the manifest handle and its run caches are new.

**5. [Choice] The pack list of a no-record relocate.** The re-list of the index keys before the full refresh cannot find the object of a relocate (the call has no ids), so it only replaces the handle. It is done as the plan says (one LIST, asserted).

**6. [Choice] NOT_SURE packs stay out of the base,** as `refresh` gives no hit for them. Old manifest keys and old runs are not deleted by this plan: the runs of an older manifest are collected by a later round (`unnamed_snaps`), the manifest keys stay (plan 57-08 deletes them).

## What this plan does not do (read before 57-06 and 57-08)

- **BOPEN-01, BOPEN-02 and BOPEN-03 are not complete.** They are proved at engine level with the switch on. With the switch off (the default) no store has a manifest, so no open uses the index. No requirement is marked complete.
- **No deltas.** An object stored after the last build is not in the index, so the first read, pin or commit of such an object (for a long-lived branch: its own earlier commits) runs the full refresh, and that ends the lazy mode. This is the first-commit cost of research Pitfall 7. Plan 57-09 writes the deltas.
- **`Writer::contains` can run a full refresh on a lazy writer** (index miss, then LIST of keys, then refresh), where it was index-only. Callers: `ChunkStore::try_contains` (`engine.rs`), `ChunkStore::contains` (`engine.rs:745`, "true or an error is false") and `metadata::closure::walk_closure` (`closure.rs:33`). All three need "absent" to be true, so the change is for correctness; each call for an absent id costs one full refresh on a lazy writer.
- **A failed build fails the round.** `build_index` runs inside `Collector::run` (the early exit and before step 11). An error of the backend there ends the round with that error; the runs that were written stay as unnamed snapshot objects and a later round collects them.
- The first-open cost of a run is one whole copy (a run of at most 64 MiB is read whole); at 5,001 entries it is 1 GET.
- Memory is bounded: the reader holds at most `IndexCfg::open_runs` (8) runs with `page_cache` (1 MiB) of pages each; the build holds one run builder. Plan 57-09 wires both into `Tuning`.
- The design page `docs/design/store-index.md` still says "proposal"; plan 57-11 rewrites it.

## Checks run

- `cargo test -p storage-engine --test store_index` (18), `--lib store_index` (13), `--test branch_open_gets` (3), `cargo test -p storage-engine` (all), `-p storage` (all), `-p storage-s3 -p slicefs --lib`, `-p slicefs --test store_v11_fixture --test backend_conformance --test branch_open_gets`, `-p slicefs-cli --test engine_layout_tests --test store_create_tests --test gc_cli_tests --test gc_clock_tests --test scrub_report_tests --test rehash_tests` (67): all pass.
- The project coverage gate, `scripts/safety/coverage.sh` (Linux Docker, nextest, whole workspace): 2,989 tests run, 2,989 passed, 31 skipped. `COVERAGE tests workspace=95.44 ... storage=97.61 storage-engine=96.29`, `floor=95.00 result=ok`.
- `cargo clippy --all-targets` on `storage`, `storage-engine` and `slicefs`: no new warning. No `cargo fmt`. `cargo check --workspace --all-targets` passes.
- New tests: 13 unit tests in `store_index.rs`, 18 in `tests/store_index.rs` (all virtual time, each with a watchdog), 2 in `tests/branch_open_gets.rs`, 2 in `shared_dir.rs`, 1 in `dir.rs`.

## Threat Flags

| Flag | File | Description |
|---|---|---|
| threat_flag: new-store-input | crates/storage-engine/src/store_index.rs | Manifest, run objects and keys are read from the store (T-57-11, T-57-14): a value is checked for its exact length and `bits` before any allocation; a run goes through the snapshot reader checks (offsets, page hashes, role); a wrong entry is only a pack to look at, and the table read is the proof. Hostile-input tests for the codecs are in `store_index.rs`; plan 57-06 adds the rest. |
| threat_flag: new-store-write | crates/storage/src/shared_dir.rs | The first write of `Space::Index` makes the folder `sindex/` and its lock file in a directory store. A read makes neither. |

## Known Stubs

None. The build switch is off by design (plan 57-08 turns it on).

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/store_index.rs, crates/storage-engine/tests/store_index.rs
- FOUND commits: 285a95f1, a4fffc4c, 25d26594, 2f460514, c64cc3eb (all ancestors of HEAD)
- `fn indexed_open_is_flat`, `fn a_duplicate_after_a_lazy_open_adds_no_pack` and `fn full_read_open_reads_one_table_for_each_pack` are in crates/storage-engine/tests/branch_open_gets.rs (one each)
- `grep -c "fn " crates/storage-engine/tests/store_index.rs` is 27, with 18 tests (at least 6)
