# Phase 45: Virtual time in tests - Context

**Gathered:** 2026-12-10
**Status:** Ready for planning
**Source:** smart discuss (autonomous); reversible choices decided by the orchestrator, per the owner's standing rule

<domain>
## Phase Boundary

VT-01, VT-02, VT-03 (#390, #332 overlap): each wait and each time read in `slicefs` and `storage-engine` prod code goes through the injected `Clock`; `storage-s3` tests use tokio `pause()`/`advance()`; the #390 tests run on the manual clock in process through `App`. Precondition: PR #411 (44-04, `retry.rs`) is merged before any 45 PR merges.
</domain>

<decisions>
## Implementation Decisions

### Decided autonomously (reversible)
- [Scope of "in src"] In-`src` `#[cfg(test)]` modules count as tests: they move to the virtual clock too (owner rule: tests use virtual time). They are converted in the last wave.
- [Wall time] `Clock` gets no wall-clock read. Wall-clock reads (timestamps written to records, log times) are one listed exception group in the time inventory, each with a reason.
- [Tokio adapter] The tokio adapter named in the #390 comment is in scope, as the last task of 45-02.
- [ManualClock home] The public `ManualClock` lives in `storage_engine` and is re-exported from `slicefs`. `App::clock()` becomes public.
- [Crate scope] The two named crates plus `chunk-store` `SyncWait::wait_timeout` (used by `wait_step`). Waits in `metadata` and `storage` (WAL timer, `scrub_walk`, `journal.rs`) are listed exceptions in the inventory, not converted in this phase.
- [Cross-process waits] Waits on other processes (`unmount.rs`, flock retries, the `ctl` client poll, real child-process tests, FUSE tests in Docker) stay on real time and are listed exceptions.
- [Hang guard] Every test on a `ManualClock` has a real-time watchdog that fails the test, not hangs CI. Big advances go in steps (`run_for`) so leases are renewed.
- [Gate] A `scripts/time-inventory.sh` gate, modeled on `scripts/storage-inventory.sh`, runs in `ci.yml`.
- [Crash gate] Plans that touch lease, GC, commit, shutdown, mount or pool code need crash.yml (both, 50 rounds) green on the PR head. Loom models are run by hand (`scripts/safety/model.sh`) for plans that touch loom-covered code.
- [storage-s3 spike] 45-02 starts with a spike: async backoff on a `current_thread` runtime with `pause()`. If it fails, stop and report; do not change the VT-02 wording without the owner.

### Claude's Discretion
- The exact `Clock` API additions (timed wait, slice/park), as long as all waits of one thread wake on `advance`.
</decisions>

<code_context>
See 45-RESEARCH.md (file:line at origin/develop@ade20ff1). Key seams: `Clock` (`now`, `sleep`), set at `opener.rs:59`; `StopSignal` (`stop.rs`) is the wait of all periodic threads; other seams to fold in: `request::now`, flusher `now_ms`/`test_advance_clock`, `oplog::Clock`, `retry.rs` (PR #411).
</code_context>

<deferred>
## Deferred
- `metadata` and `storage` crate waits: listed exceptions; convert later only if a test needs it.
</deferred>
