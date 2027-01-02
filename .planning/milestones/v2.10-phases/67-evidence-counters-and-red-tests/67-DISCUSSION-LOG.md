# Phase 67: Evidence, counters and red tests - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-24
**Phase:** 67-evidence-counters-and-red-tests
**Areas discussed:** Transport of live counters, JSON shape

---

## Transport of live counters

| Option | Description | Selected |
|--------|-------------|----------|
| New ctl op | A `stats` request in the ctl spool; written only when asked | ✓ |
| Counters file in ctl/ | The mount rewrites `ctl/counters.json` every few seconds | |
| Stderr at unmount only | Counters printed at unmount; `stats` shows none | |
| Unix socket | A socket in ctl/ for stats only; zero bytes written | |

**User's choice:** first answer: "can it be in-memory, ssd-friendly?" Then, after the answer that the ctl op keeps the counters in memory and writes only two small unsynced files per `stats` call: "Yes, ctl op".
**Notes:** The owner wants no periodic disk writes for counters.

---

## JSON shape

| Option | Description | Selected |
|--------|-------------|----------|
| Nested object | `live.busy_sources.{slot_wait, ...}`, missing when no mount is live | ✓ |
| Flat keys | `busy_slot_wait`, ... at the top level | |

**User's choice:** Nested object.

---

## Decided autonomously

[auto] [Counters] — Q: "Where do the counters live?" → Selected: "Atomics in one struct injected through App" (reversible technical — decided autonomously: an internal type with a few call sites)
[auto] [EVID-04] — Q: "How does the test reach a busy manifest put?" → Selected: "Existing busy-store test seams on virtual time" (reversible technical — decided autonomously: test code only)
[auto] [EVID-02] — Q: "How is the S7 run set up?" → Selected: "As the criterion says, record appended to the #170 debug file" (reversible technical — decided autonomously: a run and a record only)

## Claude's Discretion

- Rust item names for the counters and the ctl op.
- How the slowest commit is split into gate, cut and finish.

## Deferred Ideas

- Unix socket for live stats; periodic counters file (rejected).
