---
status: awaiting_human_verify
trigger: "Investigate and fix the root cause of a 26 s commit stall: all_writers_throttled_while_a_commit_waits_flusher_in_a_step failed once in run.sh coverage (host cargo test on the same machine) with 'the commit is queued for the exclusive gate'; the commit did not reach its exclusive-gate wait for ~26 s, 16 s after the gate was free. Owner: that must be investigated and fixed."
created: 2026-12-16
updated: 2026-12-16
audit_acknowledged:
  milestone: v2.7
  at: 2026-12-17
  status: awaiting_human_verify
---

## Current Focus

hypothesis: CONFIRMED (by elimination, with timing). The commit thread spent the 26 s in its own pre-gate content().sync(): ChunkStore::sync -> Writer::flush seals two packs (4124 B and 18642661 B) and SharedDir::write_pack writes each with a file fsync and a directory fsync. No other thread was inside the content store in the window, so no lock or cross-thread wait was possible. The time was the file-system calls of the commit thread under the machine load (63 coverage tests in the VM + the host test suite). No product dependency on the parked step or on another writer.
test: done (code inventory, failed-run log, host and Docker timing idle / dd load / host flush load, red/green of the test cure with a 12 s slow-sync mutation).
expecting: n/a
next_action: owner reads the verdict; the test cure is committed on feature/53-seed-tag-only (not pushed).
bug_class: Mandelbug (load-dependent; the product path is deterministic, the latency is the environment)

reasoning_checkpoint:
  hypothesis: "The commit did not reach exclusive_wait for 26 s because its pre-gate content sync (2 pack writes, 4 fsyncs) was slow under load; nothing else held it."
  confirming_evidence:
    - "Failed log: one [rebase] line only; the step was released at the panic (~t=309.05), the cut began at t=325.217: 16 s later, not ms."
    - "Thread inventory: the parked step is in the rebase hook outside every ChunkStore call; the writers are in throttle_wait; no other put, no pack in flight."
    - "Instrumented runs (host, Docker idle, dd load, host flush load): turn_ms=0, flock_ms=0, no slot wait, tail_waits=0 in every run; the write_pack sub-steps sum to sync_ms within about 10 ms."
    - "Host flush load: pre-gate sync 1263-1376 ms against 59 ms Docker idle (one run; 148 ms host idle; 39/41/788 ms beside the dd load), all growth in file fsync and dir fsync; the 4124 B pack as slow as the 18.6 MB one."
  falsification_test: "A lock or other-thread wait would show as turn_ms/flock_ms > 0, a slot wait or tail_waits > 0, or a cut within ms of the step release. None showed."
  fix_rationale: "No product change: the product does not wait on the parked step or on unrelated work. The test cause is a real-time bound on a wait whose work contains the commit's fsyncs; those bounds are removed (#471 pattern), the 60 s watchdog stays the hang bound."
  blind_spots: "Which call stalled in the failed run (write, fsync or dir fsync), and whether it was one stall or several, is not measured. The largest reproduced pre-gate sync was 1.38 s, not 26 s."
  candidate_causes:
    - "code: a lock or ordering dependency of the sync on the parked step or a writer's in-flight pack (eliminated)"
    - "environment: file/dir fsync latency of the VM under VM + host flush load (confirmed by elimination + timing)"
    - "code: SharedDir.packs held across write+fsync+dir sync (exists, but no other writer in the window: not a cause here)"
  and_gate: "yes: a test with a real-time bound on a wait that contains fsyncs AND a loaded machine. Either alone gives no failure."

## Symptoms

expected: the commit of timed_commit reaches its exclusive-gate wait while the flusher step is parked (it does in 50/50 idle runs).
actual: in Docker coverage run 1 (63 tests at a time, host cargo test --workspace on the same Mac) the commit did not call exclusive_wait for ~26 s: step parked t=1797406299.054, test gave up 10 s later (go dropped), commit cut began t=1797406325.217, finish 440 ms.
errors: panicked at crates/slicefs-cli/tests/flusher_tests.rs:1113:9: the commit is queued for the exclusive gate
reproduction: not reproduced at 26 s; seen once under load (scratchpad docker-cov.log).
started: seen once, 2026-12-15 (run on 19587516).

## Eliminated

- hypothesis: H1 the pre-gate sync waits on the parked flusher step
  evidence: the parked thread holds no ChunkStore/Writer/SharedDir guard (all are scoped inside store calls; the hook runs after splice and prepare_manifest returned); in the failed run the cut began 16 s after the step was released; in every passing run (and since b071edaa with an unbounded park) the commit queues while the step stays parked.
  timestamp: 2026-12-16
- hypothesis: H1b the sync waits on another writer's in-flight pack (the SUMMARY idea "after the panic the four writers upload packs")
  evidence: Writer::flush waits for other threads' packs only when one is sealed and in flight (documented contract). In the window no other thread put: the writers do overlay writes and Op journal appends (no put, no sync); files stay under the 2 MiB limit (no own step); StopGuard stops the flusher; the log has no second [rebase] line. Instrumented runs: others_in_flight=0, no slot wait, tail_waits=0.
  timestamp: 2026-12-16
- hypothesis: H1c the head lock or the pack mutex/flock of SharedDir is held by another party
  evidence: hold_head is taken only by commits and ctl; turn_ms=0 and flock_ms=0 in every run; one process per store.
  timestamp: 2026-12-16

## Evidence

- timestamp: 2026-12-16
  checked: docker-cov.log stderr of the failed test
  found: one [rebase] line only (ino=5, t=299.054, splice_ms=14.2, rechunked=1719840); [commit-cut] begin t=325.217, finish_ms=440. No other step ran in 299-325.
  implication: no other flusher step put or uploaded packs in the window.
- timestamp: 2026-12-16
  checked: commit_timer::commit (commit_timer.rs:91-130), hold_head users, Pause hook
  found: before exclusive_wait the commit does hold_head (only commits and ctl take it), is_shut_down, content().sync(), pause (no hook in this test), rank::enter.
  implication: the only wait that can last is in content().sync().
- timestamp: 2026-12-16
  checked: ChunkStore::sync -> with_writer (engine slot RwLock read; write only in close) -> Writer::flush; Writer::upload/write_pack; SharedDir::write_pack
  found: flush waits (a) for a slot when 2 packs are in flight (wait_slot), (b) for packs with seq < upto that other threads upload (slot condvar). Uploads run inline in the putting thread with no Writer lock held. SharedDir::write_pack holds the process mutex `packs` across write_all_at + fsync + flock + rename + dir fsync (pack writes of one process are serial).
  implication: the sync waits for another thread only when that thread has a sealed pack in flight.
- timestamp: 2026-12-16
  checked: host run of the in-step test with throwaway timing in SharedDir::write_pack, Writer::flush, commit_timer::commit
  found: the pre-gate sync seals two packs, 4124 B and 18642661 B (the 4 x 4 MiB file contents put since the first commit + the parked step's 1.7 MB), others_in_flight=0, no slot wait, tail_waits=0, turn_ms=0, flock_ms=0; pre-gate sync 148 ms. The step stays parked the whole time.
  implication: the pre-gate work is two pack writes, each with a file fsync and a dir fsync, and no wait on another thread. The data sizes are deterministic, so the failed run had the same two packs.
- timestamp: 2026-12-16
  checked: resolved session s7-write-eio-under-load.md (same Docker/OrbStack environment)
  found: under a dd conv=fsync + sync loop, one 8.4 MB pack sync took 22018 ms and a commit 20 s, with no ranked lock held.
  implication: pack syncs of 20+ s under disk load were measured in this environment before.
- timestamp: 2026-12-16
  checked: thread inventory at the park (run_step/unlocked/step_io, single flusher thread, throttled_write, StopGuard, per_op.rs, wal/journal.rs)
  found: parked flusher thread: in the rebase hook after splice + prepare_manifest returned; holds the gate shared and the cell's step token (cell lock released by `unlocked`); no ChunkStore call open. Four writers: in throttle_wait before the gate. After the panic StopGuard lifts the budget and stops the flusher; writers then write overlays + Op records (journal append = page-cache write, no sync). No own step (files 1.4 MiB < 2 MiB limit).
  implication: the commit thread was the only thread inside ChunkStore/Writer/SharedDir for the whole 26 s.
- timestamp: 2026-12-16
  checked: failed-run log timing against H1
  found: the step was released at the panic (~t=309.05); the cut began 16 s later.
  implication: H1 is refuted by the failed run itself.
- timestamp: 2026-12-16
  checked: Docker (run.sh cli-test), idle and 3 runs beside a 4 x dd conv=fsync + sync sidecar
  found: idle pre-gate sync 59 ms. dd load: 41, 39, 788 ms; in the 788 ms run the 4124 B pack fsync took 466 ms and its dir fsync 173 ms, the 18.6 MB fsync 98 ms. turn/flock/slot/tail waits 0 in every run.
  implication: the pre-gate time grows only in fsync and dir fsync (latency, not bytes).
- timestamp: 2026-12-16
  checked: Docker runs with a host flush load (24 processes: 4 MiB write + F_FULLFSYNC loop, as sync_all on macOS; the failed run had the host test suite beside it)
  found: with that load plus the dd sidecar, run.sh did not finish `docker build -q` in 150 s (twice). With the host load during the test (3 runs): pre-gate sync 1338/1376/1263 ms (Docker idle 59 ms, one run; host idle 148 ms); the write_pack sub-steps sum to sync_ms within about 10 ms; each of the 4 flushes 160-470 ms; the 4124 B pack as slow as the 18.6 MB one; turn/flock/slot/tail waits 0; commit finish 2.1-3.2 s (idle 50 ms).
  implication: all growth is in file fsync and dir fsync, which follow the host flush queue. The largest reproduced pre-gate sync is 1.38 s; for the failed run (26 s) the cause is by elimination, and which call stalled is not measured. The 440 ms finish right after fits a flush queue that had drained.
- timestamp: 2026-12-16
  checked: windows of the named sibling waits (code + markers on host and Docker): all_writers_ok in both throttle tests, the three receives in the_flusher_skips_a_cell_with_a_step_in_flight
  found: each all_writers_ok window starts after the commit returned; its work is flusher splices (CPU, page-cache reads, puts into the open pack in RAM) and Op journal appends (no sync). The open pack cannot fill (32 MiB pack; at most a few steps of ~2 MB). The skips windows have the same work on fresh_fs (open pack ~20 MB < 32 MiB). No pack upload or fsync in any window.
  implication: the named waits do not have the fsync exposure; left as they are.
- timestamp: 2026-12-16
  checked: every real-time bound in flusher_tests.rs whose window contains a commit sync
  found: a_queued_commit_is_seen (5 s queue, 10 s return), shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends (10 s queue - the same assert as the failure - 10 s commit and shutdown returns, 30 s park), a_commit_that_gets_the_gate_after_shutdown_does_no_commit (10 s "parked before its gate wait", 30 s park), a_commit_that_finishes_during_the_destroy_work_ends_before_the_close (10 s cut receive, 30 s park).
  implication: same exposure as the failed wait: cure them the same way (b071edaa).
- timestamp: 2026-12-16
  checked: the window of destroy_rx.recv_timeout(10 s) in a_commit_that_finishes_during_the_destroy_work_ends_before_the_close (shutdown -> test_destroy -> finalize_locked -> destroy_steps -> settle_locked -> rebase_step -> step_io, hook at filesystem.rs:3140; the hook at :4638 is setattr_size_closed, not on this path)
  found: shutdown sets shut_down, stop_flusher returns at once (no flusher in this test), no ctl, the gate is free (the commit is parked after its cut); settle_locked returns at once for an overlay; step_io splices (reads, puts into the open pack that the commit's pre-gate sync emptied, ~2-3 MB < 32 MiB) and puts the manifest node, then the hook fires. No sync and no pack upload before the hook.
  implication: this wait does not have the fsync exposure; it stays at 10 s.
- timestamp: 2026-12-16
  checked: red/green with a throwaway 12 s sleep after content().sync() in commit_timer::commit (a slow sync)
  found: old test file: the 4 tests fail at their real-time waits (lines 735, 793, 857, 918 of HEAD); new test file: these 4 + both throttle tests pass (17.6 s). Mutation reverted.
  implication: the change removes exactly the time dependence on the commit sync.

## Resolution

root_cause: Environment, not product. The commit's pre-gate content().sync() writes two packs (4124 B, 18642661 B), each with a file fsync and a directory fsync, on the commit thread with no other thread in the content store. Under the load of the failed run (63 coverage tests in the VM, the host test suite beside it) the ~26 s were spent in these pack writes of the commit thread (write, file fsync, directory fsync): by elimination, not measured in the failed run. In the reproduced runs only the fsync and directory fsync calls grew (largest pre-gate sync 1.38 s). The test failed because it gave that wait 10 s of real time.
fix: no product change. Test: the remaining real-time bounds in flusher_tests.rs whose window contains a commit sync (4 tests) wait to the end under the 60 s watchdog, and their 30 s parks wait for `go` with no limit (b071edaa pattern, #471).
verification: flusher_tests 28/28 on host; 20/20 loops of the 5 commit tests; red/green with a 12 s slow-sync mutation; time-inventory --gate, storage-inventory --gate, fault-ledger --strict, pinned clippy 1.100.0: all ok.
files_changed: [crates/slicefs-cli/tests/flusher_tests.rs]
oracle_type: derived (the order contract: commit queued while the gate is held; the result checks of each test)
open:
  - the 26 s was not reproduced (largest pre-gate sync 1.38 s); which call stalled in the failed run, and whether it was one stall or several, is not measured.
  - the commit waits of six tests in flusher_tests.rs are now bounded only by the 60 s watchdog of each test (the 2 throttle tests and the 4 of this change).
  - the changed test file ran on the host only (28/28, 20 loops), not in Docker.
  - throttle_setup sets a 30 s throttle-wait limit on the real clock (new_fs_with); a commit longer than 30 s lets the writers pay and fails `throttled_now == 4` in the paused test. Not raised.
  - other files with the same exposure: commit_timer.rs timer_commits_changes_and_waits_for_the_gate (`until`, LIMIT 10 s, queued timer commit on a disk store); ctl_spool_tests.rs:335 (`wait_for` with DEADLINE, request 1 waits for the gate).
  - report only: SharedDir.packs is held across write + fsync + dir fsync (pack writes of one process are serial); the pre-gate sync does 4 serial flushes (file + dir fsync per pack).
