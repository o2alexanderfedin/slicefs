---
status: awaiting_human_verify
trigger: "Suspected data loss at unmount on a busy store: test_destroy runs finalize_locked for each live dirty cell, only prints an error, always retires the cell, then meta.commit() covers the write log (Phase 71 D-28; same shape as #792)."
created: 2026-12-26T00:00:00Z
updated: 2026-12-26T04:45:00Z
---

## Current Focus

status_note: both root causes CONFIRMED red-first (#846 destroy, #847 replay truncate), fixed, mutation-checked; all gates green on head e929583d; awaiting owner verification. Not archived, no knowledge-base entry yet.
bug_class: Bohrbug (deterministic once the store is busy for one put and free for the later commit)
next_action: owner confirms; then move this file to .planning/debug/resolved/, append the knowledge-base entry, push the branch fix/destroy-busy-finalize and open the PR (not done here: no push, no PR by instruction).

reasoning_checkpoint:
  hypothesis: "test_destroy loses acknowledged bytes because a failed finalize_locked (busy put: no upload end for slot_stall) only prints, retires the cell, and the following meta.commit() succeeds (a busy content put keeps no put error) and its commit_head covers the write-log records that hold the bytes."
  confirming_evidence:
    - "red e2e test 1 on 254aba85: '[FUSE] destroy: could not write open file ino=3: errno 5', then committed=true, final_commit_failed=false, next mount: 'read open.bin: errno 5'"
    - "red e2e test 2 on 254aba85: fsync returned Ok, release=Error(5), destroy committed=true, next mount reads 65536 bytes with the old first 4 KiB (patch kept=false)"
    - "code: prepare_manifest and end_padded return the error without self.kept(w); begin_put_sync only fails on a kept put error"
  falsification_test: "with the commit skipped after a failed finalize, the next mount must replay the log and read the full content; if the content is still missing, the loss has another cause (e.g. records not in the journal)"
  fix_rationale: "the write log is the only copy of the bytes once the finalize fails; not committing keeps the records uncovered (same as a crash before the final commit, which replay already handles, and as the #792 fix); syncing the log makes a buffered strategy (flush-on-fsync, periodic) write its RAM records; stopping at the first error avoids N x stall_limit waits"
  blind_spots: "a finalize error that is permanent makes every later mount replay and fail at the same file (same rule as #792/#793); not tested on a real FUSE session (destroy callback) - only via shutdown() as the rig does; the commit-failure path (meta.commit() Err) also skips flush; left as is"
  candidate_causes:
    - "code: test_destroy ignores the finalize error and commits (confirmed)"
    - "code: finalize_locked retires the cell on error, so nothing relogs it (contributing)"
    - "config/environment: slot_wait 10 s fixed in releases / slot_stall 60 s on develop makes the finalize put give up while uploads are slow (trigger, not cause)"
    - "data: a busy put keeps no put error, so the commit does not fail (the missing guard)"
  and_gate: "yes: loss needs (a) a dirty live cell at destroy AND (b) a finalize put that gives up busy AND (c) a later commit that succeeds; the fix removes the code cause that turns (a)+(b) into loss regardless of (c)"

## Symptoms

expected: bytes that a write(2) (and an fsync) acknowledged are in the store after the unmount, or the write log that holds them replays at the next mount.
actual: (suspected) after a busy finalize at destroy the final commit covers the log; the bytes of that cell are lost for good.
errors: "[FUSE] destroy: could not write open file ino=N: errno 5" (stderr only); the mount exits 0 (commit_ok=true).
reproduction: dirty cell live at destroy (open at a signal stop / forced unmount, or a release that failed busy, WR-04); store busy for the finalize put (no upload end for slot_stall), then free for the commit.
started: print-and-go-on shape since v2.2.0 (write log #20); busy put error since v2.3.0 (59231006).

## Eliminated

## Evidence

- timestamp: 2026-12-26T00:00:00Z
  checked: crates/slicefs/src/filesystem.rs test_destroy (6569), finalize_locked (2435), destroy_steps (2443)
  found: each live cell: finalize_locked -> on Err only eprintln; finalize_locked sets g.retired = true and removes the cell even on Err; then reclaim_all_orphans; then meta.commit() -> true on Ok.
  implication: a failed finalize is followed by a commit; the cell is retired so nothing relogs it.

- timestamp: 2026-12-26T00:00:00Z
  checked: crates/metadata/src/store.rs begin_commit_with / finish_inner
  found: begin_commit cuts the write log; finish_inner syncs objects and content, then wal.commit_head(cut, ...) commits the head to the branch "covering the records up to the cut".
  implication: after a successful final commit, the next mount does not replay the records of the failed cell.

- timestamp: 2026-12-26T00:00:00Z
  checked: storage-engine writer.rs slot_turn; chunk-store lib.rs slot_busy
  found: the slot wait of a put gives Busy only after Tuning::slot_stall (= mount.stall_limit) with no upload end; it does not read the stop flag (D-04); the destroy thread has no HandBack scope. A busy put records no put error, so the commit's begin_put_sync / cs.sync() do not fail because of it.
  implication: the finalize can fail busy while the later commit succeeds (uploads end after the stall limit, e.g. a slow S3 upload).

- timestamp: 2026-12-26T00:00:00Z
  checked: filesystem.rs flush_handle doc and flush_cell; handlers.rs handle_fsync
  found: fsync = flush_cell (streamed prefix only into the manifest) + flush_wal. "An overlay needs nothing: its base is in the manifest, and its extents are durable through the write log (#20)". Pending out-of-order bytes also stay only in the log.
  implication: fsync'd overlay extents and fsync'd pending bytes are durable ONLY through the write log; a covering final commit after a failed finalize loses fsync'd data too. The streamed prefix of a streaming file at its last fsync is in the manifest and survives.

- timestamp: 2026-12-26T00:00:00Z
  checked: filesystem.rs finalize (2288) doc (WR-04)
  found: a release whose finalize fails leaves the dirty cell in the map with no write handle: "the next open and last release (or destroy) store it".
  implication: destroy is the documented safety net of a busy release; on a store that is still busy it loses the bytes.

- timestamp: 2026-12-26T00:00:00Z
  checked: git grep of "could not write open file" in tags
  found: present in v2.3.0, v2.6.0, v2.6.1, v2.7.0, v2.8.0, v2.8.1, v2.8.2, v2.9.0, v2.9.1; v2.2.0 has the same shape (finalize_write, print, commit); StoreWaitTimeout (busy put) from v2.3.0.
  implication: all released versions from v2.3.0 to v2.9.1 have the busy path.

- timestamp: 2026-12-26T00:00:00Z
  checked: metadata wal per_op.rs / flush_on_fsync.rs
  found: PerOp writes each record into the journal (no sync); FlushOnFsync/Periodic hold records in RAM until flush_and_sync; test_destroy calls shutdown_wal only after a commit that worked.
  implication: a fix that skips the commit must still flush and sync the log (shutdown_wal), else a buffered strategy loses the records at the process end.

- timestamp: 2026-12-26T02:32:00Z
  checked: red e2e tests (patient_wait_tests.rs) on develop 254aba85; log .planning/debug/destroy-busy-finalize-red.log
  found: test 1 committed=true slot_waits=1 took=9s final_commit_failed=false, next mount 'read open.bin: errno 5'; test 2 release=Error(5) committed=true, next mount 65536 bytes, patch kept=false
  implication: CONFIRMED: written bytes of an open file and fsync'd overlay bytes are lost; the mount reports success.

- timestamp: 2026-12-26T02:35:00Z
  checked: metadata store.rs prepare_manifest / kept / begin_put_sync; filesystem.rs end_padded
  found: prepare_manifest returns w.result()? without kept(); end_padded maps the content error to EIO; begin_put_sync fails only on a kept put error.
  implication: the guard that could stop the commit does not see a busy finalize (direct code reading, matches the red run).

- timestamp: 2026-12-26T02:36:00Z
  checked: storage-engine Tuning at v2.6.0, v2.8.2, v2.9.1; chunk-store lib.rs at v2.3.0
  found: releases use slot_wait = 10 s fixed (a put gives Busy after 10 s of slot wait in all, also with progress); v2.3.0 STORE_WAIT 10 s; develop uses slot_stall = mount.stall_limit with progress.
  implication: in released versions the window is wider (any slot wait > 10 s at destroy).

- timestamp: 2026-12-26T02:40:00Z
  checked: gh issue create
  found: https://github.com/o2alexanderfedin/slicefs/issues/846 (labels bug, priority: high)
  implication: issue opened the same day.

- timestamp: 2026-12-26T02:45:00Z
  checked: the rig of the second red test (busy release, then busy destroy)
  found: first run hung: the flusher took the dirty cell (no handle after the failed release), its step waited on the clock, and shutdown's stop_flusher joined it in real time inside ManualClock::drive.
  implication: rig issue, not product: the tests pause the flusher (test_pause_flusher(true)); the flusher is not the subject.

- timestamp: 2026-12-26T02:50:00Z
  checked: integration test in slicefs-cli store_busy_tests (MemShared held disk)
  found: freeing the disk at a clock time deadlocks on the base (the commit's sync waits for the held uploads in real time, so the clock stops); freeing at the event "slot_wait count moved" (the finalize gave up) gives a clean red on the base (committed=true) and green on the fix.
  implication: the integration test is event-driven, not time-driven.

- timestamp: 2026-12-26T03:00:00Z
  checked: mutations M0-M4 (.planning/debug/destroy-busy-finalize-mutations.log)
  found: M0 revert (5 red), M1 go on to commit (5 red), M2 break then commit (5 red), M3 retire on error (unit + integration red), M4 no log sync (e2e flush-on-fsync red: 'lookup buffered.bin: errno 2'). 20 loops of the 5 new tests: 0 failures.
  implication: every rule of the fix has a test that kills its undo.

- timestamp: 2026-12-26T03:05:00Z
  checked: other places that cover the log after an ignored store error (callers of commit, commit_cut*, begin_commit*/finish_commit*, note_replayed)
  found: commit_cut_begin_with (timer, root commit, file fence): a flush error of an open file fails the commit (Corrupted), RAM-only bytes are relogged; Replayer::finish/Release arms: fixed by #792/#793; Op::Write arm: handle_open(O_RDWR) fails only with ENOENT (open_write with trunc=false does no I/O), so "skipped" is right; Op::Setattr stops the replay on error; tar destroy hook ignores the shutdown result but Started::stop reads final_commit_ok; import/seed have no write log and propagate errors with ?.
  implication: one more candidate: the Op::Truncate arm (next entry).

- timestamp: 2026-12-26T03:25:00Z
  checked: setattr_size_open(g, 0) (filesystem.rs ~5345), reached by handle_open(O_TRUNC) in the Op::Truncate arm of the replay
  found: new_size == 0 runs g.run_step(prepare_manifest(&[])): a put of the empty manifest page; since #830 (v2.9.1) a failed put gives Err. The arm counted any failed open as skipped and returned Ok. A put of an object that is in the store is a hit (no slot wait), so the page must be new.
  implication: CORRECTION of the first survey (which read only open_write): the arm can end busy.

- timestamp: 2026-12-26T03:28:00Z
  checked: red integration test store_busy_tests::a_busy_truncate_in_a_replay_fails_the_replay on the code with only the #846 fix
  found: replay=Ok(ReplayStats { applied: 1, skipped: 1, last: None }) slot_waits=1 size=Ok(1048576) (expected 3000)
  implication: CONFIRMED second site (#847): the truncate is dropped, the write goes on the old bytes, the replay ends Ok, and recover_pending commits and covers the log. Affected: v2.9.1 and develop (before v2.9.1 the failed page put gave ZERO + a kept put error, #830, so the replay commit failed). Issue https://github.com/o2alexanderfedin/slicefs/issues/847 opened the same day.

- timestamp: 2026-12-26T03:32:00Z
  checked: fix of the Truncate arm (oplog.rs) and its tests
  found: a failed O_TRUNC open of an inode that is there returns Err(bad("truncate")); a gone inode (test_getattr Err) stays skipped. Unit (oplog a_truncate_that_does_not_apply_is_an_error, via a read-only fs), integration (store_busy_tests), e2e (mount::tests::a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content: recovery fails "write log record 0 (truncate) did not replay", next start reads the 3000 new bytes).
  implication: green; mutations M6 (skip all errors) and M7 (no gone-inode guard) in the mutation log.

- timestamp: 2026-12-26T03:34:00Z
  checked: advisor review item 3 (one dirty file per test)
  found: the first e2e test now has two open files; busy_destroy uses the real FUSE destroy callback (MountedFs::destroy) and frees the disk at DESTROY_FREE = stall + 4 s; the test asserts took <= stall + 2 steps and reads both files after the next mount.
  implication: "stop at the first error" and "the other files come back by replay" are tested; mutation M5 (finish the other files, then return false) is in the log.

## Resolution

root_cause: "(1, #846) test_destroy (filesystem.rs) prints a finalize_locked error and goes on; finalize_locked retires the cell also on error; the following meta.commit() succeeds (a busy content put keeps no put error) and commit_head covers the write-log records that hold the bytes. Bytes acknowledged by write(2), and fsync'd overlay/out-of-order bytes (durable only through the log), are lost; the mount exits 0.; (2, #847) the Op::Truncate arm of the replay counted a failed handle_open(O_TRUNC) (its put of the empty manifest page meets a busy store) as a skipped record; later writes went on the old bytes, the replay ended Ok and recover_pending's commit covered the log (old size and tail kept)."
fix: "finalize_locked retires the cell only on Ok; test_destroy stops at the first finalize error, prints that no final commit is made and that the next mount replays the write log, syncs the log (meta.flush_wal: also writes out the RAM records of flush-on-fsync/periodic), and returns false (final_commit_ok false -> StopReport.final_commit_failed -> exit code 1). Test hook test_fail_steps also fails the locked destroy rebase step. (#847) the Truncate arm returns Err(bad(\"truncate\")) when the open fails on an inode that is there; a gone inode stays skipped."
oracle_type: specified (exact bytes after the next mount; exact final_commit_failed and exit text)
verification:
  target_test: { result: pass, tests: [e2e_a_busy_finalize_at_destroy_keeps_the_write_log_and_the_next_mount_reads_back, e2e_fsynced_overlay_bytes_survive_a_busy_release_and_a_busy_destroy, e2e_a_busy_destroy_writes_out_a_buffered_write_log, a_failed_finalize_at_destroy_makes_no_commit_and_keeps_the_file_dirty, a_busy_finalize_at_destroy_makes_no_final_commit] }
  mutation_check: { result: pass, mutant_killed: [M0, M1, M2, M3, M4, M5, M6, M7], note: "hand mutations (no Stryker for Rust); log destroy-busy-finalize-mutations.log" }
  no_op_deletion: { result: flagged, deletion_justified_by_rca: true, note: "early return before meta.commit(): the commit is the harm (it covers the log); the RCA requires that no commit follows a failed finalize" }
  adjacent_tests: { result: pass, suites_run: ["cargo test -p slicefs --tests on e929583d (lib 831 ok + 10 integration targets ok)", "cargo test -p slicefs-cli in 12 bounded batches on e929583d (1213 passed, 0 failed, 15 ignored)", "clippy -p slicefs -p slicefs-cli --all-targets -D warnings (ok)", "scripts/storage-inventory.sh --gate (0)", "scripts/time-inventory.sh --gate (0)", "scripts/fault-ledger.sh --strict (LEDGER ok)", "scripts/docs-check.py pages + index (ok)", "SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh (all) on e929583d: exit 0, 3663 passed, 0 failed, 33 ignored, FUSE smokes ok"] }
  stability: "20 loops of the 8 new tests: 0 failures"
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "M0 (#846) and M6 (#847) = revert by file swap (no git stash per owner rule)" }
  guardrail_verdict: accepted
files_changed: [crates/slicefs/src/filesystem.rs, crates/slicefs/src/oplog.rs, crates/slicefs/src/mount.rs (test), crates/slicefs/src/patient_wait_tests.rs, crates/slicefs-cli/tests/store_busy_tests.rs, docs/design/write-log.md, docs/user/config.md, docs/releases/whats-new.md]
