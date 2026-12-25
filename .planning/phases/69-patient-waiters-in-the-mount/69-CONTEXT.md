# Phase 69: Patient waiters in the mount - Context

**Gathered:** 2026-12-25
**Status:** Ready for planning

<domain>
## Phase Boundary

The waits in the mount (slicefs) move onto the Phase 68 parts (`Stall`, the store progress count, `mount.stall_limit`, `StopFlag`). A wait ends with an error only after `stall_limit` with no store progress, or at once at a stop. The engine slot wait does not change here (Phase 70). Release, replay-release and the whole-commit retry are Phase 71; this phase builds the shared blocking busy-retry that Phase 71 uses.

It delivers:
- WAIT-01: `CellGuard::wait_step` on `Stall` over the step token progress and `content.progress()`. `STEP_WAIT_MAX` is deleted. A waiter of a holder whose pack upload takes 40 s gets no EIO; with no progress it gets EIO at `stall_limit`.
- WAIT-02: a sliding request deadline (`request::Deadline` extends while the store makes progress), the commit-gate wait (`gate_shared_bounded`) and the parked-queue space wait (`RetryPark::admit`) end in EIO only after `stall_limit` with no progress.
- WAIT-03: one generic blocking busy-retry on `Stall` (merge of `handle_write_retrying` and `busy_retrying`, research name `retry_busy`) used by replay, commit and the test harness; it gives the typed busy error at the stall limit; every wait that sees progress ticks the pool watchdog (`pool::tick()`).
- Criterion 4: the stop flag ends each of these waits at once, with no clock advance.

</domain>

<decisions>
## Implementation Decisions

### Decided autonomously
- [Design] Q: "Which design for the waits?" → Selected: "the milestone research design (ARCHITECTURE.md component table and section 'Phase C'): sliding `Deadline` with a shared atomic `at` and `extend()`; `wait_step` input = step token progress + `content.progress()`; one `retry_busy` that starts its `Stall` before the first attempt, sleeps with `request::pause` on the mount clock and holds no lock while it sleeps; park items hold a `Stall` instead of `limit_at`" — internal, follows the approved milestone research.
- [Limit] Q: "Which limit ends a wait?" → Selected: "only `mount.stall_limit` (default 60 s) with no progress; the fixed limits that these waits used (`STEP_WAIT_MAX`, the step slice rule, `limit_at`, the 60 s busy limit window, the fixed gate deadline) go away or become `Stall`" — the requirement; no limit is raised, a fixed limit is replaced by a progress rule.
- [Counters] Q: "What happens to the Phase 67 counters?" → Selected: "each counter keeps counting at the exit that replaces its old exit (`step_wait`, `request_deadline`, `gate_deadline`, `parked_queue_space`, `busy_limit` now count the stall exit of that wait); the JSON keys do not change" — internal mapping, keys are a public contract and stay.
- [Wake] Q: "How does a waiting thread see the stop flag?" → Selected: "each wait that blocks on a condvar or a pause gets a wake source when a stop flag is set (for example a `notify_all` on the waited condvar, or a cap on the wait slice so the flag is read within one short slice); tests on the manual clock show the end at once" — from the 68-01 finding.
- [Failed start] Q: "What about a mount whose start fails?" → Selected: "`Started::stop` also sets the own stop flag of that mount" — from the 68 review fix.
- [User text] Q: "What about the 'no wait uses it yet' text?" → Selected: "remove it from `--help`, `docs/user/config.md` and `docs/user/commands.md` (regenerated) and say what `mount.stall_limit` now does, in plain ASD-STE100 English; the full user page about waits stays Phase 73" — the first waits now use the key.
- [Tests] Q: "How are the changes tested?" → Selected: "owner rule 2026-12-25: tests at every level for every change — unit (manual clock, edge cases, seeded where useful), integration (real `Store`/`ChunkStore`/file system), regression (each test written first and red on the old code, as the criteria require), end to end (a mount or CLI round trip with a slow upload simulated, read back), and a mutation check (deliberate breaks of each new wait rule fail a test)" — test code.

### Claude's Discretion
- Rust names of the new helpers, provided that the public names and JSON keys stay.
- Where `pool::tick()` is called, provided that every wait that sees progress ticks it.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- Phase 68: `storage_engine::Stall` / `StallVerdict` / `StopFlag`, `ChunkStore::progress()`, `mount.stall_limit` in `Config`, the busy mark in chunk-store.
- Phase 67: `BusyCounters` and their count sites.
- `request.rs` (`Deadline`, `RequestScope`, `pause`), `filesystem.rs` (`wait_step`, `gate_shared_bounded`), `retry.rs` (`RetryPark`, `admit`, `Item`), `handlers.rs` (`handle_write_retrying`, `busy_retrying`), `pool.rs` (`tick`, `SUBMIT_WAIT`), `oplog.rs` (replay), `commit_timer.rs`.
- Test rigs: `store_busy_tests.rs`, `lock_free_io.rs`, the `ManualClock`, the #793 replay rig in `mount.rs`.

### Established Patterns
- Owner rules: cure causes; never raise a timeout or add a retry count; virtual time in tests; DI, no globals; per-file memory bounded; coverage floor 95.00.
- The pool watchdog bound `SUBMIT_WAIT > 3 x stall_limit` (Phase 68).

### Integration Points
- Each wait of a request job; the commit timer and ctl commit; replay; the S7 harness.

</code_context>

<specifics>
## Specific Ideas

- Research: `.planning/research/ARCHITECTURE.md` (pitfalls P1, P8, P9, P20; the deadlock check; "Phase C"), `SUMMARY.md` Phase 3, and the tests that encode the old limits and must be rewritten, not deleted (`seal.rs`, `store_busy_tests.rs`, `lock_free_io.rs`, `front_bounded_memory.rs`, `stress_harness.rs`).
- Phase 68 notes in `68-CONTEXT.md` "Deferred Ideas" (wake source, failed start, user text).

</specifics>

<deferred>
## Deferred Ideas

- Phase 70: the engine slot wait on `Stall`, and how the final commit waits after `destroy` with the stop flag set.
- Phase 71: release, replay-release and the whole-commit retry on the shared busy-retry; the busy mark on the `Corrupted(String)` path of `metadata`.
- Issue #838 (freed packs still named in the head list) is outside this phase.

</deferred>
