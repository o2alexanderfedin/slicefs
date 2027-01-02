---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 03
subsystem: storage-engine
tags: [flush, stall, busy-store, slot-stall, chunk-store]

requires:
  - phase: 71-01
    provides: 71-base.txt, 71-suites.sh
provides:
  - Writer::flush_turn (private), the one wait turn of both upload waits of Writer::flush
  - Writer::flush, ChunkStore::sync and ChunkStore::close end with Busy(slot_stall) after slot_stall with no store progress, and with LeaseLost at a lost lease
affects: [71-04, 71-08, 71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "Row-2 rig (`seal_a`): helper threads put and flush (or sync), so each helper uploads its pack inline into a held write, and the open packs of the writer under test are empty"
    - "Soft gate before the first clock move (`soon`, `waits_on_clock`): a base wait with no clock never slices, so the test fails at its result with the reason of the missing rule"
    - "The engine test `Spy` can add 1 to `Store::progress` inside the first `now()` of one thread at or after a time (`bump_at`), the #853 model of `seal.rs` `BumpClock`"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-03-red-flush.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-03-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-03-suites.log
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/upload_slots.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs (the rig busy_shutdown only)

key-decisions:
  - "A4 (reversible): the flush stall adds 1 to busy.slot_wait; no new stats key"
  - "A5 (reversible): flush_turn does not read the close flag; the stall and the lock order end a flush of another thread during a close"
  - "One Stall for the whole flush call: the slot wait and the wait for sealed packs count against one stall limit with no progress"
  - "flush_turn does not read HandBack: only a put of a caller with a park hands back (Phase 70 D-10)"

requirements-completed: []

actuals:
  tokens: 12700  # chars/4 of the crate diff against the plan start
  tasks: 3
  commits: 4  # measured from the ledger at summary time; the summary commit comes after
plan_head_before: b1dd60511b58aa54ce8fc68d1fb2ced05d30ab75
plan_head_after: 5fe28f9e189ad52fdc4bf98b55fabfe0144ff4ff

duration: 130min
completed: 2026-12-28
status: complete
---

# Phase 71 Plan 03: The upload waits of flush end at the stall Summary

**`Writer::flush` waits for uploads through one new turn, `flush_turn`. It ends with `Busy(slot_stall)` after `Tuning::slot_stall` with no store progress, and with `LeaseLost` at a lost lease. It does this for both waits: the wait for a free slot, and the wait for the packs sealed before the call. `ChunkStore::sync` and `ChunkStore::close` thus give the busy error that `is_store_busy` knows. A busy close leaves the front usable.**

## What changed

- `crates/storage-engine/src/writer.rs`:
  - New `struct FlushWait` keeps one `Stall` and one `SliceScope` for the whole `flush` call.
  - New `fn flush_turn`. Each turn reads the progress count and the clock as one snapshot through `crate::stall::progress_at` (#853). Then, in this order:
    1. It takes a failed pack that the caller accepts and uploads it again on this thread (after the end of the scope).
    2. It gives `LeaseLost` when `core.lost` is set.
    3. It gives `Busy(limit)` at the stall and adds 1 to `busy.slot_wait`.
    4. Else it waits one slice, at most `slot_wake`, and it holds `flight` from the checks to the wait.
  - `flush_turn` does not read `closing` or `HandBack`.
  - `flush_wait_slot` is one call of `flush_turn` with the claim `!s.large`. The final loop of `flush` calls `flush_turn` with the claim `s.seq < upto`. When an upload thread failed, it calls with no claim, so the failed pack waits for the next flush, as before.
  - `flush` ends the scope before each inline upload (after a slot wait, and at the end of the final loop).
  - `writer.slot_waits()` grows only at the row-1 call site, as before.
- Docs:
  - `Tuning::slot_stall` (store.rs): the limit applies to every upload wait of the engine: a put, `flush`, `sync`, `close` and each commit that flushes. It does not bound one backend call.
  - `Writer::flush` and `flush_wait_slot`: the new end rules. The old text "reads no stall, no hand-back and no clock" is gone.
  - `ChunkStore::sync`, `ChunkStore::close`: the busy error after `slot_stall` with no progress. A busy close leaves the front usable and drops nothing.
  - The limit of the bound, in `ChunkStore::close`, `Writer::close` and `Uploads::stop`: after its flush, the close waits for each upload thread to end the upload that it runs. A backend call that never returns keeps that wait.
  - The doc of `Unwound` no longer says "for ever".

## Note for the release note (Plan 71-13)

- `sync`, `flush` and `close` of a program that embeds SliceFS now give the busy error after `slot_stall` with no store progress. Before, they waited with no limit.
- A lost lease now ends a waiting `flush` with `LeaseLost`. Before, the flush waited again.
- The limit of the bound: the stall rule bounds the waits for uploads to end. It does not bound one backend call that hangs. After its flush, `close` (and the drop of a writer with background uploads) waits for each upload thread to end the upload that it runs. A backend call that never returns keeps that wait.

## Tests

Engine, `crates/storage-engine/tests/upload_slots.rs`:

| Test | Row | Kind |
|------|-----|------|
| `flush_upload_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress` | 2 | red on the base |
| `flush_waits_through_ten_rounds_of_store_progress` | 2 | guard |
| `flush_slot_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress` | 1 | red at the Task 1 commit |
| `flush_a_lost_lease_ends_the_waiting_flush` | 1, notify rig | red at the Task 1 commit |
| `flush_wakes_at_an_upload_end_with_no_clock_move` | 2, notify rig | guard |
| `flush_ends_at_an_upload_failure_and_uploads_the_pack_again` | 2, notify rig | guard |
| `flush_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock` | 2 | guard of M43 |
| `eng01_a_flush_waits_while_uploads_end_and_gives_busy_at_the_stall` | 1 | rewrite of `eng01_a_flush_waits_past_the_stall_limit_for_its_uploads`, red at the Task 1 commit |

Front, `crates/chunk-store/tests/upload_slots.rs`:

| Test | Kind |
|------|------|
| `sync_ends_with_busy_at_the_stall_and_is_store_busy` | red on the base |
| `close_with_held_uploads_waits_while_uploads_end_and_returns_ok` | guard (M19 turns it red) |
| `close_gives_busy_at_the_stall_and_leaves_the_front_usable` | red at the Task 1 commit |

`eng02_flush_does_not_read_the_close_flag` did not change.

## Red results (`71-03-red-flush.log`)

- Task 1, on the plan start commit `b1dd6051`:
  - `flush_upload_wait_...` FAILED with "no Busy at the stall limit: the flush wait has no limit".
  - `sync_ends_with_busy_...` FAILED with the same reason.
  - `flush_waits_through_ten_rounds_of_store_progress` ok.
- Task 2, on the Task 1 commit `0270ec78`:
  - `flush_slot_wait_...` FAILED: "no Busy at the stall limit: the flush wait has no limit".
  - `flush_a_lost_lease_ends_the_waiting_flush` FAILED: "the waiting flush did not end at the lost lease".
  - `eng01_a_flush_waits_while_uploads_end_...` FAILED: "no Busy at the stall limit after the last upload end".
  - `close_gives_busy_...` FAILED: "no Busy at the stall limit: the flush wait of close() has no limit".
  - The guards were ok.

## Mutations (`71-03-mutations.log`)

| Mutation | Change in `flush_turn` | Killing tests | Result |
|----------|------------------------|---------------|--------|
| M18 | does not read `core.lost` | `flush_a_lost_lease_ends_the_waiting_flush` | red |
| M19 | gives `Stopped` when `core.closing` is set | `eng02_flush_does_not_read_the_close_flag`, `close_with_held_uploads_waits_while_uploads_end_and_returns_ok` | red |
| M20 | a new `Stall` at each turn | `flush_slot_wait_...`, `flush_upload_wait_...` | red |
| M43 | two plain reads of the count and the clock (no `progress_at`) | `flush_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock` (Busy at 60 s, the false stall) | red |

After each revert, `git diff --quiet -- crates/storage-engine/src/writer.rs` exits 0. No mutation survived.

## Suites (`71-03-suites.log`)

One background job of `71-suites.sh` with a cap of 150 min, on HEAD `5fe28f9e`. The last line is `SUITES runs=5 failed=0`, and the suite check exits 0.

| Suite | Test binaries | Passed | Failed | Ignored |
|-------|---------------|--------|--------|---------|
| `-p storage-engine` | 47 | 580 | 0 | 2 |
| `-p chunk-store` | 15 | 224 | 0 | 3 |
| `-p metadata` | 24 | 324 | 0 | 4 |
| `-p slicefs --lib` | 1 | 854 | 0 | 6 |
| `-p slicefs-cli` | 90 | 1303 | 0 | 15 |

The counts include the doc tests. The ignored tests of `slicefs --lib` are the six red tests of Plan 71-01.

The first job (on `119ede96`) ended with `SUITES runs=5 failed=1`: the first four suites passed, and in `-p slicefs-cli` the test `store_busy_tests::a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest` failed. Cargo then stopped that suite, so the test binaries after `store_busy_tests` did not run in that job. The second job replaces its log.

## Gates

- `scripts/time-inventory.sh --gate`: exit 0 (`unclassified=0`, `fixed-wait=0`, `unmarked=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0 (also at `5fe28f9e`).
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22` (also at `5fe28f9e`).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok` (at `5fe28f9e`). `scripts/time-inventory.sh --gate` also passed at `5fe28f9e`.
- `Cargo.lock` and the `Cargo.toml` files did not change against the phase base.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `0270ec78` | feat(71-03): the flush wait for sealed packs ends with Busy at the stall |
| 2 | `094fd351` | feat(71-03): the slot wait of flush ends at the stall and at a lost lease |
| 2 | `119ede96` | test(71-03): mutation log of M18, M19, M20 and M43 |
| 3 | `5fe28f9e` | test(71-03): the busy destroy rig frees the disk in a tracked clock loop |
| 3 | (this commit) | docs(71-03): suite log and summary |

## Deviations from Plan

**1. [Rule 1 - plan rig] Row 2 uses a put and a flush on each helper thread.**
- The plan says "two helper threads each put one object, so each put seals its pack". In `store_at` a put seals only a pack that is full before the put. With `pack_objects: 1` the first put goes into the open pack, and a flush then goes to row 1.
- So each helper puts one object and then flushes (`Two::seal_a`, `Fronts::seal_a`). The helper flush uploads its pack inline into the held write. The open packs of writer A are then empty. The row-2 test asserts that `slot_waits()` did not change.

**2. Row 1 uses the case-1 rig (`fill_a`), not `pack_objects` above 1.**
- `fill_a` leaves one object in the open pack of writer A, and both slots hold uploads. A flush must seal that pack and finds no slot, which is row 1. The test asserts that `slot_waits()` rose.

**3. Soft gates before the first clock move.**
- A base flush waits with no clock and never slices. A hard gate would fail before the clock reached the limit, which is a wrong red by rule 1. So the stall tests wait up to 5 s of real time for the slice (`soon`), still move the clock, and assert the slice only after the result.

**4. The lost-lease test uses row 1 with the notify rig.**
- On row 2 the test is green at the Task 1 commit, because `flush_turn` already reads `lost` there. On row 1 it was red at the Task 1 commit.

**5. The close-with-progress test has two rounds (118 s), not ten.**
- Front A has two held uploads. Each round ends one of them with `end_one_upload` (#851), so the close waits past one stall limit (60 s) with progress. M19 turns it red.

**6. [Rule 1 - test rig] `store_busy_tests.rs` changed (outside the files of the plan).** See "Tests whose premise was a wait with no limit". Commit `5fe28f9e`.

**7. Branch.** The commits are on `gsd/phase-71-busy-store`, as the owner rules say. That is not an `agent-*` branch, and it is not a protected branch.

ROADMAP, STATE and REQUIREMENTS were not changed. REL-03 needs Plans 71-04 and 71-08 too.

## Tests whose premise was a wait with no limit

One test, in a file outside the two test files of Task 3 (a deviation, see 6 above):

- `crates/slicefs-cli/tests/store_busy_tests.rs`, the rig `busy_shutdown` of the four #846 destroy tests (`a_busy_finalize_at_destroy_makes_no_final_commit`, `a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest`, `a_busy_destroy_syncs_the_write_log_before_the_finalize_waits`, `a_busy_finalize_at_destroy_after_a_failed_log_append_commits_what_is_stored`).
  - The old premise: "a commit after the finalize can wait for the held uploads in real time (a sync), and then the clock does not move". So the rig freed the disk from a thread that polled the slot-wait count in real time.
  - With Q3 that sync waits on the clock and ends with the busy error after `slot_stall` (1 s here) with no progress. In the first suite run the pump of `drive` passed that 1 s before the poll thread freed the disk. `a_busy_finalize_at_destroy_with_no_write_log_commits_the_rest` failed: the final commit gave "object sync failed: ... no pack upload of the store ended for 1 s", `slot_waits=2`, and the head did not move.
  - The fix: the free is a tracked loop of the clock (the #588 rule of `with_slow_disk`). At the first change of the slot-wait count it stops the helpers, ends the hold, and waits until both helpers end, with the clock held. The `EndDisk` guard of `with_slow_disk` wakes the loop when the destroy returns first (the write-log case). Without that guard, two of the tests hung in a first try of the fix.
  - No assert changed. No stall limit changed. No retry was added.
  - The proof is the mechanism: the free now comes with the clock held, so the pump cannot pass the stall before the uploads end. The runs agree. The old rig with the new engine, one test by name: 0 failures in 30 runs. The old rig, the four `destroy` tests in parallel: 1 failure in 25 runs. The new rig, the four tests in parallel: 0 failures in 33 runs. The file was restored after the old-rig runs (`git diff --quiet` exits 0).
  - The test names are the same, so the `test=` lines of `71-d28.txt` stay valid.

### Other rigs checked for the same premise

The pattern: a thread frees a held disk off the clock, the stall limit is short, and a flush, sync, close or commit waits on the clock after the give-up. Only `busy_shutdown` had it.

- `store_busy_tests.rs`:
  - `with_slow_disk` and the disk script of the commit test free in a tracked loop.
  - The other frees run after `drive` ended, when nothing moves the clock.
  - The #847 rig of `a_busy_truncate_in_a_replay_fails_the_replay` frees the disk from a real-time poll at a 1 s stall. Today the replay returns `Err` at the give-up of the truncate, and no wait on the clock comes after it. So it is not a hit now. **Note for Plan 71-07:** when the truncate waits and tries again, this rig must free the disk in a tracked loop, as `busy_shutdown` now does.
- `mount.rs`: the #847 truncate rigs, the busy replay rig (`FREE_AT`) and the REL-02 rig (`rel02_run`) free in tracked loops.
- `slicefs-cli/tests/patient_waits.rs` (`Disk::free` from a script) and `upload_slot_waits.rs`: tracked loops, stall limit 60 s.
- `chunk-store/src/file.rs` and `tests/front_faults.rs`: they free with no pump of the clock.
- `slicefs/src/patient_wait_tests.rs` is a #842 file, so it was not read for a change. Its suite (`-p slicefs --lib`) passed.

## Behaviour of callers until Plans 71-04 and 71-08

The first suite job showed it: an unmount with no write log at a busy store now gives up its final commit at the stall. Before, its sync waited with no limit. The failure text then says "corrupted data: commit: object sync failed: chunk store I/O: no pack upload of the store ended for ... s". Plan 71-04 gives the busy result its own type. Plan 71-08 adds the retry of the commit.

## Test levels

- Integration: the engine tests (`storage-engine/tests/upload_slots.rs`) and the front tests (`chunk-store/tests/upload_slots.rs`).
- Regression: the red logs on the plan start commit and on the Task 1 commit.
- Mount level: the four #846 destroy tests in `store_busy_tests.rs` run the new waits through `shutdown` and its final commit.
- Mutations M18, M19, M20 and M43.
- This plan adds no unit test in a `#[cfg(test)]` module: `flush_turn` is private, and its rules are tested through `flush`.

## Flakes and issues

No flake was seen. The one failure of the first suite job came from this plan (a rig premise that Q3 made false). It was fixed the same day in `5fe28f9e`. No GitHub issue was opened: no test showed loss or damage of acknowledged bytes.

## Rule slip

The suite jobs ran in the background, and I read their log in bounded waits of 170 s. Rule 6 says to wait for the exit notice and not to poll. The reads did not start a cargo process.

## Self-Check: PASSED

- FOUND: 71-03-red-flush.log, 71-03-mutations.log, 71-03-suites.log
- FOUND: commits 0270ec78, 094fd351, 119ede96, 5fe28f9e in HEAD
- `grep -c "fn flush_turn" writer.rs` is 1; the body of `flush_turn` has `progress_at` and no `closing.load`; the text "reads no stall, no hand-back and no clock" is gone; `eng01_a_flush_waits_past_the_stall_limit_for_its_uploads` is gone and `eng02_flush_does_not_read_the_close_flag` stays.

## Known Stubs

None.

## Threat Flags

None. The change bounds waits that had no limit (T-71-05). A busy return drops nothing (T-71-06, checked by `close_gives_busy_at_the_stall_and_leaves_the_front_usable`). No package was added (T-71-SC).
