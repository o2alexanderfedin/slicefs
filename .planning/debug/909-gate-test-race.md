---
status: awaiting_human_verify
trigger: "GitHub issue #909: store_host::tests::the_gate_of_a_is_not_the_gate_of_b failed once (coverage run, under load) with 'the timed commit of a is at its gate: Timeout' after 92 s"
created: 2026-12-30T22:00:00Z
updated: 2026-12-30T23:10:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

reasoning_checkpoint:
  hypothesis: "The 30 s real-time bound of the wait for the hook spans the pass of the timer up to its gate, and that pass makes real disk syncs: the pre-gate sync of the timed commit uploads the packs of a inline on the timer thread with FileSync::Full (6 disk syncs). The clock waits for that pass (a running loop), so a slow disk makes the hook late; on a loaded host it passed 30 s"
  confirming_evidence:
    - "probe: pre-gate sync 128 ms alone, 391-561 ms with 6 copies at once; hook time = sync start (2-86 ms) + sync time; adv_finished=false at the hook"
    - "E2b: 2 x 17 s of slow disk in write_pack of the timer gives the #909 stderr exactly: 'is at its gate: Timeout', no advance panic, then commit-cut begin/finish and 'committed: gate_wait_ms=0 hold_ms=0 total_ms=0 relog_bytes=0'"
    - "red: with FileSync::Full the timer thread made 6 disk syncs before the hook (both MULTI-02 tests)"
  falsification_test: "a hook that is late while the pre-gate sync is short (refuted in 18 + 18 loaded copies: the hook follows the sync); a timer late to its first wait that the advance does not wait for (refuted by E1)"
  fix_rationale: "FileSync::Skip for the stores of these tests (temporary folders) removes the disk syncs from every pass that a real-time bound of the tests spans; the hook then comes in 4-89 ms on a loaded host. The bound stays 30 s"
  blind_spots: "The failed Linux run is not reproduced on Linux; the log cannot say which part of the pass stalled there. Skip removes syncs, not writes or renames: a sync storm of other processes on the same volume can still hold a rename (#907 macOS finding). The first settle of the advance also waits for other tracked loops (flusher, renew); with Skip their I/O makes no sync either"
  candidate_causes:
    - "code (test): a race of the timer start and the advance (refuted: spawn_loop + first settle, E1)"
    - "config (test): FileSync::Full for stores in temporary folders, so the bounded pass makes disk syncs (confirmed)"
    - "environment: disk sync latency of the Docker VM under host load 45-92 (supported: trivial tests of the same run took 119-161 s)"
  and_gate: "yes: full disk syncs inside the bounded pass AND a slow disk; either alone does not fail the test"
next_action: "owner check of PR"

## Symptoms

expected: the test passes in a few seconds
actual: the hook Pause::CommitGateWait of the timed commit of a did not come within the 30 s recv_timeout; the test failed after 92.489 s; later stderr shows commit-cut begin/finish and 'commit-timer committed: gate_wait_ms=0 hold_ms=0 total_ms=0'
errors: "panicked at crates/slicefs/src/store_host.rs:2054:62: the timed commit of a is at its gate: Timeout"
reproduction: once, scripts/safety/coverage.sh (Docker Linux on a Mac host, cargo-llvm-cov + nextest), host under load; trivial tests in the same run took 119-160 s
started: seen once, 2026-12-30, branch gsd/phase-72-step-fallback at 6fc83891 (on develop c4c6b90c)

## Eliminated

- hypothesis: H1 (issue): the timer thread of a had not put its deadline on the clock when advance started, so advance made no stop
  evidence: StopSignal::spawn_loop returns only after the thread has its track (#489), and advance starts with a settle that waits for a running loop; E1 (the timer 3 s late to its first wait) passes, the hook came at 3165 ms; the commit after the failure needs the clock at the timer deadline, and only the test advance moves the clock
  timestamp: 2026-12-30T22:25:00Z

## Evidence

- timestamp: 2026-12-30T22:28:00Z
  checked: coordinator note (also on the issue)
  found: the failed coverage run was the Linux run in Docker, host load 45-92. On macOS the test passed 17 of 17 runs, one run took 25 s (close to the 30 s limit)
  implication: real time of the test varies with the host by a factor of about 10; check both the timer race and a slow disk

- timestamp: 2026-12-30T22:00:00Z
  checked: the failed log (cov-run1.raw lines 336-366) and the run header
  found: the run was in Docker Linux (/src paths, SLICEFS_TARGET_VOL); in the same run chunk-store::file_tests an_empty_file_has_a_key_and_reads_nothing took 160.9 s and front_parity a_zstd_level_that_zstd_does_not_know_is_refused_at_open 119 s. No panic of the advance thread (no 'ManualClock::advance: after 60s' text) is in the stderr
  implication: the host was extremely loaded (disk/CPU); the advance thread ended without a settle-cap panic

- timestamp: 2026-12-30T22:00:00Z
  checked: commit_timer::commit, CommitTimes
  found: gate_wait, hold and total are measured on the clock of the mount (the ManualClock), not in real time
  implication: 'gate_wait_ms=0' only says that the virtual clock did not move during the gate wait; it is no evidence of when (in real time) the commit ran or that the timer did not fire inside the advance

- timestamp: 2026-12-30T22:00:00Z
  checked: StopSignal::spawn_loop (stop.rs:92), ManualClock::advance/settle (manual_clock.rs:300-345)
  found: spawn_loop waits until the new thread has its track (Running) before it returns (#489); advance starts with settle, which waits while a tracked loop runs its pass outside a clock wait; StopSignal::wait computes deadline = now + interval and calls track.waits(Some(deadline)) before its first slice
  implication: when timed() returns, the timer of a is known to the clock; the first advance waits until it is in its wait with deadline 1 s (clock at 0) <= 1.2 s. H1 cannot happen by this code path

- timestamp: 2026-12-30T22:00:00Z
  checked: the timer loop (commit_timer.rs:267-290) and the stop path
  found: after a stop, StopSignal::wait returns true and the loop returns with no commit; a commit line is printed only after timed_commit in the loop, which runs only when the wait of the clock ended by time
  implication: the 'commit-timer committed' line after the failure means the timer's deadline did pass on the clock, so the timer fired inside the advance (no other advance runs after the failure). This contradicts H1

- timestamp: 2026-12-30T22:00:00Z
  checked: commit_timer::commit order, Writer::flush, flush_turn (storage-engine writer.rs:2506-2750)
  found: the timed commit runs fs.content().sync() (the pre-gate sync) BEFORE fs.pause(Pause::CommitGateWait). The sync waits for pack uploads in flush_turn with a SliceScope slice of the stall limit (slot_stall, 60 s): a settled clock wait. The test app (app_on) uses FileSync::Full (AppBuilder default), so the uploads do real disk syncs
  implication: a slow disk can hold the timer before the hook while the clock counts it as settled; the advance can end at 1.2 s, and the 30 s real-time wait for the hook then covers real disk I/O

- timestamp: 2026-12-30T22:20:00Z
  checked: probe run on unchanged logic (eprintln at the pre-gate sync, in Writer::flush and in Core::upload; adv.is_finished() at the hook)
  found: normal run 2.8 s. The pre-gate sync of the timer uploads two packs INLINE on the slicefs-commit thread (write_pack 63-64 ms each with full syncs, sync 128 ms); at the hook adv_finished=false. The normal stderr also prints 'gate_wait_ms=0 hold_ms=0 total_ms=0'
  implication: the clock waits for the timer while it uploads (a running loop, not a clock wait); the 30 s real-time wait for the hook spans the real disk I/O of two pack uploads with FileSync::Full. gate_wait_ms=0 is the normal value of this test

- timestamp: 2026-12-30T22:25:00Z
  checked: E1 (falsification of H1): the timer thread waits 3 s of real time after its track, before its first wait (local patch, env EXP909_TIMER_DELAY=3)
  found: test passes; the hook came after 3165 ms with adv_finished=false
  implication: advance waits (first settle) for a timer that is late to its first wait; a late timer thread makes the test slower, not wrong. H1 refuted

- timestamp: 2026-12-30T22:30:00Z
  checked: E2a: slow disk, each write_pack of the commit timer waits 35 s (2 uploads = 70 s)
  found: 'hook false after real_ms=30007 adv_finished=false', test panics at the recv; then the advance thread panics at its 60 s settle cap ('loop slicefs-commit has not finished its pass')
  implication: a pre-gate sync of more than 30 s gives the failure message of #909; when the sync passes 60 s the advance panics too (not in the #909 log, so there the sync ended between 30 s and 60 s after the advance start)

- timestamp: 2026-12-30T22:32:00Z
  checked: correction of the 22:00 entry on Writer::flush
  found: the probe shows that the pre-gate sync of this test uploads inline (Writer::flush detaches the open pack and uploads it on the timer thread); it does not wait in flush_turn. The timer is a running loop during the uploads, and the advance waits for it (adv_finished=false at the hook)
  implication: the 22:00 words 'a settled clock wait' are wrong for this test; the 30 s bound spans the uploads because the clock waits for them, not because the advance ended

- timestamp: 2026-12-30T22:40:00Z
  checked: E2b: each write_pack of the commit timer waits 17 s (2 uploads, 34 s)
  found: 'hook false after real_ms=30008 adv_finished=false'; panic 'the timed commit of a is at its gate: Timeout'; no advance panic; then pre-gate sync end 34147 ms, commit-cut begin and finish, 'commit-timer committed: gate_wait_ms=0 hold_ms=0 total_ms=0 relog_bytes=0'; 53.6 s in all
  implication: the stderr of #909 is the stderr of a pre-gate sync that ended between 30 s and 60 s after the advance start. The panic drops the shared gate hold (it is moved into the scope closure), so the commit then gets the gate at once

- timestamp: 2026-12-30T22:50:00Z
  checked: natural-load A/B, 6 copies at once, 3 rounds each, host load 26-66: FileSync::Full (unchanged) vs FileSync::Skip (fix), probes in
  found: Full: pre-gate sync 391-561 ms, advance start to sync start 3-86 ms, hook 454-626 ms, 12-13 s for each copy. Skip: pre-gate sync 2-4 ms, hook 4-89 ms, 0-2 s for each copy; write_pack of the timer 1 ms (Full: 128-194 ms)
  implication: the hook time follows the sync time; with Skip the bounded pass has no disk sync and the window shrinks by about 50 times

- timestamp: 2026-12-30T23:00:00Z
  checked: red/green of the regression asserts (the CommitGateWait / CommitGateReleased hooks send storage::syncs_on_this_thread() of the timer thread; the test asserts 0)
  found: red (FileSync::Full in services): both MULTI-02 tests fail, left 6 right 0. Green: both pass in 0.12 s. Mutant M2 (app_on bypasses services): the_gate_of_a_is_not_the_gate_of_b fails, left 6
  implication: the asserts catch a disk sync in the bounded pass, by count and not by time

- timestamp: 2026-12-30T23:05:00Z
  checked: cargo test -p slicefs --lib store_host; clippy -p slicefs --tests -D warnings; time-inventory --gate; stress
  found: store_host 46 passed in 7.75 s (develop: 51.13 s); clippy clean (only the vendored fuser dead-code warnings); time-inventory --gate exit 0; stress 60 processes (10 rounds x 6 copies) x 3 tests (the two MULTI-02 tests and writes_go_on_while_a_round_runs): 180 of 180 passed, 0.40-0.62 s each
  implication: no regression; the suite no longer follows the disk

- timestamp: 2026-12-30T23:20:00Z
  checked: storm A/B on macOS: the Skip build in a loop beside 6 copies x 3 rounds of the Full build (the #907 method)
  found: Skip hook 7-859 ms, its pre-gate sync 3-648 ms (5-6 runs); Full in the same storm: hook 320-805 ms
  implication: Skip removes the syncs of the test itself (its own disk load), but under a sync storm of other processes on the same macOS volume, the writes and renames of the pre-gate sync still wait (#907 finding); the window is still under 1 s, 35 times under the 30 s bound

- timestamp: 2026-12-30T23:30:00Z
  checked: extra experiment (not kept): the test syncs a on its own thread before the gate hold, so the pre-gate sync of the timer has nothing to upload; same storm
  found: hook 11-212 ms; the pre-gate sync 0 ms in 4 of 6 passes, 42-43 ms (one inline upload) in 2
  implication: the remaining time of the window is mostly before the sync (thread runs, the first settle); the pre-sync does not remove the upload in every run, so no assert can keep it. Not kept: small gain, it changes the scenario of the test

- timestamp: 2026-12-30T23:35:00Z
  checked: scope search: test code of crates/slicefs/src, crates/slicefs/tests, crates/slicefs-cli/tests for commit_interval_secs / gc_interval_secs not zero and spawn_commit_timer(
  found: |
    fixed (Skip + sync-count guard): store_host the_gate_of_a_is_not_the_gate_of_b, commit_of_a_does_not_stop_b (timed(), commit timer 1 s, 30 s bound over the timer pass), writes_go_on_while_a_round_runs (collector 1 s, 30 s bound over writes and commits)
    fixed (Skip, no guard, no bound over a timer pass): store_host gc_app tests (the_timer_runs_rounds_with_two_roots and others: end_on 60 s bound over a stop), growth_of_b (no timer), app() tests (send 30 s bound over ctl requests)
    not exposed: commit_timer.rs timer_commits_changes_and_waits_for_the_gate and the_timer_does_not_commit_after_shutdown (Full, but no real-time bound: the wait ends at the hook or at the end of the advance, the settle cap is the guard); store_host 2581 (interval 3600 s, never fires); mount.rs 3863 (record values only), 4188 (read-only mount, no commit), 7557/7588 (interval 10 s, no advance to it); slicefs-cli collector_tests, collector_wiring_tests, crash_inproc/hosts.rs, crash_inproc/commit_retry.rs (manual_app or file_sync Skip)
    same class, not changed (a real-time bound over store I/O with FileSync::Full, not the shape of #909): mount.rs a_stop_does_not_wait_for_a_thread_tick (10 s bound over s.stop()), mount.rs replay_keeps_its_lease (r4_app, virtual limit only), slicefs-cli mount_clock_tests a_commit_timer_commits_on_the_manual_clock (common::builder, Full; process watchdog), slicefs-cli flusher_tests 833/922/997 (common::builder / new_fs_with, Full; 10 s bounds over a flusher step, a commit, a destroy)
  implication: the three tests with a fixed real-time bound over a timer pass are fixed and guarded; the other exposures are bounds over stop/commit I/O in other files, for a follow-up

- timestamp: 2026-12-30T23:50:00Z
  checked: guard for writes_go_on_while_a_round_runs (its worker sends storage::syncs_on_this_thread() with the files) and the failure paths
  found: red (Full): left 33 right 0. An assert inside the scope while the round is parked hangs at the drop of Started (CollectorThread::stop joins a collector whose guarded worker waits on a clock that nobody moves); so the asserts of commit_of_a_does_not_stop_b and writes_go_on_while_a_round_runs moved after their scopes (after the release and the end of the advance). Red again: the three tests fail in 3-5 s, left 33 / 6 / 6
  implication: the guards fail clean and fast; green: store_host 46 passed in 7.85 s, clippy clean, time-inventory --gate exit 0, stress 60 of 60 processes x 3 tests passed (0.41-0.59 s)

## Resolution

root_cause: "The MULTI-02 tests (the_gate_of_a_is_not_the_gate_of_b, commit_of_a_does_not_stop_b) wait at most 30 s of real time for a hook in the timed commit of a. That window spans the pass of the timer up to the hook, and in that pass the pre-gate sync uploads the packs of a inline with FileSync::Full (6 disk syncs on the timer thread). The clock waits for the pass, so the hook comes when the disk is done. On a loaded host these syncs can take more than 30 s; this fits the log of the Linux Docker coverage run (trivial tests there took 119-161 s), but that run was not reproduced, and the log cannot say which part of the pass stalled (the first settle of the advance would give the same stderr). The race of the issue (a timer with no deadline on the clock) does not happen: spawn_loop and the first settle of advance prevent it. AND-gate: full syncs in the bounded pass and a slow disk"
fix: "The store_host tests build their services through one helper, services(clock), with FileSync::Skip (the rule of #463, #728, #907 for stores in temporary folders): app(), app_on(), growth_of_b, gc_app and writes_go_on_while_a_round_runs use it. The two MULTI-02 hooks send storage::syncs_on_this_thread() of the timer thread, the worker of writes_go_on_while_a_round_runs sends its own count, and the tests assert 0. The 30 s bounds do not change"
oracle_type: derived (a disk-sync count on the timer thread, not elapsed time)
verification:
  red: "FileSync::Full: both MULTI-02 tests fail (6 syncs before the hook), writes_go_on_while_a_round_runs fails (33 syncs)"
  green: "both pass, 0 syncs, 0.12 s; store_host 46 passed in 7.75 s (was 51.13 s)"
  repro_of_symptom: "E2b (local slow-disk patch, not committed) gives the stderr of #909 exactly"
  load_ab: "6 copies x 3 rounds: hook 454-626 ms (Full) vs 4-89 ms (Skip)"
  mutants: "M1 no file_sync(Skip) in services: red in all three guarded tests (6, 6, 33 syncs); M2 app_on without services: red (6 syncs)"
  stress: "180 of 180 passed (60 processes, 6 at once)"
  regression: "clippy -p slicefs --tests -D warnings clean; time-inventory --gate exit 0"
  not_covered: "no Linux run of the fix; Skip removes syncs, not writes or renames: beside a sync storm of other processes (macOS) the hook of the Skip build came in up to 859 ms"
  guardrail_verdict: accepted
files_changed: [crates/slicefs/src/store_host.rs]
same_exposure: "see the 23:35 evidence entry: not changed are mount.rs a_stop_does_not_wait_for_a_thread_tick (10 s over a stop), slicefs-cli mount_clock_tests (watchdog) and flusher_tests 833/922/997 (10 s over a flusher step, a commit, a destroy), all FileSync::Full"
