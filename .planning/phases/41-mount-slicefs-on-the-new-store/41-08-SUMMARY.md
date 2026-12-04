---
phase: 41-mount-slicefs-on-the-new-store
plan: 08
subsystem: storage
tags: [storage-engine, takeover, branch-log, journal, INT-04, issue-313]
requires: [41-06, 41-02]
provides:
  - "storage_engine::{LogHome, DirHome, OpenOptions, WaitInfo, OnWait, Take}, BranchLog::open_with, Writer::open_branch_with"
  - "storage_engine::conformance::{MemHome, VirtualClock} (feature conformance)"
  - "same-host takeover of the own branch in about renew + poll (issue #313, in the engine)"
affects: [41-17, 41-19]
tech-stack:
  added: []
  patterns: ["a trait for the place of the journal, the lock token is a Box<dyn Any>", "a watch of the branch record for renew + poll replaces the expire wait when four owner conditions hold"]
key-files:
  created:
    - crates/storage-engine/src/conformance/log_home.rs
    - crates/storage-engine/tests/takeover.rs
    - crates/storage-engine/tests/branch_log_faults.rs
  modified:
    - crates/storage-engine/src/branch_log.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/conformance/mod.rs
    - scripts/fault-ledger.tsv
    - docs/design/storage-many-writers.md
key-decisions:
  - "Fourth owner condition is read as a watch of the branch record for renew + poll (a lease has no time stamp); wait is about 34 s with default Tuning"
  - "An own-host check that fails (host id differs, or the journal has none) gives an empty owner list, so the open falls back to the full expire wait"
  - "force is a field of Take for one call; Tuning.expire is never changed, so the collector is not affected"
  - "BranchLog::set_aside keeps returning Option<&Path>; LogHome::set_aside gives a String that is stored as a PathBuf"
  - "The journal note is [id, host, writers...]; old notes are not read (no users)"
requirements-completed: []  # INT-04 done here; INT-05 is only started (the write log moves in 41-17). The orchestrator owns requirement state.
status: complete
duration: 120min
completed: 2026-12-04
actuals:
  tokens: 30000
  tasks: 3
  commits: 3   # measured: git rev-list --count 9efb996..HEAD before this summary commit
plan_head_before: 9efb996
plan_head_after: 8d1b81b3973593d31ad3485108ec5b410db7cb80
---

# Phase 41 Plan 08: Takeover of the own branch (#313) and BranchLog over any journal Summary

A machine that was killed takes its own branch back in about 34 s and not after the 15 min `expire`, one open call can force the takeover, a wait reports its progress, and `BranchLog` runs on any `Journal` through `LogHome` with the journal faults tested on `MemStore`.

## What was built

- **Task 1 (66c2071, tracer).** `Take { own, force, on_wait }` and `Writer::open_branch_with`; `open_branch` is the old call with no own, no force. `take_branch` skips the wait on force, watches the record for `renew + poll` when `own(lease id)`, else waits `expire`; `finish_tag` runs on every path. `dead()` now takes the most time and a progress callback. Test `same_host_remount_after_a_crash_is_fast` (real directory, renew 1 s, expire 60 s) passes in about 1.1 s; with `own` forced to false it fails after 63 s.
- **Task 2 (9761708).** `LogHome` (lock, journal, set_aside, host), `DirHome` (flock, `FileJournal`, aside rename, `HOST` file linked in so no process reads half of it), `OpenOptions`, `WaitInfo`, `BranchLog::open_with`. `conformance::MemHome` (journals on `MemStore`, an in-process lock set, `mem(branch)` for the fault switches, `copy`/`copy_as` for a restored home) and `conformance::VirtualClock` (time moves in `sleep` only; a hook lets a live writer renew). Three tests in `branch_log_faults.rs`. Ledger rows 7, 8, 9 and 21 name the journal tests; `pending:41-08` left row 7.
- **Task 3 (8d1b81b).** The host id goes into the note. The owner list is empty unless the journal's host id is this home's id. Nine tests in `takeover.rs` (see below). The protocol doc has the rule, the force flag and attack rows B15 and B16.

## Tests

- `takeover.rs`: `same_host_remount_after_a_crash_is_fast`, `the_same_host_waits_one_renew_and_not_expire`, `another_home_waits_for_expire`, `host_id_mismatch_falls_back_to_the_wait`, `a_copied_journal_of_a_live_writer_is_busy` (the live writer renews only when virtual time crosses a `renew` boundary, started at the worst phase), `a_live_writer_is_busy_at_once_on_the_same_host` (zero clock advance), `force_takes_over_at_once_and_the_old_writer_loses_its_lease` (zero advance, old `renew` and `commit` give `LeaseLost`, last commit reads back), `waiting_reports_progress`, `the_dir_home_has_one_host_id_that_stays`.
- `branch_log_faults.rs`: `a_torn_journal_tail_replays_only_synced_records`, `a_failed_journal_sync_fails_every_later_change_until_reopen`, `another_home_had_the_branch_so_the_journal_is_set_aside`.
- Mutation checks (not committed): host check removed fails `host_id_mismatch_falls_back_to_the_wait`; force ignored fails the force test; a watch of one poll fails `a_copied_journal_of_a_live_writer_is_busy` and the same-host wait test.
- `cargo test -p storage-engine`: all pass (build.rs journal tests unchanged). clippy with `-D warnings -D clippy::allow_attributes_without_reason`: clean. `bash scripts/fault-ledger.sh`: `LEDGER ok rows=22 kept=20 retired=2 pending=20`; `--self-test` ok. `check-daemon.sh`: `DAEMON ok`.
- Coverage (Docker, own target volume): `COVERAGE tests workspace=95.48 ... storage-engine=95.30 ...`, `COVERAGE floor=95.00 result=ok`.

## Deviations from Plan

- **[Rule 2 - small addition]** `VirtualClock` and `MemHome::copy_as` are in `conformance` (the plan names only `MemHome`). The tests of both files need the same virtual clock, and the copied-journal tests need a copy with a changed host id.
- **[Style]** Ledger row 21 (`crash`) also names `a_torn_journal_tail_replays_only_synced_records`, because its note already said "journal half: MemStore::crash(torn), plan 41-08".
- `rustfmt` is not installed for the pinned 1.100.0 toolchain; formatting used `cargo +1.100.1 fmt`, and two unrelated files that it changed (`pack.rs`, `tests/seal.rs`) were restored.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None beyond the plan's register. T-41-11 is covered by `a_copied_journal_of_a_live_writer_is_busy` and `host_id_mismatch_falls_back_to_the_wait`; T-41-12 by the force test (force is a parameter of one call, `Tuning.expire` is untouched).

## Notes for later plans

- `MemHome::copy` keeps the records but not the LSN numbers after a `drop_before`; a test that replays a copy must not depend on them.
- The mount option `--force-takeover` and the printed warning are not here; they use `OpenOptions` in a later plan of phase 41.
- Issue #313 stays open until the mount option and the Docker kill test exist.

## Self-Check: PASSED
