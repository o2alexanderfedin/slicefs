---
phase: 57-branch-open-at-scale
plan: 11
subsystem: storage-engine-store-index
tags: [store-index, gc, rebuild-rule, old-binaries, docs, coverage, bopen-01, bopen-02, bopen-03]

requires:
  - "57-01: old-binaries.sh and run.sh old-binaries; the owner answer on D1-D14"
  - "57-08: GC builds and merges the index; the store index: line"
  - "57-09: deltas at commit; Tuning::store_index (off = the seam of an old writer)"
  - "57-10: finding F1 and the owner answer of 2026-12-20 (GC rebuilds for packs that the index does not cover)"
provides:
  - "D7 rebuild rule: a round also builds when a listed pack has an object that the base and the deltas do not name (Collected::index_uncovered)"
  - "INDEXED=1 mode of old-binaries.sh with the steps old-gc-keeps-index and new-gc-after-old"
  - "docs/design/store-index.md as the design page of what was built"
  - "pointers from store-format.md, storage-many-writers.md and README.md; the rebuild case in docs/user/roots.md"
affects: []

estimate:
  tokens: 150000
  tasks: 3
actuals:
  tokens: 26268
  tasks: 4
  commits: 4

plan_head_before: 056a71ddbe1387d9b85d3d4abde8a9503c42bde0
plan_head_after: 936948f9db024f405c3f5fca92a4141d75f19eeb

tech-stack:
  added: []
  patterns:
    - "coverage from the pack dictionaries of the index objects (no location page), one bit for each listed pack, one pass over the sorted places of the round"

key-files:
  created: []
  modified:
    - crates/storage-engine/src/collect.rs
    - crates/slicefs/src/collector.rs
    - crates/storage-engine/tests/store_index_writer.rs
    - crates/storage-engine/tests/collect_index.rs
    - crates/slicefs/tests/store_v11_fixture.rs
    - scripts/docker-linux-test/old-binaries.sh
    - scripts/docker-linux-test/run.sh
    - docs/design/store-index.md
    - docs/design/store-format.md
    - docs/design/storage-many-writers.md
    - docs/user/roots.md
    - README.md

key-decisions:
  - "Coverage is known with no layout change: the pack dictionaries of the base runs and of the deltas name the covered packs. No pack set or count is stored."
  - "An object is covered when any of its places (durable for sure) is in a named pack, so a duplicate-only pack does not make a rebuild loop."
  - "Places of a live writer (at or above its floor) do not count: its next commit writes their delta."
  - "When packs are left after the base and the listed deltas, the delta keys are listed one more time (a commit between the key list and the pack list)."

requirements-completed: [BOPEN-01, BOPEN-02, BOPEN-03]
duration: 145min
completed: 2026-12-19
status: complete
---

# Phase 57 Plan 11: GC coverage rebuild, old binaries on a real index, the design page, and the gates Summary

GC now builds a new base of the store index when a listed pack has an object that neither the base nor a delta names (owner answer of 2026-12-20, finding F1 of 57-10). It finds those packs from the pack dictionaries of the base runs and the deltas, with no layout change. After the commit of an old writer, the next `slicefs gc` builds, and the next branch open reads no pack table. The v2.6.0 and v2.7.0 binaries work on a store with a real base and a delta (16 of 16 steps ok). `docs/design/store-index.md` is now the design page of what was built. The macOS and Linux tests pass, but the coverage gate gave no number: its one run stopped at the 60 s watchdog of a `slicefs-cli` collector test (#712) while the host was under load.

## Part A: the coverage rule of D7 (commit 9756a253, tests 936948f9)

Code (`collect.rs`, `index_round`): when a base exists, the round dooms no pack and the deltas are below the limits, the round calls `uncovered`:

1. `cover` opens each base run and each delta that step 3 listed with `ListReader` and reads only its dictionary pages. Each named pack gets a bit (`by_name` and `listed_at`, one byte for each listed pack). An object that is gone, does not read, or is not role 3 names no pack. A dictionary that does not read to its end names no pack.
2. `count_uncovered` makes one pass over the sorted places of the round. For each object it skips places that are not durable for sure. When no place is in a named pack, each GOOD place (not of a live writer) marks its pack.
3. When packs are left, it lists the delta keys once more and reads only the new ones, then counts again.
4. A count above 0 builds (`IndexBuild::Built`); `Collected::index_uncovered` holds the count (summed in `run_rounds`).

No byte layout changed. The `store index:` line text did not change.

Tests (all with `ManualClock`):

| Test | What it shows |
|---|---|
| `store_index_writer::a_commit_of_an_old_writer_makes_the_next_round_rebuild` | 200 one-entry packs, a build, then a writer with `store_index` off commits 10 objects (no delta). Before the next round, a lazy writer reads those objects with the full refresh: 1 pack LIST, 212 table reads, 228 requests. The next round: `Built`, `index_uncovered` >= 10. The branch open after it: 0 pack GETs, 0 table reads, 0 pack LISTs, 6 requests. The gets of the 10 objects: 0 pack LISTs (10 table reads, the proof of each hit). Two more rounds: `Current`, 0 uncovered |
| `store_index_writer::a_round_builds_nothing_when_each_pack_is_named` | No build for: no change (`Current`); the packs of a writer with deltas (`BelowLimit`, 1 delta); the uncommitted packs of a live writer with the switch off (`round_beside`); a duplicate-only frozen pack (two writers store the same blob, each keeps it with a snapshot tag; the round after the build is `Current` twice). The live writer's packs make the round after its commit and close build (>= 5 uncovered). The idle round: 2 snapshot GETs (17,623 bytes) beside 101 table reads |
| `collect_index::a_commit_between_the_key_list_and_the_pack_list_makes_no_build` | A hook makes a tag writer commit (with a delta) right after the first LIST of the delta keys. The round lists the keys again, finds the delta: `Current`, 0 uncovered, the key stays. The next round: `BelowLimit`, 1 delta |
| `store_v11_fixture::an_old_writer_on_an_indexed_copy_loses_no_data` | v2.6.0 fixture copy: after the commit of the old writer, the second `slicefs gc` prints `store index: built 1 shards, merged 0 deltas, deleted 2 old index objects` (was "no build, the index is up to date"). The branch open after it: 0 table reads, 0 pack LISTs, 6 requests. A writable mount: 0 pack LISTs (80 requests; it was 86 with 1 pack LIST before the gc). The third gc: `store index: no build, the index is up to date` |

Mutation runs (each reverted): counting OF_WRITER places fails the live-writer step; ignoring named places of other packs fails both writer tests; skipping the second key list fails the new collect_index test (`Built`, 5 uncovered).

Cost of the check: in each round with no other reason to build, one open and the dictionary pages of each base run and listed delta. A dictionary entry needs at least one object of its pack in its shard, so the dictionaries hold at most one 41-byte entry for each object, against the 46-byte table entry for each object that the round reads already. At 1B objects, packs of 16,384 objects and 2,048 shards: about 125M entries, 5.1 GB raw, against 46 GB of tables (derived).

## Task 1: old binaries on a real index (commit 31b86081)

`INDEXED=1 scripts/docker-linux-test/run.sh old-binaries`: this build seeds, runs `gc` (must print `store index: built`), and writes `indexed.bin` on `main` through a writable mount (a delta key). For each tag: the steps of 57-01 and #719, `old-gc-keeps-index` (after the old `gc`: `sindex/` has the same files, no `snap/` file is gone, the `badcopy/` record stays) and `new-gc-after-old` (this build reads `main` and the branch of the old binary back by sha256, then its `gc` exits 0). Exit 0, 16 ok lines, 0 FAIL.

```text
base store: made by the new binary
base store: indexed by the new binary (1 keys in sindex/)
fact base gc store index: built 1 shards, merged 0 deltas, deleted 0 old index objects
base store: a write of this build on main wrote a delta
fact base index-keys manifests=1 deltas=1 snap-files=6
== v2.6.0: slicefs 2.6.0
fact v2.6.0 store-create-control exit=2 line=error: unrecognized subcommand 'store'
fact v2.6.0 store-create exit=2 line=error: unrecognized subcommand 'store' tree=same
v2.6.0 root-create: ok
v2.6.0 branch-write: ok
v2.6.0 scrub: ok
v2.6.0 gc: ok
v2.6.0 old-gc-keeps-index: ok
fact v2.6.0 rehash-dry-run-control exit=1 line=slicefs rehash error: no committed state found on the branch of /tmp/old-bin/work/v2.6.0.ctl
v2.6.0 rehash-dry-run: ok
v2.6.0 read-back: ok
v2.6.0 new-gc-after-old: ok
fact v2.6.0 new-gc store index: built 1 shards, merged 1 deltas, deleted 3 old index objects
== v2.7.0: slicefs 2.7.0
fact v2.7.0 store-create-control exit=0 line=store exists, same settings: nothing was written
fact v2.7.0 store-create exit=0 line=store exists, same settings: nothing was written tree=same
v2.7.0 root-create: ok
v2.7.0 branch-write: ok
v2.7.0 scrub: ok
v2.7.0 gc: ok
v2.7.0 old-gc-keeps-index: ok
fact v2.7.0 rehash-dry-run-control exit=0 line=Objects of another hash: 186, about 1706808 bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.
v2.7.0 rehash-dry-run: ok
v2.7.0 read-back: ok
v2.7.0 new-gc-after-old: ok
fact v2.7.0 new-gc store index: built 1 shards, merged 1 deltas, deleted 3 old index objects
```

The new gc built in both runs. This run does not show which rule of D7 caused it: the delta of `indexed.bin` can also hold 1/8 or more of the bytes of the small base. The engine and fixture tests above show the build for uncovered packs alone. Tracer gate: the run was the verify of the committed script (the script did not change after the run); it was not run a second time.

## Task 2: docs (commits 9571725a, 936948f9; rebuild rule in 9756a253)

- `docs/design/store-index.md`: title `# Store index (#709)`, status built with the owner dates; Why and Rules kept; the D1-D14 table with the later owner answers; the bytes of run, delta, filter, manifest key and delta key (checked against `snapshot.rs` and `store_index.rs`: head byte 13 role, byte 14 version, 50-byte location entry, 41-byte dictionary entry, 68-byte filter tail, `2 + 82 x 2^bits` manifest value, empty delta key value); the versions rule (each later change needs a read path or a conversion); the read path with the fallback; the commit order and crash rules; the GC rules with the rebuild rule and its cost; the settings; the measured counts of 57-05, 57-09, 57-10 and this plan; the Phase 62 rows unchanged; the old-binary facts of 57-01 and of Task 1; rehash; the follow-up issues #714, #715, #717, #729, #730.
- `store-format.md`: `sindex/` keys in the shared names (lock file `lock-sindex`, checked on a store after gc), `snap/` holds index objects, roles 3 and 4, a Stability item. `storage-many-writers.md`: the index steps of a round, the lazy writer. `README.md`: the page in the design list. `docs/user/roots.md`: the new rebuild case and the meaning of "up to date".

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-index.md | rewrite (new in plan 57-01) | yes | ok |
| docs/design/store-format.md | edit | yes | ok |
| docs/design/storage-many-writers.md | edit | yes | ok |
| docs/user/roots.md | edit (also plan 57-08) | yes | ok |
| README.md | edit | yes | ok |
| docs/design/chunk-store.md | edit (plan 57-07) | yes | ok |
| docs/user/README.md | edit (plan 57-03) | yes | ok |
| docs/user/limits.md | edit (plan 57-03) | yes | ok |

The store-index.md draft was written in STE; the af:plain pass changed five sentences of it, and later fixes went through af:plain one by one. same-facts ran on each rewritten part (draft against final). The `lock-index` of the first pointer draft was wrong and was corrected to `lock-sindex` (checked on a store), so same-facts ran again on the corrected draft.

## Task 3: gates

| Gate | Command | Exit | Time | Result |
|---|---|---|---|---|
| macOS, Part A code | `cargo test -q -p storage-engine -p slicefs -p slicefs-cli` | 0 | not timed | 2,366 passed, 0 failed, 15 ignored |
| macOS, whole workspace | `cargo test -q --workspace` | 124 (own `timeout 3600`) | 3,600 s | 171 test binaries passed, 0 failed; stopped in `storage-engine` (`pack_list` long tests) under load from other processes (deviation 7) |
| macOS, the other packages | `cargo test -q -p slicefs-traits -p metadata -p chunk-store -p object-core -p storage -p pools -p prolly -p storage-s3 -p storage-cli -p chunk-bench -p prolly-bench -p index-bench` | 0 | 528 s | 749 passed, 0 failed, 16 ignored |
| macOS, changed test binaries at the end | `cargo test -q -p storage-engine --test collect_index --test store_index_writer` | 0 | under 3 s | 9 and 15 passed |
| clippy | `scripts/safety/clippy.sh` | 0 | 37 s | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=37 tokens=174 result=ok` |
| Linux | `scripts/docker-linux-test/run.sh all` | 0 | 840 s | 3,236 passed, 0 failed, 31 ignored; every FUSE step ok, with `fixture-v11.sh` (fixture, v1 and fixture-clone: sha256sum, listing, read-only, unmount ok) |
| Linux, old binaries | `INDEXED=1 scripts/docker-linux-test/run.sh old-binaries` | 0 | not timed | 16 ok, 0 FAIL (Task 1) |
| Coverage | `scripts/safety/coverage.sh` | 100 | 258 s | **no number**: nextest stopped at 1,587 of 3,102 tests after one failure (below). Not run again (owner rule) |
| Floor file | `git diff --quiet HEAD -- scripts/safety/coverage-floor.txt` | 0 | - | unchanged, 95.00 |

The coverage failure: `slicefs-cli::collector_tests a_second_collector_is_skipped_with_a_note`, SIGABRT after 60.014 s, `watchdog: test a_second_collector_is_skipped_with_a_note did not finish in 60 s`. Three other tests of the same binaries were SLOW at 60 to 68 s in the same run. This is the symptom of open issue #712 (collector tests in `slicefs-cli` hit their 60 s real-time watchdog under CPU load in a coverage run). During the run, other processes on the host used about 6 cores at 100 %. The same test on macOS, 3 runs each: 4.86 to 5.19 s with this plan, 4.18 to 4.55 s with the collector code of 056a71dd (the coverage check adds about 0.6 s, about 13 %). So the change does not explain a run above 60 s, but it adds to the same test.

## Deviations from Plan

1. **[Owner order] Part A before the plan.** The rebuild rule of D7 changed (owner answer of 2026-12-20). Product code changed in `collect.rs` and `collector.rs` (not in `files_modified` of the plan).
2. **[Scope] Collected::index_uncovered** is a new public field, for tests and the reason of a build. The gc line text did not change.
3. **[Plan wording] Steps.** The script already had a `scrub` step (#719), so each tag has 8 steps, not 7 (16 ok lines, the plan asks at least 14).
4. **[Plan wording] roots.md** already had the `store index:` line and table (57-08); this plan added the rebuild case and the meaning of "up to date".
5. **[Rule 3] Test fix.** The last round of the new collect_index test used `low()`, whose bytes rule built for the delta of the late tag; it now sets `index_rebuild_part: 1`.
6. **[Gate not met] Truth 4 of the plan is not met.** The tests-only coverage number at or above 95.00 is not shown: the one run of `coverage.sh` stopped (exit 100) at the #712 watchdog. The gate needs one rerun on a quiet host (owner call). If that run is below 95.00, the first lines to test are the error branches of `cover` (an object that is not a run, a dictionary page that does not read). Ledger: `.planning/WINDOWS.md`, kind unrun-verify, phase 57.
7. **[Environment] macOS workspace run.** The first `cargo test --workspace` hit its own `timeout 3600` in `storage-engine` (pack_list long tests) while other processes held the machine (load 10 to 19; `each_step` took 697 s against about 60 s in 57-08). No test failed. The workspace was then covered in parts at the final product code (see the gates).

## Owner decisions (information, no block)

1. **Steady rebuild by writers with no delta.** The delta mode of a writer is fixed at its open. A mount that opened before the first base, a writer with `store_index` off, or a v2.6.0 or v2.7.0 binary that commits between rounds makes the next round rewrite the whole base, with no threshold. This includes a `--gc-interval` mount whose own collector built the first base. It follows the rule of 2026-12-20.
2. **Cost of the check.** Each round with no other reason to build reads the dictionaries of the base runs (at most one 41-byte entry for each object; 5.1 GB raw at 1B objects, derived). A cheaper check needs a stored pack set, which is a layout change.
3. **Damage.** A base run that is gone or whose dictionary does not read now makes GC build (it covers no pack). Damage in a location page alone is not seen by the check (issue #730 has the scrub check of index objects).

## Known Stubs

None.

## Threat Flags

None. No new endpoint, key or object. T-57-33 (old collector on an indexed store): the indexed run checks that `sindex/` and every `snap/` file stay and that all data reads back. T-57-34: each byte field of the page was checked against the code. T-57-35: the floor file has no diff.

## Self-Check: PASSED (with the coverage gate open)

- FOUND commits (ancestors of HEAD): 9756a253, 31b86081, 9571725a, 936948f9; `git rev-list --count 056a71dd..HEAD` = 4 before the SUMMARY commit.
- FOUND files: crates/storage-engine/src/collect.rs, scripts/docker-linux-test/old-binaries.sh, docs/design/store-index.md.
- Acceptance greps: `INDEXED` 5, `old-gc-keeps-index` 2, `^# Store index (#709)` 1, `store-index.md` in store-format.md 3 and in storage-many-writers.md 2, `docs/design/store-index.md` in README.md 1, `store index:` in roots.md 9; floor 95.00, no diff.
- `docs-check summary 57-11-SUMMARY.md origin/develop`: ok. `docs-check pages` on the five pages: ok.
- Open: the coverage number of Task 3 (the gate run stopped at the #712 watchdog; see the gates).
