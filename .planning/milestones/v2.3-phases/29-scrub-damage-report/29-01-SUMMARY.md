---
phase: 29-scrub-damage-report
plan: 01
subsystem: slicefs-cli scrub, metadata gc
status: complete
tags: [scrub, damage-report, external-sort, exit-codes, "#159", "#210"]
requires: []
provides:
  - "metadata::gc::{scrub_objects, ScrubFind, ScrubCounts}"
  - "DictMetadataStore::{manifest_of, for_each_manifest_entry}"
  - "slicefs_cli::scrub::{scrub, run_scrub, ScrubReport, Damaged, FileUse, DamageFound, BAD_CAP, PATH_CAP, DIR_BATCH, NODE_CACHE}"
  - "slicefs scrub exit status 0 / 1 / 2"
affects: [29-02, 29-03, docs/user/scrub.md]
tech-stack:
  added: []
  patterns:
    - "two external sorters (ChunkStore::gc_sorter) for the verify pass"
    - "depth-first path pass, one batch of at most 1024 entries per directory level"
    - "typed error (DamageFound) downcast in main.rs to pick the exit status"
key-files:
  created:
    - crates/slicefs-cli/tests/scrub_report_tests.rs
    - .planning/phases/29-scrub-damage-report/runs/gate-29-01.log
  modified:
    - crates/metadata/src/gc/mod.rs
    - crates/metadata/src/store.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/scrub.rs
    - crates/slicefs-cli/src/main.rs
decisions:
  - "Error kinds come from the chunk_store::Error variant: missing, damaged (bad CRC, wrong ID, wrong hash, and TooLarge), unknown hash, I/O"
  - "PATH_CAP = 10,000 file entries in total for the whole report; files_total counts every use"
  - "One entry counts once per bad object (a sequence number on the bad-set record, no per-entry set)"
  - "The stderr line of a scrub error keeps today's form: slicefs scrub error: <error>"
  - "Status is clean or damaged; corrupted_roots is the count of roots with a find, not the count of error lines"
  - "Text: Objects verified and Bad objects come after Saturated blocks; the cut line reads: The list is cut: N bad object(s) in total; not all objects and files are listed."
requirements: [SCRB-01, SCRB-02, SCRB-03]
metrics:
  duration: "about 1 h 10 min"
  completed: 2026-11-28
estimate:
  tokens: 130000
  tasks: 2
actuals:
  tokens: 12650
  tasks: 2
  commits: 2
plan_head_before: 9944dc23157221578ee9592b620504fbf76faae3
plan_head_after: fc032b73927c3742db2003eca9f4f25f9ae275c7
---

# Phase 29 Plan 01: Scrub damage report (tracer) Summary

`slicefs scrub` now finds each bad object with a streamed verify pass (two external sorters, each object read once). When it finds damage, it walks the live root depth first and lists each path that uses a bad object, in text and in JSON. It exits 0 for a clean store, 1 for damage and 2 when it cannot run.

## What was built

- **`metadata::gc::scrub_objects`** (next to `mark`). The walk of each root (`for_each_referenced`) sends the file values to the sorter `scrub-keys`. The values are read back sorted and unique, and the walk of each one (`for_each_file_object`) sends every object ID to the sorter `scrub-objects`. The IDs are read back sorted and unique, and `cs.read` checks each one once. A walk that stops is a `Walk` find, and a refused read is a `Bad` find. `Err` comes only from a sorter or its temp files. A push error is kept apart from walk errors. `collect_content_keys` is removed.
- **`DictMetadataStore::manifest_of`** returns the manifest tree read and its errors. **`for_each_manifest_entry`** wraps the windowed `for_each_manifest_key`. `manifest_digest` is unchanged.
- **`content::open_read_only`** now sets `gc_tmp_dir = <store>/gc-tmp`. The open itself still writes nothing, and a read-only open never removes `gc-tmp`.
- **`scrub.rs`** has these parts:
  - `scrub()`, which does all the checks and writes nothing to stdout.
  - `run_scrub()`, which keeps its signature. It prints the report, then returns `Ok`, or `Err(DamageFound)` when the report is not clean.
  - The bad set: a `BTreeMap` with a cap of `BAD_CAP`.
  - The path pass on the live root. It uses `Frame` stacks, `for_each_dir_entry_after` batches of `DIR_BATCH` entries, and a 4 MiB node cache.
  - The new report fields `objects_verified`, `bad_objects`, `damaged` and `damaged_truncated`, and the `Damaged objects` text section.
  - The step 2 refcount count now uses a 4 MiB node cache.
- **`main.rs`**: the Scrub arm downcasts the error to `DamageFound` (exit 1). Every other error is exit 2.
- **Tests**:
  - `tests/scrub_report_tests.rs` (the real binary, two files that share a damaged chunk; text and JSON).
  - Four `scrub_*` unit tests in `gc/mod.rs`: spilling sorters, sorters in RAM, a damaged chunk, a missing root.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 (tracer) | caad53a | feat(29-01): scrub names the files of a bad object, exit 1 on damage |
| 2 | fc032b7 | test(29-01): unit tests of scrub_objects, and the gate log |

## Verification

- `cargo test -p slicefs-cli --test scrub_report_tests`: 1 passed.
- `cargo test -p slicefs-cli --lib scrub`: 14 passed.
- `cargo test -p metadata --lib scrub_`: 4 passed.
- `cargo test --workspace` on the final tree: 1864 passed, 0 failed, 15 ignored, rc=0. `retry_tests` did not fail.
- `RUST_STABLE=stable scripts/safety/clippy.sh` on the final tree: `CLIPPY result=ok`, `UNSAFE files=35 tokens=153 result=ok`, rc=0.
- The grep gates of Task 1 hold on HEAD (run again after Task 2): `collect_content_keys` 0, `file_objects(` 0, `pub fn collect_content_keys` 0, the Status println 1, `DamageFound` in main.rs 1.
- Gate log `runs/gate-29-01.log`: no `rc=[1-9]`, and no user or temp paths.
- A run by hand on a seeded store with `/a.bin` and `/d/b.bin` (same bytes) and one byte flipped in its pack: exit 0, then want=1 got=1 with both paths, including the subdirectory path. A store that does not exist: want=2 got=2.
- A run by hand of the batch resume and the caps: one directory with 10,500 files of the same 5,000 bytes, and a subdirectory `f05000_dir` (it sorts in the middle) with one more copy. One byte of the chunk payload was flipped in its pack. The results:
  - Exit want=1 got=1, `bad_objects` 1, error `damaged`, `errors` empty.
  - `files_total` 10501 (every file once), 10,000 `files` with no duplicate path, in name order. `/f05000_dir/inner` comes between `/f05000` and `/f05001`.
  - `damaged_truncated` true. The text has `(501 more files not listed)` and the cut line.

## Tracer feedback gate

The tracer `<verify>` checks are all automated. They passed before the Task 1 commit and ran again in the final workspace run. No checkpoint was needed.

## Deviations from Plan

1. **[Rule 1 - Test threshold] The spilling-sorter unit test asserted more than 50 objects.** The fixture without tree nodes and without the open file root has 39 distinct objects. 50 came from the mark test, which also counts tree nodes. `scrub_objects` had no fault. The threshold is now `> 20`, which is still many times the 3 records a sorter keeps in RAM. The test also asserts that `gc-tmp` was made, which proves that the sorters spilled. (Task 2, fc032b7.)
2. **[Rule 3 - Clippy gate] An allow with no reason.** The Task 1 commit had `#[allow(clippy::too_many_arguments)]` on `check_entry`, and the clippy gate refuses an allow with no `reason`. Task 2 puts the root, path and sequence number into one `Entry` value, so the attribute is gone. The final tree passes the gate. The Task 1 commit alone passes `cargo test --workspace` but not the clippy gate. (fc032b7, scrub.rs is in `files_modified`.)
3. **Branch check.** The generic per-commit allow-list wants `agent-*` branches. Rule 1 of 29-EXEC-RULES.md names `exec/29-01`, so each commit asserted `HEAD == exec/29-01` instead.

No change outside `files_modified`.

## Decisions (rule 15)

- Error kinds come from the `chunk_store::Error` variant: `missing`, `damaged` (`Corrupt`, and also `TooLarge`), `unknown hash`, `I/O` (Output, [Text] refinement in the plan).
- `PATH_CAP` covers the whole report, not one object. `files_total` counts every use (Scan, [Bad set]).
- One entry counts once per bad object. The bad-set record keeps the number of the last entry that used it, so no set per entry is needed (Scan, [Hard links]: each name is its own entry, so each name gets its own path).
- `object` is an `Option<String>` already, so 29-02 can give `null` for metadata entries with no change of type. `xattr` and `incomplete` are not added yet (29-02).
- `status` is `clean` or `damaged`. `corrupted_roots` is the count of roots with a find: a step 1 read error, a `Walk` of that root, a path-pass find under the live root, or a step 2 error on the live root. Today it was the count of error lines (Output, [JSON]).
- The stderr line keeps today's form, `slicefs scrub error: <error>` (`{"error": ..}` with `--json`). For damage it reads `scrub found damage: N bad object(s), M error(s)`.
- When `damaged_truncated` is set, the text gives one line at the end of the `Damaged objects` section: `The list is cut: N bad object(s) in total; not all objects and files are listed.`
- In the path pass, a walk error after a hit in the same walk is not a separate error line. This includes a failed manifest listing when the manifest digest itself was a hit.

## Known Stubs

None that stop the goal of this plan. The plan leaves these items to 29-02 on purpose:
- The path pass covers only the live root. Damage reached only from a snapshot gives a `damaged` entry with `files: []` and `files_total: 0`.
- A `Walk` of a root ends that root's walk at the first error.
- Path-pass read errors are lines of `errors`, not `unreadable metadata` entries.

## Threat Flags

None. The only new file-system write is the sorter temp directory below `<store>/gc-tmp`, which is in the threat model (T-29-03).

## Notes for plan 29-02

- **Snapshots in the path pass.** `path_pass(store, cs, label, root, findings, errors, seq)` takes a `RootLabel { root: "snapshot", version: Some(v) }`. Call it for each snapshot in version order, with the same `findings` and `seq`, and set `bad_root[i]`. `roots[i]` of `scrub()` already holds `(RootLabel, ObjectKey)` for the live root (index 0 when there is one) and every snapshot.
- **`errors` has no cap yet.** `ERROR_CAP = 1_000` comes in 29-02. `MAX_DEPTH` is not there either: a damaged tree with a directory cycle would loop.
- **Walk continuation.** `scrub_objects` ends the walk of a root at its first error (`for_each_referenced` returns the error). 29-02 makes it go on.
- **Unreadable metadata.** These are the places that today push a line to `errors`. 29-02 turns them into `damaged` entries with `object: null` and `incomplete`:
  - `check_entry`: manifest read, manifest walk, manifest listing, content walk.
  - `path_pass`: `load_from_root`, directory read.
  The `Frame` drop on a failed directory read is where `incomplete: true` belongs.
- **Spilled xattr values.** `for_each_referenced` already gives each spilled value as `Ref::Node`, so the verify pass reads it. The path pass does not look at xattrs yet (`for_each_spilled_xattr`, 29-02).
- **Exit 2 tests and `--help`.** `main.rs` maps the exit status, and a run by hand gave want=2 got=2 for a store that does not exist. There is no test of exit 2 yet, and `cli.rs` help is unchanged.
- **Docs.** `docs/research/gc-memory.md` line 300 still names `collect_content_keys` as the scrub memory problem (#210). That file is not in this plan; 29-03 should update it.
- **No committed test of a large directory.** No committed test has a directory with more than `DIR_BATCH` entries, and no committed test reaches a cap (`BAD_CAP`, `PATH_CAP`). Only the run by hand above checks them. A test with a smaller batch or cap (a parameter, not the const) would cover this.
- **Duplicate lines.** A `Walk` of a value that is also in the bad set gives an `errors` line and a `damaged` entry. This is harmless, but 29-02 may want to fold them together.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/scrub_report_tests.rs
- FOUND: .planning/phases/29-scrub-damage-report/runs/gate-29-01.log
- FOUND: caad53a (ancestor of HEAD)
- FOUND: fc032b7 (ancestor of HEAD)
