---
phase: 37-baseline-and-pre-registration
plan: 04
subsystem: testing
tags: [inventory, storage-call-sites, memio-switches, d8, review]

requires:
  - phase: 37-baseline-and-pre-registration
    provides: "scripts/storage-inventory.sh and inventory.generated.tsv (plan 37-02); check-phase37.sh inventory (plan 37-01)"
provides:
  - "INVENTORY.md: the reviewed inventory of 36 prod files with storage call sites, the D8 map, 22 MemIo switch rows with their tests, the MemIo model rules, the storage with no fault switch, the other PackIo implementors"
affects: [41, 42, 44]

actuals:
  tokens: 11255
  tasks: 2
  commits: 3

plan_head_before: 720a45919a65d29199a1eac2ae9d08a1d78a2f54
plan_head_after: 5695e2e535adbae0397aebbec0eea73af214d212

tech-stack:
  added: []
  patterns:
    - "A switch row names the test functions in backticks and the file in parentheses; the check greps each name in crates"
    - "A helper that holds a switch call is named in its own column, and the tests that call the helper are in the Tests cell"

key-files:
  created:
    - .planning/phases/37-baseline-and-pre-registration/INVENTORY.md
  modified: []

key-decisions:
  - "The 31 not-storage prod hits stay in the listing and get their own table with a reason per file; they are not moved by any later phase"
  - "The hits of PackIo handles (lib.rs, run.rs, retry.rs, mem.rs) get a separate table: they are calls through the trait, with one direct call (lib.rs:1703, D8 yes)"
  - "The dry-run temp directory of slicefs rehash (rehash.rs:481) is D8 yes, in the class of rehash-tmp"
  - "The D8 map uses lines read in the code, not the first-hit lines of the check records"
  - "The pattern gaps of the script are recorded in INVENTORY.md as a table of 60 extra prod hits; the script is not edited"

requirements-completed: [BASE-02]

coverage:
  - id: D1
    description: "INVENTORY.md lists every prod file of the listing (36 files) with role, hit lines and what the lines do; the hits that go through PackIo and the hits that are not storage are separate tables"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "bash scripts/baseline/check-phase37.sh inventory (PASS inventory)"
        status: pass
      - kind: integration
        ref: "scratch script: for each of the 36 file rows, role, prod count and covered lines equal the listing records (0 differences)"
        status: pass
    human_judgment: false
  - id: D2
    description: "22 switch rows in the order of mem.rs, each with signature, effect, test functions that exist and the helper names"
    requirement: "BASE-02"
    verification:
      - kind: integration
        ref: "bash scripts/baseline/check-phase37.sh inventory (each named test function is found by grep of fn name( in crates)"
        status: pass
    human_judgment: false
  - id: D3
    description: "The D8 map: gc-tmp, idx-tmp, rehash-tmp, extsort, ctl/, the gc.* spool, flock locks, punch probe; mount.lock with the exists-then-write lines; FORMAT"
    requirement: "BASE-02"
    verification:
      - kind: other
        ref: "each D8 line was read in the code (content.rs, lib.rs, ctl.rs, online_gc.rs, header.rs, roots.rs, pack_io.rs, mount_lock.rs)"
        status: pass
    human_judgment: true
    rationale: "The meaning of each D8 row is a reading of the code; the owner checks that the rows match D8"
  - id: D4
    description: "The model rules, the storage with no fault switch and the other PackIo implementors"
    requirement: "BASE-02"
    verification: []
    human_judgment: true
    rationale: "These sections are statements about the code; the check only tests that the headings exist"

duration: not measured
completed: 2026-12-02
status: complete
---

# Phase 37 Plan 04: Storage inventory review Summary

**INVENTORY.md is the reviewed form of the storage listing: 36 prod files by role, the D8 local-by-contract map with the `mount.lock` exists-then-write lines, 22 MemIo switch rows resolved to existing test functions through 8 helpers, the three MemIo model rules, and the storage that has no fault switch; `check-phase37.sh inventory` passes.**

## Performance

- **Tasks:** 2 (1 tracer, 1 auto), plus one follow-up edit to the document
- **Files created:** 1 (`INVENTORY.md`); no product code changed
- **Duration:** not measured (no start time was recorded at the start of the plan)

## Accomplishments

- Task 1 (tracer): the nine headings, the `wal/mod.rs` call-site row and the `hold_syncs` switch row resolved to 18 test functions. The helpers `phase_two_sync` and `with_slow_disk` hold the calls.
- Task 2: all 36 file rows, the D8 map, 22 switch rows, the model rules, the storage with no fault switch, the other implementors and the how-to. The draft marker is removed.
- Follow-up: a table of 60 prod hits that the script pattern does not match, in 17 known files and one new file (`scrub.rs`).

The 18 test functions of the `hold_syncs` row (each was found by `grep -rn "fn <name>(" crates`, one hit each): `put_and_read_pass_a_held_seal_join`, `put_and_read_pass_a_held_keep_cap_wait`, `put_and_read_pass_a_held_phase_two_sync`, `retrying_put_and_read_pass_a_held_phase_two_sync`, `put_and_read_pass_a_held_index_flush_sync`, `a_handle_sync_drops_the_copies_made_before_it`, `a_write_does_not_wait_for_a_slow_background_sync`, `a_write_waits_for_the_sync_at_the_cap`, `sync_waits_for_the_background_sync_and_the_rest`, `writes_after_the_start_of_a_background_sync_are_kept_until_synced`, `a_put_that_fills_a_pack_does_not_wait_for_its_seal`, `puts_go_on_while_a_store_sync_waits_for_the_disk`, `puts_go_on_while_a_store_sync_waits_for_a_seal`, `a_put_that_waits_too_long_for_a_sync_gives_a_busy_error_and_the_store_goes_on`, `a_write_waits_for_a_busy_store_and_succeeds`, `an_append_that_meets_a_busy_store_is_in_the_file_once`, `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit`, `a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again`.

## Results of the hand review

- **Helpers:** the 14 helper sites are in 8 helper functions (`phase_two_sync`, `retry_and_reopen`, `check_damage_below_the_hwm`, `assert_durable`, `cut_then_crash`, `random_case`, `with_slow_disk`, `open_after_reads`). Each helper is called only from `#[test]` functions of its own file. No helper calls another helper, and no helper is used across files. The one-level resolution of the script was complete. All 121 (file, function) pairs of the direct test sites carry `#[test]`.
- **`.crash(` receivers:** all 69 calls are on a variable `mem`. Only `MemIo` has a method `crash`. Four free functions `crash(started: Started)` exist in `crates/slicefs-cli/tests` and the script does not match them. No site was excluded. No switch name is also a method of another type.
- **No switch has the text `no test`.**

## Task Commits

1. **Task 1: skeleton, `wal/mod.rs` row, `hold_syncs` row (tracer)** - `54d593e` (docs)
2. **Task 2: all rows, D8 map, model rules, strict check** - `4662cf7` (docs)
3. **Follow-up: prod calls that the pattern misses** - `5695e2e` (docs)

**Plan metadata:** the commit that holds this SUMMARY (docs: complete plan)

## Decisions Made

- **The 31 `not-storage` prod hits** (mutex `try_lock`, FUSE `statfs` names, an fd flag, the FUSE-T library lookup) keep their place in the listing. INVENTORY.md has a table with one row per file and the reason. No later phase moves them.
- **PackIo-handle hits** (`lib.rs`, `run.rs`, `retry.rs`, `mem.rs`: 30 hits) are calls through the trait. They have their own table. One hit is direct: `lib.rs:1703`, `remove_dir_all` of `gc-tmp` and `idx-tmp`, D8 yes.
- **`rehash.rs:481`** (the dry-run temp directory) is D8 yes, in the class of `rehash-tmp`. This is a reversible reading.
- **D8 lines** come from a read of the code. The `check` records of the listing give the first hit of a name, and several are comments, tests or other items (`FORMAT` is `FORMAT_VERSION` at `lib.rs:407`; `TryLockError` is the mutex type in `lock_stats.rs`).

## Deviations from Plan

### Findings on the listing (for a fix of `scripts/storage-inventory.sh`; the script is not edited, per rule 3)

**1. [Finding] A `cfg(all(test, ...))` module counts as prod**
- **Found during:** Task 2
- **Issue:** The script knows a test region only after `#[cfg(test)]`. `crates/chunk-store/src/sync.rs:664` has `#[cfg(all(test, debug_assertions, not(loom)))]`, so the hits at lines 765, 770 and 773 are counted as prod. The prod total should be 247, not 250. All three are `not-storage`.
- **Where it is recorded:** INVENTORY.md, "Notes on the listing".

**2. [Finding] The pattern misses calls that are real storage**
- **Found during:** the review of mount-lock and segment code, then a scratch run of the script with a wider pattern (in the scratch area, not in the repo)
- **Issue:** The pattern has `read_at` and `write_at` but not `write_all_at` or `read_exact_at`, and not `.exists()`, `.is_dir()`, `.is_file()`, `.metadata()`, `read_to_end`, `read_to_string`, `canonicalize`, `BufReader`, `SeekFrom`. The wide run gives 310 prod hits instead of 250: 60 more, in 18 files, one of them new (`crates/slicefs-cli/src/scrub.rs`: `mount.lock` check at line 410, `dictionary.bin` at 421, `segments/` at 426). The 60 hits are in INVENTORY.md as a table. Important groups: 8 existence checks of `mount.lock` that D8 must move together with the writer fence; the segment record and header writes (`writer.rs:163`, 230, 283) and the `BufReader` reads of the segment reader, which Phase 42 must cover.
- **Fix needed in the script:** add the patterns above, and make `QUAL-04` (Phase 44) run the widened script.

**3. [Finding] The `check` records point at comments and unrelated names**
- `FORMAT` first hit is `lib.rs:407` (`FORMAT_VERSION`); `TryLockError` first hit is the mutex type; `gc.request` is found in a comment (`ctl.rs:20`); `gc-tmp` is found in a test (`extsort.rs:428`); `rehash-tmp` in a test fixture (`rehash/mod.rs:752`). The check proves only that a name exists somewhere.

### Departures from the plan text

**4. [Rule 1 - Plan statement was wrong] "No in-process fault injection exists today" for the write log**
- **Found during:** Task 2, section "Storage with no fault switch"
- **Issue:** `SegmentWriter` has two `#[cfg(test)]` hooks: `fail_next_io` (`segment/writer.rs:403`) and the field `fail` of `WriteSlot` (line 134). They are usable only by unit tests inside `crates/metadata`, not by tests of other crates, and they cover only the write path of a segment file. `CommitFault` (`store.rs:104`) is a switch for commit steps, not for file calls. INVENTORY.md states this exactly. The claim that the log, the segments, the head switch, the mount lock, FORMAT and `ctl/` have no switch that any crate can set is true.
- **Impact:** Phase 42 (INT-04) should reuse or replace these two hooks, not ignore them.

**5. [Rule 3 - Plan numbers] Counts and lines differ from the plan text**
- The listing has 36 prod files, not the number in the research draft (about 24). The MemIo module doc with the three rules is lines 1 to 12 of `mem.rs` (the plan says 3 to 13); rule 1 is at lines 6 to 8, rule 2 at lines 8 and 9, rule 3 at lines 11 and 12.

**Total deviations:** 5 recorded (3 findings on the script, 2 departures from the plan text). **Impact:** no change in scope; no file other than `INVENTORY.md` is written.

## Issues Encountered

- The start time of the plan was not recorded, so the duration is not measured. No value is invented.
- The tracer gate: the plan has `type="tracer"` for Task 1. The config has no `human_verify_mode` and `_auto_chain_active` is false, so the default `end-of-phase` applies. The `<verify>` of Task 1 has only automated checks. It was re-run (grep for the row and the headings) and passed, so Task 2 started without a checkpoint.

## Known Stubs

None. The text "To be filled in task 2" of the Task 1 skeleton is gone from the final document.

## Threat Flags

None. The plan reads code and writes one document. No home or user path is in `INVENTORY.md` (grep count 0). No package was installed.

## Next Phase Readiness

- Phase 41 (INT-03) has the list of 22 switches with their tests, the three model rules, the three other PackIo implementors, and the D8 map that names the two items that move behind the trait (`mount.lock` with its 8 existence checks, and FORMAT).
- Phase 42 has the list of log-side storage with no switch, and the table of write-log and segment calls that the script pattern missed.
- Phase 44 (QUAL-04) should widen the pattern of `scripts/storage-inventory.sh` first (finding 2) and fix the test-region rule (finding 1).
- Plan 37-05 and later plans do not depend on this document.

## Self-Check: PASSED

- `INVENTORY.md` exists; `bash scripts/baseline/check-phase37.sh inventory` prints `PASS inventory`.
- Commits `54d593e`, `4662cf7` and `5695e2e` are in the history of HEAD.
- Acceptance: 22 switch rows (`grep -c` gives 22), `mount_lock.rs` 4 hits, `probe_punch` 2, `RetryingIo` 2, home and user paths 0.
- `git diff --name-only 30dca0f..HEAD -- crates vendor Cargo.toml Cargo.lock` prints nothing; `check-phase37.sh product` and `trailer` print PASS.
- A scratch comparison of the 36 file rows with the listing (role, prod count, covered lines) found 0 differences.
