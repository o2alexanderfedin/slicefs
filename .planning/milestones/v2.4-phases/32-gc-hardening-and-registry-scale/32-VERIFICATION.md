---
phase: 32-gc-hardening-and-registry-scale
verified: 2026-11-30T17:48:44Z
status: passed
score: 14/14 must-haves verified
covered_files:
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-01-PLAN.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-01-SUMMARY.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-02-PLAN.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-02-SUMMARY.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-03-PLAN.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-03-SUMMARY.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-04-PLAN.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-04-SUMMARY.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-05-PLAN.md"
  - ".planning/phases/32-gc-hardening-and-registry-scale/32-05-SUMMARY.md"
  - "crates/chunk-store/src/lib.rs"
  - "crates/chunk-store/tests/gc_fault_tests.rs"
  - "crates/chunk-store/tests/gc_tests.rs"
  - "crates/metadata/src/gc/mod.rs"
  - "crates/metadata/src/registry.rs"
  - "crates/metadata/src/store.rs"
  - "crates/metadata/tests/gc_prolly_tests.rs"
  - "crates/metadata/tests/ref_race_tests.rs"
  - "crates/metadata/tests/ref_scale_bench.rs"
  - "crates/metadata/tests/segment_registry_tests.rs"
  - "crates/prolly/src/lib.rs"
  - "crates/prolly/src/tests.rs"
  - "crates/prolly/src/visit.rs"
  - "crates/slicefs-cli/src/filesystem.rs"
  - "crates/slicefs-cli/src/online_gc.rs"
  - "crates/slicefs-cli/tests/registry_gc_tests.rs"
  - "crates/slicefs-cli/tests/rehash_tests.rs"
  - "docs/design/limits.md"
  - "docs/research/ref-scale.md"
  - "docs/user/limits.md"
covered_digest: "v4:sha256:be31b463990f830dc6b3748cb65cceb6f69becacc7c63bd43bc617c70ccd2f14"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 32: GC hardening and registry scale Verification Report

**Phase Goal:** GC stays correct while refs change and when refs are many, and the cost of a large registry is measured before any command creates refs freely (#86)
**Verified:** 2026-11-30T17:48:44Z
**Status:** passed
**Re-verification:** No (initial verification)

## Goal Achievement

### Observable Truths

Truths 1-4 are the ROADMAP success criteria (the contract). Truths 5-14 are plan truths that add detail and do not restate a criterion.

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1: a GC captures the registry once, under the same gate hold as its start, and uses that list for all parts (decision A1: first capture = floor, plus current registry and head per part); refs created, moved and deleted during a GC lose nothing of the captured list | VERIFIED | `crates/slicefs-cli/src/filesystem.rs:2432` takes the exclusive gate, `:2435` `gc_begin*`, `:2459` `commit_cut`, `:2469` `gc_capture()`, `:2470` `drop(gate)`. `:2480` keeps the first capture as `floor`; `:2517` one floor per `gc_online_paced` run, passed to the exact try and to `gc_partitioned` (`:2521`, `:2542`). `crates/metadata/src/registry.rs:418-428` roots every floor entry plus each current entry that is new or moved. Tests run: `refs_made_moved_and_deleted_during_an_online_gc_lose_nothing` and `refs_made_moved_and_deleted_between_parts_lose_nothing` (2 and 3 parts) pass. |
| 2 | SC2: a ref made from a raw commit hash during a GC never loses objects; protocol chosen by a written spike and proved with forced interleavings; an unresolved target is refused with an error that names the ref | VERIFIED | Spike: `32-RESEARCH.md` "Spike: four protocols compared" (line 211) picks protocol C. Code: `crates/metadata/src/store.rs:1551-1630`. Free path for head or named target (`:1579-1580`); raw path verifies with no lock (`:1616`), publishes only if `gc_state()` equals the state read before the verify, under `commit_lock` (`:1596`); `GcRunning` / `GcChangedDuringVerify` at the retry limit (`:1604-1610`) by design (decision A2). Forced interleavings via `test_set_ref_verify_hook` (`:1752`). Test run: all 13 tests in `crates/metadata/tests/ref_race_tests.rs` pass, among them `a_whole_gc_between_verify_and_publish_refuses_the_ref`, `a_gc_that_begins_between_verify_and_publish_refuses_the_ref` and `a_raw_hash_ref_to_a_partly_swept_state_is_refused`. These tests check that the error text holds the ref id and `(t7)`/`(t8)`. |
| 3 | SC3: mark cost at 1, 100 and 10,000 refs sharing a 1M-inode state is measured and recorded; result is a fix with its numbers | VERIFIED | Fix: capped visited set `Seen` (`crates/metadata/src/gc/mod.rs:191` `SEEN_CAP_BYTES`, `:107` leaf quota), used by both strict marks (`:312` mark, `:494` partition) through `for_each_referenced_skipping`. Numbers: `docs/research/ref-scale.md` "After the fix" table (3.95 s / 4.03 s / 11.24 s), "Before the fix" (about 4.0 s per root). The rows are the same as the hand-run log `target/ref-scale-bench.log` (not committed; read during this verification). Test run: `tag_roots_share_walked_subtrees` passes. |
| 4 | SC4: a registry of 10,000 refs is measured (commit time and checkpoint size) and the soft limit is in `docs/user/limits.md` | VERIFIED | `docs/user/limits.md:133-141`: soft limit 10,000 refs, 768,900 B, 95-104 ms commit, hard caps 16,384 / 32 MiB, link to `ref-scale.md`. Same numbers as the bench log row `10000 \| 768900 \| ... \| 95-104`. |
| 5 | `ChunkStore::gc_state()` reports active/begun and takes only the store lock | VERIFIED | `crates/chunk-store/src/lib.rs:2442-2445` (`self.inner.lock()` only); `gc_begun` bumped at `:2288`, `:2335`. Test run: `gc_state_follows_every_gc_from_begin_to_end` passes. |
| 6 | Every `gc_finish*` refuses a GC that never began (so every sweep follows a `begun` bump; review WR-02) | VERIFIED | Test run: `every_gc_finish_refuses_a_gc_that_never_began` passes. |
| 7 | The free path (head or named target) never walks and never calls the hook | VERIFIED | `store.rs:1596` publishes on `named` before any verify. Test run: `the_free_path_never_walks` and `a_ref_to_the_head_or_a_named_target_during_a_gc_is_made_and_kept` pass. |
| 8 | The verify streams, checks every chunk with `contains`, and does not rely on touches | VERIFIED | `crates/metadata/src/gc/mod.rs:367-407`: `for_each_referenced` walk with no list; `check_value` calls `cs.contains` on each object of each value. Test run: `a_state_whose_content_chunks_alone_are_gone_is_refused` passes. |
| 9 | The WR-06 skip pair is the one of the first capture of the run | VERIFIED | `filesystem.rs:2484` `get_or_insert`. Test run: the three `a_ref_change_*` tests in `registry_gc_tests.rs` pass. The churn tests check that the epoch is the one of the capture. |
| 10 | `prolly::visit_skipping` asks before loading a node (root, child, leaf) | VERIFIED | `crates/prolly/src/visit.rs`. Test run: 6 `visit_skipping_*` tests pass (`never_loads_a_skipped_child`, `never_loads_a_skipped_leaf`, `asks_before_loading_every_node`, ...). |
| 11 | The marked set with the visited set equals the set without it, at every cap | VERIFIED | Test run: `gc::tests::the_visited_set_marks_the_same_objects_at_every_cap` passes. |
| 12 | Scrub (lenient walk) never skips | VERIFIED | `crates/metadata/src/store.rs:2364` lenient walk passes `None`. Test run: `scrub_reports_damage_under_a_shared_node_for_every_root` passes. |
| 13 | The temp-space estimate follows the set (largest root plus a fixed amount per other root; never more than the sum; level-1 subtree past the leaf quota) | VERIFIED | `gc/mod.rs:94`, `:123`, `:131`. Test run: the 5 `temp_keys_*` unit tests pass (21 tests of `gc::` pass in total). |
| 14 | The mark heap does not grow with the map; the bench is `#[ignore]`; the docs have no local path | VERIFIED | Test run: `gc_mark_heap_does_not_grow_with_the_map` passes. `ref_scale_bench.rs:79` has `#[ignore]`; a normal run shows "1 ignored". A grep of the three docs and the bench found no local paths. |

**Score:** 14/14 truths verified (0 present but behavior-unverified)

### Required Artifacts

`verify.artifacts` passed for all 18 artifacts of plans 32-01..05. `verify.key-links` passed for all 8 key links.

| Artifact | Status | Details |
|----------|--------|---------|
| `crates/chunk-store/src/lib.rs` | VERIFIED | `GcState`, `gc_state`, `gc_begun`, finish-without-begin refusal |
| `crates/metadata/src/store.rs` | VERIFIED | `put_ref` protocol C, `GcRunning`, `GcChangedDuringVerify`, `TargetUnresolved`, `gc_capture`, `gc_roots_from`, `for_each_referenced_skipping` |
| `crates/metadata/src/registry.rs` | VERIFIED | `gc_roots_with_floor` + 4 unit tests |
| `crates/metadata/src/gc/mod.rs` | VERIFIED | `verify_closure`, `Seen`, `SEEN_CAP_BYTES`, `temp_keys` |
| `crates/prolly/src/visit.rs` | VERIFIED | `visit_skipping`; `visit` delegates to it (`visit.rs:31-32`) |
| `crates/slicefs-cli/src/filesystem.rs` | VERIFIED | capture in the gate hold, one floor per run, `test_gc_partitioned` |
| `crates/metadata/tests/ref_race_tests.rs` | VERIFIED | 13 forced-interleaving tests |
| `crates/slicefs-cli/tests/registry_gc_tests.rs` | VERIFIED | churn during exact and 2/3-part GCs |
| `crates/metadata/tests/gc_prolly_tests.rs` | VERIFIED | `tag_roots_share_walked_subtrees` |
| `crates/metadata/tests/ref_scale_bench.rs` | VERIFIED | `#[ignore]` bench, output agrees with the docs |
| `docs/research/ref-scale.md`, `docs/user/limits.md`, `docs/design/limits.md` | VERIFIED | numbers, soft limit, visited set, capture, `GcRunning` |

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| store.rs `put_ref` | chunk-store `gc_state()` | recheck under `commit_lock` (`store.rs:1596`) | WIRED |
| store.rs `put_ref` | gc `verify_closure` | `store.rs:1616` | WIRED |
| gc `check_value` | `ChunkStore::contains` | `gc/mod.rs:395` | WIRED |
| filesystem.rs `gc_start_with` | `gc_capture()` / `gc_roots_from` | `:2469`, `:2485` | WIRED |
| filesystem.rs `gc_partitioned` | `run_partitioned(_with)` | `:2547-2548` | WIRED |
| store.rs `walk_tree` | `prolly::visit_skipping` | `store.rs:2229` | WIRED |
| gc `mark`, `live_objects_partition` | `for_each_referenced_skipping` | `gc/mod.rs:312`, `:494` | WIRED |
| online GC thread | `gc_online_paced` | `online_gc.rs:126` | WIRED |
| `docs/user/limits.md` | `docs/research/ref-scale.md` | relative link `:141` | WIRED |

### Behavioral Spot-Checks

All runs were on the host: `cargo test -p <crate> --test <file> [filter]`. No full suite run (it already passed in Docker: 2,087 passed, 0 failed).

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Protocol C interleavings | `cargo test -p metadata --test ref_race_tests` | 13 passed | PASS |
| Ref churn during exact / 2- and 3-part GC | `cargo test -p slicefs-cli --test registry_gc_tests refs_made_moved_and_deleted` | 2 passed | PASS |
| WR-06 skip pair | `cargo test -p slicefs-cli --test registry_gc_tests a_ref_change` | 3 passed | PASS |
| Shared subtrees walked once | `cargo test -p metadata --test gc_prolly_tests tag_roots_share_walked_subtrees` | 1 passed | PASS |
| Mark heap bounded | `cargo test -p metadata --test gc_prolly_memory_tests` | 1 passed | PASS |
| Visited set, scrub, temp keys, verify I/O error | `cargo test -p metadata --lib gc::` | 21 passed | PASS |
| `visit_skipping` | `cargo test -p prolly visit_skipping` | 6 passed | PASS |
| `gc_state` / finish guard | `cargo test -p chunk-store --test gc_tests gc_state` and `every_gc_finish_refuses_a_gc_that_never_began` | 1 + 1 passed | PASS |
| Bench skipped by the normal suite | `cargo test -p metadata --test ref_scale_bench` | 1 ignored | PASS |

### Probe Execution

No probe found (`scripts/*/tests/probe-*.sh` is empty, and no plan or summary names a probe). Step 7c: not applicable.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| GC-02 | 32-01, 32-02, 32-03 | One registry capture per GC under the start gate hold, used for all parts; a raw-hash ref during a GC never loses objects (protocol by spike) | SATISFIED | Truths 1, 2, 5-9 |
| GC-03 | 32-04, 32-05 | Mark cost with many refs measured (1/100/10,000 on 1M inodes); fix or documented limit | SATISFIED | Truths 3, 10-14 |
| REG-06 | 32-05 | 10,000-ref registry measured (commit time, checkpoint size); soft limit in `docs/user/limits.md` | SATISFIED | Truth 4 |

No orphaned requirement: REQUIREMENTS.md maps only GC-02, GC-03 and REG-06 to Phase 32, and plans claim all three.

### Anti-Patterns Found

No `TBD`, `FIXME`, `XXX`, `TODO`, `HACK`, `todo!` or `unimplemented!` is added in `git diff 0990db0..HEAD -- crates docs`. No stub found: each new path is exercised by a passing test.

### Human Verification Required

None. The one manual-only check in `32-VALIDATION.md` (the 1M-file bench) was run by hand. Its log (`target/ref-scale-bench.log`, 1,194.70 s) has the same rows as `docs/research/ref-scale.md` and `docs/user/limits.md`.

### Gaps Summary

No gaps. Known items, for information only (not gaps; accepted by the owner or deferred by the review):

- Review IN-04: the cost of the raw-hash verify is not benchmarked. Phase 33 adds the caller and should measure it.
- Review WR-01 known limit: the temp-space switch looks at the largest root only. Near the ref cap, extra roots can be counted low. The per-write space check still stops the mark before the disk is full. This limit is recorded in the WR-01 status of `32-REVIEW.md`. The docs describe only the switch at about 2M files.
- Review IN-06 remainder: `ChunkStore::contains` answers false on an index read error, so that case is still reported as "missing" (`TargetUnresolved`), not as an I/O error.
- Review WR-03 remainder: no "verify pending" deferral of a due GC. A raw-hash ref on a large state can be refused again and again while GCs run often. The error text now tells the two causes apart.
- Bench timing: the bench ran before the review fix commits. Those commits changed the temp-space estimate (WR-01), not the visited set or the walk, so the recorded mark times still apply.

---

_Verified: 2026-11-30T17:48:44Z_
_Verifier: Claude (gsd-verifier)_

### Re-attestation (2026-12-02, milestone audit)

Later phases and the v2.4 audit text fixes changed files that this report covers. The v2.4 milestone audit (`.planning/v2.4-MILESTONE-AUDIT.md`) and its cross-phase integration check examined the code at `4ca4b27` and later: 32 of 32 requirements met, 12 of 12 flows pass. The digest below is refreshed for that code.
