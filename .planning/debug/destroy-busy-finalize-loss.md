---
status: resolved
trigger: "Suspected data loss at unmount on a busy store: test_destroy runs finalize_locked for each live dirty cell, only prints an error, always retires the cell, then meta.commit() covers the write log (Phase 71 D-28; same shape as #792)."
created: 2026-12-26T00:00:00Z
updated: 2026-12-27T04:30:00Z
---

## Current Focus

status_note: resolved (owner instruction, session 3). Code head d5d81d67 (fix #849 + the missing test levels), docs 527ed868; all gates green on d5d81d67 (cargo per crate, clippy, the three inventory/ledger scripts, docs-check, Linux Docker). Not moved to resolved/ and no knowledge-base entry: not asked; the branch is not pushed and has no PR (owner instruction).
session_3: (1) CR-02/WR-03 integration + e2e, WR-01/IN-01 unit + integration, each red on its mutation; (2) the 1160 of session 2 missed the folder target crash_inproc (54 passed, 1 ignored), no test lost; (3) IN-05 = data loss (set-aside log), no damage; fixed (#849), the lease stays when the log stays.
open_items: "(a) closed in session 3b: the reset keep_lease_at_drop(false) of test_destroy and the keep at 'commit after replay failed' of recover_pending now have tests that kill their removal; (b) the fence of #849 is the crash fence: slicefs gc on this machine with the same journal folder ends the kept lease, and another writer takes the branch after expire, then the log is set aside (comment on #849, write-log.md); (c) #848 (no way to mount a branch whose log never replays) and IN-04 (abort paths) stay open; (d) the gate script of session 2 listed tests/*.rs only: a batch script must add folder targets (crash_inproc)."
next_action: owner review; then push fix/destroy-busy-finalize and open the PR (not done: no push, no PR by instruction).
bug_class: Bohrbug (deterministic once the store is busy for one put and free for the later commit)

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

- timestamp: 2026-12-27T01:10:00Z
  checked: slicefs-cli test count (owner task 2): `cargo test -p slicefs-cli --no-run`, then each test binary with `--list --format terse` (and `--ignored`), on 254aba85 (develop), e929583d (first session) and 89b85759 (last session); the old trees in a detached scratch worktree
  found: |
    254aba85: lib 87; 85 test targets, 1139 tests, 15 ignored; lib + targets run = 1211; examples crash_load 79 + gen_assets 1 (test = true); bin slicefs 0
    e929583d: lib 87; 85 targets, 1141 tests (store_busy_tests 11 -> 13), 15 ignored; lib + targets run = 1213 (= the first session: right)
    89b85759: lib 87; 85 targets, 1142 tests (store_busy_tests 14), 15 ignored; lib + targets run = 1214
    No test name of 254aba85 or e929583d is missing at 89b85759.
    The last session recorded 1160 passed + 14 ignored = 1214 - 54 and 15 - 1: exactly the target crash_inproc (55 tests, 1 ignored). Its gate script (scratchpad gates.sh) listed the targets with `ls crates/slicefs-cli/tests/*.rs`; crash_inproc is a folder target (tests/crash_inproc/main.rs), so it was not run. The first session's script added it by hand. Neither session ran the examples (80 tests).
  implication: no test was lost or skipped in the code; one target was not run by the last gate. The gates of this session run crash_inproc and the examples too.

- timestamp: 2026-12-27T01:15:00Z
  checked: the shared CARGO_TARGET_DIR with a second worktree of the same workspace
  found: after the scratch worktree built e929583d, `cargo test` in this worktree failed: `no method named sync_for_replay` (the metadata rlib of e929583d was taken as fresh: same artifact names for the same workspace, and the sources of this worktree were older than that build)
  implication: a build in another worktree can give stale artifacts here. All sources of this worktree were touched before the build; any later build of another worktree needs the same step.

- timestamp: 2026-12-27T02:10:00Z
  checked: CR-02 / WR-03 at the integration and e2e levels (owner task 1)
  found: |
    integration (slicefs-cli store_busy_tests): a_store_read_error_of_the_inode_does_not_drop_a_{truncate,write,change}_in_a_replay. 1500 empty files, then t.bin (inode tree with more than one leaf), commit, a cold load (new node cache, load_from_root reads only the path to the root inode), replay_stream with MemShared::fail_reads on only while record 0 applies (the stream turns it on/off). Asserts the data of the next mount first, then the error text and fired(FailReads) > 0.
    e2e (slicefs mount::tests): a_store_read_error_in_a_replayed_{truncate,write,change}_... A crash leaves the log; the full mount start runs while the backend hook (ReplayHook) fails each pack read of a thread whose replay applies a record of FAULT_TIME (the frozen record clock, oplog::frozen_now); then a later start reads the data. truncate: 2 failed reads (the open and the gone check); write, setattr, setxattr, removexattr: 1.
    Mutations (log, session 3): CR02, WR03a, WR03b, WR03c and PRE_FIX_all_four each red at unit, integration and e2e, on the data (e.g. CR02 e2e: start Ok, next start 65536 old bytes).
  implication: the store read error case has tests at every level.

- timestamp: 2026-12-27T02:20:00Z
  checked: WR-01 and IN-01 at the unit and integration levels
  found: |
    unit metadata sync_for_replay_says_when_the_log_can_give_the_requests_back (NoLog, NoRequests, Failed until the next commit, Ok); unit slicefs after_a_failed_log_append_a_failed_finalize_at_destroy_commits_what_is_stored (handlers log the create of hole; flush_wal fails; test_fail_steps(1); head moves, hole in the final commit) and the_destroy_work_syncs_the_write_log_before_the_first_finalize (a stub log records the put count at each sync: the first sync sees the count before the puts of the finalize); integration a_busy_finalize_at_destroy_after_a_failed_log_append_commits_what_is_stored (KeepsRequests + failed append; a new front on the same disk reads hole.bin from the final commit) and a_busy_destroy_syncs_the_write_log_before_the_finalize_waits (a stub log records the slot-wait count at each sync: [1, 2], the first is before the slot wait).
    Mutations: WR01_failed_log_ignored red at metadata unit, slicefs unit, integration, e2e; IN01_no_early_log_sync red at slicefs unit, integration, e2e.
  implication: WR-01 and IN-01 have tests at every level.

- timestamp: 2026-12-27T02:40:00Z
  checked: IN-05 (owner task 3): BranchLog::open_with (branch_log.rs 300-370), Writer::take_branch (writer.rs 1100-1165), every writer of Space::Branch, note_replayed, the cover in the head (`covered` = Lsn(0) unless the cover is of this journal id)
  found: |
    Every move of a head comes from a writer that took the branch, and the take sets Branch.last to the new writer (create, take; close and end_dead only clear the lease). The open replays a journal only when Branch.last is in its writer list; else a journal with records is set aside (`<key>.aside-N`, a line on stderr) and a new journal starts. So no replay on a moved head: no damage.
    But the records of a set-aside journal are not on the branch, and no command puts them back (read_aside has no CLI caller): loss. Red e2e test on the code without the fix: after a failed final commit (log kept), a mount of b with another local dir waited 0 s (lease given back by ChunkStore::drop -> Writer::close), committed b.bin; the next mount here printed "the write log of branch b was set aside at .../local/b.aside-1"; a.bin not on the branch. (red log, session 3)
    Same path: a mount start whose replay fails (the log stays, #792) also gave the lease back.
    Released: v2.6.0 to v2.9.1 (failed final commit or failed replay + ChunkStore drop gives the lease back). Issue https://github.com/o2alexanderfedin/slicefs/issues/849 opened the same day.
  implication: fix = keep the lease when the write log stays for the next mount (as after a crash). The same machine and journal folder takes the branch at once (dead proof: same kernel, free lock file); another journal folder waits for expire or needs --force-takeover.

- timestamp: 2026-12-27T03:00:00Z
  checked: the IN-05 fix and its tests
  found: |
    ChunkStore::keep_lease_at_drop (a field; Drop skips Writer::close as for a lost lease); test_destroy resets it, sets it on the two log-kept paths (failed finalize with a usable log; failed final commit with a usable log); recover_pending sets it when the replay or the commit after it fails. Texts: filesystem::LEASE_STAYS in the failure text, the StopReport default text and the start errors. Docs: write-log.md, config.md, install.md, machine-id.md, whats-new.md.
    Tests: unit chunk-store a_front_that_keeps_its_lease_does_not_give_it_back_at_the_drop; unit slicefs a_destroy_that_leaves_the_write_log_keeps_the_lease_of_the_branch (clean, failed finalize, failed commit, hole in the log: lease only for the two log-kept ends); integration temp_branch_tests a_failed_final_commit_with_a_write_log_keeps_the_lease_and_the_next_mount_replays; e2e after_an_unmount_that_left_a_write_log_a_writer_with_another_journal_waits_for_the_lease (waited 60 s = expire), ..._the_next_mount_here_takes_the_branch_at_once_and_replays (0 s, a.bin back), a_failed_start_renews_nothing (lease kept), patient_wait busy finalize (lease kept).
  implication: see the mutation log (IN05a/b/c).

- timestamp: 2026-12-27T05:30:00Z
  checked: session 3b (coordinator): the two changes of #849 with no killing test
  found: |
    (1) the reset keep_lease_at_drop(false) at the start of test_destroy: reachable, and right. shutdown() is public and not idempotent (it runs test_destroy each time); a program that embeds SliceFS can call it again (store_busy_tests does). The reset matters when the first call kept the lease and the second call leaves no usable log and no commit (finalize fails, the log has a hole, the final commit fails): then no close runs, and the drop must give the lease back. A clean second call closes the content store, which gives the lease back anyway. Tests: unit a_second_destroy_that_leaves_no_usable_log_gives_the_lease_back, integration a_second_shutdown_that_leaves_no_usable_log_gives_the_lease_back (lease records of the MemShared store: 1 while open, 0 after the drop). No e2e level: a mount calls shutdown once.
    (2) the keep at "commit after replay failed" in recover_pending: reachable, and right. A metadata-only record (setxattr of the root) puts no content in the replay, so the first pack write is the commit's object sync on the same thread; the hook fails it, the head does not move, and the log stays uncovered. Tests: unit a_failed_commit_after_a_replay_keeps_the_lease_at_the_drop_of_the_front, e2e a_start_whose_commit_after_the_replay_fails_keeps_the_lease_and_a_later_start_replays (the next start takes the branch at once and sees user.ok), integration a_start_whose_commit_after_the_replay_fails_keeps_the_lease (a folder backend whose next pack write on the armed thread fails).
    Mutations RESET_keep_not_reset and COMMIT_KEEP_removed: each red on the lease assert at every level it touches (mutation log, session 3b).
  implication: no change was removed; both have tests now. Production code unchanged in session 3b (tests only).

## Resolution

root_cause: "(1, #846) test_destroy (filesystem.rs) prints a finalize_locked error and goes on; finalize_locked retires the cell also on error; the following meta.commit() succeeds (a busy content put keeps no put error) and commit_head covers the write-log records that hold the bytes. Bytes acknowledged by write(2), and fsync'd overlay/out-of-order bytes (durable only through the log), are lost; the mount exits 0.; (2, #847) the Op::Truncate arm of the replay counted a failed handle_open(O_TRUNC) (its put of the empty manifest page meets a busy store) as a skipped record; later writes went on the old bytes, the replay ended Ok and recover_pending's commit covered the log (old size and tail kept); also any inode read error counted as a gone inode (CR-02, WR-03).; (3, #849) an unmount that left the write log for the next mount (no final commit) and a start whose replay failed gave the branch lease back (ChunkStore::drop -> Writer::close); a mount with another journal folder could take the branch at once and commit, and the next mount here set the log aside (Branch.last not in its journal): its changes were not on the branch."
fix: "finalize_locked retires the cell only on Ok; test_destroy syncs the log before the first finalize, stops at the first finalize error, and with a log that keeps the requests makes no commit (log synced, exit 1); with no-wal or a log with a hole it commits all that is stored and names the lost inodes (exit 1). (#847) the replay arms skip only a NotFound inode (open_logged maps other read errors to EIO); a truncate, write, setattr or xattr change that does not apply stops the replay. (#849) ChunkStore::keep_lease_at_drop: test_destroy keeps the lease on its two log-kept paths and recover_pending when the replay or the commit after it fails; the texts (filesystem::LEASE_STAYS) and the docs say so."
oracle_type: specified (exact bytes after the next mount; exact final_commit_failed and exit text; lease record present or absent; virtual wait time of another writer >= expire)
verification:
  target_test: { result: pass, tests: [e2e_a_busy_finalize_at_destroy_keeps_the_write_log_and_the_next_mount_reads_back, e2e_fsynced_overlay_bytes_survive_a_busy_release_and_a_busy_destroy, e2e_a_busy_destroy_writes_out_a_buffered_write_log, a_failed_finalize_at_destroy_makes_no_commit_and_keeps_the_file_dirty, a_busy_finalize_at_destroy_makes_no_final_commit, "session 3: a_store_read_error_* (3 integration, 3 e2e), WR-01/IN-01 unit x3 + integration x2, #849 unit x3 + integration x2 + e2e x4"] }
  mutation_check: { result: pass, mutant_killed: [M0, M1, M2, M3, M4, M5, M6, M7, CR01, CR02, WR01, WR02a, WR02b, WR03a, WR03b, WR03c, PRE_FIX_all_four, IN01, IN05a, IN05b, IN05c, RESET_keep_not_reset, COMMIT_KEEP_removed], note: "hand mutations (no Stryker for Rust); log destroy-busy-finalize-mutations.log; each at unit, integration and e2e" }
  no_op_deletion: { result: flagged, deletion_justified_by_rca: true, note: "early return before meta.commit(): the commit is the harm (it covers the log); the drop without Writer::close for #849 is the crash path the engine already has (lost lease)" }
  adjacent_tests: { result: pass, suites_run: ["session 3 on d5d81d67, one cargo process at a time, each < 600 s: chunk-store 219 passed 0 failed 3 ignored (15 results); metadata 324 passed 0 failed 4 ignored (24); slicefs lib alone 847 passed 0 failed; slicefs integration 65 passed (10 targets), example 1, doc 2; slicefs-cli lib + bins + examples 167 passed (lib 87, bin 0, crash_load 79, gen_assets 1), doc 0; slicefs-cli 85 test targets incl. crash_inproc in 11 batches: 1134 passed, 0 failed, 15 ignored (lib + targets = 1221)", "clippy -p chunk-store -p metadata -p slicefs -p slicefs-cli --all-targets -- -D warnings: exit 0", "scripts/storage-inventory.sh --gate: exit 0 (unclassified=0, store-path=0)", "scripts/time-inventory.sh --gate: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0)", "scripts/fault-ledger.sh --strict: LEDGER ok rows=22 kept=20 retired=2 pending=0", "scripts/docs-check.py pages (5 pages), index, inbound: ok", "SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh (all) on d5d81d67: exit 0, 3689 passed, 0 failed, 33 ignored (3671 on 835dc650 + the 18 new tests), FUSE smokes, fixtures and the quick-start check ok"] }
  stability: "session 1: 20 loops of the 8 first new tests, 0 failures; session 3: 20 loops of the 20 new tests (slicefs 11, store_busy_tests 5, temp_branch_tests 2, metadata 1, chunk-store 1), one binary at a time, alone on the host: 0 failures"
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "M0 (#846), M6 and PRE_FIX_all_four (#847), IN05a (#849) = revert by file swap (no git stash per owner rule)" }
  guardrail_verdict: accepted
files_changed: [crates/chunk-store/src/engine.rs, crates/metadata/src/store.rs, crates/metadata/src/wal/journal.rs, crates/metadata/src/wal/mod.rs, crates/metadata/src/wal/no_wal.rs, crates/metadata/src/wal/per_op.rs, crates/slicefs/src/filesystem.rs, crates/slicefs/src/oplog.rs, crates/slicefs/src/mount.rs, crates/slicefs/src/patient_wait_tests.rs, crates/slicefs-cli/tests/store_busy_tests.rs, crates/slicefs-cli/tests/temp_branch_tests.rs, docs/design/write-log.md, docs/user/config.md, docs/user/install.md, docs/user/machine-id.md, docs/releases/whats-new.md]
