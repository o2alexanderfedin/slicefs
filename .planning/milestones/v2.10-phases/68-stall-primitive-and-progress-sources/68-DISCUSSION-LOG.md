# Phase 68: Stall primitive and progress sources - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-24
**Phase:** 68-stall-primitive-and-progress-sources
**Areas discussed:** Public setting

---

## Public setting

| Option | Description | Selected |
|--------|-------------|----------|
| mount.stall_limit | TOML, env `SLICEFS_MOUNT_STALL_LIMIT`, flag `--stall-limit`; store-wide option | ✓ |
| store.stall_limit | Same, under a `store.` prefix | |
| No flag | TOML and env only | |

**User's choice:** mount.stall_limit (Recommended).

---

## Decided autonomously

[auto] [Stall] — Q: "Where does Stall live?" → Selected: "storage_engine::Stall, pure, pool::Watch shape" (reversible technical — internal type)
[auto] [Progress] — Q: "What counts as progress?" → Selected: "Core.done +1 per pack upload end" (reversible technical — internal)
[auto] [Busy mark] — Q: "Where is the busy mark set?" → Selected: "moved into chunk-store at the timeout error" (reversible technical — internal move)
[auto] [Stop flag] — Q: "Where does the stop flag live?" → Selected: "AtomicBool per store process via App" (reversible technical — internal)
[auto] [Tests] — Q: "How are the parts tested?" → Selected: "manual clock only" (reversible technical — test code)
