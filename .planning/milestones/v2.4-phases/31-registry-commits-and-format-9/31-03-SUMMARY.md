---
phase: 31-registry-commits-and-format-9
plan: 03
subsystem: metadata
tags: [segment-format, ref-records, strict-replay, gc, rust]

requires:
  - phase: 31-02
    provides: Registry, RefEntry codec, scan_store with registry checkpoint, SegmentError::Corrupt
provides:
  - Record types 0x05 RefPut and 0x06 RefDel, replayed in file order by scan_store
  - SegmentEntry::Bad and a reader that never skips a CRC-valid record it cannot decode
  - Ref records are not operation records of the write log
  - The dormant segment compactor, GarbageCollector and background GC thread are deleted
affects: [31-04 live registry changes, 31-05, 31-08 GC roots, 31-10 snapshot removal]

actuals:
  tokens: 14400
  tasks: 2
  commits: 2

plan_head_before: c026ab51bf3ae29ac2137cfc8bce7f83ab28cf2e
plan_head_after: 23e164fcb9b18a5634f8431c407296d798a7fb1e

tech-stack:
  added: []
  patterns:
    - "The reader yields SegmentEntry::Bad for a record with a good CRC and sequence that does not decode; only a cut, bad-CRC or out-of-sequence tail ends a segment silently"
    - "RefPut carries raw RefEntry bytes; scan_store decodes them, so the reader stays cheap and a decode failure is a SegmentError::Corrupt naming file and record number"

key-files:
  created:
    - crates/metadata/tests/segment_registry_tests.rs
  modified:
    - crates/metadata/src/segment/mod.rs
    - crates/metadata/src/segment/reader.rs
    - crates/metadata/src/segment/writer.rs
    - crates/metadata/src/gc/mod.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/gc.rs
    - crates/metadata/tests/segment_tests.rs
    - crates/metadata/tests/write_log_tests.rs
    - crates/metadata/tests/gc_tests.rs
    - crates/slicefs-cli/tests/crash_recovery_tests.rs
  deleted:
    - crates/metadata/src/segment/compaction.rs
    - crates/metadata/src/gc/background.rs

key-decisions:
  - "Type 0x01 and every other unknown type is Bad; undecodable snapshot records are Bad too (same rule: never skip)"
  - "Ref records apply in file order whatever the broken flag says; a later RootUpdate replaces the registry wholesale"
  - "The cursor-past-span check in WriteLogRecords is removed: the reader no longer skips records, so one call cannot read past the span"

requirements-completed: [REG-02, GC-01]

coverage:
  - id: D1
    description: "RefPut and RefDel replay in file order; the last record for an id wins; a later checkpoint replaces the registry; they apply after a broken Cut"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#ref_records_replay_in_file_order"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_later_checkpoint_replaces_the_registry"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_ref_put_after_a_broken_cut_still_applies"
        status: pass
    human_judgment: false
  - id: D2
    description: "A CRC-valid record of unknown type or that does not decode makes scan_store fail, naming file and record number"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_record_that_does_not_decode_is_a_hard_error"
        status: pass
    human_judgment: false
  - id: D3
    description: "Ref records are not operation records; a torn last record at every byte length gives the previous head and registry"
    requirement: REG-02
    verification:
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#ref_records_are_not_operation_records"
        status: pass
      - kind: unit
        ref: "crates/metadata/tests/segment_registry_tests.rs#a_torn_last_record_gives_the_previous_state"
        status: pass
    human_judgment: false
  - id: D4
    description: "No compactor, GarbageCollector or background GC remains; online GC at mount and offline gc still work"
    requirement: GC-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/gc_cli_tests.rs"
        status: pass
      - kind: integration
        ref: "scripts/docker-linux-test/run.sh test"
        status: pass
    human_judgment: false

duration: ~40min
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 03: Ref change records, strict replay and compactor removal Summary

**RefPut (0x05) and RefDel (0x06) replay in file order after the last checkpoint, a reader that returns SegmentEntry::Bad instead of skipping a record it cannot decode, and the dormant segment compactor, GarbageCollector and background GC thread deleted.**

## Accomplishments

- `RecordType::RefPut` / `RefDel`; `SegmentEntry::{RefPut(Vec<u8>), RefDel(RefId), Bad}`. `write_entry` and `WriteSlot::write` refuse a Bad entry with `InvalidInput`.
- Reader: unknown type (also 0x01), RootUpdate and snapshot records that do not decode, a Cut under 16 bytes and a RefDel not exactly 16 bytes yield `Bad`. Torn, bad-CRC and out-of-sequence records still end the segment silently.
- `scan_store`: `Bad` and an undecodable `RefPut` return `SegmentError::Corrupt` with the file, the record number, the type and the reason. `RefPut` / `RefDel` apply to the registry in file order, whatever the write log's `broken` flag says, and do not count as operations. `WriteLogRecords` skips them.
- 10 tests in `segment_registry_tests.rs`, including a torn last record at every length for RefPut, RefDel and RootUpdate, and the crash window with two root segments on disk.
- Deleted `compaction.rs`, `gc/background.rs`, `GarbageCollector`, the segment `GcStats` and `GcError`, the mount's segment GC thread, and the "GC complete: scanned ..." report line. Online GC at mount is untouched (`spawn_online_gc` still in `mount.rs::start`).

## Task Commits

1. **Task 1: RefPut / RefDel records, SegmentEntry::Bad and strict replay** - `bb479f5`
2. **Task 2: Delete the dormant segment compactor, GarbageCollector and background GC (OQ8)** - `23e164f`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `compaction.rs` match arms in Task 1**
- **Found during:** Task 1 (`cargo check`)
- **Issue:** `compact_segment` matches `SegmentEntry` exhaustively, so the new variants broke the build before Task 2 deleted the file.
- **Fix:** Added the three arms (keep ref records, error on Bad) in Task 1; the whole file is deleted in Task 2.
- **Commit:** `bb479f5`

**2. [Rule 1 - Bug] `write_log_tests` relied on the reader skipping type 0x01**
- **Found during:** Task 1
- **Issue:** `an_op_after_an_unknown_last_record_is_not_read` appended an unknown record type and expected pass 2 to error on a later op. Unknown types are now `Bad`, and the reader no longer reads past the span in one call.
- **Fix:** Rewrote it as `an_op_after_a_ref_record_at_the_end_is_not_read` (a RefDel at the end, then a late op: pass 2 returns only the first op). Removed the now dead cursor-past-span check in `WriteLogRecords::next`.
- **Files modified:** `crates/metadata/tests/write_log_tests.rs`, `crates/metadata/src/segment/mod.rs` (the first is in the plan's file list only via `write_log_tests` in `<verify>`)
- **Commit:** `bb479f5`

**3. [Scope note] Undecodable snapshot records are Bad too**
- The plan lists RootUpdate, Cut, RefDel and unknown types. A CRC-valid snapshot record that does not decode is the same class (silently ending the segment would drop later records), so it is `Bad` as well. Plan 31-10 deletes snapshot records.

**4. [Process] RED not recorded separately**
- Task 1 is `tdd="true"`. The reader and the tests were written in one pass and committed together (dispatch: commit only when tests pass). The plan is `type: execute`.

**Total deviations:** 2 auto-fixed (Rule 1, Rule 3), 2 notes. No scope change.

## Issues Encountered

None. Gate: `scripts/docker-linux-test/run.sh test` exit 0, 99 result lines `ok`, no failed result. Stale mentions of `compact_segment` remain in `docs/design/write-log.md` (historical design notes, not edited). Test names `test_run_gc_with_dead_entries_compacts` in `gc_cli_tests.rs` keep their old name.

## Known Stubs

None.

## Threat Flags

None. T-31-08 (a skipped undecodable record), T-31-09 (older-segment RefDel after a newer checkpoint), T-31-10 (RefPut decode is total and bounded, the read is capped by `MAX_PAYLOAD`) and T-31-11 (compactor deleted) are mitigated as planned.

## Next Phase Readiness

- Plan 31-04 can write RefPut / RefDel records; they replay as specified, and `WriteLog::len` ignores them.
- Nothing writes RefPut / RefDel yet, so only tests exercise the replay.

## Self-Check: PASSED

- Files found: segment_registry_tests.rs; compaction.rs and background.rs absent
- Commits found: `bb479f5`, `23e164f` (ancestors of HEAD)
