---
status: awaiting_human_verify
trigger: "PR #850 head 1a4d631a, CI macOS (run 52116119067, job 161149996449): storage-engine --test seal, test a_writer_that_waits_for_slots_waits_while_uploads_end_and_gives_busy_at_the_stall ran > 60 s and the binary died with SIGABRT; 30 other seal tests passed. Pre-existing on develop (Phase 70). Also audit the Phase 70 rigs for the class: the clock moves before an engine-side effect is visible."
created: 2026-12-27
updated: 2026-12-27T23:40:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: "CONFIRMED: a wait reads the progress count and then the clock in two plain reads; a test clock step between them pairs an old count with a later time (a false stall at a deadline turn, or a change seen one turn late)"
next_action: "owner review of fix/seal-slot-wait-flake (pushed, no PR by instruction)"
bug_class: Heisenbug (a race of a waiter with the test clock)

reasoning_checkpoint:
  hypothesis: "a wait reads its progress key and then the clock in two plain reads; a clock step (or an upload end) between them pairs an old key with a later time, which gives a false stall at the deadline turn or a stall that starts one turn late (the CI hang)"
  confirming_evidence:
    - "turn log of a hung experiment run: progress=9 now=82 (count read before the upload end at 81 s, clock read after the move); count 10 seen only at 92 s; deadline 102 s > last step 101 s"
    - "random delays: the CI test 21/30 and 16/30 (2 hangs with the CI signature) before, 0/30 after; two other seal waits 18/30 and 17/30 before, 0/30 after"
    - "a sample of a hung run: test thread in c.join(), the put in slot_turn"
  falsification_test: "the hang or the false Busy with the snapshot in place under the same delays (0/30 at 3 ms and at 20 ms: not seen); a mutation back to two reads that the deterministic tests do not kill (none: all seven mutations red)"
  fix_rationale: "progress_at makes the key and the time one snapshot, so a change before the time is in the key; this removes the pairing at its source in every wait of this shape (slot_turn, Patience check/start, pool::Watch check/start); no timeout or retry changes"
  blind_spots:
    - "CI printed nothing (the watchdog line is captured, abort drops it): the match of the CI failure to this cause is by signature (hang in the slot wait test, no text, SIGABRT at 60 s) and by the reproduction, not by a CI trace"
    - "the slicefs sites have deterministic unit tests only; no higher-level test failed before the fix (the rigs wait for the waiter's turns)"
    - "the Watch::start call sites have no killing test each; the submit order (clock, then counts) was not wrong for the abort case"
  candidate_causes:
    - "code: two plain reads in the waiter (confirmed)"
    - "code (test rig): the script moves the clock before the engine counted an upload end (#851 class; audited: no instance in the Phase 70 rigs outside #852)"
    - "environment: real-time limits under load (#842; g839 and the e2e parked write: real-time limits, not this cause)"
  and_gate: "no: the hang needs only the pairing in the waiter plus a test that stops the clock at a fixed time; load only widens the window"

## Symptoms

expected: the test passes in about 0.07 s
actual: no output; libtest "has been running for over 60 seconds"; the process died with SIGABRT
errors: none printed
reproduction: one CI macOS run
started: Phase 70 (develop)

## Eliminated

- hypothesis: "PR #850 causes it"
  evidence: "git diff of the branch has no change in crates/storage-engine; the same hang with the injection below on develop d147f979"
  timestamp: 2026-12-27

- hypothesis: "a delay only between the count read and the clock read, or only after the condvar wait of the waiter (20 ms, fixed)"
  evidence: "0 of 6 runs each; the hang needs a turn that reads the count before the test adds an upload end and the clock after the test moved; random small delays at the waits give it"
  timestamp: 2026-12-27

## Evidence

- timestamp: 2026-12-27
  checked: the CI log and the test (crates/storage-engine/tests/seal.rs)
  found: |
    The test has a real-time watchdog of 60 s that writes one line with eprintln! and calls std::process::abort. The line is in the output that libtest captures for the test (threads that the test starts inherit the capture), and abort drops it: so nothing is printed. All other seal tests ended in 0.5 s; this one hung.
  implication: SIGABRT = the watchdog of the test, after a hang (not a double panic and not a ManualClock cap, which would panic with a text)

- timestamp: 2026-12-27
  checked: experiment build (not committed) with random delays of 0..EXP_RAND_MS at the waits of the engine (slot_turn between its reads and after its wait, Core::upload before and after the pack write, flush, the loop of store_at); the test 6 at once, 5 rounds
  found: "3 ms: 21 of 30 fail ('the put gave up while uploads of the store ended': a false Busy); 20 ms: 16 of 30 fail (14 false Busy, 2 hangs with the CI signature: 'has been running for over 60 seconds', no text)"
  implication: reproduced

- timestamp: 2026-12-27
  checked: macOS `sample` of a hung run
  found: "the test thread in ScopedJoinHandle::join (c.join()); the waiting put c in Writer::put -> store_at -> slot_turn (its slot wait); a and h parked in LargeGate::write"
  implication: the put did not reach its stall deadline after the last step of the test

- timestamp: 2026-12-27
  checked: a log of each turn of the put and of the clock after each round (experiment build, --nocapture), a hung run
  found: |
    round 9: the test added the upload end 10 at 81 s and moved to 90 s; the advance stopped at the put's deadline 82 s. The turn there read `progress=9 now=82s`: the count before the test added 10, the clock after the move. Since = 82, seen = 9.
    The next turn saw count 10 only at 92 s (since = 92, deadline 102). After the 11 steps of 1 s the clock was at 101 s: "slice waits: [ThreadId(6) until 102s]". c never ended.
  implication: CONFIRMED: two plain reads (count, then clock) pair an old count with a later time

- timestamp: 2026-12-27
  checked: every wait of the products that reads a progress count and a clock (grep of Stall, progress(), Patience)
  found: |
    storage-engine Writer::slot_turn (count, then clock); slicefs request::Patience::check (part and count, then clock; the busy retry in handlers, the step wait in filesystem, the gate wait gate_shared_bounded and the retry park all use it) and Patience::start (count, then clock for the start of the stall). No other site: the request deadline (fuse_callbacks request_scope) only extends at a check.
  implication: three sites, one helper

- timestamp: 2026-12-27
  checked: the fix (storage_engine::progress_at, generic over the key; slot_turn, Patience::check_with/check/start) and the tests
  found: |
    Unit stall::tests::progress_at_gives_the_count_at_the_time_that_it_read; integration seal::a_slot_wait_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock (the clock adds an upload end inside the now() of the turn at the deadline: before the fix Busy(10s) at the deadline); unit request::tests::patience_sees_a_change_between_its_reads_of_the_key_and_the_clock (the count, the part of a step wait, and the start).
    Mutations (log 853-slot-wait-snapshot-mutations.log): SLOT_TURN_two_plain_reads, PATIENCE_two_plain_reads, PATIENCE_part_outside_the_snapshot, PATIENCE_START_two_plain_reads, SNAPSHOT_no_second_look: each red.
    Injection after the fix (the same random delays, with the delay inside progress_at between the first key read and the clock read): the CI test 0 of 30 at 3 ms and 0 of 30 at 20 ms; one_putting_thread_does_not_get_busy_from_its_own_uploads before 18 of 30, after 0 of 30; a_put_does_not_get_busy_from_the_background_uploads_of_other_threads before 17 of 30, after 0 of 30.
    Patience with the same delays in the patient_wait_tests rounds (w0*, w01*, i02*, g839*): 0 of 18 before and after: those rigs wait for the waiter's turns after each bump (seen_rounds, space_rounds), so they hide the race; the deterministic unit test shows it.
  implication: the class of the waiter side is closed at all three sites

- timestamp: 2026-12-27
  checked: the rig side of the class (the test moves the clock before the engine counted an upload end, #851) in the Phase 70 rigs
  found: |
    chunk-store tests/upload_slots.rs: fixed in #852 (end_one_upload waits for Store::progress).
    storage-engine tests/seal.rs: store_progress puts and flushes on the test thread (the upload and its count end before flush returns); the releases are followed by joins and flush, not by clock steps.
    storage-engine tests/upload_slots.rs: release_one is followed by the wait for the put, not by a clock step; rounds_b puts and syncs (synchronous count).
    chunk-store src/file.rs tests: gate.open() then joins, no clock step.
    slicefs patient_wait_tests: end_held_uploads waits until progress moved; Helpers::free joins the helpers (their puts return after their uploads were counted); seen_rounds and space_rounds wait for the turns of the waiter.
    slicefs-cli store_busy_tests (with_slow_disk waits until the helpers ended), upload_slot_waits and patient_waits (they add to Store::progress themselves).
  implication: no other instance of the rig side found

- timestamp: 2026-12-27
  checked: gates on 737f0592 (own CARGO_TARGET_DIR, one cargo process at a time, each < 600 s); the machine had a load average of 50 to 260 from other work in this time
  found: |
    storage-engine lib 162 passed; test targets in batches of 8: batch 1 62 passed (1 ignored), batch 3 to 6: 29 + 75 + 95 + 50 passed; batch 2 ran 47 tests, then hit its 590 s bound inside each_step (load), and pack_list in batch 3 hit its own 300 s watchdog (load). Run again alone: fork 22 passed; pack_list 17 passed (184 s); each_step, each test alone: 11 of 11 passed (3 s to 222 s). doc 3 passed.
    chunk-store 220 passed, 3 ignored; slicefs lib 826 passed; slicefs integration 65, example 1, doc 2; slicefs-cli lib + bins + examples 167; slicefs-cli 85 test targets in 11 batches: all exit 0.
    cargo +1.100.0 clippy --workspace --all-targets -- -D warnings: exit 0; storage-inventory and time-inventory --gate: exit 0; fault-ledger --strict: LEDGER ok.
  implication: the gates pass; the two time-outs were the load of the machine (the same targets pass alone). pack_list (300 s watchdog; CI 48 s) added as a row to #842; each_step only hit the 590 s bound of the batch command, not a test limit

- timestamp: 2026-12-27
  checked: review of the new seal test (v1)
  found: |
    v1 armed the move for the next now() of the waiter and asserted on its slice count. The waiter also takes a turn about each TICK of real time: a turn between the arm and the advance used up the move at 0 s (false failure on fixed code), and a poll turn could make the slice count rise before the put gave its result (false pass under the mutation).
    v2 arms for the deadline time (a read before it does not use it up) and asserts on the result of the put after the holds end (Ok, not Busy). SLOT_TURN_two_plain_reads and SNAPSHOT_no_second_look: red again ("the put gave Err(Busy(10s))"). Loop: 0 of 300 (8 at once).
  implication: the seal test checks the turn at the deadline and nothing else

- timestamp: 2026-12-27
  checked: the step-wait call site (filesystem.rs wait_step: p.check_with(part)); mutation back to p.check(part())
  found: |
    The first step-wait test did not kill the mutation: the move fired in the clock read of SyncWait::wait_on_until (its slice ended by the time), whose own condition (p.changed(part())) reads the token again, so any check saw the move. That read is benign: the wait only ends, and the check reads again.
    v2 fires the move on the first read of the waiter at the limit outside a wait in slices (the clock tracks slice / wait_ends per thread): the read of the check of the turn. Mutation STEP_WAIT_check_part_outside: red ("the step waiter gave Err(5) at 10s"). A draft of v2 hung on fixed code: it asserted at once after advance that the move fired, but the advance settles at the read of the wait and the check reads after it; the panic in the scope then waited for the waiter on the manual clock. Fixed: a bounded wait for the move, and EndWaitOnPanic moves the manual clock on at a panic so a failure ends. Loop: 0 of 200.
  implication: the step-wait call site has its own killing test

- timestamp: 2026-12-27
  checked: slicefs pool::Watch (the no-progress watch of submit, the drain and the retry park; on Abort the daemon aborts)
  found: |
    check_now read p.read() and then clock.now() as two plain reads (same class); the start of the watch of close_and_wait and of the retry park read the counts and then the clock (submit read the clock first). Fixed: check_now and the new Watch::start use progress_at.
    Test pool::tests::watch_sees_a_tick_between_its_reads_of_the_counts_and_the_clock (the clock adds a tick inside now()). Mutations WATCH_CHECK_two_plain_reads ("a tick before the time of the check is progress") and WATCH_START_two_plain_reads ("a tick in the start is not a tick after the start"): red. Loop: 0 of 200.
  implication: a fourth site of the class, closed

- timestamp: 2026-12-27
  checked: each_step (conformance sim.rs / model.rs)
  found: "Each actor is a thread, but only one runs at a time; Host::now() only locks the state and reads it (not a switch point); the clock moves only in pass (a sleep or a Stall fate of the actor that runs). No other actor and no clock move can come between two reads of one actor."
  implication: each_step cannot hit this race; no change

- timestamp: 2026-12-27
  checked: injection after the fix over whole binaries (experiment build of 0788f662: random delays in progress_at between the key read and the clock read, after the slot wait, before and after the pack write of Core::upload; 30 runs, 6 at once)
  found: |
    storage-engine seal (all 32 tests): 0 of 30 at 3 ms, 0 of 30 at 20 ms.
    storage-engine upload_slots: 0 of 30 at 3 ms, 0 of 30 at 20 ms.
    chunk-store upload_slots: 0 of 30 at 3 ms, 0 of 30 at 20 ms.
    slicefs patient_wait_tests (whole module, 41 tests): at 3 ms 4 of 30 runs, then 3 of 18 runs (output kept; 4 test failures, one run had two): 3x g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move "no event: the commit waits for the gate (no new reader gets in)", 1x e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back "no event: a held upload ended ... not settled: [loop a pack write of the slow backend has not finished its pass x2]" then "completed at 60.8s, before the disk was free at 150s". At 20 ms the loop of 30 did not end in its 290 s bound (no result).
    Alone with the same delays: g839 0 of 1104 (no run >= 4 s); the e2e test 0 of 234 (max 5.4 s).
  implication: |
    no failure of the #853 or #851 class. The two failures are rows 2 and 3 of #842 (real-time limits under load): g839 does not move the test clock (it asserts now() == 0); the e2e event waited for two real disk writes of the rig inside their PACK_WRITE track (D70-04-1), outside the injected delays. Recipe and texts posted to #842 (comment 8132705919); the slow part is still open there.

- timestamp: 2026-12-27
  checked: control for the patient_wait_tests failures: the committed slicefs lib test binary of 0788f662, no injected delay, the whole module, 30 runs, 6 at once, load average 130 to 230
  found: "5 of 30 runs fail, each g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move; module runs 47 to 51 s (my #842 comment had said 'about 10 s with no delay', which was not measured; corrected in comment 8133630352)"
  implication: the #842 row 2 recipe is 6 module processes at once under load, no delays needed; not the #853 class (the test does not move the clock); left open in #842 for dispatch

- timestamp: 2026-12-27
  checked: a sweep by shape (not by name) over all crates for a stored since/seen compared with a limit: grep -E '\bsince\s*[:=]|\.since\b|\bseen\s*[:=]|\.seen\b|last_progress|last_change' crates/ --include='*.rs' (no test files), and every Stall::new / observe / check
  found: |
    storage-engine writer.rs slot_turn (fixed) and wait_slot_event (calls slot_turn); slicefs request.rs Patience (fixed; the gate wait at filesystem.rs ~2504 and retry.rs check call it); slicefs pool.rs Watch (fixed); opener.rs Stall: test code only.
    storage-engine collect.rs look (lease and hold watch, HoldWatch): the version comes from the listing and the clock is read after it, the same shape, but a collector pass is a tracked loop (the test clock does not move inside it), and real time has the expire tolerance: not an instance.
    slicefs lease.rs Answer (counts ticks, reads no clock), filesystem.rs lock_namespace (metadata looks, no clock), chunk-store file.rs (slot_events counts, CutMark flag), fuset_watch / mount / unmount / seed / locks / reader / metadata (sets of names or test probes): not of this shape.
  implication: no further site; the class of the waiter side is closed at the sites of this shape

- timestamp: 2026-12-27
  checked: since when each site is in a release (git log -S, git tag --contains)
  found: "Watch::check_now with two reads since 45f7e046 (Phase 45): v2.6.0 to v2.9.2. Patience::check (07629fdf, Phase 69) and the slot_turn reads (18046b8c, Phase 70): in no tag"
  implication: the #853 body says so; with the real clock the Watch window is two reads on one thread (an abort at the limit after a whole limit with no other tick)

- timestamp: 2026-12-27
  checked: gates on 0788f662 (the commits after 737f0592 change slicefs pool.rs, retry.rs, the filesystem tests and the seal test); load average 160 to 240 from other work
  found: |
    storage-engine seal 32 passed; storage-engine lib 162 passed; metadata 323 passed, 4 ignored (not run on 737f0592; it puts through the slot wait); slicefs lib 828 passed (826 + the two new tests); slicefs integration 65 passed; slicefs-cli lib + bins + examples 167 passed; slicefs-cli 85 test targets in 11 batches: all exit 0.
    cargo +1.100.0 clippy --workspace --all-targets -- -D warnings: exit 0; storage-inventory --gate and time-inventory --gate: exit 0; fault-ledger --strict: LEDGER ok.
  implication: the gates pass on the final code

## Resolution

root_cause: "a wait read the progress count (and the step token) and then the clock in two plain reads (storage-engine Writer::slot_turn; slicefs request::Patience::check and ::start; slicefs pool::Watch check_now and its start). A test clock step between the reads paired an old count with a later time: at a deadline turn a false stall (Busy/EIO); else the change was seen one turn late, the stall ended after the last step of the test, and the test hung until its watchdog aborted (the CI failure)."
fix: "storage_engine::progress_at: the key and the clock as one snapshot (key read before and after the clock read, again while it moves, at most 16 looks); used by slot_turn, Patience::check_with/check (the step wait passes its token reader), Patience::start, pool::Watch::check_now and Watch::start. No timeout or retry changed; no rig change needed."
oracle_type: specified (no Busy/Stalled when the key changed before the time of the turn; Stalled at exactly the limit after a change in the start)
verification:
  reproduction_before: "random-delay injection 21/30, 16/30 (2 CI-like hangs) on the CI test; 18/30 and 17/30 on two other seal waits"
  reproduction_after: "0/30 at 3 ms and at 20 ms on the whole seal binary and both upload_slots binaries"
  regression_tests: "7 new tests: stall progress_at; seal a_slot_wait_sees_...; request patience_sees_...; filesystem wait_step_sees_...; pool watch_sees_...; plus the seal test v2 and the step-wait test v2 fixes"
  mutation_check: "SLOT_TURN_two_plain_reads, SNAPSHOT_no_second_look, PATIENCE_two_plain_reads, PATIENCE_part_outside_the_snapshot, PATIENCE_START_two_plain_reads, STEP_WAIT_check_part_outside, WATCH_CHECK_two_plain_reads, WATCH_START_two_plain_reads: all red (log 853-slot-wait-snapshot-mutations.log); not killed: a revert at one Watch::start call site"
  stability: "the new seal test 0/300 (8 at once); the three new slicefs tests 0/200 each"
  gates: "see the two gate entries in Evidence (737f0592 and 0788f662): all pass; clippy +1.100.0 -D warnings exit 0; inventories and fault-ledger ok"
  guardrail_verdict: accepted
files_changed: [crates/storage-engine/src/stall.rs, crates/storage-engine/src/lib.rs, crates/storage-engine/src/writer.rs, crates/storage-engine/tests/seal.rs, crates/slicefs/src/request.rs, crates/slicefs/src/filesystem.rs, crates/slicefs/src/pool.rs, crates/slicefs/src/retry.rs]
