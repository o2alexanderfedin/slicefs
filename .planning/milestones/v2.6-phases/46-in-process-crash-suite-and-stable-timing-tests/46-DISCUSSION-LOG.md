# Phase 46: In-process crash suite and stable timing tests - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-10
**Phase:** 46-in-process-crash-suite-and-stable-timing-tests
**Areas discussed:** fault hook seam, stop semantics, model reuse, CI placement and seeds, gate rule, VT-06 scope and method, plan shape
**Mode:** auto, no owner present. Each choice is the conservative option; the reason is in CONTEXT.md.

---

## Fault hook seam

| Option | Description | Selected |
|--------|-------------|----------|
| Injected through `AppBuilder` / extended `Pause` seam | No global; follows the DI rule and the #390 library-API comment | ✓ |
| Static failpoint crate (global) | Simple, but a global and a private test hook | |

**Choice:** injected seam (D-01).

## Stop point

| Option | Description | Selected |
|--------|-------------|----------|
| Seeded count of hook visits | Replayable from the seed | ✓ |
| Random timer | Not replayable | |

**Choice:** visit count (D-02). Stop = halt at a hook, no clean shutdown; `common::crash` (drop) is not valid because it gives back the lease (D-03).

## Model reuse

| Option | Description | Selected |
|--------|-------------|----------|
| Share the `crash_load` model source; check through the library | No change to the `crash_load` CLI | ✓ |
| New model for the suite | Two oracles that can drift | |

**Choice:** share (D-05).

## CI placement and seeds

| Option | Description | Selected |
|--------|-------------|----------|
| `ci.yml`, each PR, no path filter, fixed seed count | `gh pr checks` exit 0 covers it | ✓ |
| Separate workflow with a path filter | A PR could merge without it | |

**Choice:** `ci.yml` (D-07); time limits by `timeout-minutes` and watchdog, not asserts (D-08).

## Gate rule

| Option | Description | Selected |
|--------|-------------|----------|
| Owner rule of 2026-12-10: crash.yml optional before merge; nightly on develop; update ROADMAP Gates | Owner decision | ✓ |
| Keep the old Gates paragraph | Contradicts the owner | |

**Choice:** owner rule (D-12, D-13). VT-05 wording left as is; owner call. `release.yml` not touched (D-14).

## VT-06 scope and method

| Option | Description | Selected |
|--------|-------------|----------|
| Whole class (inventory), named tests as the minimum; virtual clock, conditions or counts, or `#[ignore]` strict form | Follows VT-06 first sentence and the owner rule | ✓ |
| Only 6 named tests | 3 of the 6 body names are gone or unnamed | |
| Wider margin | Raises a bound; owner forbids it | |

**Choice:** D-16, D-17, D-18.

## Plan shape

**Choice:** 2-3 tasks per plan, no overlapping file ownership in a wave (D-20).

## Claude's Discretion

- Hook API, hook point list, model sharing mechanism, seed count, file names, the split of the VT-06 work.

## Deferred Ideas

- `crash.yml` check in `release.yml` (Phase 50/51); VT-05 wording (owner call); `metadata`/`storage` waits.
