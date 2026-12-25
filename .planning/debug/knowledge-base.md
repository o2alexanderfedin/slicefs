# GSD Debug Knowledge Base

Resolved debug sessions. Used by `gsd-debugger` to surface known-pattern hypotheses at the start of new investigations.

---

## 839-gate-wait-clock-stops — a poll wait on the ManualClock costs one clock stop for each pause
- **Date:** 2026-12-25
- **Error patterns:** real-time limit, slow test under load, ManualClock, clock stops, advance, settle, poll, pause_watch, gate wait, gate_shared_bounded, w02, i02, 120 s hold
- **Root cause(s):** gate_shared_bounded polled the commit gate with a 1-10 ms pause_watch that only time or the stop flag ended; on a ManualClock each pause was one stop of advance (35514 stops for a 355 s wait); machine load (50 on 32 CPUs) made each stop slow, and the test passed its 120 s real-time hold
- **Fix:** GateWake: the end of every exclusive hold (GateEnd in the exclusive guard, after the lock is free; commit_timer::commit goes through gate_exclusive) counts and wakes; the waiter reads the count before each ask and sleeps until the count changes, store progress, the stop flag or p.left(); the end marks waiter tracks as running before the notify
- **Files changed:** crates/storage-engine/src/manual_clock.rs, crates/slicefs/src/filesystem.rs, crates/slicefs/src/commit_timer.rs, crates/slicefs/src/patient_wait_tests.rs, docs/design/request-handling.md
- **Why not caught:** no gate existed for this class: tests checked clock times only, never the count of clock stops; a 120 s real-time hold hid the cost at a normal load. Also seen in the mutation check: a commit test can be masked by the store progress of the commit itself, and a loom model whose reader asks at any time explored no failed try_read (5 schedules)
- **Recurrence guard:** crates/slicefs/src/patient_wait_tests.rs:g839_the_gate_wait_costs_a_few_clock_stops_for_each_event (ManualClock::stops bound), the g839 release/commit/progress/tells-the-clock tests, the exact release time in i02_the_gate_wait_waits_while_real_uploads_end, loom model M3c (loom_gate_bounded_read_wakes_at_the_end_of_an_exclusive_hold)
---

