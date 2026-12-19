---
phase: 57-branch-open-at-scale
plan: 06
subsystem: storage-engine-store-index
tags: [store-index, tracer, one-way-door, filters, deltas, hostile-input, backend-folders]

requires:
  - "57-01 owner answer: layout B, sindex/, bits in the manifest, D1-D14 as proposed"
  - "57-05 thin path: Space::Index, ROLE_INDEX_RUN, manifest v1, RunWriter, StoreIndex, CollectOptions::index_build"
provides:
  - "snapshot::ROLE_INDEX_FILTER (4) and snapshot::INDEX_RUN_VERSION (1, head byte 14 of every role-3 object)"
  - "store_index: filter object form (FILTER_VERSION 1, FILTER_TAIL 68), shard_bits, SHARD_TARGET, RunWriter::with_filters"
  - "store_index::write_delta and the delta reader (DELTA_LIST, StoreIndex::deltas, delta_fetches)"
  - "StoreIndex counters: filter_fetches, filter_no, run_lookups, filter_cache_bytes; IndexCfg::filter_cache, delta_cache"
  - "CollectOptions::index_shard_bytes (default 32 MiB): the GC build writes 2^bits shards, each with a run and a filter"
  - "the collector reads the origin of a filter object from its tail, and keeps role 4 under a manifest of an unknown version"
affects: [57-07, 57-08, 57-09, 57-10, 57-11]

estimate:
  tokens: 160000
  tasks: 3
actuals:
  tokens: 21610
  tasks: 3
  commits: 5

plan_head_before: ec6e04852d4856c557fd0a69360f3d50c5339130
plan_head_after: 5308c02e6555014d05f7cd4646237467d18682f2

tech-stack:
  added: []
  patterns:
    - "an index object of its own form carries a version byte, a role byte and a magic in its tail, checked with a short hash before any read or allocation"
    - "a reader handle keeps all fetched filters in one scratch file and one page cache with a byte budget"

key-files:
  created:
    - crates/storage-engine/tests/store_index_objects.rs
  modified:
    - crates/storage-engine/src/store_index.rs
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/src/index.rs
    - crates/storage-engine/src/collect.rs
    - crates/object-core/src/extsort.rs
    - crates/storage-engine/tests/store_index.rs
    - crates/storage-engine/tests/branch_open_gets.rs
    - crates/storage/src/conformance.rs
    - crates/storage-s3/tests/layout.rs
    - crates/slicefs/tests/backend_conformance.rs

key-decisions:
  - "Run and delta objects (role 3) carry a version byte: head byte 14 = 1 (INDEX_RUN_VERSION). Roles 0-2 keep 0 there. A run of another version reads as damage: the index falls back, the collector keeps it."
  - "Filter object (role 4) is its own form, not the snapshot form: P pages of 4096 bytes (4080 bits + 16-byte BLAKE3 short hash), then a 68-byte tail: version 1, role 4, hash tag, shard bits, writer id, number, ids, pages, short hash of the tail, magic slfsfilt."
  - "The filter part of an id is part_of of index.rs over its digest with the shard bits shifted out; its 7 bits are probes of index.rs (10 bits and 7 probes for each id, D5)."
  - "The delta key value is empty (the key text names the object, D2). Deltas are read newest first by origin number, then writer, then key: the key has no time, so across writers the order is only a tie rule."
  - "A handle lists the delta keys at its open (one LIST, at most DELTA_LIST = 1000 keys): an indexed open is now 2 value LISTs and 1 value GET for the index, as the design page says."

requirements-completed: []
status: complete
completed: 2026-12-19
duration: 55min
---

# Phase 57 Plan 06: Store index objects of layout B (shards, filters, deltas, hostile bytes) Summary

A GC round with `index_build` now picks the shard bits from the entry count and `CollectOptions::index_shard_bytes`, and writes one run and one filter object for each shard, then the manifest. A lookup asks the filter of the shard first: the filter is fetched whole one time into one scratch file of the handle and read through a page cache with a byte budget, and a "no" costs no run read. `store_index::write_delta` writes a commit delta and its create-once key. A handle lists the delta keys at its open and looks in the deltas, newest first, before the base. Every index object kind refuses hostile bytes with no panic and no wrong answer. The directory and S3 backends keep the `sindex/` folder rules, and the storage conformance suite covers `Space::Index`. The build switch is still off by default, so the product does not change until plan 57-08.

## Counts of the tracer (Task 1)

Test `a_sharded_base_with_filters_answers_every_id`: memory backend, `ManualClock`, 5,000 one-entry packs plus the node (5,001 objects), one GC round with `index_shard_bytes` 50,000.

| Item | Value |
|---|---|
| Shards (`bits` 3) | 8, each with a run and a filter |
| 1,000 miss ids on a fresh handle: filter GETs | 8 (one for each shard) |
| Filter "no" answers | 1,000 |
| Run lookups after a filter "maybe" | 0 |
| Run page GETs for the misses | 0 (snapshot GETs in all: 8, the filters) |
| After the 5,001 hits: filter GETs / run GETs in all | 8 / 8 |
| Damaged objects | 0 |

Why no false positive: a filter has at least one part of 4 KiB. A shard of about 626 ids then has about 52 bits for each id, so the derived false-positive rate is (1 - e^(-7 x 626 / 32,640))^7, about 5 x 10^-7. The plan's 0.82% (about 8 of 1,000) is the rate at 10 bits for each id, which a shard of the 32 MiB target has. The test allows up to 30 run lookups, and it fails when the filter is bypassed (then all 1,000 misses read a run).

The rate at 10 bits for each id is measured by the unit test `filters_of_many_parts_answer_at_their_rate`: `bits` 2, 52,224 ids, 4 shards with filters of 4 parts each. The ids of each shard spread over all 4 parts (so the shifted part rule and the page offsets work), every id is found, and 10,000 absent ids gave **86 run lookups (0.86%)** against 82 derived (0.82%). The test band is 30 to 160.

## Version bytes (owner rule: a version byte for each object defined here)

| Object | Version | Where | Unknown version |
|---|---|---|---|
| Round manifest value | 1 | byte 0 (57-05) | no manifest: full refresh; GC keeps it and every run and filter |
| Run of a base shard (role 3) | 1 | head byte 14 (`INDEX_RUN_VERSION`); it was a zero byte | the object does not read (no role gives the tail hash): `Lost`, fallback; GC counts it in `snaps_damaged` and keeps it |
| Delta object | 1 | the same run form (role 3, head byte 14) | skipped and counted; the shard is not made dead |
| Filter object (role 4) | 1 | tail byte 0 (`FILTER_VERSION`) | no filter (the lookup reads the run); GC cannot read its origin, counts it in `snaps_damaged` and keeps it |
| Delta key | none | the key text `d-<hex 66>-<len:016x>` (D2, unchanged); its value is empty and no reader GETs it | a key text that does not parse is skipped |

Any later change of these bytes needs a read path or a conversion for every older version (the store rule since v2.6.0). The comments in `store_index.rs` and `snapshot.rs` say so.

## For the owner: one-way bytes chosen in this plan

The owner answer fixed D1-D6. These bytes were not written down in it, and this plan chose them. None is released (the build switch is off and no store has a manifest), so each can still change before plan 57-08 turns the build on. After that, each is format 11 for ever.

1. **Run version byte:** head byte 14 of a role-3 object is 1. It was a zero byte. Runs written by the 57-05 commits (version 0 there) no longer read; no store has them.
2. **Filter object form:** 4096-byte pages (4080 bytes of bits and a 16-byte BLAKE3 short hash), then the 68-byte tail described above, with magic `slfsfilt`. D1 says "snapshot form, role byte 4 for a filter". The design page (layout B row) and this plan describe the filter as pages and a tail of its own, so the filter is not a snapshot-form object; role 4 is a byte of its tail.
3. **Filter part rule:** `part_of` over the digest shifted left by `bits`, and the shard bits in the tail. With the plain digest, all ids of a shard would be in a few parts.
4. **Delta key value:** empty. The key text of D2 is unchanged.
5. **Delta order:** by origin number (highest first), then writer id, then key. The key has no time, so this is only a tie rule across writers.

No one-way item of D1-D6 (role bytes 3 and 4, the key syntax, the shard rule of D4, 10 bits and 7 probes, one unsharded delta for each commit) was changed.

## Hostile cases tested

Filter object (`a_hostile_filter_is_no_filter`; each gives no filter, every object is still found, the filter is counted as damaged one time): cut by one byte (no GET), no page (no GET), one page more than the tail says, role 3, version 2, another hash tag, other shard bits, shard bits 200, a page count of `u64::MAX`, zero pages, an id count above the bits, a bad tail hash, a bad magic, one page with a bad hash, junk bytes, a filter that is gone.

Run and manifest (`a_hostile_run_or_manifest_gives_no_wrong_answer`): a run cut short is `Lost` one time and a miss after that, and the other shard still answers; a manifest with bits 17 at the length that fits 17, a manifest one byte short, and a one-byte manifest each give no index. (57-05 tests a changed run page, a role-0 object under a manifest, a gone run, wrong manifest lengths, versions and half-none names.)

Delta keys (`a_hostile_delta_is_skipped`; each is skipped, each that parses counted one time, the good delta still answers): `d-junk`, `d-`, a key with a short hex part (all three do not parse), a length field one more and one less than the object, a key that names no object, an object cut short, an ordinary role-0 snapshot object, a filter object named as a delta, a delta with a page of a bad hash (found at a lookup, then dropped).

Run version (`snapshot::tests::a_run_has_a_version_byte_and_another_version_does_not_read`): roles 0-2 have 0 in byte 14 and read; a role-3 object has 1 and reads; version 2 with a tail hash that fits it does not read.

`write_delta` (`deltas_are_written_once_and_read_newest_first_before_the_base`): a second write of the same delta is `AlreadyExists` and adds no key; ids out of order or an id twice are `BadInput`; no entry writes nothing; a key with another value is `AlreadyExists` and the value stays.

No check allocates from a length of the store before its bound check: the filter length is checked against the page form and `snapshot_whole_max` (64 MiB) before the GET, the copy goes to a scratch file through the fixed buffer of the backend, a piece past the end is refused, and the tail counts use checked arithmetic.

## Tasks

| Task | Commit | What |
|---|---|---|
| 1 (tracer) | 486ffdf2 | shard bits, filter object form and builder, the filter reader, the run version byte, the collector reads filter origins; the tracer test |
| 2 RED | 15e985d7 | the delta, hostile-input and filter-collection tests (did not compile: no `write_delta`) |
| 2 GREEN | 13ac897e | `write_delta`, the delta list at open and the delta reader; the run-version unit test; the 57-05 count asserts below |
| 3 | 5570fa20 | `Space::Index` in the storage conformance suite, the S3/directory folder test, the root-entries test of the directory store |
| 1 (follow-up) | 5308c02e | unit tests: filters of 4 parts at their rate, `shard_bits` against the D4 rows; the `IndexCfg` doc of the delta bounds |

Tracer gate: the Task 1 verify (`store_index_objects` tracer, `store_index`, `branch_open_gets`) passed end to end before Task 2 began.

## Deviations from Plan

**1. [Owner rule] Run version byte.** The snapshot head had 2 zero bytes after the role byte. Byte 14 is now the run version, 1 for role 3 only. Roles 0-2 do not change by one byte. This changes the bytes of the role-3 runs that 57-05 writes; no store has them (switch off, not released).

**2. [Rule 2 - Missing critical] The collector knows filter objects.** A filter is not in the snapshot form, so without a change the collector counts each filter in `snaps_damaged` and keeps it for ever. `snap_origin` now reads the filter tail when the snapshot open says damage, and returns the origin with role 4; the `index_foreign` guard covers roles 3 and 4. Test: four rounds collect the runs and filters of older builds with `snaps_damaged` 0, and a newest manifest of an unknown version keeps them all.

**3. [Rule 1 - Correctness] The filter part rule shifts the shard bits out.** All ids of a shard have the same first `bits` bits, so `part_of` over the plain digest would put them in a few parts of the filter. The part is `part_of` over the digest shifted left by `bits`. `probes` is unchanged. The shard bits are in the filter tail, and a filter with other bits than its manifest is no filter.

**4. [Rule 3 - Blocking] `SortedFile::len` is public** (it was `cfg(test)`), with `is_empty`. The build needs a count before its one pass. It is an upper bound (an id can have more than one place), so a filter gets 10 bits or more for each id on average; a heavier shard can get somewhat less.

**5. [By design, asserts changed on purpose] 57-05 counts.** An indexed open makes 2 value LISTs (manifest keys and delta keys; the design page says 2 LIST + 1 GET), not 1: `indexed_open_is_flat` and `gc_builds_the_index_and_a_branch_open_uses_it`. The first dedup put makes 2 snapshot GETs (filter and run), not 1. A re-list that finds a newer manifest makes 2 value LISTs (`a_lost_run_is_found_again_through_a_newer_manifest`). The indexed open is still flat (equal counts at 101 and 5,001 packs).

**6. [Plan wording] A second create of the same delta key.** The plan says it fails as `AlreadyExists`. A second `write_delta` of the same delta does fail as `AlreadyExists`, at the object (the origin is in its bytes). The key alone, with the same empty value, is not an error: `swap_sure` reads back the same bytes and takes it as its own write (the key names the same object). A key with another value gives `AlreadyExists`.

**7. [Choice] "Newest first" for deltas.** The key text (one-way, D2) has no time. At the first lookup all listed deltas are read whole (one GET each) and ordered by origin number, highest first, then writer id, then key. The numbers of one writer rise; for two writers the order is only a tie rule. Any hit is a hint that the table read proves, so the order does not change correctness.

**8. [Choice] Sizes.** `IndexCfg` has `filter_cache` and `delta_cache` (1 MiB each); each delta gets `delta_cache / deltas` of page cache, at least one 16 KiB page. One LIST of at most `DELTA_LIST` (1,000) keys at open; plan 57-09 adds the cap of D7 and the fall back. A filter longer than `snapshot_whole_max` is no filter (no GET). A damaged filter or delta counts in `damaged()`; `Probe::Lost` stays for base runs only, so a lost delta or filter never makes a shard dead.

**9. [Choice] The origins of a build** are `take_origins(2 << bits)` (a run and a filter for each shard).

## What this plan does not do (read before 57-08, 57-09 and 57-11)

- **BOPEN-01 and BOPEN-02 are not complete.** The switch is off; no store has a manifest. No requirement is marked complete (as in 57-05).
- No GC merge of deltas and no delete of old manifest keys or delta keys (57-08). The runs and filters of an older build are collected as unnamed objects by a later round.
- **The collector of this build removes delta objects and keeps their keys.** A delta object is a role-3 object that no manifest names, so `unnamed_snaps` dooms it when its origin is below the floor of its writer. A probe (a temporary test, not committed) confirmed it: after `write_delta` and one round, the object is `NotFound` and the `d-` key stays. A reader then counts that delta as damaged and goes on. No product code writes a delta yet, so this has no effect today. Plan 57-08 Task 1 item 2 adds the keep rule ("each delta object" that a listed key names is kept).
- `crates/slicefs-cli/tests/seed_snapshot_tests.rs:46-58` opens every `snap/` object with `SnapshotReader::open(...).unwrap()`. A filter object (role 4, own form) does not open that way. It is not hit today (the build switch is off); when 57-08 turns `index_build` on by default, that test must skip role-4 objects (or use the collector rule of `snap_origin`). No other product code lists `snap/` but the collector.
- Deltas at open: the first lookup reads every listed delta whole (one GET each, up to `DELTA_LIST` = 1,000) under the delta lock. Each delta holds one open file, and a delta of at most 64 KiB is whole in RAM. The soft open-file limit of a macOS process from launchd is 256 (`launchctl limit maxfiles`). Plan 57-09 must cap the deltas that an open reads well below that (the cap of D7).
- No delta at commit (57-09). `write_delta` is ready; plan 57-09 calls it and wires `IndexCfg` and the shard target into `Tuning`.
- The local disk of the filters grows by each filter that a lookup fetches, for the life of the handle (T-57-18; the disk budget comes in 57-09).
- `docs/design/store-index.md` and `docs/design/store-format.md` do not yet describe the filter bytes, the run version byte (head byte 14) or the delta key value. Plan 57-11 rewrites the page; it must take the tables above.

## Checks run

- `cargo test -p storage-engine --test store_index_objects`: 6 passed (tracer with `--nocapture` gives the counts above).
- `cargo test -p storage-engine --test store_index --test branch_open_gets`: 20 + 3 passed.
- `cargo test -p storage-engine --lib store_index`: 15 passed (2 new: `filters_of_many_parts_answer_at_their_rate`, `shard_bits_give_the_shards_of_the_design_page`); `--lib snapshot::tests`: 1 passed.
- `cargo test -p storage-engine -p object-core`: 40 test binaries, all pass, exit 0.
- `cargo test -p storage`: all pass. `cargo test -p storage-s3 --test layout`: 5 passed.
- `cargo test -p slicefs --test backend_conformance --test store_v11_fixture`: 3 + 5 passed (the fixture `CHECKED_DIRS` is unchanged).
- `cargo test -p slicefs-cli --test engine_layout_tests`: 17 passed (unchanged; no `index/` folder).
- `cargo clippy --all-targets` on storage-engine and object-core, and `--tests` on storage, storage-s3 and slicefs: no warning outside `vendor/`. No `cargo fmt`.
- Coverage gate (`scripts/safety/coverage.sh`, Linux Docker): `result=ok`, see "Coverage" below.

## Coverage

`scripts/safety/coverage.sh` (Linux Docker, nextest, whole workspace), second run: 3,002 tests run, 3,002 passed, 31 skipped. `COVERAGE tests workspace=95.43 ... storage=97.71 storage-engine=96.24 storage-s3=93.48`, `COVERAGE floor=95.00 result=ok`. (57-05: workspace 95.44, storage-engine 96.29.)

The first run failed: 5 tests of `slicefs-cli` (`collector_service_tests` 2, `collector_tests` 1, `collector_wiring_tests` 2) hit their 60 s watchdog at the same time. During that window this executor compiled and ran storage-engine tests on the host, in parallel with the instrumented run in the Docker VM. The same 5 tests pass on macOS (18 s, 40 s and 19 s for the three binaries) and in the second run with no host load. The index build is off in them, and the only code of this plan that they run is the `snap_origin` fallback on a damaged snapshot object. This is a timeout under load that I caused, but the owner rule "flake seen once: fix now" applies: see "Open items".

## Open items

- The 60 s watchdogs of the 5 collector tests above fail under CPU load in an instrumented run. No issue was filed and nothing was pushed (the executor rules of this run). Owner: file an issue or accept.

## Threat Flags

| Flag | File | Description |
|---|---|---|
| threat_flag: new-store-input | crates/storage-engine/src/store_index.rs | Filter objects and delta keys and objects are read from the store (T-57-15, T-57-16): checked tails, page hashes, lengths before any GET or allocation; a bad object is no filter or a skipped delta, never a wrong answer. |
| threat_flag: local-disk | crates/storage-engine/src/store_index.rs | Fetched filters stay in one scratch file of the handle (T-57-18): at most `snapshot_whole_max` for each filter, one filter for each shard; no total budget yet (57-09). |

## Known Stubs

None. The build switch is off by design (plan 57-08 turns it on).

## Self-Check: PASSED

- FOUND: crates/storage-engine/tests/store_index_objects.rs, crates/storage-engine/src/store_index.rs
- FOUND commits: 486ffdf2, 15e985d7, 13ac897e, 5570fa20, 5308c02e (all ancestors of HEAD); `git rev-list --count ec6e0485..HEAD` = 5
- Acceptance greps: `ROLE_INDEX_FILTER` in snapshot.rs 2 (>= 1); `pub(crate) fn part_of` in index.rs 1; `index_shard_bytes` in collect.rs 4 (>= 2); `pub fn write_delta` in store_index.rs 1; `fn ` in tests/store_index_objects.rs 21 (>= 8); `Space::Index` in storage/src/conformance.rs 5 (>= 1)

## Owner answer (2026-12-18)

The owner accepted all five layouts listed under "Decisions for you": run and delta version byte (head byte 14 = 1), the filter in its own form (4 KiB pages, 68-byte tail, magic `slfsfilt`, role 4 in the tail), the shifted filter part rule, the empty delta key value, and the delta order by origin number. The collector-test timeout under load is filed as issue #712.
