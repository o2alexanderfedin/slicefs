# Phase 72: Pessimistic step fallback (#655) - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-29
**Phase:** 72-pessimistic-step-fallback-655
**Areas discussed:** Fallback shape, Policy and configuration, Counters, Tests, Docs
**Mode:** --auto (all areas auto-selected; recommended option chosen; reversible choices only)

---

## Fallback shape

| Option | Description | Selected |
|--------|-------------|----------|
| A. Locked step after K drops | Same step with the cell lock held; cannot be dropped (research ARCHITECTURE.md Design 3) | ✓ |
| B. Priority ticket / token plus flush exclusion | Other movers wait for the holder's token (PITFALLS P7) | fallback if the wave-1 check fails |
| C. One global publish token | Serializes all files | |

**Choice:** [auto] A, with the research spike kept as the first wave-1 check (same-file reader and queued commit not blocked beyond the stall limit; other-file reader not blocked).

## Policy and configuration

| Option | Description | Selected |
|--------|-------------|----------|
| `StepPolicy` trait, `write.step_fallback` = off or K, default 3, through Config/App | Owner DI rule, roadmap text | ✓ |
| Constant K in code | No config | |

## Counters

| Option | Description | Selected |
|--------|-------------|----------|
| `steps_dropped`, `step_fallbacks` in `live` next to `busy_sources`, and in `steps_line` | Research names; `LiveStats` doc reserves the place | ✓ |
| Add to `busy_sources` | They are not busy sources | |

## Tests

**Choice:** [auto] owner rule 2026-12-25: every level plus a mutation check, each red first; K = 16, 17, 1000 red, 15 a control; real-contender fsync test through a hook; rank checker and stress harness with `drop_every`.

## Docs

**Choice:** [auto] config and stats docs through af:plain; the full waits page stays Phase 73.

## Claude's Discretion
- Rust names, helper structure, the upper bound of K, flag/env names, where the counters live in code.

## Deferred Ideas
- Sticky per-file pessimistic mode.
- `FINAL_TRIES` / `REBASE_TRIES` unchanged (no EIO from them).
