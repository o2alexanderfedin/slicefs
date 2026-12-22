---
phase: 57-branch-open-at-scale
verified: 2026-12-20T00:26:36Z
status: passed
score: 61/62 must-haves verified (5 roadmap criteria + 57 plan truths; 4 of the 61 by owner override)
covered_files: [".planning/phases/57-branch-open-at-scale/57-01-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-01-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-02-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-02-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-03-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-03-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-04-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-04-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-05-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-05-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-06-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-06-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-07-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-07-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-08-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-08-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-09-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-09-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-10-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-10-SUMMARY.md", ".planning/phases/57-branch-open-at-scale/57-11-PLAN.md", ".planning/phases/57-branch-open-at-scale/57-11-SUMMARY.md", "README.md", "crates/chunk-store/examples/first_commit_ab.rs", "crates/chunk-store/tests/profile_tests.rs", "crates/object-core/src/extsort.rs", "crates/slicefs-cli/src/cli.rs", "crates/slicefs-cli/tests/gc_cli_tests.rs", "crates/slicefs-cli/tests/rehash_tests.rs", "crates/slicefs-cli/tests/seed_snapshot_tests.rs", "crates/slicefs/src/backend/dir.rs", "crates/slicefs/src/collector.rs", "crates/slicefs/src/gc.rs", "crates/slicefs/tests/backend_conformance.rs", "crates/slicefs/tests/branch_open_gets.rs", "crates/slicefs/tests/store_v11_fixture.rs", "crates/storage-engine/LONG-TESTS.md", "crates/storage-engine/src/collect.rs", "crates/storage-engine/src/conformance/counting.rs", "crates/storage-engine/src/conformance/mod.rs", "crates/storage-engine/src/conformance/model.rs", "crates/storage-engine/src/error.rs", "crates/storage-engine/src/index.rs", "crates/storage-engine/src/lib.rs", "crates/storage-engine/src/snapshot.rs", "crates/storage-engine/src/store.rs", "crates/storage-engine/src/store_index.rs", "crates/storage-engine/src/writer.rs", "crates/storage-engine/tests/bad_copies_index.rs", "crates/storage-engine/tests/big_objects.rs", "crates/storage-engine/tests/branch_open_gets.rs", "crates/storage-engine/tests/collect_index.rs", "crates/storage-engine/tests/collect_lists.rs", "crates/storage-engine/tests/collect_snapshots.rs", "crates/storage-engine/tests/each_step.rs", "crates/storage-engine/tests/model.rs", "crates/storage-engine/tests/seal.rs", "crates/storage-engine/tests/store_index.rs", "crates/storage-engine/tests/store_index_objects.rs", "crates/storage-engine/tests/store_index_writer.rs", "crates/storage-s3/tests/layout.rs", "crates/storage/src/conformance.rs", "crates/storage/src/shared.rs", "crates/storage/src/shared_dir.rs", "docs/design/chunk-store.md", "docs/design/storage-many-writers.md", "docs/design/store-format.md", "docs/design/store-index.md", "docs/user/README.md", "docs/user/limits.md", "docs/user/roots.md", "scripts/docker-linux-test/old-binaries.sh", "scripts/docker-linux-test/run.sh", "scripts/upload-slots/ab.sh", "scripts/upload-slots/table.py"]
covered_digest: "v4:sha256:ce3e2b936d590812a5bbffd018e7c3d531c96ff307941901085b7c0ed84171b0"
behavior_unverified: 0
overrides_applied: 4
overrides:
  - must_have: "`root create` and `mount --branch` make a number of GETs that does not grow with the pack count. A test counts the GETs on a store with about 100 packs and on a store with about 5,000 packs, and compares them (BOPEN-01)."
    reason: "Owner: BOPEN-01 complete. The branch open of mount --branch is flat at 6 requests (equal field by field, tested). root create reads 2 tables (the proof of an index hit) and a bounded number of snapshot GETs: 19 and 22 requests at 103 and 5,003 packs (test output), 24 and 26 at 20,005 and 40,007 (measured by hand). F2 and F3 are in #730. Answer recorded in 57-10-SUMMARY with the date 2026-12-20."
    accepted_by: "owner"
    accepted_at: "2026-12-20"
  - must_have: "A one-entry pack of a large chunk does not take one of the 2 upload slots (`seals_in_flight`), or large chunks get more slots. In an interleaved A/B run, a first commit with the profile 256/1024/4096 is no longer about 2x slower than a first commit with ordinary packs (BOPEN-05)."
    reason: "Owner: BOPEN-05 is partial, as READ-01 was in v2.7. The first sentence holds in code and tests. A/B: 1 thread 0.59 [0.52-0.72]; 4 threads straddle 1.5 (6 rounds: 1.40 [1.02-1.73]; the large-chunk time is steady at about 4.1 s)."
    accepted_by: "owner"
    accepted_at: "2026-12-19"
  - must_have: "`Tuning::large_seals_in_flight` exists (CONTEXT [Upload slots]): a sealed one-entry pack of a large object counts against it, not against `seals_in_flight`; ordinary and small packs keep `seals_in_flight`; `flush` waits for both kinds; its default comes from the interleaved A/B of Task 3"
    reason: "Owner: the default comes from a byte budget, slots = max(2, 32 MiB / max_object); large_seals_in_flight is an Option override; no cap on the slots. The rest of the truth holds (store.rs:264-297, :481-483; writer.rs:1806)."
    accepted_by: "owner"
    accepted_at: "2026-12-19"
  - must_have: "Through `App`, after one `slicefs gc` (the library function that the CLI calls), `root create` and the branch open of `mount --branch` (`BranchLog::open_with`) make the same requests on stores of about 100 and about 5,000 packs, with 0 table reads; without the gc the counts still grow (BOPEN-01, ROADMAP criterion 1)"
    reason: "Owner: BOPEN-01 complete with root create bounded, not equal (2 table reads, snapshot GETs 4 and 7 at 103 and 5,003 packs). The branch open is equal with 0 table reads; the no-gc counts grow (root_create_and_branch_open_grow_with_packs_today). Answer recorded in 57-10-SUMMARY with the date 2026-12-20."
    accepted_by: "owner"
    accepted_at: "2026-12-20"
gaps:
  - truth: "docs/design/chunk-store.md has a section with the A/B facts of #709 (57-07 truth 3: the method, the tables and the facts, with no number changed)"
    status: partial
    reason: "The Budget section ends with the conclusion that the #709 gap is closed at the default values (chunk-store.md:750-752). The later 3 rounds at jobs 4 (runs/upload-budget-j4-more, 57-09-SUMMARY:179-186: 1.60 [1.43-1.64]; 6 runs together 1.40 [1.02-1.73]) are not on the page, and the page does not say that BOPEN-05 is partial (REQUIREMENTS.md:14). A reader of the design page gets a result that the owner record contradicts."
    artifacts:
      - path: "docs/design/chunk-store.md"
        issue: "lines 750-752: 'So the gap of #709 is closed at the default values in this run.' No trace of upload-budget-j4-more or of the partial status (grep '1.60', '1.02-1.73', 'j4-more' over docs/: 0 hits)"
    missing:
      - "Add the 3 more jobs-4 rounds of runs/upload-budget-j4-more (table rows copied with no number changed) and the 6-run ratio 1.40 [1.02-1.73] to the Budget section"
      - "Say that at 4 threads the ratio straddles 1.5 and that BOPEN-05 is partial (owner, 2026-12-19); keep the per-run wording factual; run af:plain and docs-check pages"
---

# Phase 57: Branch open at scale Verification Report

**Phase Goal:** The time to open a branch does not grow with the number of packs in the store. A first commit with a large-chunk profile is no longer about 2x slower than a first commit with ordinary packs.
**Verified:** 2026-12-20T00:26:36Z
**Status:** gaps_found (one documentation gap; the code delivers the goal within the owner decisions)
**Re-verification:** No (initial verification)

## Goal Achievement

The branch open is flat: after one GC, `mount --branch` makes 6 requests at 103 and 5,003 packs (the test asserts equal counts; the 6 is from its output, which I ran) and at 20,005 and 40,007 packs (measured by hand in 57-10). `root create` is bounded: 19 and 22 requests at 103 and 5,003 packs (test output), 24 and 26 by hand (owner accepted). The store index is optional. A store without it uses the full read, and v2.6.0 and v2.7.0 binaries work on an indexed store. The large-chunk part is partial by owner decision. The one gap is a design page that still says the #709 gap is closed.

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|---|---|---|
| SC1 | `root create` and `mount --branch` make a number of GETs that does not grow with the pack count; a test compares about 100 and about 5,000 packs (BOPEN-01) | PASSED (override): VERIFIED for `mount --branch`, bounded for `root create` | `crates/slicefs/tests/branch_open_gets.rs:235` `root_create_and_branch_open_are_flat_after_gc`: the branch open is equal field by field at both sizes, with 0 table reads and 0 snapshot GETs (`:256-258`). `root create`: equal except the snapshot fields, which are bounded by `4 + 4 x puts` (`:216-218, :248`), and no pack LIST. Engine level: `crates/storage-engine/tests/branch_open_gets.rs:118` `indexed_open_is_flat` (both paths equal, 0 table reads, 0 pack GETs, 0 pack LISTs, at most 10 requests). The control test `root_create_and_branch_open_grow_with_packs_today` (`:163`) shows growth with no index. I ran both binaries: ok. Output of `--nocapture`: branch open 6 requests at 103 and 5,003 packs (0 pack GETs, 0 table reads, 0 snapshot GETs); `root create` 19 and 22 requests (4 pack GETs, 2 table reads, snapshot GETs 4 and 7). |
| SC2 | A format-11 store of v2.6.0 or v2.7.0 opens a branch and writes; the fixture check still passes in CI; the new object is optional, with a read path for a store without it (BOPEN-02) | VERIFIED | `store_v11_fixture.rs:701` (write with no gc), `:808` `the_first_gc_indexes_a_copy_of_the_fixture`, `:848` `an_old_writer_on_an_indexed_copy_loses_no_data` (I ran them: 8 passed). The fixture is unchanged (`git diff` of `crates/slicefs/tests/fixtures` against the merge base: empty). CI: `ci.yml:94` runs `run.sh all`, which runs `fixture-v11.sh` (`run.sh:53`). Optional object: `backend/dir.rs:18-23` (`sindex` is in `OPTIONAL_DIRS`), `store_index.rs` tests `a_manifest_of_an_unknown_version_or_length_gives_the_full_read_open` and `a_damaged_manifest_falls_back_to_the_full_read_open`. v2.7.0: the `INDEXED=1` old-binaries run (session fact: passed for v2.6.0 and v2.7.0, including `old-gc-deleted-indexed` after the review). |
| SC3 | A write of data that is in an old pack adds no new chunk, also when the open did not read that pack's table (BOPEN-03) | VERIFIED | `crates/slicefs/tests/branch_open_gets.rs:317` `a_duplicate_file_after_a_lazy_open_adds_no_pack`: 5,000 packs, a lazy mount, 0 pack LISTs, no ID of an old pack in the added packs, and a control with new bytes. Engine: `branch_open_gets.rs:152` (1 table read, pack count unchanged). Through a delta: `store_index_writer.rs` `a_commit_writes_a_delta_and_the_next_writer_uses_it`. |
| SC4 | The help text and docs of `--chunk-profile` say that chunks of 1 MiB or more give one object for each chunk (BOPEN-04) | VERIFIED | `cli.rs:252, :505, :812` (store create, mount, rehash), test `cli.rs:1276` `chunk_profile_help_states_the_large_chunk_rule` renders each long help. `docs/user/README.md:36`, `docs/user/limits.md:130`. The rule matches `large_object_min: 1 << 20` (`store.rs:427`). |
| SC5 | A one-entry pack of a large chunk does not take one of the 2 `seals_in_flight` slots, or large chunks get more slots; the A/B gap of about 2x is gone (BOPEN-05) | PASSED (override): first sentence VERIFIED, second sentence partial | `store.rs:264-297, :481-483` (`large_seals_in_flight: Option`, `large_seal_bytes_in_flight` 32 MiB, `background_uploads` on, `large_slots()`); `writer.rs:370, :1806` (large packs use `large_slots()`, others `seals_in_flight`). Tests: `seal.rs` (`a_large_put_returns_before_its_upload_ends`, `background_uploads_keep_the_large_slot_bound`, `the_large_bytes_in_flight_stay_in_the_budget`, `a_panic_in_an_upload_thread_gives_an_error_and_no_hang`, `a_put_does_not_get_busy_from_the_background_uploads_of_other_threads`), `big_objects.rs` `large_slots_follow_the_byte_budget`, `profile_tests.rs` `the_large_slots_follow_the_max_chunk_of_the_profile`. I ran `seal`: 29 passed. A/B: 1 thread 0.59; 4 threads 1.40 [1.02-1.73] over 6 rounds (owner: partial). |

### Plan must-have truths

| Plan | Truths | Verified | Notes |
|---|---|---|---|
| 57-01 | 5 | 5 | `docs-check.py pages` on the 7 changed pages: `pages: ok` (run by this verifier); the af:plain rows are process claims of the SUMMARYs. `store-index.md` exists (now the as-built page, which keeps D1-D14 and the Phase 62 rows: `:61`, `:201`). The probe is in `old-binaries.sh` and `run.sh`. The 7 commits of 57-01 touch no file under `crates/` or `vendor/`. The owner answer is in `57-01-SUMMARY.md:38`. |
| 57-02 | 6 | 5 + 1 override | `first_commit_ab.rs`, `ab.sh` (it runs `table.py`), `large_seals_in_flight`, gated tests. Truth 4 (default from the A/B) has an override: the byte budget. |
| 57-03 | 4 | 4 | See SC4. docs-check pages ok (run by this verifier); af:plain rests on the SUMMARY row. |
| 57-04 | 5 | 5 | `conformance/counting.rs` (`CountingStore`), `full_read_open_reads_one_table_for_each_pack`, `root_create_and_branch_open_grow_with_packs_today`, fixture write test. |
| 57-05 | 7 | 7 | `store_index.rs` (`pub fn lookup`), `Space::Index`, `ROLE_INDEX_RUN` in `snapshot.rs`. Fallback tests: `pin_resolves_through_the_index_then_the_full_refresh`, `relocate_with_no_record_falls_back_to_the_full_refresh`, `a_run_that_is_gone_is_dropped_counted_and_the_read_falls_back`, `a_condemned_pack_named_by_the_index_gives_no_hit`, `a_directory_store_gets_its_index_folder_with_the_first_build_only`. |
| 57-06 | 5 | 5 | Shards, filters, `write_delta`, hostile-input tests (`store_index_objects.rs:281` `a_hostile_filter_is_no_filter`, `:336` `a_hostile_run_or_manifest_gives_no_wrong_answer`, `:385` `a_hostile_delta_is_skipped`), `Space::Index` in `storage/src/conformance.rs`, S3 key `PREFIX/sindex/<key>` in `storage-s3/tests/layout.rs:411-417`. |
| 57-07 | 4 | 3 + 1 FAILED (partial, gap) | Truth 1 (case rule, case B with numbers): in the SUMMARY. Truth 2 (background uploads): `writer.rs` `Uploads`/`Core`, `seal.rs` tests, ran ok. Truth 4: gated backends and the manual clock; `seal.rs` has one `thread::sleep` (the old `until`). Truth 3: the 57-07 SUMMARY judged its own run by the rule, but the doc section omits the later jobs-4 rounds: the gap below. |
| 57-08 | 6 | 6 | `collect.rs:960-1004` `index_round`. `CollectOptions::index_build` is true by default (`collect.rs:90`). The `store index:` line is in `gc.rs:117-146`. Tests: `gc_merges_deltas_and_an_index_run_pins_no_pack`, `a_delta_key_made_during_step_8_does_not_stop_the_doom`, `an_index_object_that_no_key_names_follows_the_floor_rule`, the model and each-step run with delta writers (`each_step.rs:10, :41-85`; `conformance/model.rs:16-19` exempts the index objects that keys name). Truth 1 still holds; D7 also builds for uncovered packs and for a base run that does not read (owner F1, review WR-04), an addition, not a deviation. |
| 57-09 | 6 | 6 | `write_delta` at commit (`writer.rs:1440`; no delta when `delta_on` is false or the lease is lost), `Tuning::store_index`/`index_keys_max` 640/`index_page_cache`/`index_filter_disk` (`store.rs:372-439`). Tests: `first_commit_after_a_lazy_open_is_bounded_by_the_node`, `the_pin_loop_of_adopt_older_does_not_grow_with_the_store`. `Writer::open` (tag writer) still calls `refresh` (`writer.rs:680`); since D12 it also turns deltas on when a manifest exists (`:683-684`, owner accepted 2026-12-19). This adds to truths 1 and 6 and contradicts neither. |
| 57-10 | 5 | 4 + 1 override | Truth 1: `root create` (override, see SC1). Fixture, old-writer and rehash matrix (`rehash_tests.rs:3046, :3069`) are verified. |
| 57-11 | 4 | 4 | Old binaries `INDEXED=1`: `old-binaries.sh` has the steps `old-gc-keeps-index`, `new-gc-after-old` and `old-gc-deleted-indexed` (6 matches). Session fact: passed for v2.6.0 and v2.7.0. The design page and the pointers pass the key-link checks. Gates: `run.sh all` passed in 57-11. Coverage on the final code (session fact): 3,113/3,113 tests, 95.53 against the floor 95.00, `result=ok`. `git diff e7c9b7b0 HEAD -- crates scripts` is empty, so that run covers HEAD. |

**Score:** 61/62 truths verified (4 of them by owner override; 0 present but behavior-unverified). The failed truth is 57-07 truth 3 (docs).

### Required Artifacts

`gsd-tools verify.artifacts` on all 11 plans: 32/32 passed (exist, substantive, contain the pattern). Wiring is in the key links below. Each new module is used by product code (`store_index::` in `collect.rs` and `writer.rs`; `index_line` in `gc.rs`; `large_slots()` in `writer.rs`).

### Key Link Verification

`gsd-tools verify.key-links` on all 11 plans: 21/21 verified. I also read these: `index_round` → `uncovered`/`cover`/`count_uncovered` → `build_index` (`collect.rs:960-1160`); `index_line` ← `Collected` fields (`gc.rs:117-146`); `branch_open_gets.rs` → `CountingStore` user backend.

### Behavioral Spot-Checks (targeted test binaries, run by this verifier)

| Behavior | Command | Result | Status |
|---|---|---|---|
| BOPEN-01/03 at slicefs level, fixture BOPEN-02 | `cargo test -q -p slicefs --test branch_open_gets --test store_v11_fixture` | 3 passed, 8 passed, exit 0 | PASS |
| Engine flat open, writer deltas, GC index rules, upload slots | `cargo test -q -p storage-engine --test branch_open_gets --test store_index_writer --test collect_index --test seal` | 3, 17, 13, 29 passed, exit 0 | PASS |
| Exact counts of the flat test | `cargo test -q -p slicefs --test branch_open_gets root_create_and_branch_open_are_flat_after_gc -- --exact --nocapture` | branch open 6/6 requests, `root create` 19/22, 1 passed | PASS |
| Docs pages | `python3 -I scripts/docs-check.py pages` on the 7 changed pages | `pages: ok` | PASS |
| Whole workspace with coverage | session fact (not rerun) | 3,113/3,113, 95.53 ≥ 95.00 | PASS (reported) |

### Probe Execution

`old-binaries.sh` is a Docker probe. I did not run it again. Session fact: the `INDEXED=1` run passed for v2.6.0 and v2.7.0 after 57-11 and after the review fixes.

### Requirements Coverage

| Requirement | Source plans | Description | Status | Evidence |
|---|---|---|---|---|
| BOPEN-01 | 57-01, 04, 05, 09, 10, 11 | `root create` and `mount --branch` GETs do not grow with N packs | SATISFIED (owner: `root create` bounded, 19-26) | `branch_open_gets.rs:235` (slicefs), `:118` (engine); `mount --branch` = 6 requests at every size; follow-up #730 |
| BOPEN-02 | 57-01, 04, 05, 06, 08, 10, 11 | v2.6.0/v2.7.0 stores open and write; fixture CI passes; optional object with a read path | SATISFIED | `store_v11_fixture.rs:701, :808, :848`; `run.sh:53` → `fixture-v11.sh`; old-binaries `INDEXED=1` run; unknown-version and damaged manifest fall back to the full read |
| BOPEN-03 | 57-01, 05, 08, 09, 10, 11 | A write of data in an old pack adds no new chunk | SATISFIED | `branch_open_gets.rs:317` (slicefs), `:152` (engine), delta dedup in `store_index_writer.rs` |
| BOPEN-04 | 57-03 | `--chunk-profile` docs state the 1 MiB rule | SATISFIED | `cli.rs:252/505/812` + test `:1276`; `docs/user/README.md:36`; `limits.md:130` |
| BOPEN-05 | 57-02, 57-07 | Large-chunk packs do not fill the 2 slots; A/B gap gone | PARTIAL (owner accepted, 2026-12-19) | Slots from a 32 MiB budget and background uploads (code + tests). 1 thread 0.59; 4 threads 1.40 [1.02-1.73] over 6 rounds |

No orphaned requirements: REQUIREMENTS.md maps only BOPEN-01..05 to Phase 57, and the plans claim all five.

### Docs against code

| Page | Check | Result |
|---|---|---|
| `docs/design/store-index.md:127-133, :135` | Rebuild rule against `collect.rs:971-985, :655-663` (no base, a doomed pack, deltas ≥ 1/8 of the base bytes or ≥ 64 keys, uncovered packs, and a base run that does not read builds with no count) | Match |
| `docs/user/roots.md:348-372` | Rebuild cases and each `store index:` line against `gc.rs:117-146` (each arm and the suffixes `; deleted <k> old index objects`, `; <d> damaged index objects kept`, `; the index step failed in <n> rounds, ...`, exit status unchanged) | Match. Small point: the code prints "1 round" in the singular, and the page shows `<n> rounds`. |
| `docs/design/chunk-store.md:720-756` | Budget section against the owner record of BOPEN-05 | **Mismatch: see the gap** |

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| `scripts/upload-slots/ab.sh` | 76-77 (`mktemp ...XXXXXX`) | `XXX` match | Info | A false positive (mktemp template) |
| all 53 changed files under crates/scripts/docs | - | `TBD`/`FIXME`/`XXX`/`TODO`/`HACK`/`todo!`/`unimplemented!` | None | No debt marker |

### Human Verification Required

None. The owner items below are decisions, not test steps.

### Gaps Summary

There is one gap, in the docs only. The code paths of the five requirements exist, are wired, and are tested by named tests. I ran the BOPEN test binaries and they pass. `docs/design/chunk-store.md:750-752` ends the Budget section with "So the gap of #709 is closed at the default values in this run". The 3 later rounds at 4 threads (1.60 [1.43-1.64]; 6 runs 1.40 [1.02-1.73]) are only in `57-09-SUMMARY.md:179-186` and `runs/upload-budget-j4-more/`. The page does not say that BOPEN-05 is partial. The owner rule is that perf pages give facts only, so the page must show the later run. Fix: add the rows and the partial status to the Budget section, then run af:plain and `docs-check pages`. This does not need a new plan of code.

## Items for the owner

1. **Exit status when the index step fails (review WR-03), pending.** `gc` exits 0 and the line ends with `; the index step failed in <n> rounds, the next round tries again` (`gc.rs:141-144`, `roots.md:372`). Keep exit 0 (the index is advisory) or make it non-zero.
2. **Owner answer dates.** The answers on BOPEN-01, F1 (D7 rebuild for uncovered packs), and the as-built status line of `store-index.md`, have the date 2026-12-20 (`57-10-SUMMARY.md:222`, `store-index.md:3`, comments in `collect.rs`). The commits are from 2026-12-19. Confirm or correct the date.
3. **Stale records outside the code.** `STATE.md` still says that the coverage gate is open with no number. The session fact is 95.53 with result ok. `57-07-SUMMARY.md` (addendum) and `57-11-SUMMARY.md` say "BOPEN-05 is met" or "coverage gate open". REQUIREMENTS.md has the correct partial status.
4. **`root create` counts at 20,005 and 40,007 packs (24, 26) were measured by hand** with a temporary edit. The committed test asserts the 100 and 5,000 sizes only.
5. **Review items left open:** IN-01 (background upload error rules), IN-02 (manifest key LIST with limit 1), IN-03 (no single flight for the delta open), IN-04 (read path of excluded packs), and IN-06 (concurrent `refresh` and `load_pack`, not tested). Each is a cost or liveness item, with no data loss.
6. **Follow-up issues:** #714, #715, #717, #729 (`index_keys_max` 640, delta merge without GC), #730 (F2 hash check instead of a table read, F3 scrub of index objects), #731, #733, #734. Flakes: #712, #724, #728.
7. **`run.sh all` is older than HEAD.** It last ran in 57-11, before the review fixes and e7c9b7b0. HEAD has the coverage run, the `INDEXED=1` old-binaries run and the Rust fixture tests. CI runs `run.sh all` on the PR; merge only when `gh pr checks` exits 0.
8. **Steady rebuild cost (57-11):** a writer with no delta (an old binary, `store_index` off, or a mount opened before the first base) makes each next round rewrite the whole base.

---

_Verified: 2026-12-20T00:26:36Z_
_Verifier: Claude (gsd-verifier)_

## Gap closed

The docs gap in `docs/design/chunk-store.md` is fixed: the page now has the later 4-thread rounds and says that BOPEN-05 is partial. STATE.md now gives the coverage result. Status: passed.
