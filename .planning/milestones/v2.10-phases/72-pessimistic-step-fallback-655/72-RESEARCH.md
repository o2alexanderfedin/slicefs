# Phase 72: Pessimistic step fallback (#655) - Research

**Researched:** 2026-12-29
**Domain:** Rust, one crate family (`slicefs`, `slicefs-cli`, `storage-engine`). Write path of `SliceFsFilesystem`: optimistic I/O steps with the cell unlocked, and a locked fallback.
**Confidence:** HIGH for the code facts and the lock-cycle verdict (all read this session). MEDIUM for two test shapes that were not run (site 3 reach, the `to_overlay` hook seam).

Tag key: `[VERIFIED: path:lines]` = I read the file this session (the value is quoted next to it). `[CITED: file]` = a planning or design document. `[ASSUMED]` = not checked this session; it is listed in the Assumptions Log.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions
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

### Deferred Ideas (OUT OF SCOPE)
- A sticky per-file pessimistic mode under long contention (not needed; D-07).
- `FINAL_TRIES` and `REBASE_TRIES` stay as they are: they end only test-hook drops (finalize) or return Ok (rebase), so they give no EIO.

</deferred>
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| STEP-01 | After K dropped steps (default 3, `write.step_fallback`, injected through `App`) the write runs its step with the cell locked and always finishes, unless the store has a real error. All four `STEP_TRIES` sites use it. | Section "The four sites" (every step kind and its locked twin), "Policy and wiring" (trait, config, `App`), "Lock-cycle verdict" (the locked step is safe). |
| STEP-02 | `slicefs stats` shows the dropped steps and the fallbacks. | Section "Counters and stats". Two fields in `BusyCounters`, two flat keys in `live`, two text rows, `steps_line`. |
| STEP-03 | A reader of another file is not blocked by a fallback; a real contender (writer plus fsync loop) gives no EIO; no deadlock. | Sections "Lock-cycle verdict", "What really drops steps" (the real contender cannot chain 16 drops; the test design that is possible), "Validation Architecture". |
</phase_requirements>

## Summary

The phase adds one policy object that the four `STEP_TRIES` sites ask: "run this step unlocked, run it locked, or give up". The locked twin of each step already exists in part (`stream_step_in(as_step = false)`, `rebase_step`, `settle_locked`, `finalize_locked`). Three twins are new and small: `to_overlay` locked, and the inline `get_inode`, `has_content` and `prepare_manifest(&[])` reads. The locked step takes the cell lock for its whole I/O. It does not take the step token and does not consult `forced_drop`, so nothing can drop it. All the facts below come from the code as it is now.

**Lock-cycle verdict: no cycle.** Nothing that a locked step waits for can need the cell lock of the same file. The engine, the chunk store and the object store crates do not depend on `slicefs`, so no engine thread can ask for a cell lock. The only waits inside a locked step are puts and reads of the store; they end on uploads that need no cell, or at the stall limit (`slot_stall`), or at the 10 s hand-back of a request. The rank order `Gate 1 < Cell 4 < Store 7` allows cell-then-store, and `destroy` and the closed-file size change (case B) already hold a cell across store I/O. The pool watchdog counts the holder's store work as progress (`with_progress` nests, so the pool counter sees the thread's puts). So the PITFALLS P7 option (token plus flush exclusion) is not needed. The real cost is that a same-file reader, fsync, flusher step or release waits on the cell mutex for as long as the holder's step, bounded by the holder.

**Two findings change the test plan (the planner must see these).** (1) A real fsync cannot chain 16 drops. `flush_cell` Phase C moves only `last_committed_root` and `last_published_gen`, and it installs only when the stream has new bytes since the last install. Only `to_overlay` and the size-0 truncate check `last_committed_root`. After one install the stream is clean, so later fsyncs skip. A writer cannot add bytes between its own retries (it holds the lock between steps). So a real contender drops one step at most. D-10 ("red on old code, EIO after 16, by real installs") cannot be met; the honest real-contender test is green-before and green-after on the errno, and red-before only on the new counters. (2) The `run_step`-only steps (append size read, `has_content`) check only `generation`, and a flush install does not move `generation`. So a real flush cannot drop them either (D-09 says it can). They can be exercised only by an injected policy that locks every step. Both points are in "Open Questions" as items for the orchestrator.

**Primary recommendation:** Add `trait StepPolicy { fn decide(&self, dropped_in_a_row: usize) -> StepDecision }` with `Unlocked | Locked | GiveUp`; `Off` gives `GiveUp` at `STEP_TRIES`, `Fallback { after }` gives `Locked` at `dropped >= after`. Keep one `Tries` helper per call (drop count, counters, policy) so the four sites change little. Put `steps_dropped` and `step_fallbacks` in `BusyCounters` (not in `BusySources`), flat in `LiveStats`. Add `write.step_fallback` as a new `WriteConfig` section. Inject policy as a set-once `Arc<dyn StepPolicy>` on the file system (no lock on the hot path). Run the spike as wave 1 task 1, as D-02 says; the answer is already "no cycle", so the spike is a test, not a design fork.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Choose unlocked / locked / give up | Mount process, file system (`filesystem.rs`) | Composition root (`config.rs`, `app.rs`) | The policy is data from `Config`, built once in `App`, called per step in the write path. |
| Locked step I/O | Mount process, file system | Store (chunk store, engine) | The step holds the cell lock; the store does the put or read. |
| Counters | Store process, `BusyCounters` (one per `App`) | `ctl` `stats` op, `stats.rs` | One set is shared by all roots of a store process (`app.rs:189`). |
| `slicefs stats` output | CLI client (`stats.rs`) | Mount process answers the `ctl` request | Same path as `busy_sources` (Phase 67). |
| Config key, flag, env | CLI (`config_file.rs` `KEYS`, `cli.rs`) | `slicefs::config` | Same path as `mount.stall_limit`. |

## Standard Stack

No new library. Everything uses what the workspace has: `std`, `serde` (already on `LiveStats`), `clap` (already in the CLI), `toml` (already in `config_file.rs`).

### Package Legitimacy Audit

No external package is installed by this phase. Nothing to check. **Packages removed (SLOP): none. Packages flagged (SUS): none.**

**Toolchains (read, not installed):** `RUST_STABLE: "1.100.0"` and `NIGHTLY: nightly-2026-02-11` [VERIFIED: .github/workflows/safety.yml:42-43]. The default `cargo` on this machine is `cargo 1.95.0-nightly`; the gates run with `RUST_STABLE=stable` locally (as the Phase 70 plans did).

## Architecture Patterns

### System flow of one write (where the policy sits)

```
FUSE write -> write_job -> throttle_write (no lock) -> serve(): gate shared (whole callback)
   -> handle_write_admitted -> write_logged_admitted -> write_in_cell
        lock cell (rank 4)
        loop:
          tries.decide() --GiveUp--> EIO + step_tries++ (off only)
                         --Locked --> locked twin of the step (cell held, no token, no forced_drop)
                                      steps_fallbacks++ ; result is final: published or a real Err
                         --Unlocked-> run_step (cell released, token set) -> relock
                                      dropped? steps_dropped++, drops++ ; published? drops = 0
        apply write (memory) -> post-apply hard-cap loop (site 3, same helper)
        rebase_cell / pay_budget (not fallback sites)
   <- reply after the gate is released
setattr size / open O_TRUNC -> setattr_size_open (site 4, same helper)
```

### The four sites: every step kind and its locked twin

Line numbers are from this tree (`crates/slicefs/src/filesystem.rs`) [VERIFIED]. The constant is quoted: `const STEP_TRIES: usize = 16;` [VERIFIED: filesystem.rs:277].

| Site | Check line | Step kinds that can be dropped there | What drops it (production / test) | Locked twin |
|------|-----------|--------------------------------------|-----------------------------------|-------------|
| **A. `write_in_cell` main loop** | `if drops >= STEP_TRIES` at 4095 | (1) append size read `g.run_step(\|\| self.meta.get_inode(ino)...)` 4129; (2) `cap_step` 4155; (3) `has_content` `run_step` 4176; (4) gap-fill `stream_step` 4195-4196; (5) in-order `stream_step` 4211; (6) `to_overlay` 4241 | (1)(3): only a retire (nothing else moves `generation` without the token); no `forced_drop`. (2): `forced_drop`; retire. (4)(5): `forced_drop`; retire. (6): `forced_drop`; **a real fsync/flush install** (`last_committed_root`); retire. | (1) inline `self.meta.get_inode(ino).map_or(0, \|m\| m.size)`. (2) `rebase_step(ino, &mut g.file, free)` 3399 (push the returned line to `g.notes`). (3) inline `self.has_content(ino)`. (4)(5) `stream_step_in(.., as_step = false)` 3277 (`stream_step_locked` 3272 is the wrapper). (6) NEW: `to_overlay` with the Phase B call `self.overlay_base(...)` made directly, no `run_step`, no `forced_drop`. |
| **B. `drain_lined_up`** | `if drops >= STEP_TRIES` at 3373 | `stream_step` of the pending entry (3369) | `forced_drop`; retire. | `stream_step_in(.., as_step = false)`. |
| **C. post-apply hard-cap loop** | `if drops >= STEP_TRIES` at 4281 | `cap_step` (4290). It returns Ok even on the old EIO path (`after_err`). | `forced_drop`; retire. | `rebase_step` with the same `excess.max(REBASE_STEP).min(most)` size that `cap_step` passes. |
| **D. `setattr_size_open`** | `if drops >= STEP_TRIES` at 5324 | (1) `has_content` `run_step` 5342; (2) `prepare_manifest(&[])` `run_step` 5370; (3) pending `stream_step` 5394; (4) `to_overlay` 5395 | (1): only retire. (2): **a real flush install** (`last_committed_root`). (3)(4): as site A. No `forced_drop` for (1)(2). | (1) inline `has_content`. (2) inline `self.meta.prepare_manifest(&[]).map_err(manifest_err)`. (3)(4) as site A. |

Other callers that are NOT fallback sites and stay unlocked: `finalize_steps` (2357, 2359; Phase 71 and `FINAL_TRIES`), `rebase_cell` (3434; `REBASE_TRIES` 2, returns Ok), `free_dirty` (4589, calls `to_overlay` for the flusher and `pay_budget`). Pass `StepMode::Unlocked` there.

**Existing locked bodies that can be reused as they are:** `stream_step_in(as_step = false)` (it skips the push hook, `run_step` and `forced_drop`); `rebase_step` (it already calls `forced_fail()`, so `test_fail_steps` gives a real-looking EIO through the locked step). **Differences the new code must close:**

1. `rebase_step` does not add `save_steps` and `freed_bytes` (the unlocked `rebase_unlocked` does at 3509). `rebase_unlocked` also sets `WRITE_MAX_COPY`. Add both to the locked cap path, or `steps_line`, the flusher "empty pass" rule and the bounded-copy test (`test_last_write_max_copy`) see less than before.
2. `rebase_step` runs `step_io`, and `step_io` runs the rebase hook (filesystem.rs:3579-3582) with the cell now locked. A test hook that waits for another thread to touch the same file would deadlock. `widen` in `lock_free_io.rs` is bounded (64 yields), so it is safe [VERIFIED: lock_free_io.rs:304-321]. A parking hook is the intended way to hold a locked step (D-02 spike b).
3. A locked step cannot be "dropped". But `stream_step_in` still returns `Ok(false)` if the state is not `Streaming` or the cell is `retired`. In a loop that never gives up (fallback mode) this would spin. The fallback code must treat `Ok(false)` from a locked step as a bug: `debug_assert!` and return `Err(EIO)`. [VERIFIED: filesystem.rs:3284-3288, 3314-3316 return `Ok(false)`.]
4. The two `run_step`-only reads and `prepare_manifest(&[])` are plain calls when locked. `get_inode` and `has_content` can read tree nodes from the store (a read through the engine) while the cell is held. That is rank-legal (see below).
5. Doc comments to change (D-01): `stream_step_locked` ("Never on a request path", 3268-3271), `rebase_step` ("never on a request path", 3396-3398), `settle_locked`, the `CellState::stepping` doc ("Readers and flushes never take it or wait for it": still true for the token, but they now can wait on the cell lock during a fallback), the `write_logged` doc and `drain_lined_up`, `setattr_size_open` docs that say "at most `STEP_TRIES` in a row, then EIO", and `busy.rs:19` for `step_tries`.

**Which `drops` bookkeeping sites exist (replace with one helper):** 4131, 3459 (inside `cap_step`), 4178, 4200, 4212, 4244, 3372, 5347, 5375, 5403 (`drops += 1`), and the matching `drops = 0` at 4199, 4242, 3370, 3457, 5401. A small `Tries { dropped: usize, policy, counters }` with `decide()`, `dropped()`, `published()` keeps the edit local and eases the merge with Phase 71 (the other worktree edits `filesystem.rs` too).

**Counting rule (D-06, D-08):** `steps_dropped` +1 at each `dropped()` (both modes, including a retire-caused drop; the retire case returns EBADF at the loop top, so tests that assert exact counts must not retire). `step_fallbacks` +1 when a locked step starts. `step_tries` +1 only on `GiveUp` (mode `off`), at the same four places as today (3374, 4096, 4284, 5325). `drops` is shared by the main loop and the post-apply loop of one call (one variable at 4087); keep that (D-06: per call).

### Pattern: policy and wiring (STEP-01, D-04, D-05)

```rust
// Source: this research; shape follows STALL_LIMIT_DEFAULT / HostPlaces::stall_limit.
/// The answer of a step policy for the next step of one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepDecision { Unlocked, Locked, GiveUp }

pub trait StepPolicy: Send + Sync + std::fmt::Debug {
    /// `dropped`: dropped steps in a row of this call (a published step resets it).
    fn decide(&self, dropped: usize) -> StepDecision;
}
/// `write.step_fallback = off`: today's behavior.
struct Off;       // GiveUp when dropped >= STEP_TRIES, else Unlocked
/// `write.step_fallback = K`.
struct After(usize); // Locked when dropped >= K, else Unlocked
```

- **Config** [VERIFIED: config.rs:11-17, 197-198, 225-227]: `Config` has `host`, `s3`, `mount`, `gc`; setters come from the `setters!` macro (`mount_stall_limit: mount.stall_limit: u64;`); `build()` checks values and names the key (`ConfigError { key: "mount.stall_limit", .. }`). Add `pub write: WriteConfig` with `pub step_fallback: Option<StepFallback>`, `pub enum StepFallback { Off, After(u32) }` (a data type, `Default` = `After(3)`), the setter `write_step_fallback: write.step_fallback: StepFallback;`, and a check in `build()` that refuses `After(0)` with key `"write.step_fallback"`. Export `WriteConfig` from `lib.rs` next to `MountConfig` [VERIFIED: lib.rs:107].
- **CLI key table** [VERIFIED: config_file.rs:96]: `Key { name: "mount.stall_limit", env: "SLICEFS_MOUNT_STALL_LIMIT", sub: Some("mount"), arg: "stall_limit", set: |b, v| put(b, text(v).and_then(parse_stall_limit), ConfigBuilder::mount_stall_limit) },`. New row, same shape: `Key { name: "write.step_fallback", env: "SLICEFS_WRITE_STEP_FALLBACK", sub: Some("mount"), arg: "step_fallback", set: ... parse_step_fallback ... }`. TOML works with no change: `flatten` turns `[write]` + `step_fallback = 3` into `write.step_fallback` and an integer or string into text [VERIFIED: config_file.rs:277-293]. The test `assert_eq!(KEYS.len(), 28);` [VERIFIED: config_file.rs:527] becomes 29.
- **Flag:** add `step_fallback: Option<StepFallback>` with `value_parser = parse_step_fallback` to `Cmd::Mount` next to `stall_limit` [VERIFIED: cli.rs:373-374]. `cmd/mount.rs` names every `Cmd::Mount` field in two patterns (lines 41 and 81); add the field in both and the line `step_fallback: c.step_fallback.or(step_fallback)` style in `with_config`. `parse_step_fallback` (in `cli.rs`, beside `parse_stall_limit`): `"off"` -> `Off`; a whole number >= 1 -> `After(n)`; `0` or text -> an error that says "use off or a whole number of at least 1". Regenerate `docs/user/commands.md` with `python3 -I scripts/docs-check.py commands --write target/debug/slicefs`.
- **Whole-store option:** the file system takes the policy from the `App` of the store process (the first mount). A later mount with another value would be ignored silently. Add `v("--step-fallback", ..., c.write.step_fallback.is_some())` to `mount::store_options` [VERIFIED pattern: mount.rs:915] so a mismatch is refused like `--stall-limit`. Update the test list at `cmd/mount.rs` (~273-280).
- **DI** [VERIFIED: app.rs:75-82, 338-340; mount.rs:1449, 293; follow.rs:241]: `HostPlaces::stall_limit` has a default and `App` overrides it from `crate::mount::stall_limit(&self.inner.config)`. Add `HostPlaces::step_policy(&self) -> Arc<dyn StepPolicy>` (or `step_fallback() -> StepFallback`) with a default of `After(3)`, and an `App` override that reads `config.write.step_fallback`. `SliceFsFilesystem::with_stall_limit` has three production callers: `mount.rs:1449` (mount; `app.stall_limit()`), `mount.rs:293` (`recovery_fs`, from `RecoverOpts.stall_limit` built at `mount_target.rs:70-82`) and `follow.rs:241` (a read-only view). Give the fs a set-once setter like `set_read_only(&mut self)` / `set_fixed` [VERIFIED: filesystem.rs:2038 and 2072, mount.rs:1450-1456], and call it at the first two (recovery replay writes too, so it must get the same policy). The field is a plain `Arc<dyn StepPolicy>`, read with no lock (the hot path owner rule). `new()` and `with_stall_limit()` default to `After(3)` so the default matches the config default.
- **Test injection:** build the fs, call `set_step_policy(Arc::new(fake))` while it is still an owned value (the `lock_free_io.rs` helper `fresh_fs()` returns an owned `SliceFsFilesystem`, so `let (mut fs, _dir) = fresh_fs(); fs.set_step_policy(..)` works [VERIFIED: lock_free_io.rs:35-41]).

### Counters and stats (STEP-02, D-08)

- **Where:** add `steps_dropped` and `step_fallbacks` (`AtomicU64`) to `BusyCounters` and to `BusySnapshot`, at the end of the structs, with a doc line "not busy sources: step counts". Reason: `FlushCtl` already holds `busy_sources: Arc<BusyCounters>` and counts into it at the four sites [VERIFIED: filesystem.rs:1007, 3374, 4096, 4284, 5325]; one `App` shares one set across all roots, so the `ctl` `stats` op and the host answer ("the host answers with the counters of both roots", store_host.rs:1153) need no new route. The alternative (a new struct in `FlushCtl`) needs a per-root sum in `store_host.rs` and a second `Arc` into `Store`. It is more wiring for no gain.
- **Do not put them in `BusySources`.** The JSON object `live.busy_sources` has exactly seven keys and a test asserts it: `assert_eq!(keys.as_object().unwrap().len(), 7, "the seven keys");` [VERIFIED: store_host.rs:1168]. And `BusySnapshot` equality tests assume "each exit counts exactly one field" [VERIFIED: busy.rs doc]. So: flat fields on `LiveStats` next to `busy_sources`: `pub steps_dropped: u64, pub step_fallbacks: u64` (the struct is `#[serde(default)]`, so old and new clients still parse each other) [VERIFIED: stats.rs:156-190]. `LiveStats::of(&BusyCounters)` builds them from the snapshot.
- **Text rows** [VERIFIED: stats.rs:499-513]: the section `Live mount counters` prints `rows = [("Slot wait", ..), .. ("Busy limit", b.busy_limit)]` with `"  {label:<18} : {n}"`. Add `("Steps dropped", live.steps_dropped)` and `("Step fallbacks", live.step_fallbacks)` after the seven rows (label width 18 fits).
- **`steps_line`** [VERIFIED: filesystem.rs:1976-1983]: append ` steps_dropped={..} step_fallbacks={..}`. The only test is `starts_with("steps: save_steps=")` [VERIFIED: flusher_tests.rs:354], so appending is safe. `stress_harness.rs:2690` prints `busy_step_tries=`; add the two there.
- **Compile breaks to expect (adding fields):** the exhaustive `BusySnapshot { ... }` literal in `handlers.rs:1175-1184`; the literal `LiveStats { busy_sources: BusySources {..} }` in `stats.rs:812` (use `..Default::default()`). `LiveStats` derives `Copy, Eq`; two `u64` keep that.
- **Docs:** `docs/user/README.md:228` lists the keys of `live.busy_sources` and says "In JSON, they are in the object `live.busy_sources`". Add one sentence: `live.steps_dropped` and `live.step_fallbacks` (not busy sources; they count steps, not errors). Write it through `af:plain`.

### What really drops steps (the mover table, STEP-03)

Verified by reading every place that sets `generation`, `last_committed_root` and `last_published_gen`:

```
filesystem.rs:478  generation: next_gen()       (OpenFileState::new: cell creation; truncate to 0)
3211/3214/3217     to_overlay publish           (token held)
3331/3332          stream_step publish          (token held)
4230/4232          pending insert               (waits for the token first, 4096-4101 loop top)
5133/5138/5140     flush_cell Phase C           (NO token; sets last_published_gen, last_committed_root, cas_committed)
5356/5358          setattr extend               (waits for the token: g.wait_step() at 5330)
5380               setattr truncate to 0        (waits for the token)
3618               step_publish                 (token held)
```

- `flush_cell` Phase C [VERIFIED: filesystem.rs:5129-5141]: `g.last_published_gen = generation;` then, only `if old != Some(new)`, `s.last_committed_root = Some(new);`, then `s.cas_committed = s.generation == generation;`. It never writes `generation`. The early exit at 5102 is `if s.cas_committed && s.last_committed_root.is_some() { return Ok(false); }`.
- Steps that check `last_committed_root`: `to_overlay` (`if s.generation != generation || s.last_committed_root != committed` [VERIFIED: filesystem.rs:3196]) and the size-0 truncate of `setattr_size_open` (5374: `g.file.generation != generation || g.file.last_committed_root != committed`). Steps that check only `generation`: append size read (4130), `has_content` (4177, 5346), `stream_step` (3317), `rebase` publish (overlay generation).
- Who runs `flush_cell` with the cell unlocked and no token: fsync/flush (`flush_logged`, `FlushIo::Unlocked`, 5065-5069). The flusher never calls it (`flush_step` calls `free_dirty` only, 4587). The commit cut calls it `Locked` under the exclusive gate (4929), which a request in its callback excludes (gate shared held).
- **Consequence.** One real install can drop one `to_overlay` or one size-0 truncate. After the install the stream is clean (`cas_committed`), so more fsyncs skip. New stream bytes need the token, which the step holder holds; and the holder keeps the cell lock between two steps of its own loop (the relock in `unlocked` and the next `run_step` have no free window). So the count of real drops in a row is at most 1 per fsync-able change, never 16. The code comment at filesystem.rs:4097-4102 says the same ("or an fsync that installs a newer snapshot (at most once)"). Production value of the fallback: a safety net, plus tests and replay. [VERIFIED by reading; HIGH]

**Deterministic real-contender test that is possible (D-10, adjusted).**
- Write shape: create a file, write 64 KiB in order (stream, dirty, `last_committed_root` None), then a **random write at an offset below `next_expected_offset`** (for example a 4 KiB write at offset 0). That is not in order, not ahead, so it takes the "random write" branch and calls `to_overlay` (site A step 6).
- Hook: a real install must run inside Phase B of that `to_overlay`. No existing hook runs there: the push hook runs in `stream_step_in` Phase B (3301-3304) and `flush_cell` Phase B (5118-5127), the rebase hook in `step_io` (3579), the pause hook at five named points that are not in the write I/O (3843, 3956, 5192, 5243 and the commit pauses), the mkdir hook in `new_entry`. **Add one test seam:** call `self.run_push_hook()` at the end of `overlay_base` (3227; the closure `io` of `to_overlay` at 3185). With no hook set it costs one short mutex lock and an `Arc` clone per switch, and a switch is rare (one way). The test hook then calls `fs.test_fsync(ino, other_fh)` inline on the writer thread: the cell is unlocked and the token is set, `flush_logged` locks the cell (free), runs `flush_cell(Unlocked)`, whose own Phase B calls the push hook again (guard with an `AtomicBool` "inside"), and installs a new root. The writer relocks and finds `last_committed_root` changed: dropped. No thread, no sleep, no clock.
- Assertions (new code): the write returns `Ok`; content equals the model after the random write; `steps_dropped == 1`. With the default K = 3, `step_fallbacks == 0` (retry unlocked works). With `write.step_fallback = 1` (policy `After(1)`), `step_fallbacks == 1`. With `off`, EIO is not reached (1 drop). **On old code this test passes the errno part**; it is red only because the counters do not exist (the test does not compile / reads nothing). Say this plainly in the plan. The red-on-EIO evidence for STEP-01 comes from `test_drop_steps` (16, 17, 1000), as SC1 says.
- The same shape works for site D: `setattr(size = 0)` on a dirty stream file with the hook installing a flush in the `prepare_manifest(&[])` step (needs the same seam in that closure, or run the truncate with the push-hook seam added to the `run_step` closure of 5370).
- **Writer plus fsync loop (the SC4 wording).** Use the stress harness: its op mix has `fsync` and `release`, `short_cfg` has a `drop_every` field, `errno_mismatch` makes any EIO a failure [VERIFIED: stress_harness.rs:161-162, 457, 1540-1560, 840]. Add default-suite tests `short_one_file` with `drop_every: 1` and `3` on the manual clock (debug build, rank checker on). On old code, `drop_every: 1` gives EIO mismatches (16 forced drops), so this one is red-before. By hand: `STRESS_DROP_EVERY=1` and `=3` with `long_run` (see Validation Architecture).

### Lock-cycle verdict (D-02, D-03)

**Verdict: no cycle. HIGH.** Evidence, in the order of the questions.

1. **Rank.** [VERIFIED: chunk-store/src/sync.rs:208-237] The enum is `Head = 0, Gate = 1, Rename = 2, Stripe = 3, Cell = 4, Short = 5, Apply = 6, Store = 7`. A thread takes ranks in ascending order, and the engine front only forbids ranks at or above `Store` (`assert_none_at_least(Rank::Store)`, engine.rs:544 and 20 more sites). Cell (4) then Store (7) is legal. A locked step holds Gate 1 (shared, by `serve`) and Cell 4, and calls meta (Short/Apply/Store) and the engine. `destroy_steps` and case B of `setattr_size_logged` already do this (case B comment: "This is the one I/O under a cell lock on a request path, accepted", filesystem.rs:5208-5225), and run in debug builds in the suite.
2. **The commit gate.** [VERIFIED: fuse_callbacks.rs:140-152] `serve` takes `fs.gate_shared_bounded()` and runs the handler inside it; the write job calls `handle_write_admitted` inside `serve` (fuse_callbacks.rs:323-333, and the parked retry 341-343). So a request holds the gate shared for its whole callback, before and after a locked step. The commit cut takes the gate exclusive first, then locks cells (`commit_cut_begin_with`, 4916-4930), so it cannot run while a request holds the gate. Order Gate -> Cell, same as the writer's. A queued commit waits for the writer exactly as it waits for an unlocked step; a locked step adds no new gate wait. Other callers of `write_logged_admitted`: replay (`oplog.rs:427` -> `handlers::handle_write`) holds no gate and no other lock; the test API `test_write` holds nothing; the stress harness takes the gate itself (stress_harness.rs:649).
3. **Engine slot wait and pack uploads.** `storage-engine` and `chunk-store` list no `slicefs` dependency [VERIFIED: crates/storage-engine/Cargo.toml and crates/chunk-store/Cargo.toml `[dependencies]`: `object-core`, `pools`, `storage`, `zstd`, `blake3` / `storage`, `storage-engine`, ...]. So no engine thread, no upload thread and no seal can call into a cell. A put that waits for a slot waits for upload ends (`wait_slot_free`, writer.rs:1635-1665); an upload runs on the thread of some put or a backend thread and takes no cell lock. The wait ends at an upload end, at the stall (`Tuning::slot_stall`, default 60 s [VERIFIED: store.rs:432 `slot_stall: Duration::from_secs(60)`]) or at the 10 s hand-back of a write, flush or fsync request (`pub const SLOT_YIELD: Duration = Duration::from_secs(10);` retry.rs:230; entered at retry.rs:764 and 858).
4. **The flusher.** [VERIFIED: filesystem.rs:4558-4580] `flush_step` takes the gate shared, then the cell lock; it skips only if a step token or a cap writer is set. It does not wait for a token. So it can wait on the cell lock behind a locked step while holding the gate shared. Nothing the locked step waits for needs the flusher: the throttle wait of a writer ends at `THROTTLE_WAIT` (200 ms) and then it pays itself. No cycle; a delay for the flusher up to the holder's time.
5. **fsync/flush handlers.** They lock the cell (`flush_logged`, 5065) behind the holder. A delay, no cycle.
6. **Release/finalize** wait for a step token with the cell unlocked (`finalize_steps`, 2325-2335) and then take the cell lock; with a locked step in flight they wait on the cell mutex. No token is set by a locked step, so `wait_step` does not see it; the cell mutex orders it. A delay, no cycle.
7. **Retry park thread.** Between attempts it holds nothing; each attempt re-runs `serve` (gate, then cell). A hand-back or stall inside a locked step returns `Busy` (EIO with the busy mark, `note_store_busy`), the cell guard drops, and the park retries later [VERIFIED: retry.rs:758-770]. The retry starts a new call, so `drops` starts at 0 again.
8. **Other locked holders.** `WINDOW` (global, held across a big-chunk put): the holder waits for slots, a `WINDOW` waiter holds some other file's cell and the gate shared only; neither needs cell A. Phase 70 already moved the wait out of `WINDOW` for a cut [CITED: 70-VALIDATION.md, ENG-02 rows]. No cycle.

**What the cost is, and how it is bounded (question 3).** A locked step holds the cell for the store work of one step: at most the last 1 MiB block of a stream, or about `max(excess, REBASE_STEP)` up to `final_step` bytes of an overlay (same bounded copy as the unlocked step; `step_plan(.., copy = true)`), plus tree nodes. If the store does not progress, the put ends by the Phase 70 rules above; the step returns `Busy` or EIO and the cell is released. The same-file reader, fsync, flusher step and release wait on the cell mutex with no deadline, stop flag or tick of their own (`lock_cell`: `cell.state.try_lock().unwrap_or_else(|| { ..; cell.state.lock() })`, filesystem.rs:2194-2200), so their bound is the holder's. A pure backend hang (no engine wait involved) is as unbounded as it is today for the unlocked step, and the pool watchdog aborts after `SUBMIT_WAIT` with no tick. **Watchdog sees the holder:** `with_progress` pushes a counter on a per-thread stack and `note_progress` adds 1 to every counter on the stack [VERIFIED: chunk-store/src/lib.rs:163-184]; the pool pushes its `store_ticks` around each job (`with_current_progress`, pool.rs:192). A locked step runs inside the job, so each put or read of it moves the pool's `store_ticks` (the step token is not needed). Same for the other-file reader: it never touches cell A; it uses its own cell or the manifest, so a read of B finishes at once (spike b).

**The spike (D-02, task 1).** (a) Use `slow_mount_on(config, tuning)` with a `SlowBackend` (pack writes held) and `fill_open_pack` from `patient_wait_tests.rs` (the template is `e2e_eng01_the_stall_limit_of_the_config_ends_the_slot_wait_of_a_release_on_a_mount`, 2776-2815): file A on a policy that locks at once (fake `AlwaysLocked`, or `After(1)` with `test_drop_steps(1)`); a thread reads A; a thread tries `gate_exclusive` (a queued commit). Move the manual clock: the locked write ends at the stall limit of the config with the busy error, then the reader and the commit end. (b) Hold a locked cap step with a parking hook (`parker_at(&[k])` in `lock_free_io.rs`, 93-105): the rebase hook runs inside the locked `rebase_step`; a read of file B returns at once, a read of file A does not return until the release. Both pass by the reading above; the spike confirms it and records it. If either fails, the fallback plan is the P7 option (D-02).

## Don't Hand-Roll

| Problem | Don't build | Use instead | Why |
|---------|-------------|-------------|-----|
| Locked stream step | a new push loop | `stream_step_in(.., as_step = false)` | Exists, used by `destroy`. |
| Locked overlay step | a new splice | `rebase_step` | Exists; has `forced_fail` and the bounded copy. |
| Config parse and error text | a new parser style | `config.rs` builder + `config_file.rs` `Key` + `parse_*` in `cli.rs` | Same path as `mount.stall_limit`; one table feeds flag, env and TOML. |
| Counter transport | a new ctl op | `BusyCounters` + `LiveStats::of` + `Op::Stats` | Already shared per `App` and answered by the host. |
| Waiting for a step in flight | a new wait | `CellGuard::wait_step` | Already ends at `stall_limit`; the locked step only needs its precondition (no token). |
| Virtual time | `sleep` in tests | `ManualClock`, `drive`, `advance_until` | Owner rule (#390); the `time-inventory` gate fails a fixed wait. |

## Runtime State Inventory

Not a rename or migration phase. **Omitted.** (No stored data, no service config, no OS state, no env name, no build artifact is renamed. The new env name `SLICEFS_WRITE_STEP_FALLBACK` is new, not a rename.)

## Common Pitfalls

### Pitfall 1: An infinite loop in the fallback
**What goes wrong:** With the `STEP_TRIES` exit gone, a loop that gets `Ok(false)` from a locked step again and again never ends.
**Why:** `stream_step_in` and `to_overlay` return `Ok(false)` for "not a stream", "retired" or "generation moved". Under the cell lock the last cannot happen, but the first two can be stale.
**Avoid:** a locked step is final: `Ok(true)` publishes; `Ok(false)` is a bug (`debug_assert!`, return `Err(EIO)`); `Err(e)` goes up with its errno. A test with a fake policy that locks everything and a retired cell shows EBADF, not a spin.
**Warning signs:** a test that hangs under `AlwaysLocked`.

### Pitfall 2: A hook that waits for another thread, now run under the cell lock
**What goes wrong:** `step_io` runs the rebase hook (3579) inside the locked `rebase_step`. A test hook that waits for a write of the same file deadlocks.
**Avoid:** use parking hooks that wait on a channel from a thread that does not touch cell A (`parker_at`), or `widen` (bounded). Add a real-time watchdog (`recv_timeout`, marked `// real time: watchdog:` for `time-inventory.sh --gate`).

### Pitfall 3: Counters or notes lost in the locked twin
**What goes wrong:** the locked cap step does not add `save_steps` / `freed_bytes` / `WRITE_MAX_COPY`, so `steps_line`, the flusher's empty-pass rule and the bounded-copy tests drift.
**Avoid:** one shared "after a published cap step" helper for both modes. Print the trace line after the hold: `g.notes.push(line)` (as `destroy_steps` does at 2461-2463).

### Pitfall 4: The `off` mode changes the old behavior
**What goes wrong:** the `GiveUp` path must keep today's exact results: site A and D return EIO (D pushes a note), B returns `Err(EIO)` that `write_in_cell` only prints, C returns Ok and adds a note. `step_tries` counts once per call.
**Avoid:** keep the old code under `GiveUp`. The old tests, rewritten for `off`, guard it.

### Pitfall 5: A test counts forced drops and the policy interferes
**What goes wrong:** `drop_every(k)` counts calls of `forced_drop` (`steps_seen`). A locked step does not call it, so the sequence after a fallback shifts. Tests that assert `rebase_count` or exact drop numbers can change.
**Avoid:** with K = 3 only 3 consecutive forced drops reach the fallback. Existing uses are `drop_steps(1)`, `(2)`, `drop_every(3)` and the release/flusher paths that are not sites, so none reaches K = 3 (checked in "Existing tests" below).

### Pitfall 6: Site 3 is hard to reach
**What goes wrong:** the post-apply hard-cap loop runs only if the apply leaves the cost above the hard cap although the gate predicted it would not. The gate is `if cost_before > 0 && after > cap` (4153), so it is skipped when the overlay is empty. [VERIFIED: filesystem.rs:4153] `cost_after` copies the growth rule of `put` [VERIFIED: overlay.rs:248-268], so the prediction is exact for a non-empty overlay.
**Avoid:** reach it with an empty overlay (`cost_before == 0`) and one write bigger than `cap` (for example a 3 MiB write after a random-write switch, with `test_set_dirty_limit(256 KiB)`; `REBASE_STEP = 1 << 20` [VERIFIED: filesystem.rs:154], cap = `limit + limit/GROW_DIV + 2 * REBASE_STEP`). To force drops only for the cap steps and not for the earlier `to_overlay`, let the first rebase hook call set `test_drop_steps(1000)` (the hook runs in Phase B, before the Phase C `forced_drop`). [ASSUMED: this shape was not run; the executor must confirm with a probe first, and record the red observable on old code: `step_tries` +1 and `test_dirty_cost > cap` on return.]

### Pitfall 7: A reader of file A waits longer than before
This is the accepted cost of D-01 (readers of the same file, fsync, flusher step, release wait on the cell mutex during a fallback step). Say it in the doc comments and the stats text. It happens only after K drops.

### Pitfall 8: Rank checker panics on a new call path
**What goes wrong:** a debug build panics if a step calls something that takes a lower rank with the cell held (`Rename 2` commit lock, `Stripe 3`).
**Avoid:** the new locked calls (`get_inode`, `get_manifest`, `prepare_manifest`, `set_manifest_digest`, `overlay_base`) are the ones `destroy_steps`, `overlay_base` and `step_publish` already run under the cell. The `commit_lock` (rank `Rename`) is taken only in `begin_commit_with` and a GC path [VERIFIED: metadata/src/store.rs:1163, 1260]. Run the new tests in debug builds (D-11).

## Code Examples

### One site with the helper (shape only)

```rust
// Source: this research (not compiled). Site D, the stream/to_overlay arm.
let published = match first {
    Some((o, v)) => self.stream_step_with(g, &mut tries, o, &v, Some(o))?,
    None => self.to_overlay_with(g, &mut tries)?,
};
// tries.decide() inside the *_with helpers:
//   GiveUp   -> counts step_tries, returns Err(EIO)  (mode `off` only)
//   Locked   -> counts step_fallbacks, runs the locked twin, result is final
//   Unlocked -> run_step path as today; on Ok(false) tries.dropped() (steps_dropped++)
```

### Locked `to_overlay` (the new twin)

```rust
// Source: filesystem.rs:3180-3220 (the unlocked body) with Phase B inline.
let (base, base_len, old, digest) = match mode {
    StepMode::Unlocked => g.run_step(io)?,          // as today
    StepMode::Locked => io()?,                      // cell stays locked; no token; no forced_drop
};
if g.retired || (mode == StepMode::Unlocked && self.forced_drop(g.no_drop_hook)) { return Ok(false); }
// the generation / last_committed_root check stays (always true when locked)
```

### The old-code red test for EIO at the four sites

`test_drop_steps(n)` for n = 15 (control, green before and after), 16, 17, 1000 [CITED: ROADMAP SC1]. Use the observable that the old code changes (see D-09): site A the return value; site D the return value; site B the state on return (`test_dirty_cost(ino)` is the pending bytes of a stream, `step_tries`); site C the state on return (Pitfall 6). To drive only the drain steps (site B) and not the in-order push, set `test_drop_steps(1000)` from the push hook at its second call (the first drain step), because `forced_drop` is consulted in Phase C of each step in order.

## State of the Art

| Old approach | Current approach | Changed | Impact |
|--------------|------------------|---------|--------|
| `STEP_WAIT_MAX` 120 s wait for a token | wait on `Stall` (progress) | Phase 69 | The wait case is done; not in this phase. |
| `Tuning::slot_wait` | `Tuning::slot_stall` (no upload end) plus a 10 s hand-back for requests | Phase 70 | Bounds the store wait inside a locked step. |
| 16 drops then EIO | K drops then a locked step (default 3); `off` keeps 16 then EIO | this phase | |

**Deprecated/outdated:** the research docs `.planning/research/ARCHITECTURE.md` and `PITFALLS.md` quote old line numbers (3816, 4001, 3123, 5023). Use the lines in this file.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Site 3 (post-apply loop) is reached by an empty overlay plus one write larger than the hard cap, and `test_drop_steps(1000)` set from the first rebase hook drops only cap steps. | Pitfall 6 | The test for site C needs another shape. Probe first. |
| A2 | Adding `self.run_push_hook()` at the end of `overlay_base` is enough for a deterministic inline `fsync` inside `to_overlay` Phase B (the push hook is re-entered by the flush; an `AtomicBool` guard stops recursion). | What really drops steps | The executor may need a second seam. Low risk (additive, test-only). |
| A3 | `scripts/safety/deadlock.sh` passes `STRESS_DROP_EVERY` through the environment to `long_run` (its `DEFAULTS` list names six variables; the script text I read does not show the rest). | Validation | Run `long_run` directly in release instead. |
| A4 | The Linux Docker suite and the Safety `coverage` job stay green with the new code and tests (not run here). | Validation | Add tests for uncovered new lines. |
| A5 | No `Config { .. }` struct literal outside `config.rs` is broken by the new `write` field. (I did not grep all of `crates/`.) | Policy and wiring | A compile fix. |

## Open Questions (for the orchestrator and the planner)

1. **D-10 as written cannot be met.** "Real install drops each optimistic step, red on old code (EIO after 16)" is not possible: a real install drops one step at most, and the append and `has_content` steps are not droppable by an install at all (see the mover table). Suggested wording for the plan: the real-contender test proves "a real fsync mid-step gives one counted drop and no EIO, and with `After(1)` it drives the locked path; the red evidence for EIO comes from `test_drop_steps` and from the harness with `drop_every` (red on old code)". **The owner may want to hear this: it means the production value of the fallback is mostly a safety net.** The locked decisions D-01..D-12 are otherwise kept.
2. **D-09 line "the real flush-install test covers the `run_step`-only steps" is wrong for the append size read and `has_content`** (they check `generation`, which a flush does not move). Cover their locked twins with the injected policy `AlwaysLocked` (a fake `StepPolicy`) and run existing content tests (a mix of `lock_free_io.rs` shapes) under it. That also gives a cheap broad regression.
3. **Counter home.** This research chooses `BusyCounters` (two fields, kept out of `BusySources`). Phase 71 (other worktree) may also edit `busy.rs`; put the two fields at the end to keep the merge small.
4. **Names (owner questions, built as named):** key `write.step_fallback`; env `SLICEFS_WRITE_STEP_FALLBACK`; flag `--step-fallback` on `slicefs mount`; JSON `live.steps_dropped`, `live.step_fallbacks`; text rows `Steps dropped`, `Step fallbacks`.
5. **K upper bound.** None needed. Use `u32` so a huge value parses; the check refuses 0 only (D-05).
6. **Should the locked stream step run the push hook?** `stream_step_in(as_step = false)` does not (`run_push_hook` is inside the `as_step` branch, 3301-3304). A test that wants to park a locked *stream* step has no hook; use the rebase hook (cap step) for the spike, or add the hook call for the fallback caller only (not for `destroy`).
7. **Mount record / report keys.** `report.rs` `MOUNT_KEYS` lists mount-record keys; adding `write.step_fallback` there is optional. Not required by STEP-01..03.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | all tests | yes | cargo 1.95.0-nightly (2026-01-30) | `RUST_STABLE=stable` for the gates |
| Rust 1.100.0 stable | clippy, model gates | pinned in `safety.yml`; installed by `need_toolchain` [VERIFIED: toolchains.sh] | 1.100.0 | none needed |
| python3 | `docs-check.py` | yes | 3.9.6 | none |
| Docker | Linux suite, coverage | yes | 29.8.2 | skip, run the Safety workflow instead |
| gh | PR checks | yes | 2.102.0 | none |

**Missing dependencies:** none. (I ran no build; "prefer grep over builds".)

## Validation Architecture

### Test Framework

| Property | Value |
|----------|-------|
| Framework | `cargo test` (libtest), `ManualClock` virtual time; stress harness `slicefs-cli/tests/stress_harness.rs`; coverage via the Safety workflow |
| Config file | none; floor `95.00` in `scripts/safety/coverage-floor.txt` [VERIFIED: file text `95.00`] |
| Quick run command | `cargo test -p slicefs-cli --test step_fallback` (new file) and `cargo test -p slicefs --lib step_ stats:: config:: store_host::` |
| Full suite command | `cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli`; `scripts/docker-linux-test/run.sh test` |

### Phase Requirements -> Test Map

| Req | Behavior | Test type | Command (names are suggestions) | Exists? |
|-----|----------|-----------|----------------------------------|---------|
| STEP-01 / SC1 | each site returns success with `test_drop_steps` 15, 16, 17, 1000 (A and D: return value; B and C: state on return) | unit + integration (red on base for 16/17/1000) | `cargo test -p slicefs-cli --test step_fallback sites_` | Wave 0 |
| STEP-01 | a real store error still gives its errno through the locked step (`test_fail_steps(1)` for the cap twin; `MemShared::fail_writes` / `fail_reads` in the `rig()` of `patient_wait_tests` for stream and `to_overlay`) | unit | `cargo test -p slicefs --lib patient_wait_tests::step_fallback_` | Wave 0 |
| STEP-01 / SC2 | `off` keeps EIO at 16 and `step_tries` +1 (rewrite of `sixteen_dropped_stream_steps_give_eio`, build the fs with `Off`); default policy writes through | regression | `cargo test -p slicefs-cli --test lock_free_io sixteen_dropped` | exists, must change |
| STEP-01 | policy is a trait; a counting fake and `AlwaysLocked` run the same shapes; `AlwaysLocked` covers the append / `has_content` / `prepare_manifest` twins | unit | `cargo test -p slicefs-cli --test step_fallback policy_` | Wave 0 |
| STEP-01 | config key from flag, env, TOML; `0` and text refused; default 3; `App` -> fs policy (template: `the_stall_limit_of_the_config_reaches_the_file_system`, mount.rs:2988) | unit | `cargo test -p slicefs --lib config:: mount::tests::the_step_`; `cargo test -p slicefs-cli --lib config_file:: cmd::mount::` | Wave 0 |
| STEP-01 | later mount with another value is refused (`store_options`) | unit | `cargo test -p slicefs-cli --lib cmd::mount::` | Wave 0 |
| STEP-02 | both counters rise (write with `test_drop_steps`; count 3 and 1 with K = 3); text rows; JSON keys under `live`; old client parse | unit + e2e (in-process mount + `live_stats`) | `cargo test -p slicefs --lib stats:: store_host::`; e2e in `store_host` style (template store_host.rs:1130-1170) | Wave 0 |
| STEP-03 / SC4 | a read of file B finishes while A holds a locked step (parking hook); a read of A and a queued commit end after the release; with a held store the locked step ends at the stall limit | integration (spike) | `cargo test -p slicefs --lib patient_wait_tests::step_fallback_spike_` | Wave 0 |
| STEP-03 | real fsync inside `to_overlay` Phase B: one counted drop, no EIO, content right; `After(1)` -> one fallback | integration | `cargo test -p slicefs-cli --test step_fallback real_fsync_` | Wave 0 (needs the push-hook seam in `overlay_base`) |
| STEP-03 | writer + fsync + release loop with `drop_every` 1 and 3, debug build (rank checker on), manual clock | stress, in the default suite | `cargo test -p slicefs-cli --test stress_harness short_` (add `short_one_file_drops` cases) | Wave 0 |
| STEP-03 | no deadlock / no EIO over a long run | stress by hand, release | `STRESS_DROP_EVERY=1 STRESS_MODE=one-file STRESS_THREADS=8 STRESS_SECS=20 cargo test --release -p slicefs-cli --test stress_harness long_run -- --ignored --nocapture`, and `=3` | exists |
| all | the whole write suite under `AlwaysLocked` | regression | a `step_fallback` test that runs the `lock_free_io` shapes with the fake | Wave 0 |
| mutation | each break below turns a named test red | manual log | see "Mutation checks" | Wave 0 |

### Existing tests that encode the old rule

- `crates/slicefs-cli/tests/lock_free_io.rs:700` `sixteen_dropped_stream_steps_give_eio` [VERIFIED]: it drives `test_drop_every(1)` and expects `Err(libc::EIO)` and `step_tries + 1`. Under the default (fallback on) the write succeeds with `steps_dropped == 3`, `step_fallbacks == 1`, `step_tries` unchanged. **Rewrite, do not delete:** keep this test, build its fs with `Off` (`let (mut fs, _dir) = fresh_fs(); fs.set_step_policy(..Off..)`), and add a twin that asserts success under the default.
- It also compares `BusySnapshot { step_tries: before.step_tries + 1, ..before }` (line 713). With the new fields `steps_dropped` moves by 16 in `off` mode, so add `steps_dropped: before.steps_dropped + 16` to that expected value.
- Tests that use drop hooks but do not reach K = 3 in a row, so they stay green: `lock_free_io.rs:404` (`drop_steps(2)`, rebase_cell), `:550` (`drop_every(3)`, 4 writers, cap steps: drops are never 3 in a row), `:817` (`drop_steps(1)`), `:1165` (`drop_steps(2)`, release), `:1199` (`drop_every(1)`, release: `finalize_steps`, not a site), `flusher_tests.rs:378` (`drop_every(1)`, `flush_pass`: `rebase_cell`), `lock_wait_rows.rs:344, 375` (`drop_steps(1)`). Run them as a check, do not change them.
- `stats.rs:812` literal and `store_host.rs:1153-1168`, `handlers.rs:1175-1184`: compile or key-count edits as listed above.
- No unit test in `filesystem.rs` itself uses a drop hook (grep: only the definitions).

### Sampling Rate

- **Per task commit:** the named tests of the task, plus `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict` when a test or wait is added.
- **Per plan:** `cargo test -p slicefs -p slicefs-cli` (the four crates for the whole phase), `PATH="$HOME/.cargo/bin:$PATH" RUST_STABLE=stable scripts/safety/clippy.sh`, the mutation log of the plan.
- **Phase gate:** the commands Phase 70 used [CITED: 70-07-PLAN.md Task 3]: `~/.cargo/bin/cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli`; `~/.cargo/bin/cargo check --workspace --all-targets`; `RUST_STABLE=stable scripts/safety/clippy.sh` (toolchain pinned 1.100.0 in `safety.yml`); `RUST_STABLE=stable scripts/safety/model.sh` (loom models of `chunk-store` and `slicefs`; no new sync primitive here, but `slicefs` code changes, so run it); `scripts/time-inventory.sh --gate`; `bash scripts/storage-inventory.sh --gate`; `scripts/fault-ledger.sh --strict`; docs: `python3 -I scripts/docs-check.py selftest`, `... pages docs/user/*.md README.md`, `... index`, `... facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`, `... facts docs/user/reporting-bugs.facts docs/user/reporting-bugs.md`, `cargo build -q -p slicefs-cli && python3 -I scripts/docs-check.py commands target/debug/slicefs`, `bash scripts/release/make-notes.sh --self-test`; the Linux suite `SLICEFS_TARGET_VOL=<vol> scripts/docker-linux-test/run.sh test` (background, bounded); the Safety workflow on the pushed branch with `COVERAGE floor=95.00 result=ok`; `gh pr checks N` exits 0. The `deadlock.sh` gate (`scripts/safety/deadlock.sh`, parking_lot cycle detector with the harness) adds value here; try `STRESS_DROP_EVERY=3` first (A3).
- **Max feedback latency:** quick set under 120 s.

### Wave 0 Gaps

- [ ] `crates/slicefs/src/` policy module (or inside `filesystem.rs`): `StepPolicy`, `StepDecision`, `Off`, `After`, `AlwaysLocked`, a counting fake, `set_step_policy`.
- [ ] `crates/slicefs-cli/tests/step_fallback.rs`: the site tests (A-D), the policy tests, the real-fsync test, the broad `AlwaysLocked` regression.
- [ ] The push-hook seam in `overlay_base` (and for the size-0 truncate step) for the real-contender test.
- [ ] `short_one_file` cases with `drop_every` 1 and 3 in `stress_harness.rs`.
- [ ] Red logs on the base commit for each criterion test, saved in the phase folder (as Phases 69 and 70 did: `69-01-red-*.log`, `70-01-red-*.log`).
- [ ] Framework install: none.

### Mutation checks (owner rule 2026-12-25; method of `69-04-mutations.log`)

Method: tree under `crates/` clean; apply one break; run one named test with `--exact`; "RESULT Mn: red" only if the build worked, exactly one test ran, it FAILED with a panic and the exit is not 0; restore with `git checkout`; log the diff and output in `.planning/phases/72-*/72-0N-mutations.log`. Suggested breaks: (M1) `dropped >= after` -> `>` ; (M2) `Fallback` always `Unlocked` (skip the locked path); (M3) `Off` mapped to `After(3)`; (M4)-(M7) remove the fallback at each of the four sites (one break per site, each turns that site's test red); (M8) skip `steps_dropped` add; (M9) skip `step_fallbacks` add; (M10) count `step_tries` in `After` mode; (M11) locked step still calls `forced_drop`; (M12) locked cap step skips `save_steps`; (M13) `App` ignores `write.step_fallback`; (M14) `store_options` omits `--step-fallback`; (M15) `LiveStats` skips the two keys; (M16) text rows omitted; (M17) `0` accepted by the parser; (M18) `Ok(false)` from a locked step loops instead of erring.

## Security Domain

`security_enforcement` is not set to false in this phase's inputs; included.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | - |
| V3 Session Management | no | - |
| V4 Access Control | no | - |
| V5 Input Validation | yes | `parse_step_fallback` refuses `0`, empty and non-numeric text; the same parse for flag, env and TOML (one `Key` row); `ConfigBuilder::build` rechecks. No value is a path or a command. |
| V6 Cryptography | no | - |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| One slow store call holds a cell lock and starves same-file readers (availability) | Denial of service | Only after K drops; bound by the engine stall (60 s) and the 10 s hand-back; counted in `step_fallbacks`; per-file only; documented. |
| Bad config value that disables the guard | Tampering | `off` is explicit and keeps today's behavior; `0` is refused. |
| Counter output leaks data | Information disclosure | Two integers only. |

## Sources

### Primary (HIGH: read this session)
- `crates/slicefs/src/filesystem.rs` (sites, steps, `flush_cell`, `lock_cell`, `flush_step`, `finalize_steps`, hooks, `steps_line`).
- `crates/slicefs/src/{fuse_callbacks.rs, handlers.rs, oplog.rs, retry.rs, pool.rs, config.rs, app.rs, mount.rs, stats.rs, store_host.rs, ctl.rs, follow.rs, flusher.rs, overlay.rs, lib.rs}`.
- `crates/chunk-store/src/{sync.rs, lib.rs}`; `crates/storage-engine/src/{busy.rs, writer.rs, store.rs}`; both `Cargo.toml` dependency lists; `crates/metadata/src/store.rs` (lock ranks).
- `crates/slicefs-cli/src/{cli.rs, config_file.rs, cmd/mount.rs}`; tests `lock_free_io.rs`, `flusher_tests.rs`, `lock_wait_rows.rs`, `stress_harness.rs`, `common/mod.rs`; `patient_wait_tests.rs` (rig, `slow_mount_on`).
- `scripts/safety/*.sh`, `scripts/fault-ledger.sh`, `scripts/docs-check.py`, `.github/workflows/safety.yml` pins; `docs/user/config.md`, `docs/user/README.md:228`.

### Secondary (CITED: planning documents)
- `.planning/research/ARCHITECTURE.md` Design 3; `PITFALLS.md` 7, 8, 14, 15, 21; `FEATURES.md` "#655 contention"; `70-VALIDATION.md`, `70-07-PLAN.md`; `69-04-mutations.log`; `67-VERIFICATION.md`.

### Tertiary
- None. No web source was used (this is a code-reading phase; no external library).

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new dependency.
- Architecture (locked twins, policy, wiring): HIGH, each piece read in the code.
- Lock-cycle verdict: HIGH (rank order, crate dependency lists, gate structure read).
- Real-contender limit (no 16-chain): HIGH from reading every mover; the one-drop test shape is MEDIUM (seam A2 not built).
- Pitfalls: HIGH except site 3 reach (A1).

**Research date:** 2026-12-29
**Valid until:** until Phase 71 merges into the same files (line numbers move); re-locate by function name.
