---
phase: 57-branch-open-at-scale
plan: 09
subsystem: storage-engine-store-index
tags: [store-index, writer, delta, tuning, filter-pages, single-flight, gc-keep-list, upload-slots]

requires:
  - "57-01 owner answer: D6 (one delta for each commit), D11 (delta at commit), D12 (on when a manifest exists), D13 (pin as today; measure)"
  - "57-06: write_delta, filter form (4 KiB pages, 68-byte tail), delta keys"
  - "57-07 addendum: upload slots from a 32 MiB budget"
  - "57-08: GC merges deltas, index build on by default"
provides:
  - "Each commit and each tag of a writer that found a manifest at its open writes one delta (object, then key) before its swap"
  - "Tuning::store_index, index_keys_max, index_page_cache, index_filter_disk; IndexCfg::of"
  - "StoreIndex::open_capped and Opened; a branch open above the key cap uses the full refresh (counted)"
  - "A lookup reads the filter tail once and only the 4 KiB filter page of its id; runs are read by ranges"
  - "Single flight for run opens, ranged reads, filter tails and filter pages"
  - "CollectOptions::index_keep_keys and Collected::index_keep_full"
  - "conformance::counting::synthetic_index and Counts::snap_bytes"
affects: [57-10, 57-11]

estimate:
  tokens: 160000
  tasks: 3
actuals:
  tokens: 31650
  tasks: 4
  commits: 10

plan_head_before: ab76c519ed2e66c2a81017544f58a8a99cf63032
plan_head_after: d193d4174aaba3d68aaf557bbf06b3692932f502

tech-stack:
  added: []
  patterns:
    - "a writer logs the entries of each uploaded pack in an external sort and writes the delta between the pack-list object and the swap"
    - "single flight: the first lookup fetches, the others wait for its result; an error goes to each of them, and nothing is kept"
    - "the deltas of one index handle share one scratch file; the filter pages share one scratch file of fixed 4 KiB slots"

key-files:
  created:
    - crates/storage-engine/tests/store_index_writer.rs
  modified:
    - crates/storage-engine/src/store_index.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/error.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/conformance/counting.rs
    - crates/slicefs/src/collector.rs
    - crates/storage-engine/tests/store_index.rs
    - crates/storage-engine/tests/store_index_objects.rs
    - crates/storage-engine/tests/collect_index.rs

key-decisions:
  - "D12 read as written: any writer that finds a manifest at its open writes deltas, also a tag writer (Writer::open) and a branch writer that later runs a full refresh. The delta mode is fixed at the open."
  - "index_keys_max default 640 (10 x the D7 key limit of 64). The deltas of one handle share one scratch file, so they hold one open file in all, not one each."
  - "Index runs are read by ranges: one read of the tail and the roots at the open, then one 16 KiB page for each lookup (a run of 64 KiB or less is whole in that first read)."
  - "adopt_older keeps the indexed path (R15): its cost is bounded by its closure."
  - "A round of the collector keeps the objects of at most 10,000 delta keys by name."

requirements-completed: []
status: complete
completed: 2026-12-19
duration: 3h
---

# Phase 57 Plan 09: The writer side of the store index Summary

A writer that finds a store index manifest at its open now writes one delta at each commit and each tag. The delta has the entries of the packs that the writer stored since its last delta. A later writer finds these chunks through the delta, with no full refresh. `Tuning` has the switch and the limits of the index. A lookup reads only the one 4 KiB page of a filter that holds the bits of its id, and lookups that need the same page share one GET. A round of the collector keeps a bounded list of delta keys.

Words in this text:

- **Delta**: an index object (role 3) that one commit writes, with the entries of its new packs, and its key `d-<object>-<length>` (D6).
- **Full refresh**: `Writer::refresh`, a LIST of all packs and a read of each pack table. Its cost grows with the packs.
- **Lazy writer**: a branch writer that read no pack table at its open, because the store has an index.
- **Single flight**: when many lookups need the same page, one lookup fetches it and the others wait for that result.

## Preconditions

`57-01-SUMMARY.md` "Owner answer": D6 = one delta for each commit, D11 = delta at commit, D12 = index writes on when a manifest exists with a `Tuning` switch, D13 = pin as today and measure. These are the values that this plan uses. No re-plan was necessary.

## Tuning defaults

| Field | Default | What it does |
|---|---|---|
| `store_index` | `true` | On: a writer uses the index when the store has a manifest, and writes deltas. Off: no LIST of index keys, the full refresh at a branch open, no delta (the seam of a v2.6.0 or v2.7.0 writer). |
| `index_keys_max` | 640 | The most delta keys that a branch open reads. Above it: the full refresh, counted in `Writer::index_full_opens`. 0 is refused (`BadInput`). |
| `index_page_cache` | 64 MiB | The RAM of the page caches of one handle: half for the open runs (at most 8, an equal part each), half for the deltas (an equal part each, at least one 16 KiB page each). |
| `index_filter_disk` | 256 MiB | The bytes of filter pages that one handle keeps on the local disk (65,536 slots of 4 KiB; the oldest page goes first). 0: no filter is read. |
| `CollectOptions::index_keep_keys` | 10,000 | The most delta keys whose objects a round keeps by name. |

RAM of the deltas: each delta that reads holds its roots and its part of the page cache (half of `index_page_cache`, at least one 16 KiB page each), and a delta of 64 KiB or less is also whole in RAM. At the cap of 640 the bound is about 640 x 64 KiB + 32 MiB = 72 MiB. The deltas of most commits are much smaller. Requests: the first lookup of a handle reads each listed delta whole, one GET each, one after the other under one lock (up to 640 GETs).

## Task 1: delta at commit

Order in `commit_on` and in `make_tag` (a tag): packs durable (`prepare` flushes), pack-list object or snapshot object, delta object, delta key, swap of the branch or of the lease. The writer adds the entries of each uploaded pack to an external sort (`DeltaLog`, buffer `SnapshotCfg::sort_bytes`) after the upload, with no other lock held. The origin number of the delta stays in the in-flight set until its key is written.

Test `a_commit_writes_a_delta_and_the_next_writer_uses_it` (200 one-entry packs and one round of the collector):

| Step | Result |
|---|---|
| Writer A: 50 new blobs and a node, one commit | 1 delta key; the key names the object |
| A commit with no new pack | no delta |
| Writer B (a branch of the tag) puts the same 50 blobs | no new pack, 0 pack LISTs, 0 puts, 50 table reads, 1 snapshot GET (the delta, read whole one time) |
| Writer C: the backend refuses the delta key one time | the commit works, `delta_errors` = 1; the next commit writes its own delta |

Other tests in `tests/store_index_writer.rs`:

- `a_delta_object_stays_until_its_key_is_written`: a hook runs 2 rounds of the collector (grace 30 s, the writer renews beside them) between the write of the delta object and the swap of its key. The object stays, and a new handle finds each id through the delta. Mutation run (origin released before the write): the test still passes, because the floor of the lease also keeps the own packs of the same commit, whose numbers are lower than the number of the delta. The log of a delta only has packs that are still in `own` at that time, so the pin is a second guard.
- `a_writer_with_a_lost_lease_writes_no_delta`: after another writer takes the branch with force, the first commit of the old writer fails, and its later commits write no delta (they fail in the read of the lease before the delta step). A tag writer whose lease is lost comes to the delta step at a tag of a held commit (`publish_from`) with the entries of its earlier puts: it writes no delta. A mutation run without the check of the lost lease fails this test.
- `a_manifest_of_an_unknown_version_or_length_gives_the_full_read_open` (57-05 test, extended): under a manifest of another version, a short one or a long one, neither a branch writer nor a tag writer writes a delta (`has_manifest` reads the value, as a branch open does).
- `a_tag_writer_on_an_indexed_store_writes_a_delta`: with no manifest a tag writer writes no delta. After a round, a tag writer writes the delta of its tag. A branch of that tag re-puts the node of the tag and commits: 0 pack LISTs, 21 table reads, 2 snapshot GETs.

## Task 2: switch, key cap, budgets

- `with_the_switch_off_the_writer_neither_reads_nor_writes_the_index`: switch off on an indexed store of 201 packs: the open makes 1 pack LIST, 201 table reads and 0 value LISTs. The commit writes no delta. Each of the 200 blobs reads back right. A tag writer with the switch off makes 0 value LISTs.
- `above_the_key_cap_the_open_reads_all_tables`: 5 delta keys. Cap 4: not lazy, `index_full_opens` 1, 1 pack LIST, 71 table reads. Cap 5: lazy, 0 pack LISTs. In both cases the writer writes deltas. Cap 0: `BadInput`.
- `with_no_filter_disk_no_filter_is_read`: 0 filter GETs. 50 misses on a run of 3,000 entries: 11 run GETs (163,736 bytes); each miss reads at most one run page.
- `the_page_caches_stay_in_their_budget`: budget 262,144 bytes, 8 shards and 4 deltas; the most bytes held at one time: 215,718.
- `the_filter_pages_stay_in_their_disk_budget`: a budget of 4 pages and lookups on 8 pages: the bytes on the disk stay at most 16,384, the oldest page goes and is fetched again (1 more GET), a kept page costs no GET, and each id answers right.
- `deltas_share_one_open_file`: 300 deltas read by one lookup: the open files of the process go from 4 to 5.

## Task 3: the costs that move to the first commit

Two stores: K = 1,000 one-entry objects and about 100 (1,101 packs) or about 5,000 (6,001 packs) other one-entry packs, each indexed by one round (1 shard).

| Test | Packs | Table reads | Pack LISTs | Snapshot GETs (run + filter) | Snapshot bytes | Puts | Requests |
|---|---|---|---|---|---|---|---|
| `scattered_duplicates_cost_one_table_read_for_each_pack` | 1,101 | 1,000 | 0 | 10 (8 + 2) | 142,231 | 0 | 1,010 |
| same | 6,001 | 1,000 | 0 | 39 (36 + 3) | 466,815 | 0 | 1,039 |
| `first_commit_after_a_lazy_open_is_bounded_by_the_node` | 1,101 | 1,000 | 0 | 12 (8 + 2, + 2 list pages) | 243,552 | 3 | 1,012 |
| same | 6,001 | 1,000 | 0 | 40 (35 + 3, + 2 list pages) | 725,204 | 6 | 1,040 |
| `the_pin_loop_of_adopt_older_does_not_grow_with_the_store` | 1,101 | 1,000 | 0 | 10 (8 + 2) | 142,331 | 1 | 1,015 |
| same | 6,001 | 1,000 | 0 | 39 (36 + 3) | 467,302 | 1 | 1,044 |

- No case makes a new pack (scattered duplicates) or a full refresh. The root pin of the commit is a local hit (Pitfall 7).
- All counts but the snapshot GETs are equal at both sizes. The run GETs are 1 open and the pages of the run that the 1,000 ids touch: at most 8 at 1,101 entries and 36 at 6,001 entries (the bound in the test is 1 + location pages + dictionary pages). They grow with the pages that the ids touch, and are never more than K x 2 + 1.
- The first commit also differs in its puts: 3 at 1,101 packs and 6 at 6,001 packs. These are the pages of the pack-list object of the commit (D-10) that change, not the index. The test asserts at most 8.
- R15 decision: `adopt_older` keeps the indexed path. Its cost is bounded by its closure (1,000 table reads for 1,000 pins), not by the store.

Docs (`writer.rs`): `refresh` names its callers (`Writer::open`; a branch open with no usable index, the switch off or too many deltas; the last step of the resolve in `pin`, in a read and in `relocate`) and drops "A long writer calls it from time to time". `contains` says what the code does (see deviation 6).

CONTEXT [Scope] item: there is no periodic refresh. The real callers of `refresh` on a lazy writer (`pin`, a read, `relocate`) use the index first, then a newer manifest, and only then the full refresh.

## Task 4: filter page range reads and single flight

Bytes that a lookup reads from a filter:

| | Before this plan (57-06) | After |
|---|---|---|
| First lookup in a shard | the whole filter, 1 GET | the tail, 68 bytes (1 ranged GET), and the 4 KiB page of the id (1 ranged GET) |
| Filter of 64 pages (test) | 262,212 bytes | 4,164 bytes |
| Later lookup, same page | 0 (whole filter on disk) | 0 (page on the local disk) |
| Later lookup, other page | 0 | 4,096 bytes |

`bytes_read_do_not_grow_with_the_filter` (1,000 absent ids, each on its own filter page in both stores, 100 ids for each shard, filters of 128 pages):

| Shards | GETs | Bytes read | Whole filters |
|---|---|---|---|
| 8 | 1,008 | 4,096,544 | 4,194,848 |
| 64 | 1,064 | 4,100,352 | 33,558,784 |

The page bytes are 4,096,000 in both stores; the rest is one tail of 68 bytes for each filter.

Runs: before this plan a run was copied whole at its first lookup (1 GET of the whole run, up to 64 MiB; the shard target is 32 MiB). Now the open reads the tail and the roots with one ranged read of 64 KiB (the roots of a 32 MiB run are about 240 KB, which is one more read), and a lookup reads one 16 KiB page of locations and one of the dictionary. A run of 64 KiB or less is whole in the first read.

Single flight (`same_page_is_fetched_once_in_flight`, 8 threads, each GET held open until the other 7 lookups wait for it): 5 GETs, one each for the filter tail, the filter page, the run open, the page of locations and the page of the dictionary; 35 waits (5 x 7); all 8 lookups find the right pack. Repeated 25 times: no fail. `a_failed_shared_fetch_fails_every_waiter`: the held tail GET fails, all 8 lookups get the `Io` error, the damage count stays 0, and a later lookup fetches the tail again (2 GETs of it in all). The table of fetches in flight has at most 1,024 keys; a fetch above it runs alone (unit test). A leader that unwinds gives its waiters an error (unit test).

## Other items of the order

**GC keep list (57-08 finding).** `keep_index` reads at most `index_keep_keys` delta keys, in pages, and sets `Collected::index_keep_full` when the store has more. Test `a_flood_of_delta_keys_keeps_a_bounded_list` (cap 5, 8 deltas of a writer with no lease): the objects of the first 5 keys stay, the other 3 follow the floor rule and go. Merged deltas per round stay capped at 1,000 (`DELTA_LIST`).

**Open files (57-06 finding).** The deltas of one handle share one scratch file, and the filter pages share one. The open runs are read by ranges from the backend and hold no file. So a handle holds at most 2 open files of its own, also with 640 deltas. Before this plan each delta held one open file, and the launchd limit of a macOS process is 256 open files.

**Upload slots (owner order: measure, do not change the default).** Binary: release build of ab76c519, copied to the scratchpad; no cargo command ran during the runs. Memory backend, 1 GiB, 40 ms for each request, interleaved.

Jobs 4 with the default slots (budget), 3 more rounds (`runs/upload-budget-j4-more`, load1 23.0-24.7):

| Run | 4/8/32 ms | 256/1024/4096 ms | Ratio [range] |
|---|---|---|---|
| 57-07 addendum (load1 about 42-52) | 3876 [3040-3908] | 4156 [4141-4208] | 1.07 [1.06-1.38] |
| This plan (load1 23-25) | 2513 [2438-2792] | 4008 [3994-4010] | **1.60 [1.43-1.64]** |
| Both, 6 runs each | 2916 | 4076 | 1.40 [1.02-1.73] |

The time of 256/1024/4096 is stable (3994-4208 ms). The time of 4/8/32 changes with the load of the machine, and at a lower load the ratio is above 1.5.

Profile 256/512/1024 (`max_object` 1 MiB, so the budget gives 32 slots), `--large-slots 32` (the same count as the budget) against 8:

| Writer | Jobs | Slots | First commit ms | Max in flight | Upload threads (put threads) |
|---|---|---|---|---|---|
| file writer | 1 | 32 | 4874 [4792-5006] | 8-9 | 11 |
| file writer | 1 | 8 | 5158 [4925-6315] | 8 | 10 |
| file writer | 4 | 32 | 2067 [1934-2444] | 10-17 | 14-21 |
| file writer | 4 | 8 | 2008 [1996-2015] | 10 | 13 |
| 1 MiB objects put directly | 1 | 32 | 2077 [1984-2181] | 30-32 | 31-33 |
| 1 MiB objects put directly | 1 | 8 | 6005 [5977-6060] | 8 | 9 |
| 1 MiB objects put directly | 4 | 32 | 1673 [1670-1760] | 32 | 33 |
| 1 MiB objects put directly | 4 | 8 | 5970 [5958-5986] | 8 | 9 |

Through the file writer only chunks of exactly 1 MiB are large, so 32 slots fill to at most 17 and the time does not change. With 1 MiB objects put directly, 32 slots use 33 threads and the first commit is about 2.9 to 3.6 times faster than with 8 slots.

## Tests run

- `cargo test -q -p storage-engine --test store_index_writer` (11), `--test store_index` (24), `--test store_index_objects` (6), `--test collect_index` (8), `--test pack_list`, `--test branch_open_gets`, `--lib store_index` (17): pass.
- `cargo test -q -p storage-engine --no-fail-fast` (all, before the GC keep-list change): exit 0.
- `cargo test -q --workspace --no-fail-fast` (macOS, at cc928f03): 207 test binaries, 3,058 passed, 0 failed, 31 ignored, exit 0. This includes `metadata` (the callers of `adopt_older`), the model and each-step runs, `gc_cli_tests` and `branch_open_gets`.
- The same at d193d417: 206 binaries, 3,040 passed, 0 failed, 31 ignored; the binary `slicefs-cli --test follow_tests` was ended by SIGABRT (see "Open items"). `follow_tests` alone afterwards: 20 passed, 3 times (23 s each).
- `store_index_writer` now has 13 tests.
- `cargo clippy -q -p storage-engine --all-targets --features conformance`: no warning. No `cargo fmt`.
- Coverage, `scripts/safety/coverage.sh` (Linux Docker, nextest, whole workspace), no host build during each run:

| Run | HEAD | Result |
|---|---|---|
| 1 | cc928f03 | stopped at the first fail: `store_index_writer::the_pin_loop_of_adopt_older_does_not_grow_with_the_store`, 3 puts at 6,001 packs against 1 at 1,101 (deviation 10, fixed in 39c37780) |
| 2 | 39c37780 | stopped at the first fail: `slicefs commit_timer::tests::timer_commits_changes_and_waits_for_the_gate`, "the timer tries a commit and waits for the gate: not seen in 10s" (see "Open items") |
| 3 | 39c37780 | 3,044 run, 3,044 passed, 31 skipped; `COVERAGE tests workspace=95.47 ... storage-engine=96.32 slicefs=94.42 slicefs-cli=92.90`, `floor=95.00 result=ok` (57-08: workspace 95.44, storage-engine 96.20) |
| 4 | d193d417 (final code, after the review fixes) | 3,046 run, 3,046 passed, 31 skipped; `COVERAGE tests workspace=95.47 ... storage=97.71 storage-engine=96.31 slicefs=94.39 slicefs-cli=92.90`, `floor=95.00 result=ok` |

All new tests use `ManualClock` or no clock, and a real-time watchdog. The single-flight tests use threads, a condition variable in the test backend and `yield_now`; they do not sleep.

## Asserts of earlier tests that changed on purpose

| Test | Old | New | Why |
|---|---|---|---|
| `store_index.rs::gc_builds_the_index_and_a_branch_open_uses_it` | 2 snapshot GETs for the first duplicate put | 3 | filter tail, filter page, run open (Task 4) |
| `store_index_objects.rs::a_sharded_base_with_filters_answers_every_id` | at most 1 filter GET for each shard; `filter_cache` | at most 2 (tail and page); 2 x shards in all; bytes = shards x (68 + 4096); `filter_disk` | Task 4 |
| `store_index_objects.rs::a_hostile_filter_is_no_filter` | 1 + (fetched) | 2 + (0, 1, or 2 for a bad page hash) | the good filter is 2 GETs; a bad page is found at its page read |
| `store_index.rs` unit `filters_of_many_parts_answer_at_their_rate` | 4 filter GETs | 4 + 16, bytes and disk bytes asserted | Task 4 |
| `collect_index.rs::gc_merges_deltas_and_an_index_run_pins_no_pack` | 21 deltas listed and merged | 22 | the tag writer writes the delta of its tag (D12) |

## Deviations from Plan

**1. [Commit order] Code of Tasks 2 and 4 landed with the Task 1 commit (065c219a).** The reader part of `store_index.rs` was written once for the delta, the `Tuning` sizes, the filter pages and the single flight. So Tasks 2 and 4 have no separate RED commit; their tests came in 841e0821 and 9be1dcd7. The Task 1 verify passed before the other tests were written.

**2. [D12] Tag writers write deltas.** The plan says that a writer "in full mode" writes no delta. D12 says index writes are on when a manifest exists. A `Writer::open` writer now reads the newest manifest after its refresh (one value LIST and, when a manifest is there, one value GET), and its tags write a delta. A manifest of an unknown version or a damaged one is no manifest for this check. Without this, the first commit of a branch of a tag that was made after the last round runs a full refresh (O(packs), research Pitfall 7). A branch writer that runs a full refresh later still writes deltas (the mode is fixed at the open).

**3. [Task 4, beyond the action] Runs are read by ranges.** The done line of Task 4 says one 16 KiB run page. With the whole copy, the first lookup in a shard read the whole run (up to 32 MiB at the shard target). Now the open reads at least 64 KiB (tail and roots) and each lookup one page of locations and one of the dictionary (two pages, not one). The roots of a 32 MiB run are about 240 KB, so with 65,536 shards and 8 open runs a lookup in a cold shard reads about 300 KB of roots. See the owner decisions.

**4. [Plan wording] "Equal counts at both sizes".** The run page GETs and the bytes grow with the pages that the 1,000 ids touch (8 against 36), and the puts of the first commit with the pages of the pack list (3 against 6). All other counts are equal; the tests assert the equality without these and bound them.

**5. [Plan wording] `contains`.** The plan says that `contains` answers from the local index only. Since 57-05, on a lazy writer it asks the index, a newer manifest and then the full refresh. The doc says what the code does.

**6. [Finding] The origin pin of a delta is a second guard.** See Task 1: the mutation run passes.

**7. [Finding] A writer that does not yet know that its lease is lost can write one delta**, before its swap fails. That delta names durable packs; each hit still goes through the table read (T-57-29).

**8. [Scope] `collect.rs`, `collector.rs`, `error.rs`, `conformance/counting.rs`** are not in `files_modified`: the GC keep-list bound (owner order), `Error::copy` for the single flight (moved from `writer.rs`), and the test helpers `synthetic_index` and `Counts::snap_bytes`.

**9. [API] `IndexCfg`** has no `filter_cache` (the filter pages are on the local disk now) and has `keys_max` and `filter_disk`; `filter_cache_bytes()` gives the bytes on the disk and is `u64`. `filter_fetches()` counts ranged GETs (tail and pages), and `filter_bytes()` is new.

**10. [Rule 1 - Test bug, 39c37780] The adopt_older test compared the puts of the commit.** The first Linux coverage run gave 3 puts at 6,001 packs and 1 at 1,101. The puts are the pages of the new pack list of the commit, and a page ends where a pack key has some bits; the pack keys hold the random id of the writer. So the count changes from run to run. The test now bounds the puts (at most 8), as the first-commit test does.

**11. [Name] The writer step is `Writer::write_delta` (7591ee7f),** so the key link of the plan (`commit_on` calls `write_delta`) holds; it was `commit_delta` before. It calls `DeltaLog::write`, which calls `store_index::write_delta`. The coverage run 3 was at 39c37780; 7591ee7f only renames the method (`store_index_writer` and clippy pass).

**12. [Finding] First-commit paths that still reach the full refresh.** These tests do not cover them, and plan 57-10 must not read "no O(packs) cost" past them: a delta that failed (its entries are not in the index until the next round); a writer with the switch off, and an old binary (no delta); objects stored after the last round by a writer that did not find a manifest at its open; and, not verified, a pin whose pack the index names while a round has it condemned (`load_pack` gives no hit, so `pin` lists the manifest key again and then runs the full refresh).

**13. [Choice] The open of a run reads 64 KiB first.** The roots of a 32 MiB run (about 240 KB) need a second GET. `first_read(len)` of `snap_file.rs` would make it one GET of about 1 MiB. No owner-accepted layout byte changed in this plan (folder `sindex/`, manifest version 1, run and delta head byte 14 = 1, filter form, key texts).

## Owner decisions needed

1. **BOPEN-05 at jobs 4.** Three more rounds give 1.60 [1.43-1.64], above 1.5; all 6 runs give 1.40 [1.02-1.73]. BOPEN-05 is marked complete since the 57-07 addendum. Keep it, or reopen it.
2. **A cap on the large slots.** With 1 MiB objects put directly, the budget gives 32 slots and 33 threads, and the first commit is about 3 times faster than with 8 slots. Through the file writer the 32 slots fill to at most 17 and give no gain. The default is unchanged.
3. **`index_keys_max` 640.** Worst-case RAM of the deltas about 72 MiB, and up to 640 GETs, one after the other, at the first lookup of a handle. A store whose GC runs rarely (no `--gc-interval`) gets more than 640 deltas, and then each branch open is a full refresh again.
4. **Roots of a run for each cold shard.** At 65,536 shards and 8 open runs, a lookup in a cold shard reads the tail and the roots of its run (about 300 KB for a 32 MiB run). A smaller shard target or more open runs changes this.
5. **Tag writers write deltas (deviation 2).** Accept, or keep tags out of the index until the next round.

## Open items

- **Flake seen once, not caused by this plan (as far as known).** Coverage run 2 failed in `slicefs commit_timer::tests::timer_commits_changes_and_waits_for_the_gate`: the timer thread did not come to its wait for the gate in 10 s of real time, and it committed only when the test panicked and let the gate go. During that run, a container of another agent (`rust:1.100.1-slim`, a review scratchpad) ran beside the coverage container. Run 1 (the same slicefs code) and run 3 passed this test. This plan does not change the commit timer or the gate. The cause is not proven. Owner rule "flake seen once: fix now": the test needs an issue (it has the same kind of real-time limit as the tests of #712). No issue was filed (this executor does not push or write to GitHub).

- **Second flake seen once.** In the workspace run at d193d417 the binary `slicefs-cli --test follow_tests` was ended by SIGABRT, after `a_follower_frees_the_slot_at_the_last_close_only` (no watchdog of its own) ran for more than 60 s. The abort came from the 60 s watchdog of another test of the binary; its message was lost with the captured output, so it is not known which test. Alone the binary passed 3 times in 23 s each, and coverage run 4 at the same HEAD passed it. The store of that test has no round of the collector, so it has no manifest, and the code of this plan does one LIST there, as before. The cause is not proven; the test needs an issue (owner rule).

## Requirements

BOPEN-01 and BOPEN-03 are not marked complete. The engine tests of this plan show no O(packs) cost in the first commit and dedup through a delta, but BOPEN-01 asks for `root create` and `mount --branch` tests, and plan 57-10 makes them through `App` and the v2.6.0 fixture.

## Threat Flags

| Flag | File | Description |
|---|---|---|
| threat_flag: local-disk | crates/storage-engine/src/store_index.rs | Filter pages (bounded by `index_filter_disk`) and deltas (each up to `snapshot_whole_max`, at most `index_keys_max` of them) go to scratch files of the handle. Each page is checked against its hash at each read from the disk. |
| threat_flag: new-store-write | crates/storage-engine/src/writer.rs | Each commit and tag writes a delta object and a `d-` key. A failed write is counted and never fails the commit (T-57-26). |

## Known Stubs

None.

## Self-Check: PASSED

(Updated after the review fixes; see the counts below.)

- FOUND: crates/storage-engine/tests/store_index_writer.rs, crates/storage-engine/src/store_index.rs, crates/storage-engine/src/writer.rs, crates/storage-engine/src/store.rs, crates/storage-engine/src/collect.rs
- FOUND commits (ancestors of HEAD): 065c219a, 841e0821, 8cc46b41, 9be1dcd7, cc928f03, 088f2ab9, 39c37780, 7591ee7f, d193d417 (and 37238dc1, the first SUMMARY commit); `git rev-list --count ab76c519..HEAD` = 10 before this commit, 9 of them code, tests or data
- Acceptance greps: `write_delta` in writer.rs >= 1; `fn a_commit_writes_a_delta_and_the_next_writer_uses_it` 1; `pub store_index: bool` in store.rs 1; `index_keys_max` in store.rs >= 2; `index_filter_disk` in store.rs >= 2; `A long writer calls it` in writer.rs 0; `fn first_commit_after_a_lazy_open_is_bounded_by_the_node` 1; `fn scattered_duplicates_cost_one_table_read_for_each_pack` 1; `fn the_pin_loop_of_adopt_older_does_not_grow_with_the_store` 1; in tests/store_index.rs `fn a_lookup_reads_one_filter_page` 1, `fn same_page_is_fetched_once_in_flight` 1, `fn a_failed_shared_fetch_fails_every_waiter` 1

## Owner answer (2026-12-19)

1. BOPEN-05 is recorded as partial, as READ-01 was in v2.7. One thread passes; four threads straddle 1.5. See REQUIREMENTS.md.
2. No cap on large upload slots: slots = 32 MiB / chunk size stays as it is.
3. `index_keys_max` stays at 640. Issue #729 tracks merging deltas without a full GC and the RAM cost per delta.
4. Tag writers write deltas, following D12. Accepted.
5. Flakes seen once: #724 (`commit_timer` 10 s real-time wait) and #728 (`follow_tests` SIGABRT).
