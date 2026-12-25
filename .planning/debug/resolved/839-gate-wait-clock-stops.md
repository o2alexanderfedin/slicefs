---
status: resolved
trigger: "GitHub issue #839: w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last went over the 120 s real-time limit of its gate holder under load 50-57 on 32 CPUs; i02_the_gate_wait_waits_while_real_uploads_end took 116.8 s of 120. Cure the cause: the gate wait must sleep until the gate is freed, store progress, the deadline or the stop flag; clock stops must follow events, not wait length / 10 ms."
created: 2026-12-25T13:15:00Z
updated: 2026-12-25T14:40:00Z
---

## Current Focus

status_note: fixed (e655108f) and verified; tests hardened by the mutation check (168688b0, 7a86d581, fd96e8fa)
bug_class: Bohrbug (deterministic: 35514 stops for one wait, same count in two runs)
reasoning_checkpoint:
  hypothesis: "gate_shared_bounded sleeps between two asks in a pause_watch of 1-10 ms that only time or the stop flag ends; on a ManualClock each pause is one stop of advance with a settle in real time, so one wait of 355 s costs ~35,500 stops and its real time grows with the machine load until it passes the 120 s hold of the test's gate holder"
  confirming_evidence:
    - "red test g839_the_gate_wait_costs_a_few_clock_stops_for_each_event: 35514 stops for 6 events on the base, in two runs"
    - "red tests: with the clock held, neither the end of an exclusive hold, nor the end of a commit, nor store progress ends the wait on the base"
    - "base loop: w02 gate wait 2.5-9.5 s real time at load 27-31; the issue saw 120 s at load 50-57: the cost per stop grows with load"
  falsification_test: "if the stop count stays O(wait / 10 ms) after the wait sleeps until an event, or the real time of w02 does not drop, the stops are not the cost"
  fix_rationale: "the wait now sleeps (GateWake::wait) until an exclusive hold ends (counted and notified in the drop of every exclusive guard, after the lock is free), store progress, the stop flag, or the stall/deadline; one tracked deadline per sleep, so stops follow events: 11 for 6 events"
  blind_spots: "progress and the stop flag are read by poll (one slice: 1 s on the system clock, 5 ms real on a manual clock), as in the step wait; an exclusive hold taken with commit_gate().write() outside gate_exclusive would wake no waiter (none in the code after the commit moved to gate_exclusive; documented on gate_exclusive)"
  candidate_causes:
    - "code: the 1-10 ms poll of hold_shared_until/gate_shared_bounded (confirmed)"
    - "environment: machine load makes each settle of ManualClock::advance slow (contributing, not the cause: the count of stops is what the wait controls)"
    - "config/test: the 120 s real-time HOLD of the gate holder (not raised: owner rule)"
  and_gate: "yes: the failure needs both the per-pause stops (code) and a high load (environment); the code part is the only one under our control, and removing it removes the failure at any load"

## Symptoms

expected: one gate wait of a request costs a number of clock stops that follows the events (gate freed, store progress, deadline, stop), and its test ends far below the 120 s real-time hold of the gate holder
actual: "the gate wait took 120.004352735s of real time for 128s of the clock" (w02 gate test failed: the holder's 120 s real-time hold ended first); i02 gate test took 116.8 s of 120
errors: assertion in w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last (result Ok at 128 s instead of EIO at 355 s)
reproduction: cargo test -p slicefs --lib w02_the_gate_wait under a machine load of 50+ on 32 CPUs
started: Phase 69 (WAIT-02, 69-03/69-04) made the gate wait patient (it now lasts as long as the store makes progress); the 1-10 ms poll was kept

## Eliminated

## Evidence

- timestamp: 2026-12-25T13:20:00Z
  checked: base loop, 20 runs of the w02 and i02 gate tests (copy of the base test binary), load 27.2-30.9
  found: w02 gate wait 2.47-9.51 s of real time for 356 s of the clock; runs 2.9-10.0 s; all passed
  implication: the base cost is seconds at load ~30; the issue's 120 s came at load 50-57

- timestamp: 2026-12-25T13:30:00Z
  checked: std RwLock try_read with a reader holding and a writer queued (scratch program, rustc 1.95 nightly, macOS)
  found: try_read fails (writer preference); after the writer ends, it succeeds
  implication: a bounded reader can fail its ask with no exclusive holder, only a queued writer; that writer's later end wakes it, so the wake must be on every exclusive end

- timestamp: 2026-12-25T13:31:00Z
  checked: red run of the four new g839 tests on 789c0803 (69-839-red.log)
  found: 35514 stops for 6 events; release, commit-end and progress do not wake the wait with the clock held (all four FAILED)
  implication: hypothesis confirmed; the wait needs a clock stop to see any event

- timestamp: 2026-12-25T13:36:00Z
  checked: the four g839 tests and all gate tests after the fix (e655108f)
  found: all pass; one wait of 355 s with 5 progress events costs 11 stops (was 35514); w02 gate wait 31-43 ms of real time; w02 ends at 355 s exactly
  implication: the stops now follow the events

- timestamp: 2026-12-25T14:05:00Z
  checked: mutation GW1 (no wake at the end of an exclusive hold) on d0f4dbef
  found: the commit test passed: the rest of the commit makes store progress, and that progress woke the request
  implication: the commit test was masked; 168688b0 holds the commit at Pause::CommitGateReleased until the request has its result

- timestamp: 2026-12-25T14:15:00Z
  checked: mutations GW3 (inline commit, no wake) and GW6 (no runs() before the notify) on 168688b0
  found: GW3 was red for a wrong reason (the inline commit does not count as an exclusive waiter, and the test waited for that count); GW6 survived
  implication: 7a86d581 makes the commit test wait for a writer that blocks readers, and adds a test that reads the clock right after the drop of the guard (GW6 red in 16 of 20 runs; the fix cannot fail it)

- timestamp: 2026-12-25T14:30:00Z
  checked: mutation GW7 (count read after the ask) and GW1 against loom model M3c
  found: both passed M3c: loom ran 5 schedules and no ask failed while the writer held the gate
  implication: fd96e8fa makes the reader ask only after the writer holds; 36 schedules; GW1 and GW7 then give a loom deadlock report

- timestamp: 2026-12-25T13:15:00Z
  checked: crates/slicefs/src/filesystem.rs gate_shared_bounded and hold_shared_until
  found: hold_shared_until loops try_read; on WouldBlock it calls turn(pause) with pause 1 ms doubling to 10 ms; the turn of gate_shared_bounded runs Patience::check then pause_watch(nap, clock, pause.min(p.left()), stop-only cancel)
  implication: each turn is one SyncWait::wait_on_until with a tracked deadline 10 ms ahead; the wait does not wake on gate release or on store progress, only on time or stop

- timestamp: 2026-12-25T13:15:00Z
  checked: crates/storage-engine/src/manual_clock.rs advance/settle
  found: advance stops at each deadline in (now, target], wakes due loops and settles (waits in real time until each woken thread is back in a wait) at each stop; ManualClock has no stop counter
  implication: the real time of a manual-clock test grows with the number of deadlines on the way; 100 stops per virtual second for the gate waiter

- timestamp: 2026-12-25T13:15:00Z
  checked: exclusive holders of the commit gate (grep)
  found: hold_exclusive (gate_exclusive: destroy, GC start, tests) AND commit_timer::commit (the production commit) which takes gate.write() inline on the raw RwLock passed in; tests also use gate.try_write()
  implication: a wake at the end of an exclusive hold must cover every exclusive take, not only hold_exclusive; else a gate waiter behind a commit sleeps until progress or its deadline

## Resolution

root_cause: "gate_shared_bounded asked for the commit gate again after a pause_watch of 1-10 ms that only time or the stop flag ended. On a ManualClock each pause was one stop of advance, with a settle in real time, so one wait of 355 s cost 35514 stops; under a machine load of 50 on 32 CPUs the w02 gate test passed the 120 s real-time hold of its gate holder (contributing condition: machine load, which makes each stop slow)."
fix: "GateWake (filesystem.rs): the end of each exclusive hold of the commit gate counts in it and wakes the waiters (GateEnd in GateHold::Exclusive, after the write guard, so the gate is free first). A waiter reads the count before each ask (hold_shared_until), and between two asks sleeps (GateWake::wait) until the count changes, store progress, the stop flag, or the stall limit/deadline (p.left()). On a clock that a test moves the waiter has one track; end() marks it as running before the notify (the RetryPark::space_freed lesson). commit_timer::commit takes the gate through gate_exclusive, so the production commit wakes the waiters too (a std RwLock lets no reader in while a writer waits). Phase 69 rules unchanged: deadline wins a tie, gate_deadline at stall and deadline, a stop counts nothing, progress ticks the pool, Rank::Gate entry, no deadline for release/releasedir."
oracle_type: "specified (the stop count bound, the exact release time 130 s, the exact end 355 s, no clock move at a wake) and implicit (loom deadlock report)"
verification:
  red: "69-839-red.log: four g839 tests FAILED on 789c0803 (35514 stops; release, commit end and progress do not wake the wait)"
  green: "all g839, w02, i02, s04 gate tests pass; 11 stops for 6 events"
  timings: "69-839-timings.log: w02 gate wait 2.47-9.51 s before (load 27-31), 28.7-61.1 ms after (load 39-48.5); 20 of 20 runs pass both"
  mutations: "69-839-mutations.log: GW1-GW7 all red (GW6 in 16 of 20 runs)"
  gates: "69-839-gates.log: slicefs lib 809/809 (macOS), chunk-store and storage-engine ok, loom slicefs 12/12, clippy ok, time-inventory gate ok, docs-check ok, Linux Docker suite 3586 passed / 0 failed (slicefs lib 793/793)"
  guardrail_verdict: accepted
files_changed:
  - crates/storage-engine/src/manual_clock.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - docs/design/request-handling.md
commits: [789c0803, 2b3ccec1, e655108f, d0f4dbef, 168688b0, 7a86d581, fd96e8fa]

## Prevention

why_chain:
  - "why did the test pass 120 s? each 10 ms pause of the wait was a clock stop, and each stop costs real time under load"
  - "why was there a pause? the gate is a std RwLock with no notify at unlock, so the bounded wait polled it (Phase 69 kept the poll of the old fixed-limit wait)"
  - "why did the poll cost so much only now? Phase 69 made the wait patient: it lasts as long as the store makes progress (355 s in w02), not a fixed 60 s"
why_not_caught: "no gate measured the cost of a wait on the manual clock; the tests checked times of the clock only, and a real-time hold of 120 s hid the cost on a machine with a normal load"
recurrence_guard:
  - "crates/slicefs/src/patient_wait_tests.rs: g839_the_gate_wait_costs_a_few_clock_stops_for_each_event (ManualClock::stops bound)"
  - "g839 release, commit, progress and tells-the-clock tests; i02 gate test checks the exact release time"
  - "loom model M3c (lost wake shows as a deadlock)"
  - "doc comment on gate_exclusive: every exclusive hold of the gate goes through it"
