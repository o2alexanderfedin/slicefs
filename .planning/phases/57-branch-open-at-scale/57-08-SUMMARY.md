---
phase: 57-branch-open-at-scale
plan: 08
subsystem: storage-engine-collector
tags: [store-index, gc, d7, d8, rebuild, model, each-step, default-on]

requires:
  - "57-01 owner answer: D2 (manifest only by the collector), D7 (GC rebuild at 1/8 of the base bytes or 64 deltas), D8 (the first GC builds)"
  - "57-05/57-06: Space::Index, manifest v1, RunWriter with filters, write_delta, delta keys, owner-accepted bytes"
provides:
  - "CollectOptions::index_rebuild_part (8) and index_rebuild_keys (64); index_build on by default"
  - "a GC round lists the index keys before the pack list, rebuilds by D7, writes the manifest last, then removes the merged delta keys and the older manifest keys, then their objects"
  - "Collected::index (IndexBuild) and index_shards, index_deltas, index_merged, index_deleted, index_damaged"
  - "slicefs gc prints one 'store index:' line (gc::index_line)"
  - "conformance::model: delta_writer, collector_with, index_options, index_run; check_end knows the store index"
affects: [57-09, 57-10, 57-11]

estimate:
  tokens: 160000
  tasks: 3
actuals:
  tokens: 25800
  tasks: 3
  commits: 8

plan_head_before: ac462592eb4f540487892ce4758684de0a317419
plan_head_after: c907370b303e39ff3d9be537b56e5a96147ee30c

tech-stack:
  added: []
  patterns:
    - "two key lists in a round: a merge list before the pack list (only these deltas are deleted) and a keep list in steps 4 and 8 (never deletes)"
    - "a key never proves an object: an object is deleted only when it reads as an index object and no live commit names it"
    - "the collector swaps its gc state right before it writes a manifest, so a round that was taken over writes none"

key-files:
  created:
    - crates/storage-engine/tests/collect_index.rs
  modified:
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/each_step.rs
    - crates/storage-engine/tests/model.rs
    - crates/storage-engine/tests/store_index.rs
    - crates/storage-engine/tests/store_index_objects.rs
    - crates/storage-engine/tests/collect_lists.rs
    - crates/storage-engine/tests/collect_snapshots.rs
    - crates/slicefs/src/gc.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - crates/slicefs-cli/tests/seed_snapshot_tests.rs
    - scripts/docker-linux-test/old-binaries.sh
    - docs/user/roots.md

key-decisions:
  - "Index keys are listed in step 3 before packs.each (research 3.4), not 'after snap_each and the leases' as the plan text says: in collect.rs the pack list is the first list of step 3, so both cannot hold. The keep list runs in keep_index (steps 4 and 8), after snap_each and the leases."
  - "Rebuild rule: no base that reads, or the round doomed a pack, or (at least one delta and (deltas >= index_rebuild_keys or delta_bytes x index_rebuild_part >= base run bytes)). index_rebuild_keys 0 means each round rebuilds (a test knob). Bytes come from the key texts and the manifest, with no GET."
  - "Any listed manifest of an unknown version (not only the newest) sets index_foreign: no build, no index delete, every role 3/4 object kept."
  - "Delete order: delta keys and older manifest keys first, then their objects; an object goes only when it reads as role 3 (or role 4 for a manifest object) and no live commit, lease or hold names it. A damaged object stays and counts in index_damaged."
  - "A round with a base and no build still removes older manifests (left by a round that ended after its manifest, before its deletes), with the same guards; the line then adds '; deleted <k> old index objects'."
  - "IndexBuild::NotRun is the default: the slicefs gc line says 'no round of the collector ran' for busy-only runs or no collector."
  - "One merge list is at most store_index::DELTA_LIST (1000) delta keys (one LIST); more keys are merged by later rounds."

requirements-completed: []
duration: 150min
completed: 2026-12-19
status: complete
---

# Phase 57 Plan 08: GC merges and keeps the store index Summary

GC is now the one merger of the store index. A round lists the index keys before the pack list, rebuilds the base when the store has no base, when the round doomed a pack, or when the deltas pass the D7 limit (1/8 of the base run bytes, or 64 delta keys), writes the shard and filter objects and then the manifest last, and only then removes the merged delta keys, the older manifest keys and their objects. Index objects are kept and pin no pack, index keys are not live names, and an index object that no key names follows the floor rule. `index_build` is on by default, so the first `slicefs gc` of this build gives an older store its index, and `slicefs gc` prints one `store index:` line.

## Thresholds used

| Option | Default | Meaning |
|---|---|---|
| `index_build` | true (was false) | D8: the first round of this build gives a store its index |
| `index_rebuild_part` | 8 | rebuild when the listed deltas hold at least 1/8 of the bytes of the base runs (0 counts as 1) |
| `index_rebuild_keys` | 64 | rebuild when a round lists at least 64 delta keys; 0: each round rebuilds |
| `index_shard_bytes` | 32 MiB (unchanged, 57-06) | shard target |
| merge list | `DELTA_LIST` = 1000 | most delta keys one round merges (one LIST) |

## The `store index:` line

Printed once by `slicefs gc`, after the round lines and before `store disk usage:`. No path, no host name. Texts (`gc::index_line`):

```text
store index: built <n> shards, merged <m> deltas, deleted <k> old index objects
store index: no build, the index is up to date
store index: no build, <m> new deltas are below the rebuild limit
store index: no build, a newer SliceFS version wrote the index
store index: no build, no build number is free
store index: no build, the index build is off
store index: no build, no round of the collector ran
```

A line with no build ends with `; deleted <k> old index objects` when the round removed an older base that an earlier round left. Each line can end with `; <d> damaged index objects kept`. Over several rounds of one run: a run that built once says "built" with the sums; else the last round says why it built nothing; `index_damaged` is the most that one round counted. The first gc of the CLI test store prints `store index: built 1 shards, merged 0 deltas, deleted 0 old index objects`, the second `store index: no build, the index is up to date` (asserted in `gc_cli_tests`).

## Tasks

| Task | Commit | What |
|---|---|---|
| 1 (tracer) | 53c73c26 | `list_index` before `packs.each`, `keep_index` (manifests + all delta keys, `Kept::index`), `index_round` (D7 rule), `build_index` with a state swap before `publish`, `drop_merged`; `SnapLook`; counters and `IndexBuild`; tracer `gc_merges_deltas_and_an_index_run_pins_no_pack`; 57-05/57-06 tests that assumed a rebuild in each round now use `index_rebuild_keys: 0` |
| 2 RED | ec3d7481 | four collector tests in `collect_index.rs`; the `gc.rs` unit test and the `gc_cli_tests` line test (did not compile: no `index_line`) |
| 2 GREEN | 321295bd | `gc::index_line`, the line in `gc_with`, `add_index` in `run_rounds` |
| 3 | fbd420c5 | default on; model and each-step runs with deltas; tests that list `snap/` leave out index objects; exact CLI lines |
| docs | e74908cc | `docs/user/roots.md`: step 4, the example output, the `store index:` table |
| fix (review) | 0ce928fe | a round with no build removes older manifests and their objects; `IndexBuild::NotRun`; `check_end` exempts only the newest manifest and the delta keys and flags more than one manifest key; three tests (an older base after a failed delete; keys of gone objects and of no index objects; a manifest key removed between LIST and GET); `roots.md`: a mount with `--gc-interval` builds too |
| fix (probe) | c907370b | `old-binaries.sh` with a given store: the gc step looked for `index/` (the name before the owner answer, `sindex/`); it now checks that the old gc keeps each file of `sindex/` and `snap/` |

Tracer gate: the Task 1 verify (`collect_index`, `collect_snapshots`, `collect_lists`, `store_index`, `store_index_objects`, `branch_open_gets`) passed end to end before Task 2 started.

Commit count: `git rev-list --count ac462592..HEAD` is 8 before this SUMMARY commit. One of the 8 (e4ddf1a4, `docs(57-09)`, 57-09-PLAN.md) is not of this plan: it landed on the branch during the run from outside this executor.

## Tests

`collect_index.rs` (new, 7 tests, manual clock, watchdogs):

- `gc_merges_deltas_and_an_index_run_pins_no_pack` (tracer): 200 one-entry packs under two plain tags; round 1 builds (one shard: a run and a filter); the tag writer adds 21 packs (20 blobs and its node), each gets one delta; round 2 (key limit 4) merges all of them (measured: `index_deltas` 21, `index_merged` 21, `index_deleted` 23 = 21 deltas + the run and filter of round 1, `index_shards` 1; the test asserts the counts against the lists), the new base finds all 220 blobs, merged keys and objects and the round-1 manifest and objects are gone; a delta written by a hook right after the first LIST of the delta keys stays (key and object). The tag of 10 packs goes; a round with a grace of 60 s dooms the 10 packs although the base names them, rebuilds, and the new base names none of them.
- `an_index_object_that_no_key_names_follows_the_floor_rule`: an orphan run below the floor (writer with no lease) is deleted; one above the floor of a live, renewing writer stays for two rounds and goes after the writer closes.
- `a_delta_key_made_during_step_8_does_not_stop_the_doom`: a hook makes a delta key after each LIST of the names; the round dooms (`skipped` 0). Control: the same hook makes a tag; the round skips (#325), so the hook is in the window.
- `a_round_rebuilds_only_by_the_rule_of_d7`: `max_packs` 16 on 200 packs; rounds with a base and no delta give `Current` and no new manifest; one small delta gives `BelowLimit`; the bytes rule (`index_rebuild_part` 1,000,000) and the key rule (`index_rebuild_keys` 1) each rebuild and merge; the switch off gives `Off`.
- `an_older_base_that_a_round_left_goes_in_the_next_round`: a forced rebuild whose remove of the older manifest key fails ends with an error after its manifest; the next round (`Current`) removes the older key and its 2 objects; the round after it deletes nothing.
- `index_keys_of_gone_or_other_objects_remove_only_the_keys`: a delta key of a gone object and one of a role-0 snapshot object that no commit names: the rebuild removes both keys and no object; the next round collects the role-0 object by the floor rule; a manifest key removed right after the LIST of the manifest keys is no manifest.
- `damaged_and_hostile_index_keys_remove_no_other_object`: a delta key that names junk (counted, object kept, key removed, later rounds count it in `snaps_damaged`); a delta key and an older manifest that name the snapshot object of the live tag (the object stays and the tag reads whole); a damaged newest manifest (counted, removed by the rebuild); an older manifest of an unknown version (`Foreign`, nothing deleted); a manifest key of the last number (`NoNumber`).

Model and each-step (Task 3):

- `model.rs::the_store_index_loses_nothing_and_pins_nothing`: 8 seeds of `index_run` (a tag writer, two `delta_writer`s, a collector with `index_options` = key limit 2, a reader, a deleter) with the faults of `rates_of`: 56 deltas, 12 builds, 39 deltas merged, nothing wrong. `MODEL_INDEX_RUNS` sets the seeds.
- `each_step.rs::a_collector_of_the_store_index` and `a_writer_of_deltas`: a fault at each call of the target that touches the index (a value call of `sindex` or a call on a snapshot object): 99 of 774 calls of the collector (step 6: one or two of the 9 fates each, 146 runs), 41 of 194 calls of the delta writer (step 3: three fates each, 123 runs), measured at 0ce928fe with `--nocapture`. All pass.
- `check_end`: the objects of the newest manifest and of each delta key are no stray snapshot objects; more than one manifest key at the end is wrong (so a delete that a fault stopped must be done by a later round); a key that names a gone object is no error (a write that landed late after a round removed its object, seen in the first each-step run: `KillLate` and `Late` on the key swap); each live id that the index finds names a pack that has it, when that pack is there.
- Time (macOS, same machine, back to back): `each_step` 52.8 s before, 59.6 s after; `model` 8.1 s before, 7.9 s after (with the new index run).

Whole workspace with the default on (`cargo test -q --workspace --no-fail-fast`, macOS, at e74908cc before the review fix): 206 test binaries, 3,033 passed, 0 failed, 31 ignored, exit 0. After the fix (0ce928fe): `cargo test -p storage-engine --no-fail-fast` exit 0, `slicefs --lib gc::tests` and `slicefs-cli --test gc_cli_tests` pass; the Linux coverage run below runs the whole workspace again. Clippy on `storage-engine` (all targets, conformance) and `slicefs-cli` tests: no warning outside `vendor/`. No `cargo fmt`.

## Tests changed for the new default (and why)

| Test | Change | Why |
|---|---|---|
| `store_index.rs::a_round_keeps_the_runs_of_the_newest_manifest_and_removes_older_ones` | asserts no build with a base and no delta, then a forced rebuild removes the older manifest key and its runs | old rounds are now deleted by the rebuild, not by a later round; a round with a base and no delta builds nothing |
| `store_index.rs::a_lost_run_is_found_again_through_a_newer_manifest` | the second round is `gc_rebuild` (`index_rebuild_keys: 0`), and the round itself removes the old run | rebuild cadence (Task 1) |
| `store_index_objects.rs::rounds_collect_older_filters_and_keep_them_under_an_unknown_manifest` | `index_rebuild_keys: 0`; counts `index_deleted` 12 (not `snaps`); asserts `Foreign` | older bases are deleted by `drop_merged` |
| `collect_lists.rs` (`list_objects`) | leaves out the objects of the newest manifest | default on: a round writes a run and a filter into `snap/` |
| `collect_snapshots.rs` (`snaps`) | takes the `Store`, leaves out the objects of the newest manifest | same |
| `seed_snapshot_tests.rs` | leaves out the objects that the store index names before the role check | a filter has no snapshot role; the test did not fail (seed runs no gc) but would after any gc (57-06 note) |
| `gc_cli_tests.rs::test_gc_report_has_the_expiry_line_the_round_lines_and_the_store_size` | asserts the exact first and second `store index:` lines | new operator line |

No test turns the default off.

## Deviations from Plan

**1. [Plan wording] Order of the key list.** The plan says "after `snap_each` and the leases, before the pack list". In `collect.rs` step 3 lists packs first, then `snap_each`, then the leases, so both cannot hold. The merge list is before `packs.each` (research 3.4: only deltas listed before the pack list may be deleted); the keep list is a fresh list in `keep_index` in steps 4 and 8, after `snap_each` and the leases. Not a one-way item.

**2. [Rule 2 - Security] A key never proves an object.** Any writer can make a `d-` or `m-` key. `drop_merged` deletes an object only when it reads as role 3 (role 3 or 4 for a manifest object) and no live commit, lease or hold names it. Test: a hostile delta key and manifest that name the snapshot object of a live tag.

**3. [Rule 2 - Correctness] Ownership before the manifest.** `write_index` swaps the gc state right before `publish`, so a stalled collector that was taken over writes no manifest from an old pack list and then deletes a newer round.

**4. [Rule 2] Any unknown manifest version, not only the newest, stops the build and every index delete** (owner rule: GC leaves it alone). Test added.

**5. [Rule 1] `check_end` key-named objects.** A first version asked every key-named object to exist; the each-step run showed that a key can land after a round removed its object (late write). The index is advisory, so this is no error; leaks are still caught (an index object that no key names must be gone at the end).

**6. [Scope] `IndexBuild` enum and `index_deltas` counter** in `Collected`, so the CLI line can say why nothing was built; `collector.rs` (not in `files_modified`) sums the index counters in `run_rounds`.

**7. [Scope] `docs/user/roots.md`** (not in `files_modified`): its sample output of `slicefs gc` would be stale. Written under af:plain; `docs-check pages`: ok.

**8. [TDD order] Task 2.** The engine behaviors of Task 2 (floor rule, digest, cadence, damage) were built in Task 1, so their tests passed at first run; the RED of Task 2 is the CLI line (no `index_line`).

**9. [Model] Deltas in the model are written after the commit** with `w.take_origins(1)` held until the key is written (plan 57-09 moves the write into the commit).

**10. [Rule 1 - Review fix, 0ce928fe] An older base stayed until the next rebuild.** A round that ended after its manifest and before its deletes left the older manifest and its objects, and later rounds with no build kept them (the keep list protects every listed manifest). Now a round with no build removes them. Test added; `check_end` now fails when more than one manifest key is left.

**11. [Rule 3 - Blocking, c907370b] `old-binaries.sh` with a given store checked for `index/`**, the folder name before the owner answer (`sindex/`). The first run with an indexed store failed the gc step on both tags only for that reason (old gc exit 0). The check now asserts that each file of `sindex/` and `snap/` stays.

**12. [Owner info] A writable mount with `--gc-interval` (default 0, off) builds the index too**: its collector thread uses `CollectOptions::default()`. `roots.md` says so.

## What this plan does not do (read before 57-09, 57-10, 57-11)

- **BOPEN-02 and BOPEN-03 are not marked.** This plan proves the GC rules at engine level. Plan 57-10 proves them through `App` and the v2.6.0 fixture (first gc, lazy open, write, old writer seam).
- **Old binaries on an indexed store (run here).** Store made by this build (macOS debug binary, c907370b's code): `store create`, `seed` of 32 files (one of 3 MB) as tag `base`, `slicefs gc` (`store index: built 1 shards, merged 0 deltas, deleted 0 old index objects`; `sindex/m-ffffffffffffffff`, a run and a filter in `snap/`). Then `scripts/docker-linux-test/run.sh old-binaries target/idx-store-57-08`: v2.6.0 and v2.7.0 each `root-create: ok`, `branch-write: ok`, `gc: ok` (each file of `sindex/` and `snap/` stays), `rehash-dry-run: ok`, `read-back: ok` (this build reads the file that the old binary wrote, through the index fallback); exit 0. Fact lines as in 57-01 (v2.6.0 has no `store create`; v2.7.0 says "store exists"). No delta object was in that store (no product code writes one yet); plan 57-11 repeats the run with deltas.
- **No product code writes a delta yet** (57-09). With the default on, every branch open after the first gc is lazy, and objects stored after the build are found by the fallback (full refresh) until 57-09 writes deltas at commit. The workspace tests pass with this.
- **57-09 floor rule:** a commit writer must keep the number of a delta object at its floor or above until the delta key is written (the model does it with `take_origins` / `release_origins`). Otherwise a round between the object and the key deletes the object.
- **57-09 open cap (from 57-06):** each listed delta holds one open file at the first lookup; the macOS launchd soft limit is 256 (`launchctl limit maxfiles`). The GC side now bounds the deltas between rebuilds to about 64 (key limit), but 57-09 must still cap what an open reads.
- The keep list in `keep_index` lists all `d-` keys (paged) into RAM, so a hostile flood of keys costs RAM in a round (41 bytes per name); the merge list is bounded by `DELTA_LIST`. T-57-25 notes the open cap of 57-09.
- `docs/design/store-index.md` still says "proposal"; plan 57-11 adds the GC rules, the D7 values and the delete order.

## Coverage

`scripts/safety/coverage.sh` (Linux Docker, nextest, whole workspace, the instrumented tests and the FUSE smoke), with no host build at the same time (#712):

| Run | HEAD | Tests | Result |
|---|---|---|---|
| 1 | e74908cc (default on, before the review fix) | 3,019 run, 3,019 passed, 31 skipped | `COVERAGE tests workspace=95.44 ... storage-engine=96.20 slicefs=94.39`, `floor=95.00 result=ok` |
| 2 | c907370b (final code) | 3,021 run, 3,021 passed, 31 skipped | `COVERAGE tests workspace=95.44 ... storage-engine=96.20 slicefs=94.40 slicefs-cli=92.90`, `floor=95.00 result=ok` |

The collector tests of #712 (60 s watchdogs) passed in both runs.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/roots.md | edit | yes | ok |

The section was written under the af:plain rules (skill loaded first) and committed in e74908cc. The review fix 0ce928fe added two sentences and one table row in the same style. `same-facts` of the e74908cc page (draft) and the final page: ok. `pages docs/user/roots.md`: ok.

## Threat Flags

| Flag | File | Description |
|---|---|---|
| threat_flag: new-delete-path | crates/storage-engine/src/collect.rs | `drop_merged` removes `sindex/` keys and `snap/` objects that keys name, with no condemn and doom pair (research A5). Mitigations: only after the manifest is written, only keys of the step-3 list, only objects that read as index objects and that no live commit, lease or hold names (T-57-24, hostile-key test). |

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/storage-engine/tests/collect_index.rs, crates/storage-engine/src/collect.rs, crates/slicefs/src/gc.rs, docs/user/roots.md, scripts/docker-linux-test/old-binaries.sh
- FOUND commits (ancestors of HEAD): 53c73c26, ec3d7481, 321295bd, fbd420c5, e74908cc, 0ce928fe, c907370b; `git rev-list --count ac462592..HEAD` = 8 (with e4ddf1a4 of 57-09)
- Acceptance greps: `index_rebuild_part` in collect.rs 4 (>= 2); `index_rebuild_keys` 5 (>= 2); `fn gc_merges_deltas_and_an_index_run_pins_no_pack` 1; `store index:` in gc.rs 10 and in gc_cli_tests.rs 4 (>= 1 each); `fn ` in collect_index.rs 30 (>= 6); `write_delta` in conformance/model.rs 1 (>= 1); `index_build: true` in collect.rs 1 (>= 1)
- `docs-check summary <this file> ac462592 HEAD`: ok
