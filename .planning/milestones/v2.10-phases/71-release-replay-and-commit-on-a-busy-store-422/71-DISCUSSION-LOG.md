# Phase 71: Release, replay and commit on a busy store (#422) - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md. This log keeps the alternatives that were considered.

**Date:** 2026-12-26
**Phase:** 71-release-replay-and-commit-on-a-busy-store-422
**Mode:** `--auto` (Claude chose the recommended option for each reversible area; one-way doors are owner questions Q1-Q3 in CONTEXT.md)
**Areas discussed:** release retry, release gate wait, replay give-up, commit retry and the gate, commit upload waits, final commit and the stop flag, busy error type, harness final commit, g839 method, counters

[auto] Selected all gray areas. No todos matched (todo.match-phase 71: 0). No discuss hooks active.

---

## Release retry (REL-01)

| Option | Description | Selected |
|--------|-------------|----------|
| Split detach and finalize; park the finalize | Detach once, retry only `finalize_released(ino)` in the per-inode FIFO (research 2b) | ✓ |
| Wrap `handle_release` in `busy_retrying` | The second try finds no handle and gives `Ok` with a dirty cell (pitfall 3) | |
| Blocking retry on the request thread | Holds a FUSE thread up to the stall limit (`--workers 1`) | |

**Choice:** split and park as background work. Reply `Ok` when the work is parked (the kernel does not show a release reply to the program); the item does not end at the stall (a release always frees its handle) and ends when done or at a stop. A release now hands back like write, flush and fsync (it has a park now).

**Amendment (review before commit):** a reply held until the item ends would make the item a wait that must end at the stall, and a release whose gate wait ended at the stall would then never free its handle on a live mount. A busy finalize at destroy (D-28) and the replay `Truncate` / `Setattr` arms got red-test-first decisions.

## Release and releasedir gate wait (SC5)

| Option | Description | Selected |
|--------|-------------|----------|
| `GateWake` turn with a `Patience` of stall + stop, no deadline; at the end, park the whole release | Same rule as the other gate waits; detach runs once; destroy finalizes what is left | ✓ |
| Free the handle with no gate at a give-up | A change of `write_handles` during a cut | |
| Keep the plain hold | Fails SC5 | |

## Replay give-up (REL-02)

| Option | Description | Selected |
|--------|-------------|----------|
| All or nothing (as #793): no `note_replayed`, the whole log stays, the start fails only at the stall | No change to what the journal keeps | ✓ |
| Mark each finished inode or record | Changes the journal rules (format 11 frozen) | |
| Start the mount with the inode dirty in RAM | The commit after replay cannot cover the log | |

## Commit retry and the gate (REL-03)

| Option | Description | Selected |
|--------|-------------|----------|
| Whole-commit retry in `retry_busy`; the retrying cut hands back at once (zero) and waits outside the gate | Requests are not blocked while the retry waits | ✓ |
| Retry only the finish of the same cut | The research and REL-03 name the whole-commit retry | |
| Let the cut wait for a slot under the gate (Phase 70) | Every request waits behind the cut | |

**Notes:** callers are `root commit` (head lock kept, `Rank::Head` allowed in the pause), the commit after replay and the final commit. Not the timer (out of scope) and not the first commit of a new branch.

## Commit upload waits (Phase 70 deferred item)

| Option | Description | Selected |
|--------|-------------|----------|
| A thread scope that a mount commit enters; the waits end at the stall | No change for a program that embeds SliceFS | ✓ |
| Change the engine default for every caller | One-way (new error for embedders): owner question Q3 | |
| Leave the waits with no limit | SC3 "no progress gives the busy error" cannot hold | |

## Final commit and the stop flag

| Option | Description | Selected |
|--------|-------------|----------|
| The final-commit retry does not read the stop flag; it ends at the stall | Phase 70 D-04 precedent; a second signal still exits | ✓ |
| Read the stop flag | One try only, because destroy sets the flag first | |

## Busy error type

| Option | Description | Selected |
|--------|-------------|----------|
| Busy inside `MetaError::Io` (`is_store_busy`), no new variant | Phase 70 D-14 precedent; owner question Q1 (variant change for embedders) | ✓ (recommended, owner to confirm) |
| New `MetaError::Busy` | API break | |
| Keep `Corrupted` | Fails SC3 | |

## Exit code of a busy `root commit`

| Option | Description | Selected |
|--------|-------------|----------|
| Keep the exit code, plain message | No new public contract | ✓ (recommended, owner question Q2) |
| New exit code | Public contract for good | |

## Harness final commit (SC6)

| Option | Description | Selected |
|--------|-------------|----------|
| The harness drives the clock while the final commit waits | Test code only | ✓ |
| An idle-advance mode in `ManualClock` | Changes a public test helper | |

## g839 under load (SC7)

| Option | Description | Selected |
|--------|-------------|----------|
| Debug session, red loop at 6 in parallel, fix the cause, 120 green runs, mutation check | Owner rule: cure causes | ✓ |
| Raise the 10 s real-time bounds | Not allowed | |

## Counters

| Option | Description | Selected |
|--------|-------------|----------|
| Existing counters at the exits (Phase 69 rule), no new JSON key | No public addition | ✓ |
| New keys for parked releases and commit retries | Public JSON addition: deferred | |

## Claude's Discretion

- Rust names; the form of the commit wait scope; releasedir parks or takes no gate wait; the shape of the busy injection in the crash rig.

## Deferred Ideas

- A mark for each inode in the replay; the first commit of a new branch on the retry; the timer cut under the gate; the engine-wide flush bound; new stats keys; #843 unless proven; #760.
