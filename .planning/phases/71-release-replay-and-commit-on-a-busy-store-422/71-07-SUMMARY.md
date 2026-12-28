---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 07
subsystem: slicefs (write-log replay)
tags: [rel-02, sc2, replay, busy-store, retry, mutation]
status: complete

requires:
  - phase: 71-01
    provides: the red replay tests and the REL-02 rig (rel02_run, Rel02Disk)
  - phase: 71-04
    provides: MetaError::Busy; the busy mark of the replay pre-check
  - phase: 71-05
    provides: release_detach (once) and finalize_released (can run again)
provides:
  - "oplog: release() (release_detach once, then retry_busy of finalize_released), failed_text() (the D-11 give-up text), change() (the read of the inode and the handler as one retried attempt), Truncated (one try of the O_TRUNC open)"
  - "handlers::write_retried (pub(crate)): handle_write_retrying with the typed outcome"
  - "every replay arm that can put waits on the blocking retry: Write, Setattr, Setxattr, Removexattr, Symlink, the Truncate open, Release, the release half of Truncate, finish (Flush was on it already)"
  - "finish: after the first failure the other handles are only detached"
  - "mount tests: Rel02Run.pending, rel02_run_with (the hand-back as a parameter), crash_with_open_files, crash_with_a_logged_symlink"
affects: [71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "A replay arm keeps the typed outcome of retry_busy (Retried::GaveUp { why }) so its text names the reason; a result that is not busy keeps the old text"
    - "A rig that frees a held disk waits, with the clock held, until the held uploads end (the REL-02 rig); a free that lets the clock move at once races the real-time upload ends"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-red-replay.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-suites-first-run.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-suites-abort-run.log
  modified:
    - crates/slicefs/src/oplog.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/filesystem.rs (open_logged: the busy mark of a busy read)
    - crates/slicefs/src/mount.rs (tests module only)
    - crates/slicefs-cli/tests/store_busy_tests.rs

key-decisions:
  - "finish: after the first failure the other replay handles are only detached (no finalize): the replay fails anyway and commits nothing, and a store with no progress then costs one stall limit, not one for each handle"
  - "The Symlink arm is on the retry too: its handler stores the target (a chunk and a manifest page) before the entry (#830)"
  - "Arms that make no put (Create, Mkdir, Mknod, Link, Unlink, Rmdir, Rename, the Write open) stay off the retry: only a real slot-wait exit sets the busy mark, so a retry there could never try again"
  - "M10 in the words of the plan is an equivalent mutant at the mount; its killing form is a commit of the same file system after the failed replay"

requirements-completed: [REL-02]

duration: 330min
completed: 2026-12-28

actuals:
  tokens: 24188  # chars/4 of the crate diff against the plan start
  tasks: 3
  commits: 14  # measured from the ledger before the last docs commit
plan_head_before: 96ba896eb425a2089c908f80fce97c352dd04455
plan_head_after: b06182ac00d00777a6af317f3a9bd784eaf173a8
---

# Phase 71 Plan 07: The replay waits on a busy store Summary

**The write-log replay at a mount start now waits on a busy store while the store makes progress. Each arm that can put runs on the blocking `retry_busy`. A release runs `release_detach` once and `finalize_released` on the retry. A give-up keeps the whole log, and its text names the inode and the reason: "the store made no progress for <stall_limit>" or "the replay was stopped; the write log replays at the next mount".**

## What changed

`crates/slicefs/src/oplog.rs`:
- `release(fs, fh)`: `release_detach(fh)` once. For a write handle, `retry_busy(fs, "replay release", || fs.finalize_released(ino, None), |r| r.0.is_err())`. A non-busy error is EIO, as in `handle_release`.
- `failed_text(fs, text, (errno, why))`: one function for the text of a failed step. With no give-up it gives the text of `847e7633` exactly (the #850 tests assert it). With a give-up it adds `; the store made no progress for 7s` (`Stalled`, the stall limit of the file system) or `; the replay was stopped; the write log replays at the next mount` (`Stopped`). `Deadline` and `ShutDown` have their own texts (the replay has no request deadline). The match has no wildcard.
- `Release`, the release half of `Truncate`, and `finish` use `release`.
- `finish`: after the first failure, the other handles are only detached (see the decision below).
- `Write`: the write runs on `handlers::write_retried`, the typed form of `handle_write_retrying` (a busy write applied nothing). The open of the arm did not change: only `ENOENT` is skipped, any other failed open is `bad("write")` at once (R3-W1, `222152d3`).
- `Setattr`, `Setxattr`, `Removexattr`: `change()` runs the read of the inode and the handler as one attempt of `retry_busy`. A busy read (`MetaError::Busy`) sets the busy mark and is tried again. `NotFound` skips. Another read error stops at once with the text of the base. A give-up keeps the 71-04 text ("the store is busy at the read of inode N") and adds the reason.
- `Truncate`: the `O_TRUNC` open runs on `retry_busy`. One try (`Truncated`) is the open, and after a failed open the read of the inode: `NotFound` is `Gone` (skipped, `d6c45ef2`); a busy read sets the busy mark; any other failure is `Failed(errno)`. A busy give-up fails the replay with the D-11 text, which keeps the prefix `write log record <n> (truncate)` and the inode. Any other failure fails at once with `bad("truncate")`, as on the base.
- `Symlink`: on `retry_busy` (see the table).

`crates/slicefs/src/handlers.rs`: `write_retried(fs, what, attempt) -> Retried<WriteResult>` (`pub(crate)`). `handle_write_retrying` wraps it; its public signature did not change.

## Arms of the replay

| Arm | Can it put? | Retried |
|-----|-------------|---------|
| Create | No. `create_logged` makes the inode, the entry and an open cell with `open_write(ino, false)`: no `O_TRUNC`, no store write. | No |
| Mkdir, Mknod | No. Metadata in RAM until the commit. | No |
| Symlink | Yes. `symlink_logged` stores the target with `content::put_all` and `prepare_manifest` before the entry (#830). | Yes (new red test) |
| Link, Unlink, Rmdir, Rename | No. An unlink or a rename over a file reclaims the inode with no store work (71-05). | No |
| Setattr | Yes, a size change (`setattr_size_closed`, `setattr_size_open`: the tail chunk and the manifest page). | Yes, with the read of the inode |
| Setxattr | Yes, a large value (`xattr::spill`). | Yes, with the read of the inode |
| Removexattr | No put. Its read of the inode can be busy (71-04). | Yes, with the read of the inode |
| Write | Yes, the stream steps put chunks during the record. | Yes (`write_retried`) |
| Write, the open of the record | No. `open_logged` with no `O_TRUNC` reads the inode and calls `open_write(ino, false)`: no put. Its read of the inode can be busy. | Yes, since owner decision 3 (`6ba9aab1`); the `ENOENT`-only skip did not change |
| Flush | Yes. | Yes: first `busy_retrying`, since owner decision 2 (`6ba9aab1`) `retry_busy` of `flush_once`, so a give-up names the reason |
| Release, the release half of Truncate, finish | Yes (the finalize). | Yes (`release`) |
| Truncate, the `O_TRUNC` open | Yes (the empty manifest page). | Yes |

A busy result is the busy mark of the thread. Only a real slot-wait exit (`chunk_store::slot_busy`) and the code that maps `MetaError::Busy` to the mark (`manifest_err`, the replay read of the inode) set it. `meta_error_to_errno` does not set it. So a retry on an arm with no put can never try again, and the arms with no put stay as on the base.

## D-12: the stop reaches the replay

`recovery_fs` builds its file system on the store of `io`. `SliceFsFilesystem::stop_flag` gives the stop flag of that store, and its process part is the one of the `App` (`StopFlag::for_store`). The test `rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log` sets the process part of the `App` (`stop_process`), sees it set on the store of `io`, and the replay ends with the stop text and with no clock move. No change was necessary. The lease is renewed during the wait: `replay_keeps_its_lease` passes.

## Decision: finish after the first failure

The advisor review found that `finish` with N open handles on a store with no progress would wait N stall limits before the mount start fails (each `retry_busy` starts a new stall). After the first failure the replay fails anyway and nothing of it is committed. So the other handles are only detached (`release_detach`), with no finalize. Their bytes stay in the log. Test: `rel02_a_replay_with_two_open_files_gives_up_at_one_stall_limit` (two open files, 7 s stall limit: the recovery fails at 7 s and within one pause, the log keeps its 4 records, and a new start reads both files). Mutation X-finish (the whole retry for each handle) makes it red.

## Red results (71-07-red-replay.log)

| Part | HEAD | Test | Red reason |
|------|------|------|------------|
| Task 1 | `96ba896e` (plan start) | the four `rel02_` tests (`--ignored`) | stop and stall: the text has no reason ("did not replay: errno 5"); rounds: the recovery fails at the release after 100 ms; WR-05: fails before the configured stall limit |
| Task 2 | `c4e5c79a` (Task 1) | `a_busy_write_in_a_replay_is_tried_again` (new) | `write log record 1 (write) did not replay: errno 5: Write { ino: 3, offset: 0, len: 4194304 }`: the Write arm, not the release |
| Task 2 | `c4e5c79a` | `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits` | `write log record 0 (truncate) did not replay: errno 5` |
| Task 2 | `c4e5c79a` | `a_busy_setattr_size_in_a_replay_waits` | `write log record 0 (setattr) did not replay: errno 5` |
| Task 2 (Rule 2) | `c4e5c79a` + the Task 2 arms | `a_busy_symlink_in_a_replay_is_tried_again` (new) | `write log record 0 (symlink) did not replay: errno 5` |

In each red test the read-back after a new start was complete: no loss on the base, so no bug issue.

## Tests

- Plan 71-01 tests without ignore: the four `rel02_`, `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits`, `a_busy_setattr_size_in_a_replay_waits`. `grep -c 'red until 71-07' crates/slicefs/src/mount.rs` is 0.
- New: `a_busy_write_in_a_replay_is_tried_again` (4 MiB of noise, free at 59 s), `a_busy_symlink_in_a_replay_is_tried_again`, `rel02_a_replay_with_two_open_files_gives_up_at_one_stall_limit`, `a_failed_replay_marks_nothing_as_replayed` (M10). The stall and stop tests now also assert that the log keeps all its records (`Rel02Run.pending`).
- EVID-03, `a_busy_store_at_the_last_release_of_a_replay_loses_no_data`: rewritten, name kept. It now runs on the REL-02 rig, and the disk is free at the first busy put of the recovery. The release waits, the recovery ends `Ok`, the log is covered (`pending == 0`), and a new start reads `open.bin` in full. Its doc names `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log` for the part "the log stays when the replay gives up".
- The two #847 tests, names kept, in the no-progress form:
  - `store_busy_tests::a_busy_truncate_in_a_replay_fails_the_replay`: stall limit 7 s, no free during the replay (the real-time poll of the old rig is gone), no upload end during it. The error starts with `write log record 0 (truncate) did not replay: errno 5: Truncate { ino: N }` and contains `; the store made no progress for 7s`. It comes at 7 s, within one pause. The disk is free at the end of the scope.
  - `mount::tests::a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content`: on `rel02_run_with` with no hand-back (slot stall 1 s), `RecoverOpts.stall_limit` 7 s, no free during the recovery. The recovery fails with "write log replay failed: write log record 0 (truncate) did not replay: errno 5", "made no progress for 7s" and "the write log stays as it was", at 7 s within one pause. The log keeps 2 records. The next start reads the 3000 new bytes.
- The 71-04 unit test `a_change_whose_inode_read_is_busy_stops_the_replay_and_keeps_the_busy_mark` asserted the old rule (a busy read stops the replay). It is now `a_change_whose_inode_read_is_busy_is_tried_again_and_applies` (three busy reads, then the change applies, for each of the three kinds), on a `ManualClock` file system (`manual_fs`), plus `a_change_whose_inode_read_stays_busy_gives_up_at_the_stall_limit`, `a_stop_ends_the_retry_of_a_busy_change_at_once` and `a_change_whose_inode_read_fails_is_not_tried_again`.
- The #850 tests keep their exact texts: `oplog::tests::a_*_whose_inode_read_fails_is_an_error`, `mount::tests::a_store_read_error_in_a_replayed_*`.
- Added after the advisor review (no test reached a give-up of the Write, Symlink, size-change or Release arm):
  - `store_busy_tests::a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit`: a write (a new file, 4 MiB), a symlink, a size change and a release, each on a store with no progress (slot stall 1 s, stall limit 7 s). Each replay fails at 7.55 s with `write log record <n> (<kind>) did not replay: errno 5: ...` naming the inode and ending `; the store made no progress for 7s`. A write over stored bytes goes to an overlay in RAM and puts only at the release, so the write case uses a new file.
  - `oplog::tests::the_text_of_a_failed_step_names_the_reason_of_a_give_up` (all four `GiveUp` reasons and no give-up).
  - `oplog::tests::a_truncate_whose_inode_read_is_busy_is_tried_again` (two busy reads: the read of the open, then the check of a gone inode).
- Other replay callers: `slicefs-cli --test replay_memory_tests` 1 passed, `--test write_log_replay_tests` 34 passed.
- After the owner decisions: `oplog::tests` 19 passed; the no-progress test of `store_busy_tests` has five cases (write, symlink, setattr, release, flush) and passes.
- Runs: `oplog::tests` 16 passed (17 with the symlink test); `mount::tests` 104 passed, 0 ignored (before the symlink and M10 tests); `store_busy_tests -- --exact a_busy_truncate_in_a_replay_fails_the_replay` 1 passed; the suite job below.

## Mutations (71-07-mutations.log)

| Mutation | Break | Red test |
|----------|-------|----------|
| M8 | the Write arm calls `handle_write` once | `a_busy_write_in_a_replay_is_tried_again` |
| M9 | the Truncate open has one try (the #847 rule of the base) | `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits` |
| M35 | the Write arm skips every failed open | `oplog::tests::a_write_whose_inode_read_fails_is_an_error`, `mount::tests::a_store_read_error_in_a_replayed_write_keeps_the_log_and_a_later_start_reads_the_bytes` |
| M10 | `replay_log` calls `note_replayed` also when `finish` failed | first run: not red (equivalent at the mount, see below); second run: `a_failed_replay_marks_nothing_as_replayed` |
| M11 | `recovery_fs` passes the default stall limit | `rel02_recover_pending_waits_with_the_configured_stall_limit` |
| X-finish | `finish` runs the whole retry for each handle | `rel02_a_replay_with_two_open_files_gives_up_at_one_stall_limit` |
| X-release | the release helper makes one try of the finalize | `rel02_a_replay_waits_on_a_busy_store_through_five_rounds`, `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` |
| X-change | `change()` makes one attempt | `a_busy_setattr_size_in_a_replay_waits`, `oplog::tests::a_change_whose_inode_read_is_busy_is_tried_again_and_applies` |
| X-symlink | the Symlink arm has one try | `a_busy_symlink_in_a_replay_is_tried_again` |
| X-text | the Stalled text does not name the stall | `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log`, `oplog::tests::a_change_whose_inode_read_stays_busy_gives_up_at_the_stall_limit` |
| X-busyread | a busy read before a change sets no busy mark | `oplog::tests::a_change_whose_inode_read_is_busy_is_tried_again_and_applies` |
| X-write-gaveup | a give-up of the Write arm counts the record as applied | `store_busy_tests::a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit` |
| X-trunc-busyread | a busy read of the inode in a truncate try sets no busy mark | `oplog::tests::a_truncate_whose_inode_read_is_busy_is_tried_again` |
| X-flush-typed | the Flush arm goes back to `handle_flush` | `store_busy_tests::a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit` (flush case) |
| X-open-mark | `open_logged` sets no busy mark for a busy read | `oplog::tests::a_write_whose_inode_read_is_busy_is_tried_again` |
| X-open-retry | the open of a Write record has one try | `oplog::tests::a_write_whose_inode_read_is_busy_is_tried_again` |
| M35 (again) | the Write arm skips every failed open, on the arm after decision 3 | the two #850 tests |

After each revert, `git diff --quiet -- <file>` exited 0.

M10 is an equivalent mutant at the mount. `note_replayed` acts only at the next cut of the same file system. `recover_pending` returns the error of a failed replay with no commit and drops the file system, so the mark never reaches a cut. The strongest killing form is a commit of the same file system after the failed replay: `a_failed_replay_marks_nothing_as_replayed` (a busy release at the end of the log, stall limit 2 s; after the free, a commit; the log must keep its 2 records). With M10 the commit covers the log (pending 0). A finding of this test: a commit after a failed replay also puts the half replay in the head, and the next start then fails at the create (EEXIST). The mount never does that commit, so this is no bug, but the test does not read back for that reason.

## Gates and suites

- `scripts/time-inventory.sh --gate`: exit 0 (`unclassified=0`, `fixed-wait=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok`.
- No `model.sh`: no change to `retry.rs`, the gate wake or the park.
- Suite job, first run (`71-07-suites-first-run.log`, HEAD `c63a07ef`): `-p slicefs --lib` 898 passed, 1 failed (`a_failed_replay_marks_nothing_as_replayed`, deviation 10); `store_busy_tests` 26 passed; `SUITES runs=2 failed=1`. A stop: the cause was fixed and committed (`cab473c8`).
- Suite job, second run (HEAD `cab473c8`): `-p slicefs --lib` 899 passed, 0 failed, 0 ignored (248 s); `store_busy_tests` 26 passed; `SUITES runs=2 failed=0`. It went stale with the tests of `17654bb0`.
- Suite job, third run (`71-07-suites.log`, HEAD `f27619e8`, cap 90 min): `-p slicefs --lib` 901 passed, 0 failed, 0 ignored (253 s); `store_busy_tests` 27 passed; `SUITES runs=2 failed=0`. The suite check of rule 6 passes (no crate change after the run).
- Suite job after the owner decisions: the run at `6c33c43d` aborted (`71-07-suites-abort-run.log`, see above). The run at `b06182ac` (`71-07-suites.log`, cap 90 min): `-p slicefs --lib` 902 passed, 0 failed, 0 ignored (235 s); `store_busy_tests` 27 passed; `SUITES runs=2 failed=0`; the suite check passes. The gates ran again at `b06182ac`: time inventory exit 0, storage inventory exit 0, `LEDGER ok`, clippy `result=ok`, `UNSAFE ... result=ok`.
- The gates ran again at `f27619e8`: time inventory exit 0, storage inventory exit 0, `LEDGER ok rows=22 kept=20 retired=2 pending=0`, clippy `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- `Cargo.lock` and the `Cargo.toml` files did not change.

## Release note (for Plan 71-13)

A truncate, a write, a size change, an xattr change, a symbolic link and a release in a write-log replay that meet a busy store now wait while the store makes progress. Since v2.9.2 (#846, #847) they failed the mount start at the first busy result and kept the log. A replay that gives up still keeps the whole log; its error names the inode and the reason ("the store made no progress for <stall limit>", or "the replay was stopped; the write log replays at the next mount"). The `Write` open rule (a failed open of a file that is there fails the mount start) is in the v2.9.2 release note already: no new item.

## Deviations from Plan

**1. [Rule 3 - Blocking] `handlers::write_retried`, a change to `handlers.rs` (not in `files_modified`).**
- `handle_write_retrying` gives back only the last result, so the Write arm could not tell a busy give-up from a plain EIO, or `Stalled` from `Stopped` (D-11).
- `write_retried` returns `Retried<WriteResult>`; `handle_write_retrying` wraps it with the same predicate. The Write arm calls `write_retried`. In `oplog.rs` the name `handle_write_retrying` is only in the comment of the arm, so the plan grep (`>= 1`) matches a comment, not a call.

**2. [Rule 1 - Bug] The EVID-03 (#793) test moved from Task 3 to Task 1, and to the REL-02 rig.**
- With the release on the retry (Task 1), the old test asserted a failure that no longer comes, so the Task 1 commit would have one red test.
- The old form also hit the `ManualClock::drive` limit (60 s of clock) in two of its three runs under the new code, at a load average near 280. The old rig freed the disk and let the clock move at once, while the held uploads ended in real time. The retry then saw busy puts for 60 s of clock. This is the race class of the owner rule (the script moves the clock before an engine effect is visible). The cure: the REL-02 rig waits, with the clock held, until the helpers end. Seen once, fixed the same day; no issue.

**3. [Rule 2 - Missing critical] The Symlink arm is on the retry.**
- The plan table step found that `symlink_logged` stores the target before the entry (#830). A busy symlink failed the replay at the first busy result.
- Red test first: `a_busy_symlink_in_a_replay_is_tried_again`; mutation X-symlink.

**4. [Rule 1 - Bug] The 71-04 unit test of a busy read before a change was rewritten.**
- It asserted that one busy read stops the replay. With the read and the change on one retry, the second read works and the change applies. It is now `a_change_whose_inode_read_is_busy_is_tried_again_and_applies`, on a `ManualClock` file system (no real sleep), with three new unit tests (give-up, stop, read error).

**5. [Rule 2] `finish` detaches the other handles after the first failure** (see the decision above), with a test and mutation X-finish.

**6. [Rule 2] The Truncate arm keys a busy read of the inode on the busy mark.** After a failed open, a `MetaError::Busy` of the read sets the mark (the 71-04 note: the retry keys on the mark, and `meta_error_to_errno` sets none).

**7. Flush keeps `busy_retrying`, as the plan says.** Its give-up keeps the old text, with no reason. All other arms that can put use `failed_text`.

**8. The red runs do not use `--test-threads=1`** (the 71-01 deviation: ids on stdout split the libtest line).

**9. M10 needed a killing form** (see the mutations).

**10. [Rule 1 - Bug in a new test] The first suite run failed one time in `a_failed_replay_marks_nothing_as_replayed`.**
- `ManualClock::drive` hit its 60 s limit after the replay gave up correctly at 2 s. The free of the disk ran on the driven thread with clock sleeps, so the clock moved while the held uploads of the helpers ended in real time (load average near 460). This is the same race class as deviation 2.
- Fix (`cab473c8`): the free runs on a tracked thread that waits, with the clock held, until the helpers end (as `rel02_run` does). Then 15 loop runs of the rig tests passed, M10 is red again on the fixed test (third M10 entry in the log), and the second suite run passed.
- The free thread takes its track after its spawn, with no handshake. The clock can move a few steps in that gap. That is harmless: the replay returned before the spawn, and only the real-time wait for the helpers needs the clock held.

## Owner decisions after the plan (orchestrator, 2026-12-28)

The four questions below went to the orchestrator. Its answers: (1) keep; (2) yes; (3) yes; (4) no answer needed.
- Decision 2 (`6ba9aab1`): the Flush arm runs `retry_busy` of `handlers::flush_once` (the typed form of `busy_retrying`). A give-up now adds the D-11 reason. Red first (`f330f368`): the flush case of `a_busy_record_with_no_progress_fails_the_replay_at_the_stall_limit` gave up at 7.55 s with the text `write log record 2 (flush) did not replay: errno 5: Flush { ino: 1000 }` (no reason). Mutation X-flush-typed (back to `handle_flush`) is red.
- Decision 3 (`6ba9aab1`): one rule, as `manifest_err`: `open_logged` sets the busy mark of the thread when its read of the inode gives `MetaError::Busy`. The open of a `Write` record runs on `retry_busy`; `ENOENT` still skips, any other failure still stops at once with `bad("write")`. Red first (`f330f368`): `oplog::tests::a_write_whose_inode_read_is_busy_is_tried_again` failed with `write log record 0 (write) did not replay: errno 5`. Mutations X-open-mark (no mark in `open_logged`) and X-open-retry (one try of the open) are red. M35 ran again on the changed arm and is red on both #850 tests.
- The red-test commit `f330f368` has two failing tests; the next commit `6ba9aab1` makes them green.
- Suite run at `6c33c43d` (`71-07-suites-abort-run.log`): the slicefs lib process ended with SIGABRT. The only unfinished test with an abort watchdog was `a_busy_write_in_a_replay_is_tried_again` (120 s real time). The test took 1.5 to 3 s alone, but more than 60 s in parallel `mount::` runs at a high machine load: it wrote 4 MiB of noise, tried the write 57 times in 59 s of clock and read 4 MiB back, all in a debug build. Fix (`1aa40f42`): 256 KiB to a new file, stall limit 7 s, free at 6 s (store progress before the stall limit, as before). It now takes 0.6 s alone, and M8 is red on it again (`record 1 (write) did not replay`). This changes the plan text ("4 MiB", "freed 59 s later") for the cause above; the point of the test did not change.
- Effect outside the replay: a FUSE open whose inode read is busy now also leaves the busy mark. Every retry loop clears the mark before its try, and `manifest_err` sets it the same way on other paths. Today no store read gives `Busy` outside the test hook.

## Owner questions (answered above)

1. `finish` only detaches the other replay handles after the first failure (no finalize). The replay fails anyway and the bytes stay in the log. Keep this, or finalize each handle once more (N stall limits on a dead store)?
2. A `Flush` give-up keeps the old text with no reason (the plan keeps `busy_retrying`; D-11 asks for the reason in every give-up). Put `Flush` on the typed retry too?
3. A busy read of the inode is handled in two ways. Before a change and in a truncate try, the replay sets the busy mark and waits. In the open of a `Write` record (and when only the read inside the `O_TRUNC` open is busy, the second read works), `open_logged` maps `MetaError::Busy` to EIO with no mark (`meta_error_to_errno`), so the replay fails at once. Today no store read gives `Busy` outside the test hook (only the slot wait of a put is busy), so no mount sees this. Should `open_logged` set the busy mark for `Busy`, as `manifest_err` does?
4. A commit after a failed replay puts the half replay in the head, and the next start then fails at the create (EEXIST). The mount never makes that commit. No change was made; this is for the record (D-11).

## Flakes and issues

- Two failures seen once, both of test rigs that let the `ManualClock` move while held uploads ended in real time (deviations 2 and 10). Both rigs now free the disk with the clock held. Fixed the same day; no issue.
- A third: the 120 s watchdog of `a_busy_write_in_a_replay_is_tried_again` aborted the suite process at `6c33c43d` (too much work for a parallel debug run, see the owner decisions). Fixed the same day (`1aa40f42`); no issue.
- One process slip: a `cargo test` loop that I thought had ended still ran its last iteration when I started the next `cargo test`, so two cargo processes overlapped for a short time.
- #862 and #864 did not show in this plan's runs.
- No new GitHub issue.
- `patient_wait_tests.rs` was not touched (not the rig, not the tests).
- The `af:plain` check of this summary was by hand. `scripts/docs-check.py` is for the docs pages and printed its usage text for this file, so it checked nothing.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `c4e5c79a` | feat(71-07): a release in replay detaches once and finalizes on the retry (REL-02, D-10 to D-12) |
| 2 | `f8fef606` | feat(71-07): every replay arm that can put waits on the retry (D-10, R3-W1 kept) |
| 3 | `abe8901b` | test(71-07): a failed replay marks nothing as replayed (M10 killing form) |
| 3 | `c63a07ef` | test(71-07): mutations M8, M9, M10, M11, M35 and six guard mutations, all red |
| 3 (fix) | `cab473c8` | test(71-07): the M10 test frees the disk with the clock held |
| 3 | `5d43ac25` | docs(71-07): the suite logs, the third M10 run and the summary |
| 3 (review) | `17654bb0` | test(71-07): give-ups of the write, symlink, size-change and release arms |
| 3 (review) | `f27619e8` | test(71-07): guard mutations X-write-gaveup and X-trunc-busyread, both red |
| 3 | `4fb1b9ae` | docs(71-07): the third suite run and the summary after the review |
| decisions | `f330f368` | test(71-07): red tests of owner decisions 2 and 3 |
| decisions | `6ba9aab1` | feat(71-07): flush give-ups name the reason; a busy read in a write open waits |
| decisions | `6c33c43d` | test(71-07): mutations of owner decisions 2 and 3, all red |
| decisions | `1aa40f42` | test(71-07): the busy write test writes 256 KiB with a 7 s stall limit |
| decisions | `b06182ac` | test(71-07): M8 red on the smaller busy write test; the aborted suite log |
| decisions | (last docs commit) | docs(71-07): the suite run and the summary after the owner decisions |

## Self-Check

## Self-Check: PASSED

- Files: `71-07-red-replay.log`, `71-07-mutations.log`, `71-07-suites.log`, `71-07-suites-first-run.log`: found.
- Commits `c4e5c79a`, `f8fef606`, `abe8901b`, `c63a07ef`, `cab473c8`, `5d43ac25`, `17654bb0`, `f27619e8`: in HEAD.
- Verify commands of the plan: four `rel02_` FAILED lines in the red log; `RESULT M8/M9/M10/M11/M35: red` (5 distinct); the suite check passes; the gates pass.
- Acceptance greps: `red until 71-07` 0; the stop text 1 time in `oplog.rs`; `made no progress for` 1; `handle_write_retrying` 1; `Err(MetaError::NotFound(_))` 2; the `ENOENT` skip line of the `Write` open 1; the names of the two #847 tests and of the EVID-03 test 1 each.
- No home path, temp path or e-mail address in the phase files of this plan.
