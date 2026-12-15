# Phase 44: Engine correctness - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-09
**Phase:** 44-engine-correctness
**Areas discussed:** none asked (smart discuss, autonomous mode)

---

## Read-only mount lease (#356)

| Option | Description | Selected |
|--------|-------------|----------|
| Write a hold lease | `ro_compat` allows lease writes; collectors on all machines respect the mount | ✓ |
| Refuse on a shared store | Allow the mount only on a local store where the host lock works | |

**User's choice:** Hold lease (owner, 2026-12-09, during milestone setup).

## Decided autonomously

[auto] [Fork race #325] — Q: "How does the collector close the 5-point race?" → Selected: "Read the name list again after the second lease read; skip dooming in this round if it changed" (reversible technical — decided autonomously: code-only change in collect.rs, no format change)
[auto] [Fork race #325] — Q: "How is each race point tested?" → Selected: "Extend the fork.rs stop hooks, one case per point and per operation" (reversible technical — decided autonomously: test-only)
[auto] [Read-only lease #356] — Q: "Which lease record?" → Selected: "The existing reader hold lease" (reversible technical — decided autonomously: reuses the existing record kind)
[auto] [Read-only lease #356] — Q: "How is the second host simulated?" → Selected: "Two Store handles with different host ids on one backing" (reversible technical — decided autonomously: test-only)
[auto] [Worker pool #174] — Q: "How is the pool limit made safe?" → Selected: "One total deadline per request; the pool limits measure time with no progress" (reversible technical — decided autonomously: internal timing logic)
[auto] [Worker pool #174] — Q: "Where does the busy-store retry wait?" → Selected: "Off the worker thread; the planner picks the mechanism" (reversible technical — decided autonomously: internal)
[auto] [Worker pool #174] — Q: "Info items?" → Selected: "Fix the small ones, close or move the rest with a reason" (reversible technical — decided autonomously: issue text and small fixes)
[auto] [CI #174] — Q: "timeout-minutes value?" → Selected: "Above the slowest green run of 30 days" (reversible technical — decided autonomously: one config line)
[auto] [Remount #313] — Q: "How is #313 closed?" → Selected: "Run the takeover test on develop, link the run, close" (reversible technical — decided autonomously: verification only)
[auto] [Gates] — Q: "Which PRs need the crash gate?" → Selected: "Collector, lease and pool PRs" (reversible technical — decided autonomously: standing owner rule)
