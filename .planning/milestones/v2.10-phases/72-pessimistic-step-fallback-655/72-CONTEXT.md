# Phase 72: Pessimistic step fallback (#655) - Context

**Gathered:** 2026-12-29
**Status:** Ready for planning

<domain>
## Phase Boundary

Contention on one file never fails a write. After K dropped steps in a row, the write runs its next step with the cell locked (the pessimistic way). That step cannot be dropped, so the write finishes, unless the store has a real error (then the honest errno).

It delivers:
- STEP-01: a step policy, chosen once in `Config` (`write.step_fallback` = `off` or a number, default 3) and injected through `App`. All four `STEP_TRIES` sites use it: `write_in_cell`, `drain_lined_up`, the post-apply hard-cap loop of `write_in_cell`, and `setattr_size_open`. With `test_drop_steps` at 15, 16, 17 and 1000 the write (and the size change) returns success at each site. `off` keeps today's behavior (EIO after `STEP_TRIES` = 16, counted as `step_tries`).
- STEP-02: `slicefs stats` (text and `--json`, in the `live` section next to `busy_sources`) shows the dropped steps and the fallbacks. A test sees both counters go up.
- STEP-03: a reader of another file is not blocked while file A falls back; a real contender (a writer plus an fsync loop on the same file) gives no EIO; the debug rank checker and the stress harness (`drop_every`) show no deadlock.

Not in this phase: the wait case of `wait_step` (done in Phase 69: `STEP_WAIT_MAX` is gone, the wait is on `Stall`); release, replay and commit busy-retry (Phase 71); the closing docs page `docs/user/limits.md` (Phase 73).

</domain>

<decisions>
## Implementation Decisions

### Decided autonomously (--auto; reversible choices, recorded here)

#### Fallback shape
- **D-01:** Option A of the milestone research (`.planning/research/ARCHITECTURE.md` "Design 3"): after K drops the same step runs with the cell lock held across its I/O (the shape of `stream_step_locked` / `rebase_step` / `finalize_locked`, which exist for `test_destroy` and are documented "never on a request path"; this phase makes a locked step legal on the request path only as the fallback, and updates those doc comments). Locked twins are needed for every step a fallback can meet: the stream step (`stream_step_in(as_step = false)`), `to_overlay`, the overlay rebase of `cap_step` (`rebase_step` shape), the `append` size read and the `has_content` check of `write_in_cell` and `setattr_size_open`, and `prepare_manifest(&[])` of the truncate to 0 in `setattr_size_open`. Precondition: a locked step runs only when no step token is in flight (the caller first waits with `wait_step`, as today). A locked step does not take the step token, does not consult `forced_drop` (as `as_step == false` already does), and cannot be dropped: every mover of the state it checks (stream publish, pending insert, `to_overlay`, size change, `flush_cell` Phase C, overlay writers, retire) needs the cell lock. — **Reversibility:** reversible — internal to `filesystem.rs`.
- **D-02:** The research open point (SUMMARY.md and STATE.md: "spike first") is kept as the first task of wave 1, with the original criterion: (a) a reader of the same file A and a queued commit are not blocked beyond the stall limit while A runs a locked fallback step (a locked step whose store I/O makes no progress ends at `stall_limit` through the Phase 70 slot stall, so the cell lock is released; a mutex waiter has no stop flag, deadline or `pool::tick()` of its own, so its bound is the bound of the holder; the pool watchdog counts the holder's store work as progress through `store_ticks`), and (b) a read of another file B finishes at once while A holds a locked step parked in its I/O by a hook. The write request holds the commit gate shared for its whole callback (`fuse_callbacks.rs:142`, `serve`; the in-process and replay callers of `write_logged` to be checked by the research), so a queued commit already waits for an unlocked step of the same size; a locked step adds no new gate wait. If (a) fails, or the research finds a lock cycle (a thread that holds an engine slot, a pack upload or the flusher and then needs the cell lock of A), switch to the PITFALLS P7 option (the step token plus a flush exclusion), and record why. — **Reversibility:** reversible.
- **D-03:** The research must verify that no thread that the locked step waits for (engine slot holder, pack upload, flusher, commit cut, fsync) needs the cell lock of the same file while the locked step holds it. The rank order is Gate -> Cell (4) -> Store (7) (`sync.rs`); the locked step must stay rank-legal in debug builds.

#### Policy and configuration
- **D-04:** A small strategy trait (research name `StepPolicy`, with `Optimistic` = today, `off`, and `Fallback { after }`), chosen once in the composition root (`Config` -> `App` -> the file system), no globals, no `cfg` switch on the hot path (owner DI rule, ADR 0002, issue #655 comment). Tests inject a counting or fake policy. — **Reversibility:** reversible.
- **D-05:** Config key `write.step_fallback`: the value `off`, or a whole number K >= 1. Default 3. It is given like the other keys (flag, environment variable, TOML; follow `mount.stall_limit` / `pools` in `config.rs`). 0 is refused with a clear message (it would mean "never optimistic", which is not a use case). An upper bound check is the planner's choice; with the fallback on, K above 16 is valid (no `STEP_TRIES` EIO is left in that mode). — **Reversibility:** costly — a config key is user-visible once released; the name and the values are fixed by the roadmap (owner-approved), so this is not a new one-way door.
- **D-06:** K counts dropped steps in a row of one call (the existing `drops` counter: a published step resets it). When `drops >= K`, the next step of that call runs locked. With `off`, the call returns EIO at `STEP_TRIES` as today, and counts `step_tries` as today.
- **D-07:** The fallback is per call and per file. It does not change the cell state for later calls (no sticky "pessimistic mode"); the next write starts optimistic again.

#### Counters (STEP-02)
- **D-08:** Two new always-on counters: `steps_dropped` (each dropped step at the four sites, in both modes) and `step_fallbacks` (each locked fallback step that ran). They are shown in `slicefs stats` text and in `--json` under `live` next to `busy_sources` (the `LiveStats` doc in `stats.rs` already reserves this place for the Phase 72 step counters), and in the `steps_line` trace. Keys are additive; `#[serde(default)]` keeps old and new clients compatible. `step_tries` keeps its key and now counts only in `off` mode. — **Reversibility:** costly — JSON keys become a public contract at release; they are additive and named by the research, so no owner gate is needed.

#### Tests (owner rule 2026-12-25)
- **D-09:** Tests at every level, each red on the old code first: unit (manual clock; the policy; each of the four sites with `test_drop_steps` = 16, 17, 1000 (red) and 15 (a control, green before and after); `off` keeps EIO at 16; a real store error still gives its errno through a locked step, with `test_fail_steps` or a failing store), integration (real `Store`/`ChunkStore`), regression, end to end (a mount or CLI round trip: `slicefs stats` shows the counters; the config key through flag/env/TOML), plus a mutation check (break the K compare, skip the locked path, drop the counter: a test fails). Two sites already return `Ok` on old code (`drain_lined_up`, whose error `write_in_cell` only prints, and the post-apply hard-cap loop, which only adds a note): their red observable is not the return value but the state on return: the pending writes are drained (the stream end moved, no pending entry left), the dirty cost is at or under the hard cap, and `step_tries` did not move. The `run_step`-only steps (append size read, `has_content`, `prepare_manifest`) never consult `forced_drop`, so `test_drop_steps` cannot drive them; the real flush-install test of D-10 (or a hook that installs a flush in their I/O phase) covers them.
- **D-10:** The real-contender test (STEP-03) uses a real `fsync` (a `flush_cell` install) that runs in the unlocked I/O phase of the writer's step through an existing hook (push, rebase or pause hook), so each optimistic step is dropped by a real install, not by `forced_drop`. It must be red on the old code (EIO after 16) and green after. Deterministic, virtual time, no real sleeps.
- **D-11:** Deadlock checks: run the new tests in debug builds (rank checker on), and the stress harness with `drop_every` (for example `STRESS_DROP_EVERY=1` and `=3`) with the fallback on; no EIO, no hang (bounded wait).

#### Docs
- **D-12:** `docs/user/config.md` (and the generated `--help` text, if it lists keys) get `write.step_fallback`; the stats docs (`docs/user/commands.md` or where `live` is described) get the two counters. Text in plain ASD-STE100 English through af:plain. The full page about waits is Phase 73.

### Owner questions (build now, ask in the phase report)
- The JSON keys `steps_dropped` and `step_fallbacks`, and the flag and environment variable names of `write.step_fallback`, come from the research, not from the roadmap text. They are built as named and listed as owner questions in the final report.

### Claude's Discretion
- Rust names of the trait, its implementations and the locked helper functions.
- Whether the locked step reuses `stream_step_in(as_step = false)` and `rebase_step` directly or through one new helper.
- The upper bound of K (if any) and the exact flag and environment variable names (follow the existing pattern).
- Where the counters live in code (`FlushCtl` next to `save_steps`, or a new struct handed to `stats` like `BusyCounters`), as long as the `ctl` `stats` op returns them.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Phase scope
- `.planning/ROADMAP.md` — Phase 72 goal and success criteria SC1..SC4
- `.planning/REQUIREMENTS.md` — STEP-01, STEP-02, STEP-03
- GitHub issue #655 — problem, "done when", owner DI rule comment

### Design research
- `.planning/research/ARCHITECTURE.md` — "Design 3: #655, pessimistic fallback" (mover table, options A/B/C, lock-order risk), rank table, Phase F
- `.planning/research/PITFALLS.md` — Pitfall 7 (cell lock across I/O), 8 (all four sites; the real dropper), 14 (livelock with the flusher), 21 (hook-only fallback), checklist line for #655
- `.planning/research/FEATURES.md` — T2 and tests 1-5 of "#655 contention"
- `.planning/research/SUMMARY.md` — "Phase 6: Pessimistic step fallback" and the fallback-shape conflict row

### Prior phases
- `.planning/phases/67-evidence-counters-and-red-tests/67-CONTEXT.md` — `BusyCounters`, `stats` live section
- `.planning/phases/69-patient-waiters-in-the-mount/69-CONTEXT.md` — `wait_step` on `Stall`, `STEP_WAIT_MAX` removed

### Code
- `crates/slicefs/src/filesystem.rs` — `STEP_TRIES` (277), `CellGuard` / `run_step` / `wait_step` (646-745), `forced_drop` / `test_drop_steps` / `test_drop_every` (1834-2026), `to_overlay` (3180), `stream_step` / `stream_step_locked` / `stream_step_in` (3265-3330), `drain_lined_up` (3358), `rebase_step` (3395), `cap_step`, `rebase_unlocked` (3475), `write_in_cell` (4050-4320), `setattr_size_open` (5320)
- `crates/slicefs/src/config.rs`, `crates/slicefs/src/app.rs` — the `mount.stall_limit` pattern for a new key
- `crates/slicefs/src/stats.rs` — `LiveStats`, `BusySources`, the text rows
- `crates/storage-engine/src/busy.rs` — `BusyCounters`
- `crates/slicefs/src/sync.rs` — rank order
- Tests: `crates/slicefs-cli/tests/lock_free_io.rs` (the 16-drop EIO test at ~697 must be rewritten for `off`, not deleted), `lock_wait_rows.rs`, `flusher_tests.rs`, `stress_harness.rs`

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- Locked step bodies for `test_destroy`: `stream_step_locked`, `rebase_step`, `finalize_locked`, `settle_locked`.
- Test hooks: `test_drop_steps`, `test_drop_every`, `test_fail_steps`, push / rebase / pause hooks, `ManualClock`.
- Counters: `BusyCounters` (Phase 67), `FlushCtl::save_steps` and `steps_line`.

### Established Patterns
- Owner rules: cure causes, never raise a timeout or add a retry count; virtual time in tests; DI composition root, no globals; per-file memory bounded (a locked step does the same bounded work as the unlocked one); store format 11 frozen (this phase changes no on-disk data); coverage floor 95.00.
- Debug lines made in a cell hold go to `g.notes` and print after the hold.

### Integration Points
- `Config` -> `App` -> `SliceFsFilesystem` construction (`with_stall_limit` style builder).
- `ctl` `stats` op -> `stats::LiveStats` -> `slicefs stats`.

</code_context>

<specifics>
## Specific Ideas

- Phase 71 runs in parallel in another worktree and also touches `filesystem.rs`, `stats.rs`, `config.rs`, `app.rs` and the planning files: keep edits local and small to ease the merge.
- The `lock_free_io.rs` test "16 dropped steps in a row give EIO" (EVID-01) stays valid with `off`; with the default it must now succeed.

</specifics>

<deferred>
## Deferred Ideas

- A sticky per-file pessimistic mode under long contention (not needed; D-07).
- `FINAL_TRIES` and `REBASE_TRIES` stay as they are: they end only test-hook drops (finalize) or return Ok (rebase), so they give no EIO.

</deferred>

---

*Phase: 72-pessimistic-step-fallback-655*
*Context gathered: 2026-12-29*

## Planning decisions (2026-12-29, after research)

Reversible choices, decided from the research open questions (72-RESEARCH.md "Open Questions"):

1. **D-10 is amended (research finding).** A real fsync install drops a step at most once per file state (it moves only `last_committed_root` / `last_published_gen`, which only `to_overlay` and the size-0 truncate check), so a real contender cannot reach 16 drops in a row. The real-contender test proves: a real fsync inside `to_overlay` Phase B (a new test seam: `run_push_hook()` at the end of `overlay_base`, with a recursion guard) gives one counted drop, no EIO and correct content; with policy `After(1)` it drives the locked path (one fallback). The red-on-old-code evidence for the EIO comes from `test_drop_steps` (16, 17, 1000) at each site and from the stress harness with `drop_every` 1 and 3 (one file, writer plus fsync loop, debug build). Consequence for the report: in production the fallback is mostly a safety net; the owner hears this in the phase report.
2. **D-09 is amended.** The append size read and `has_content` check only `generation`, which a flush does not move. Their locked twins are covered by an injected test policy `AlwaysLocked`; it also runs the existing `lock_free_io` write shapes as a broad regression.
3. **Counter home.** `steps_dropped` and `step_fallbacks` are two new fields at the end of `BusyCounters` / `BusySnapshot` (one shared counter struct through `App`, small merge with Phase 71), shown as flat keys in `LiveStats` (not inside `busy_sources`, which keeps its 7 keys), two text rows and `steps_line`.
4. **Names (owner questions in the report).** Key `write.step_fallback`; env `SLICEFS_WRITE_STEP_FALLBACK`; flag `--step-fallback` on `slicefs mount`; JSON `live.steps_dropped`, `live.step_fallbacks`; text rows `Steps dropped`, `Step fallbacks`.
5. **K bound.** `u32`, only 0 is refused.
6. **Locked step returns `Ok(false)`.** It must not happen (nothing can drop it); if it does, it is an error (EIO with a note), never a loop.
7. **Locked cap step.** Reuse `rebase_step`, but it must also count `save_steps`, `freed_bytes` and `WRITE_MAX_COPY` as `rebase_unlocked` does; the "never on a request path" doc comments are updated.
8. **Site 3 (post-apply loop).** The research shape (empty overlay plus one write bigger than the hard cap) is ASSUMED; the executor probes it first and records the red observable on old code (`step_tries` +1 and dirty cost above the cap on return).
9. **Spike (D-02).** No lock cycle found (storage-engine and chunk-store do not depend on slicefs; rank Gate 1 < Cell 4 < Store 7; `serve` holds the gate for the whole callback). The spike stays as wave-1 task 1, as tests; the P7 token option is not needed unless those tests fail.
