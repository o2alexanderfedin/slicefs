---
status: awaiting_human_verify
trigger: "intermittent failure of e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back (D70-04-1): 2 of 88 module runs (4 module processes in parallel); EIO at 216 s or no reply in 240 s; after the disk is free (150 s) no upload ends for 60 s and both large slots stay full"
created: 2026-12-26T00:00:00Z
updated: 2026-12-26T02:10:00Z
---

## Current Focus

hypothesis: CONFIRMED. RIG: the SlowBackend makes a pack write slow in virtual time only through its hold; the real write after the hold (SharedDir::write: temp file, flock, rename, mkdir, close) runs on untracked upload threads, so the ManualClock does not wait for it. Under parallel load the real I/O blocks for seconds; the test moves the clock 66 s in ~2.5 s of real time, and the parked write's Patience ends at the 60 s stall limit with EIO (or no reply in 240 s when uploads end too far apart in virtual time).
test: rig unit test rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends (MemShared hold_writes as the slow disk; advance on another thread); mutations M25a-c; loop the module under the same parallel load
expecting: red at base and under each mutation; green with the track; target test 0 failures in >= 88 module runs at 4 in parallel
next_action: owner review of the rig fix commit and of the open product window (queued large job before its upload thread reaches write_shared); then archive this session
bug_class: Heisenbug (real-time I/O latency under load vs a virtual clock)

reasoning_checkpoint:
  hypothesis: "The parked big-chunk write gets EIO / no reply because the rig lets the ManualClock run while the store's pack uploads do real disk I/O after the hold; under load that I/O takes seconds, so 60+ s of virtual time pass with no upload end."
  confirming_evidence:
    - "Flight state in 6 failing runs: after t0+150 the same two large packs are busy, both upload threads alive and not idle, queue empty, failed None; held writes 0, hold false"
    - "Stacks (macOS sample) of every failure: both slicefs-upload threads in SlowPacks::write_shared -> SharedDir::write (rename, Stages::enter, open, mkdir, pwrite, close); none idle beside busy packs"
    - "Real time: 66 s of virtual time from the free event to EIO in ~2.45 s of real time; two processes failed at the same wall time in round 23 (a system-wide I/O stall)"
    - "Injected slow inner write (experiment): the red rig gives the exact failure text (EIO at 216 s, progress 6, slot_wait 20, busy_limit 1) in 7 of 10 runs"
  falsification_test: "If a failing run showed idle upload threads beside busy large packs, or packs that stay busy after the real write returned, the cause would be in the product (lost wake / slot not freed). None of 8 failures showed it."
  fix_rationale: "The rig means a write outside the hold to take no virtual time. A clock track around the inner write makes the ManualClock wait for it (settle), so real disk latency can no longer turn into virtual time. Product timing is unchanged: on a real clock a slow upload is real time for both the upload and the stall limit."
  blind_spots: "A job queued in the engine before its upload thread reaches write_shared is still off the clock (pure wake latency, about 2 s needed to fail; product code only). The window from the release of a held write to its track is covered by the end conditions of the events today."
  candidate_causes:
    - "code (product): slot not freed / lost wake of the slot wait / upload never ends -> refuted by flight state and stacks"
    - "code (rig): helpers hold slots or a hold gate not opened -> refuted (helpers ended, hold false, held 0)"
    - "environment: real disk I/O blocks for seconds under 4-6 parallel test processes -> confirmed (stacks)"
    - "code (rig): the clock is not tied to the real write after the hold -> confirmed (red test, mutations)"
  and_gate: "yes: the failure needs slow real I/O (environment) AND a rig that lets the clock run during it (code). Removing either removes the failure; the code side is the one to cure."

## Symptoms

expected: the parked 64 KiB write (large-object chunks) hands back at 10 s, parks, and completes with Ok after an upload end (>= t0+59 s); a new mount reads it back
actual: run 1: the parked write got EIO at 216 s; the park log says the store stayed busy 206 s (19 tries), each try handed back at 10 s waiting for a free upload slot of a pack. run 2: no reply within 240 s of the virtual clock
errors: "Error(5)"; "the chunk store stayed busy for 206.0 s (19 new tries)"; "the chunk store waited 10 s for a free upload slot of a pack"; "the parked write did not reply in 240s"
reproduction: whole patient_wait_tests module, 4 module processes in parallel; 2 of 88 runs fail; 0 of 48 alone (8 in parallel)
started: seen in plan 70-04 (after eab32ca7 changed the helpers of this test to Helpers::start_waiting); not known if earlier

## Eliminated

- hypothesis: product - a large slot is not freed after its upload ends (accounting)
  evidence: flight state at every failure: the busy large packs match upload threads that are alive and not idle, inside SharedDir::write; in no-reply runs the packs end later (packs [] / idle 2 after the loop)
  timestamp: 2026-12-26T00:40
- hypothesis: product - lost wake of the slot wait (a waiter sleeps while a slot is free)
  evidence: the slot stays taken (count >= 2) for the whole time; the waiter re-reads the slots each TICK (5 ms) of real time anyway
  timestamp: 2026-12-26T00:40
- hypothesis: product - a pack upload never finishes / an upload thread is dead or idle with a queued job
  evidence: queue [] and idle 0 with 2 live threads in all EIO runs; stacks show both threads in real I/O; uploads end later in real time (no-reply runs)
  timestamp: 2026-12-26T00:40
- hypothesis: rig - the helpers (Helpers::start_waiting, eab32ca7) keep slots, or a hold gate is never opened
  evidence: at t0+150 hold false, held writes 0, the helpers ended (the free event returned); the two busy packs are the last puts of the helpers, being uploaded. The helpers' hand-back does not take part: the test was ignored before eab32ca7, so a run before it is not possible and not needed
  timestamp: 2026-12-26T00:40

## Evidence

- timestamp: 2026-12-26T00:12
  checked: base binary at HEAD 4c2cb57a, loop of the patient_wait_tests module, 4 processes in parallel (scratchpad/loop.sh), first 23 rounds
  found: round 23 had TWO failures of the target test at the same wall time (08:12:09-14), in processes p1 and p4. Both: "the parked write got Error(5) at 216s / 215.55s; at the reply: progress 6; busy {slot_wait: 20, busy_limit: 1}; failed false; hold false; held writes: 0 []; clock at 216s; loops: lease-renew waits 218s, slicefs-flusher waits 216.1s, slicefs-retry-0 waits for an event". The 20 hand-backs ran in ~5 s of real time. Also 2 failures of g839_the_end_of_a_commit_wakes_a_gate_wait (D70-04-2, not this item) in rounds 11 and 17.
  implication: after 150 s the hold is off and NO write waits in the hold, yet both large slots stay taken for 66 s of virtual time and ~5 s of real time. So the two large packs in flight are not in the rig hold. Two processes failing at the same wall time points to a real-time trigger (load spike) that opens a window, not to a pure virtual-time bug. Next: thread stacks at the failure (macOS `sample`) to see where the upload threads are, and the flight state.

- timestamp: 2026-12-26T00:20
  checked: instrumented binary (temporary Writer::flight_debug + ChunkStore::flight_debug; the test prints the flight state at each virtual second from t0+140 s and runs /usr/bin/sample on its own pid at the failure). Loop 6 processes in parallel. Failure in round 5 (r5p2.log, stacks/45481-eio.txt).
  found: |
    t0+140..149: progress 5, held 2, packs seq5+seq6 (large, busy), queue [], idle 0, live 2.
    t0+150 (after the free event): progress 7, held 0, packs seq7+seq8 (large, busy; the last puts of the helpers), queue [], idle 0, live 2 threads, not finished, failed None, stop false.
    t0+150..216: no change at all (progress 7, the same two packs). EIO at 216 s.
    Real time: the free event at ~08:20:15.95 (between the hand-backs of t0+142 and t0+153), EIO at 08:20:18.397: 66 s of virtual time passed in ~2.45 s of real time.
    Stacks (sample at 08:20:18.535, 1 s): the two slicefs-upload threads are in Core::upload -> SlowPacks::write_shared (patient_wait_tests.rs:1591, the inner write, after the hold) -> storage::shared_dir::SharedDir::write. One thread: 28 of 29 samples in the `rename` syscall (kernel). The other: in storage::disk::Stages::enter (pthread_cond_wait; SLICEFS_DISK_WRITERS default depth 1, so it waits behind the first).
  implication: the two uploads are NOT lost and NOT in the rig hold: they run on the real disk, and one rename blocks in the kernel for more than ~3.5 s of real time (from the free event to the end of the sample) under the parallel load. The upload threads are not tracked by the ManualClock, so the test moves the virtual clock on while they run: 66 s of virtual time with no store progress pass in 2.45 s of real time, and the Patience of the parked write gives EIO at the stall limit. The product slot wait, the wake and the slot accounting are correct (the packs are busy in real uploads; the threads are alive and not idle).

- timestamp: 2026-12-26T00:40
  checked: the rest of the instrumented loop (19 full rounds x 6 processes = 114 module runs; round 20 stopped by hand) and every stacks/*.txt
  found: |
    Target test failed 6 times (3 EIO at 216 s, 3 "no reply in 240 s"); g839 (D70-04-2) failed 17 times.
    EIO runs (r10p6, r11p4, r5p2): progress fixed from t0+150 to t0+216; the same two large packs busy; idle 0; both threads in SharedDir::write (rename, Stages::enter, open, mkdir, pwrite, close).
    No-reply runs (r12p6, r14p1, r18p2): progress moves slowly in virtual time (e.g. +1 at t0+194, +1 at t0+195; +1 at t0+167, +1 at t0+180); the state read after the loop shows packs [] / idle 2 (the uploads did end, later in real time). The stacks show the threads part of the time idle in Core::serve and part of the time in SharedDir::write.
    In every sample the busy packs match threads that are not idle; no sample shows idle threads beside busy packs.
  implication: one mechanism for both failure texts: real disk I/O of the uploads after the free event is slow in real time under load (not only rename: open, mkdir, pwrite, close too), and the virtual clock runs on while it runs. EIO = no upload ended for 60 s of virtual time; no-reply = uploads end, but too far apart in virtual time for the write to finish in 240 s. Stages is per SharedDir (per store connection), so the second thread waits behind the first upload of the same store.

- timestamp: 2026-12-26T01:20
  checked: red/green of the rig unit test rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends, mutations M25a-c, the e2e experiment with a slow disk from 150 s, and a loop of the fixed binary (40 rounds x 4 processes)
  found: |
    Base behaviour (no track): 3 of 3 red, "the clock moved to 1s while a pack write ran on the disk". Fix: 3 of 3 green; module 38 passed.
    M25a (write drops the track), M25b (write_shared drops the track), M25c (no track): each 3 of 3 red; each undone by exact reverse edit (byte compare).
    E2E experiment (not committed): red rig 7 of 10 with the D70-04-1 text (EIO at 215.55-223 s, progress 6, slot_wait 20, busy_limit 1), 2 ok, 1 hang; final fix 20 of 20 ok.
    Loop of the fixed binary, 4 in parallel: 160 module runs; target test 0 failures; new rig test 0 failures; g839 (D70-04-2) 3 failures ("the commit ran: Err(Timeout)", a 10 s real-time bound).
  implication: the rig fix removes the failure mode; the remaining failures of the module are D70-04-2, a separate item.

- timestamp: 2026-12-26T02:05
  checked: the wording of the earlier entries against the data (review)
  found: the samples cover 1 s after the failure, so "a rename blocks for more than 3.5 s" is an inference; the data shows the write on the disk (rename, open, mkdir, pwrite, close, Stages::enter) from the free event through the sample. The 2 base failures have only "hold false; held 0"; the flight state and samples come from the 6 instrumented failures. The guard test now reads the clock only when describe lists the write as NOT SETTLED (M25d, a track that shows a wait, is red 3/3).
  implication: the conclusions stand; deferred-items D70-04-1 and the code comment use the exact wording. The module is not green: g839 (D70-04-2) failed 19 times in the 280 fixed runs.

## Resolution

root_cause: "Rig: SlowBackend (patient_wait_tests.rs) made a pack write slow in virtual time only through its hold. The real write after the hold (SharedDir::write) ran on upload threads of the store that the ManualClock does not track, so the test moved the clock on while the write ran. Under 4-6 parallel test processes the real I/O (rename, open, mkdir, close) blocked for seconds; the clock moved 66 s in ~2.5 s of real time, and the parked write's Patience gave EIO at the 60 s stall limit (or the uploads ended too far apart for a reply in 240 s). AND-gate: slow real I/O (environment) plus a rig that lets the clock run during it (code)."
fix: "SlowBackend::before_write gives a clock track (PACK_WRITE) after the hold; SlowPacks::write and write_shared keep it until the inner write returned. The ManualClock now waits for each pack write outside the hold, so it takes no virtual time, as the rig means. SlowBackend::on (constructor) for the new rig test. No assert changed; no product code changed."
verification: "Rig unit test red on base behaviour (3/3), green with the fix; mutations M25a-c red 3/3 each (.planning/phases/70-engine-slot-wait-734/D70-04-1-mutations.log); e2e experiment with an injected slow disk: old rig 7/10 with the D70-04-1 text, final fix 20/20 green; fixed module loops: 160 + 48 runs at 4 in parallel + 120 runs at 6 in parallel, target 0 failures (g839 / D70-04-2: 3 + 5 + 16 failures, so the module is not green) (base: 2/120 at 4, 6/114 at 6); full slicefs --lib 819 passed; clippy -p slicefs --all-targets -D warnings exit 0; storage-inventory --gate exit 0; time-inventory --gate exit 0; fault-ledger --strict LEDGER ok rows=22."
guardrail:
  target_test: { result: pass, note: "rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends green; the original e2e 0 failures in 280 module runs" }
  mutation_check: { result: pass, reason_if_skipped: "no Stryker for Rust here; manual mutants at the fix site", mutant_killed: "M25a, M25b, M25c, M25d (each 3/3 red)" }
  no_op_deletion: { result: pass, deletion_justified_by_rca: n/a, note: "the fix adds a clock track; it deletes no behaviour and weakens no assert" }
  adjacent_tests: { result: pass, suites_run: ["slicefs --lib (819 passed)", "patient_wait_tests loops"] }
  revert_and_reconfirm: { result: pass, bug_returned_on_revert: true, fixed_on_reapply: true, note: "before_write with no track: guard red 3/3 and the injected e2e red 7/10; fix: green 3/3 and 20/20" }
  guardrail_verdict: accepted
oracle_type: specified (the rig contract: a pack write outside the hold takes no time of the clock; checked as the clock reading while the write runs)
files_changed: [crates/slicefs/src/patient_wait_tests.rs]
