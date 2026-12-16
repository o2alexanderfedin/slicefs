# Phase 56: Virtual time leftovers - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-15
**Phase:** 56-virtual-time-leftovers
**Areas discussed:** CI gate on fixed waits, #451 test hook

---

## CI gate on fixed waits

| Option | Description | Selected |
|--------|-------------|----------|
| No fixed waits at all | The gate removes the 'fixed wait' class. Real-time tests may only wait for an event in a bounded loop. Stress and latency tests run on the manual clock. #[ignore] by-hand spikes are exempt by an explicit rule. | ✓ |
| Keep named exceptions | Remove only the #N and real-latency tags. Keep watchdog and other-process as allowed fixed waits. | |

**User's choice:** No fixed waits at all
**Notes:** None.

---

## #451 test hook

| Option | Description | Selected |
|--------|-------------|----------|
| Public, documented | `test_ctl_stopping()`, the same pattern as `test_flusher_stopping()`. | |
| Hidden or feature-gated | #[doc(hidden)], or behind a test feature. | |
| Other (free text) | "SOLID principle + least possible surprise." | ✓ |

**User's choice:** "SOLID principle + least possible surprise."
**Notes:** Interpreted as: no test-only method on `SliceFsFilesystem`; the test observes a real documented status an embedder can use (e.g. `control_state()`), or the stop signal injected through `App`.

---

## Decided autonomously

[auto] [storage-s3 #632] — Q: "How do the TLS tests avoid the ~420 ms real retry back-off?" → Selected: "S3Store::connect_with_timer(c, common::paused())" (reversible technical — decided autonomously: test-only change through an existing pub constructor)
[auto] [pool drain #466] — Q: "How does the drain test stop sleeping a fixed 100 ms?" → Selected: "#[cfg(test)] pool hook or ManualClock pool; planner picks" (reversible technical — decided autonomously: in-crate test code only)
[auto] [gate tags] — Q: "What happens to other-process tags on bounded poll-loop pauses?" → Selected: "Re-tag as event poll" (reversible technical — decided autonomously: comment-only change)
[auto] [scope] — Q: "Do the deferred crates join this phase?" → Selected: "No" (reversible technical — decided autonomously: a later phase can widen scope)

## Claude's Discretion

- The exact #451 observation point (status enum vs injected stop signal), within the SRP/ISP rule.

## Deferred Ideas

- Extend the gate to the deferred crates (front_parity, branch_wal_tests, names_tests, mem_shared, storage-cli processes).
