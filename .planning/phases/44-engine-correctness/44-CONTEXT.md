# Phase 44: Engine correctness - Context

**Gathered:** 2026-12-09
**Status:** Ready for planning

<domain>
## Phase Boundary

This phase removes the last known data-loss race in fork and adopt (#325). It makes a read-only `ro_compat` mount safe from a collector on another machine (#356). It bounds the request time of the worker pool and frees a worker during a busy-store retry (#174). It checks the crash remount fix of Phase 41 again and closes #313 with evidence. Requirements: CORR-01..06. CORR-01 is done first.

Out of this phase: virtual time in all of `src` (Phase 45), the in-process crash suite (Phase 46), and the GC policy service (Phase 47).

</domain>

<decisions>
## Implementation Decisions

### Read-only mount lease (#356, CORR-02)
- A read-only mount of an `ro_compat` store writes its hold lease (a lease record only, never data). The `ro_compat` rule changes from "no writes" to "lease writes only". — **Reversibility:** one-way — owner decision of 2026-12-09 (option 1 of #356); older builds see lease records from a read-only mount. There is no store backward compatibility to keep (no deployments).

### Decided autonomously
- [Fork race #325] Q: "How does the collector close the 5-point race of #325?" → Selected: "After the second lease read of step 8, the collector reads the name list again. If a name was added or changed, it does not doom any pack in this round (the next round tries again). No new store record." — code-only change in `collect.rs`; no format change.
- [Fork race #325] Q: "How is each race point tested?" → Selected: "Extend the stop hooks of `crates/storage-engine/tests/fork.rs` so the collector can stop at each of the 5 points; one test case per point for `open_branch_from` and one for `publish_from`; each reads back all data and expects no `Corrupt`." — test-only.
- [Read-only lease #356] Q: "Which lease record does the read-only mount write?" → Selected: "The same reader hold lease that a read-write reader already writes (same record kind, same renew and expiry). No new record kind." — reuses the existing record.
- [Hold renewal, owner 2026-12-09] Reader holds renew every 5 min (`Tuning::hold_renew_every`, at most `expire / 3`); writer leases keep 15 s for the #313 takeover watch; a clean close removes the hold at once. Reason: fewer S3 calls. Plan 44-02 Task 4.
- [Read-only lease #356] Q: "How is the second host simulated?" → Selected: "Two `Store` handles with different host ids on one shared backing (directory or in-memory IO), plus the existing two-machine Docker test where it fits." — test-only.
- [Worker pool #174] Q: "How is the 200 s pool limit made safe for a slow daemon that still makes progress?" → Selected: "Each request gets one total deadline, set below the pool limits, that `wait_step`, the busy-store retries and the commit gate read lock all use. `flush_wal` (an fsync that cannot be stopped) counts as progress: the submit and drain limits measure time with no progress, not time since submit. The 200 s values do not go up." — internal timing logic.
- [Worker pool #174] Q: "Where does the busy-store retry wait (CORR-04)?" → Selected: "Not on the worker thread. The planner chooses the mechanism after research: a parked reply that a retry timer finishes, or a pool that adds a temporary worker while all workers wait. The write order on one file must stay the same as the request order." — internal; see Claude's Discretion.
- [Worker pool #174] Q: "What happens to the #174 info items and the open #170 items?" → Selected: "Fix the small ones in this phase (stale throttle answer, `gate_wait_ms` that includes retry sleeps, clean error for a very large `--workers`). Close the rest in the issue with a reason, or move them to a new issue." — issue text and small fixes.
- [CI #174] Q: "What `timeout-minutes` does the Linux job of `ci.yml` get?" → Selected: "A value above the slowest green run of the last 30 days, from `gh run list` data, with the number and its source in the commit message." — one line of CI config.
- [Remount #313] Q: "How is #313 closed?" → Selected: "Run `same_host_remount_after_a_crash_is_fast` (`crates/storage-engine/tests/takeover.rs`) on `develop`, link the run in #313, and close it. Add a test only if a gap shows." — verification only.
- [Gates] Q: "Which PRs need the crash gate?" → Selected: "The collector change (#325), the read-only lease change (#356) and the pool or retry change (#174): `crash.yml` in both modes, 50 rounds, on the same SHA before the merge." — follows the standing owner rule.

### Claude's Discretion
- The mechanism that moves the busy-store retry off the worker thread (CORR-04). Constraint: the write order on one file stays the same as the request order, and a `--workers 1` mount answers other requests during the retry.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `crates/storage-engine/tests/fork.rs`: has hooks that stop the collector before the swap. Extend them to the 5 points of #325.
- `crates/storage-engine/tests/takeover.rs`: `same_host_remount_after_a_crash_is_fast` covers #313.
- `crates/storage-engine/src/collect.rs`: the collector rounds (step 8 reads the names and the leases).
- `crates/storage-engine/src/writer.rs`: `open_branch_from` (line 383), `take_branch` (line 527), `publish_from` (line 1266), `dead` (line 1573).
- `crates/slicefs/src/pool.rs`: `SUBMIT_WAIT` and `DRAIN_WAIT` (200 s), `WAIT_SLICE`, `worker_loop`, loom tests.
- `crates/slicefs/src/filesystem.rs`: `CellGuard::wait_step` (line 693), `STEP_WAIT_MAX`.
- `crates/slicefs/src/header.rs`: the `ro_compat` flag rules (an unknown `ro_compat` flag gives read-only access).

### Established Patterns
- Store tests use `Tuning` with short times and the in-memory or directory IO; fault tests in `branch_log_faults.rs` and `dead_leases.rs`.
- The pool has loom tests; a change to the pool needs loom coverage for the new path.

### Integration Points
- `crates/slicefs/src/fuse_callbacks.rs`: the destroy drain uses `DRAIN_WAIT`.
- `crates/slicefs/src/lease.rs`, `collector.rs`, `gc.rs`: the mount side of leases and the collector.
- `.github/workflows/ci.yml` (Linux job) and `crash.yml` (the gate).

</code_context>

<specifics>
## Specific Ideas

- Do CORR-01 (#325) first: it is the only data-loss item.
- The original review notes: `.planning/milestones/v2.2-phases/21-worker-pool/21-REVIEW.md` (#174) and `.planning/milestones/v2.5-phases/41-mount-slicefs-on-the-new-store/41-REVIEW-FIX.md` (#356).

</specifics>

<deferred>
## Deferred Ideas

- Virtual time for `wait_step` and the pool clocks: Phase 45 (VT-01). This phase may add a `Clock` parameter where it touches the code, but does not convert all of `src`.

</deferred>
