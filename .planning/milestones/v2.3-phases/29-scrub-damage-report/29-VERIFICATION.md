---
phase: 29-scrub-damage-report
verified: 2026-11-30T01:04:11Z
status: passed
score: 21/21 must-haves verified
covered_files:
  - ".planning/debt-v2.3/gc-memory-scrub-heaptrack.log"
  - ".planning/debt-v2.3/gc-memory-scrub-idx-windows.log"
  - ".planning/phases/29-scrub-damage-report/29-01-PLAN.md"
  - ".planning/phases/29-scrub-damage-report/29-01-SUMMARY.md"
  - ".planning/phases/29-scrub-damage-report/29-02-PLAN.md"
  - ".planning/phases/29-scrub-damage-report/29-02-SUMMARY.md"
  - ".planning/phases/29-scrub-damage-report/29-03-PLAN.md"
  - ".planning/phases/29-scrub-damage-report/29-03-SUMMARY.md"
  - "crates/metadata/src/gc/mod.rs"
  - "crates/metadata/src/store.rs"
  - "crates/slicefs-cli/src/cli.rs"
  - "crates/slicefs-cli/src/content.rs"
  - "crates/slicefs-cli/src/main.rs"
  - "crates/slicefs-cli/src/scrub.rs"
  - "crates/slicefs-cli/tests/scrub_report_tests.rs"
  - "docs/research/gc-memory.md"
  - "docs/user/scrub.md"
  - "scripts/gc-memory/measure.sh"
  - "scripts/gc-memory/run.sh"
covered_digest: "v4:sha256:8c3fd48d60e13d5a0fa8f02e744fa9772ebaeb3404405474ce6405a0f32e9ad8"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 29: Scrub damage report Verification Report

**Phase Goal:** When scrub finds a bad object, the user sees which files and snapshots it damages, in a form that scripts can read, and scrub memory stays bounded (#159)
**Verified:** 2026-11-30T01:04:11Z
**Status:** passed
**Re-verification:** No. This is the first verification.

## Goal Achievement

### Observable Truths (roadmap success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | When scrub finds a bad object, it prints the paths that reference it, in the current root and in each snapshot | VERIFIED | `scrub_with` (scrub.rs:365) builds `roots` = live root + each snapshot sorted by `version` (l.397-411). It runs `path_pass` on each root when `bad_objects > 0 \|\| walks > 0` (l.450-458). The text report prints `live: <path>` / `snapshot <v>: <path>` (`print_human_report`). Test `shared_chunk_damage_lists_the_paths_of_each_snapshot` passed this run: it checks all four lines and the four JSON `files` entries. |
| 2 | Scrub memory is bounded: manifests are streamed, no whole file and no full key set in RAM (#210); a measurement on a store with many objects shows peak memory that does not grow with the object count | VERIFIED (see note) | Code: `scrub_objects` (gc/mod.rs:267) pushes keys and object IDs into two `gc_sorter` external sorters and reads each unique ID once with `cs.read`. The path pass keeps one `Frame` per directory level, with batches of at most `DIR_BATCH` = 1024 entries (scrub.rs:581-660). Manifests are streamed: `for_each_manifest_key` (store.rs:2134) reads the manifest node in windows (`for_each_window`). `for_each_file_object` (chunk-store/src/file.rs:333) keeps only a DFS stack of node IDs and loads one node at a time, so the memory per file is not O(file size). `Findings` is the only state that grows, and it has caps: `BAD_CAP` 10,000, `PATH_CAP` 10,000, `ERROR_CAP` 1,000 (scrub.rs:75-89, 255-350). Measurement: `.planning/debt-v2.3/gc-memory-scrub-idx-windows.log` gives anon 21.1 MiB at 30k and 27.7 MiB at 300k for the clean scrub (limit 34.4 MiB), and 22.5 / 28.9 MiB for the damaged scrub (limit 36.1 MiB), so the #210 rule passes. Heaptrack sample: `gc-memory-scrub-heaptrack.log` gives a peak heap of 30.57 MB and anon 28.9 / 28.9 MiB. This answers the 50 ms sampling caveat. Supporting evidence only: newer full-mode runs at rev 77713f9/938bea4 (`gc-memory-writer-spill.log`, `gc-memory-gc-after.log`) give scrub anon of 8.3 MiB clean and 10.8 MiB damaged at 300k. In full mode the clean scrub runs after the GC steps (measure.sh), so the store state is not the same as in the scrub-only rows. |
| 3 | `slicefs scrub --json` gives the same report; exit codes 0 / 1 / 2; a test plants a bad chunk that two files share, and scrub lists both files and exits 1 | VERIFIED | main.rs Scrub arm: downcast to `scrub::DamageFound` gives exit 1, any other error gives exit 2. `run_scrub` serializes the same `ScrubReport` for `--json`. Tests that passed this run: `shared_chunk_damage_lists_both_files_and_exits_1` (text and JSON, exit 0 then 1, both `/a.bin` and `/b.bin`), `clean_store_json_exits_0`, `no_store_exits_2`, `legacy_store_exits_2`, `json_error_line_is_escaped`. A manual run of `slicefs scrub --json <dir>` (flag after the subcommand) gave a JSON error line and rc=2. |
| 4 | `docs/user/scrub.md` says when to run scrub, its run time, the output, the exit codes, and what to do after corruption; `slicefs scrub --help` matches it | VERIFIED | The doc has the sections "When to run it", "Run time and memory", "The output" (text and JSON field table), "Exit status" and "What to do after damage". I ran `target/debug/slicefs scrub --help`. Its exit-status block is the same, line by line, as the doc's block and `SCRUB_EXIT_HELP` (cli.rs:21). The three option lines (`<STORE>`, `--json`, `-h, --help`) match the doc's options table. The summary sentence matches the doc's first line. Test `scrub_help_has_the_exit_status_block` passed. The gate log `gate-29-03.log` has `help-doc-same`. |

**Note on truth 2:** the measurement made during the phase (rev 5fc1a20, `runs/gc-memory-scrub.log`, `gate-29-03.log` "== memory rule") FAILED the rule: 45.4 / 44.8 MiB at 300k against limits of about 35.6 / 35.75 MiB. At that time the orchestrator accepted this as #207 item 3. Commit `b84931c` (read `.idx` in windows at the open of the store) is not in a Phase 29 plan, and it closed the gap. That commit is an ancestor of HEAD. Its measurement passes the rule. I did not run the measurement again. The evidence is the committed logs in `.planning/debt-v2.3/`. The heaptrack run shows one remaining site: 21.4 MB for the index memtable (records above the high-water mark that the last writer did not flush). The research doc says this grows with the records that the last writer did not flush. I did not check the bound of the memtable.

### Plan must-haves (merged; all VERIFIED)

| Plan | Truth (short) | Status | Evidence |
|------|---------------|--------|----------|
| 29-01 | Clean store exits 0 with `Status           : clean`; a flipped shared chunk gives exit 1 with `live: /a.bin`, `live: /b.bin` | VERIFIED | Integration test passed |
| 29-01 | JSON `damaged` has 1 entry: full hex ID, `error: damaged`, two `files`, `damaged_truncated: false` | VERIFIED | Same test, JSON part |
| 29-01 | Verify pass streams through two external sorters; each object is read once; no list of all keys; bad set and path list capped | VERIFIED | gc/mod.rs:267-337; scrub.rs `Findings`; unit test `scrub_with_spilling_sorters_reads_each_object_once` passed |
| 29-01 | Path pass runs only after damage, depth first, batches of at most 1024 entries, streamed objects; each hard-link name is its own path | VERIFIED | scrub.rs:450, 581-660; `scrub_reads_a_directory_in_batches`, `scrub_lists_each_name_of_a_hard_link` passed |
| 29-01 | Sorter temp files go below `<store>/gc-tmp` and are gone afterwards | VERIFIED | `scrub_with_spilling_sorters_reads_each_object_once` asserts that `gc-tmp` was made and that `tmp_entries == 0` afterwards; `scrub_in_ram_gives_the_same_counts_and_makes_no_temp_dir` passed. No test checks removal after an error. |
| 29-01 | `DamageFound` gives exit 1; any other error gives exit 2 | VERIFIED | main.rs:113-126; exit tests passed |
| 29-02 | Snapshot case: 4 lines, 4 JSON files, `corrupted_roots` 2, exit 1 | VERIFIED | `shared_chunk_damage_lists_the_paths_of_each_snapshot` passed |
| 29-02 | Spilled xattr reported with `xattr` name; hard links are separate paths | VERIFIED | `scrub_names_the_xattr_of_a_damaged_spilled_value` passed |
| 29-02 | Walk goes on after a bad manifest; unreadable metadata gives an `object: null` entry with `incomplete` | VERIFIED | `scrub_goes_on_after_a_damaged_manifest`, `scrub_reports_a_damaged_directory_tree_as_unreadable_metadata` passed |
| 29-02 | Above a cap: counted, not recorded; `damaged_truncated` true | VERIFIED | `scrub_counts_above_the_caps` passed; `Findings::add_bad`/`note`/`unreadable` enforce the caps |
| 29-02 | Exit 2 (no store, legacy, `--json`), temp-folder failure is an `Err` and not damage, clean store gives exit 0 and `damaged: []` | VERIFIED | Integration tests; `scrub_without_a_temp_folder_is_an_err_and_no_find` passed |
| 29-02 | `--help` has one line per option and the `SCRUB_EXIT_HELP` block | VERIFIED | Help output checked by hand; help test passed |
| 29-03 | `GCMEM_SCRUB_ONLY=1` measurement (clean and damaged, path of file N/2 under both roots) | VERIFIED | Logs show `live: /d00150/f150000` and `snapshot 1: /d00150/f150000`, damaged rc=1 |
| 29-03 | Pass rule fixed before the run | VERIFIED | Rule recorded in gc-memory.md and gate-29-03.log; passes after b84931c (truth 2) |
| 29-03 | Research doc scrub section; old "scrub keeps all content keys" item marked fixed | VERIFIED | gc-memory.md:298-301, 303-437 |
| 29-03 | User doc topics in STE | VERIFIED | Truth 4 |
| 29-01..03 | Phase gate: workspace tests and clippy pass | VERIFIED | gate-29-0{1,2,3}.log: no `rc=[1-9]`; gate-29-03 `# total: passed 1877 failed 0`, `CLIPPY ... result=ok`. I did not run the full suite again. |

**Score:** 21/21 must-haves verified (4 roadmap criteria + 17 plan truths; 0 present but not tested for behavior)

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/metadata/src/gc/mod.rs` | `scrub_objects`, two sorters | VERIFIED | verify.artifacts 01: pass; called from scrub.rs |
| `crates/metadata/src/store.rs` | lenient walk, `manifest_of`, `for_each_manifest_entry`, `for_each_spilled_xattr` | VERIFIED | verify.artifacts 01/02: pass; used in scrub.rs |
| `crates/slicefs-cli/src/scrub.rs` | report, path pass, caps, `DamageFound` | VERIFIED | 1353 lines, wired from main.rs |
| `crates/slicefs-cli/src/main.rs` | exit 0/1/2 | VERIFIED | Scrub arm |
| `crates/slicefs-cli/src/cli.rs` | `SCRUB_EXIT_HELP`, `after_help` | VERIFIED | l.21, l.259 |
| `crates/slicefs-cli/tests/scrub_report_tests.rs` | real-binary tests | VERIFIED | 7 tests, 7 passed (SUMMARY 29-02 says 6; `json_error_line_is_escaped` came later) |
| `docs/user/scrub.md` | user doc | VERIFIED | all SCRB-04 topics |
| `docs/research/gc-memory.md` | scrub memory section | VERIFIED | "Scrub (#210)", "After the `.idx` read in windows" |
| `scripts/gc-memory/{measure,run}.sh` | scrub rows | VERIFIED | verify.artifacts 03: pass |
| `runs/gate-29-0{1,2,3}.log`, `runs/gc-memory-scrub.log` | gate evidence | VERIFIED | present, no failing rc |

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| scrub.rs | gc/mod.rs | `scrub_objects(&cs, &keys, ..)` | WIRED |
| main.rs | scrub.rs | downcast `DamageFound` gives exit 1, otherwise exit 2 | WIRED |
| scrub.rs | store.rs | `for_each_dir_entry_after`, `manifest_of`, `for_each_manifest_entry`, `for_each_spilled_xattr` | WIRED |
| content.rs | chunk-store | read-only open sets `gc_tmp_dir = <store>/gc-tmp` | WIRED |
| gc/mod.rs | store.rs | `for_each_referenced_lenient` | WIRED |
| cli.rs / docs/user/scrub.md | each other | same exit block | WIRED (checked by hand and with `help-doc-same`) |
| scripts/gc-memory/run.sh | measure.sh | `GCMEM_SCRUB_ONLY`, `GCMEM_REV` | WIRED |

All 10 key links from the three plans: `verify.key-links` returned `all_verified: true`.

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| ScrubReport `damaged[].files` | paths | `path_pass`, which walks the real `DictMetadataStore` of each root and checks `Findings::note` against the bad set | yes (integration tests on seeded stores with real damage on disk) | FLOWING |
| ScrubReport `bad_objects` / `objects_verified` | counts | `scrub_objects` gives `cs.read` per ID | yes | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Damage report, exit codes, help | `cargo test -p slicefs-cli --test scrub_report_tests` | 7 passed, rc=0 | PASS |
| Path-pass edge cases and caps | `cargo test -p slicefs-cli --lib scrub` | 21 passed | PASS |
| Streamed verify pass | `cargo test -p metadata --lib scrub_` | 5 passed | PASS |
| `--json` after the subcommand | `slicefs scrub --json <empty dir>` | `{"error":"store not found ..."}`, rc=2 | PASS |
| Help matches doc | `slicefs scrub --help` compared with docs/user/scrub.md | exit block identical; option lines match | PASS |

### Probe Execution

No `probe-*.sh` is declared for this phase. The memory measurement (`scripts/gc-memory/run.sh`) needs Docker and takes minutes, so I did not run it again. The evidence is the committed logs (see the note on truth 2).

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| SCRB-01 | 29-01, 29-02, 29-03 | When scrub finds a bad object, it prints the paths that reference it, in the current root and in each snapshot; memory stays bounded (manifests streamed, no whole file and no full key set in RAM, #210) | SATISFIED | Truths 1 and 2. Path pass on the live root and each snapshot (snapshot test passed). Two external sorters, batched directory walk, capped `Findings`. The #210 rule passes after b84931c: anon 21.1 MiB at 30k, 27.7 MiB at 300k (limit 34.4); damaged 22.5 / 28.9 MiB (limit 36.1); heaptrack peak 30.57 MB. |
| SCRB-02 | 29-01, 29-02 | `slicefs scrub --json` gives the same report for scripts | SATISFIED | `run_scrub` serializes the same `ScrubReport`. JSON assertions in the shared-chunk, snapshot and clean tests. `--json` works before and after the subcommand. The JSON fields are documented. |
| SCRB-03 | 29-01, 29-02 | Exit codes 0 / 1 / 2; a test plants a bad chunk that two files share, and scrub lists both files and exits 1 | SATISFIED | main.rs downcast; `shared_chunk_damage_lists_both_files_and_exits_1`, `clean_store_json_exits_0`, `no_store_exits_2`, `legacy_store_exits_2` passed |
| SCRB-04 | 29-02, 29-03 | `docs/user/scrub.md` explains when to run, run time, output, exit codes, what to do after corruption; `slicefs scrub --help` matches it | SATISFIED | All five topics are present. The `--help` exit block and option lines are the same as the doc (compared by hand, help test, `help-doc-same` in gate log). See the warning about the stale memory paragraph. |

No requirement is orphaned. REQUIREMENTS.md maps only SCRB-01..04 to Phase 29, and the plans claim all four.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `docs/user/scrub.md` | "Run time and memory" | Stale numbers: "37 to 55 MiB (300,000 files). Most of it is the open of the store: the index of one data pack." After b84931c the values are 27.7 / 28.9 MiB, and the `.idx` decode is no longer the peak site (it is now the index memtable). "About twice as long" for a damaged scrub is also loose: the newer runs give 0.92 s vs 0.47 s, 20.50 s vs 5.63 s, and 14.21 s vs 9.60 s. | Warning | Does not block SCRB-04: memory is not one of its required topics, and help still matches. The user doc is out of date, so it should be updated. |
| `.planning/REQUIREMENTS.md` | 83 | Traceability note still says "the whole-process peak still grows with one pack's .idx decode at store open, #207 item 3" | Warning | Stale after b84931c; the rule now passes |
| `docs/research/gc-memory.md` | 291 | "Not done" still lists "`.idx` decode in windows ... not done". The later section "After the `.idx` read in windows" says it is done. | Info | Internal inconsistency in the research doc |

Debt-marker scan (TBD/FIXME/XXX) on scrub.rs, gc/mod.rs, store.rs, content.rs, cli.rs, main.rs, scrub_report_tests.rs, docs/user/scrub.md and scripts/gc-memory/*: none found.

### Human Verification Required

None.

### Gaps Summary

No gaps. All four SCRB requirements and all four roadmap success criteria are met in the code at HEAD (4eafc74), and the tests I ran confirm the behavior. During the phase, the memory criterion failed. Commit b84931c (#207 item 3, not in a Phase 29 plan) closed it, and the committed logs show the #210 rule passing. Three stale text items remain (two warnings and one info). They do not block, but the user doc's memory paragraph and the REQUIREMENTS.md traceability note should be updated to the post-fix numbers.

---

_Verified: 2026-11-30T01:04:11Z_
_Verifier: Claude (gsd-verifier)_
