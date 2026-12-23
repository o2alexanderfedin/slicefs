# Architecture Research

**Domain:** Deduplicating FUSE file system (Rust), milestone v2.10 "Writes do not fail under load": how write, release, replay, commit and the pack writer wait instead of fail (#170, #655, #422, #734).
**Researched:** 2026-12-22
**Confidence:** HIGH for what the code does today (read directly, file:line below). MEDIUM for the designs (they follow from the code; nothing is built or measured). One claim is LOW until Phase A measures it: the cause of the 45.6 s commit in #170.

**Rule from the coordinator (replaces "no time bound"):** a wait must still end. It waits as long as the store makes progress. It ends with an error only after a set time with no progress (a stuck disk, a lost S3 link). The time is measured on the injected `Clock`. The existing 60 s (`STORE_BUSY_RETRY_MAX`, filesystem.rs:297) is the limit. A fixed wall-clock limit on a store that still makes progress goes away.

## Finding 1: the four issues share two causes

| Cause | Where | Issues |
|-------|-------|--------|
| C1. A wait has a fixed time from its start, not a time since the last progress. It then turns into EIO or `Busy`. | engine `slot_wait` (writer.rs:1860); `STEP_WAIT_MAX` (filesystem.rs:284, 741); the request deadline `REQUEST_MAX` (request.rs:31); `limit_at` of the park (retry.rs:673, 704); `busy_retrying` / `handle_write_retrying` (handlers.rs:563, 603); `THROTTLE_WAIT` 200 ms (filesystem.rs:188) | #734, #422, #170, #655 (wait case) |
| C2. A wait sits where a retry is not possible or not wired: the release has taken its handle before it finalizes, replay calls `handle_write` and `handle_release` with no retry, and a commit loses the busy mark when its error becomes a `MetaError`. | filesystem.rs:4352, 2223; oplog.rs:386, 398; commit_timer.rs:121, 127; metadata `MetaError::Corrupted(format!(..))` | #422 |
| C3 (only #655 and #170). Optimistic steps have no fallback, and the dirty budget is soft. | filesystem.rs:3816 `STEP_TRIES`; 4095-4110 `throttle_write` | #655, #170 |

So one primitive (a progress watch, "Stall") fixes C1 in all places. C2 is a set of small plumbing changes. C3 needs its own two designs. After the engine wait is cured (#734), the error `Busy` means "stalled", and the mount-side busy retry shrinks to a classification step.

## Finding 2: every fixed limit that can end a wait with EIO or Busy

| # | Limit | Where | Disposition |
|---|-------|-------|-------------|
| 1 | `slot_wait` 10 s, from the first turn | writer.rs:1860-1863; store.rs:322, 429 | Becomes `slot_stall`: no upload ended for the limit. Default 60 s. |
| 2 | `STEP_WAIT_MAX` 120 s | filesystem.rs:284, 741 | Delete. The slice rule (no progress) stays and uses `Stall`. |
| 3 | `STEP_WAIT` slice 15 s, "above the 10 s store wait" | filesystem.rs:280, 731-743 | The invariant "every store wait ends in 10 s" breaks when engine waits go to 60 s. The waiter must use the stall limit and read the store progress too (see Phase C before D). |
| 4 | `REQUEST_MAX` 120 s total per request | request.rs:31; `wait_step` 721, 738; `gate_shared_bounded` 2449; `hold_shared_until` 2554; `busy_retrying` 603 | Becomes a sliding deadline: it moves forward when a wait sees progress. |
| 5 | `limit_at` = start + `store_busy_limit` | retry.rs:673, 704; `Req` limit in `retry_loop` | Replace by a `Stall` on store progress. |
| 6 | `handle_write_retrying`, `busy_retrying` window | handlers.rs:563, 598 | One generic blocking `retry_busy` on `Stall` (replay, harness, commit). |
| 7 | `STEP_TRIES` 16 (4 sites) | filesystem.rs:3816, 4001, 3123 (`drain_lined_up`), 5023 (`setattr` size) | Fallback after K drops (Phase F). The hard EIO goes away. |
| 8 | `THROTTLE_WAIT` 200 ms then admit | filesystem.rs:188, 2495-2535 | Becomes stall-bound, with a hard global credit (Phase G). |
| 9 | `SUBMIT_WAIT` / `DRAIN_WAIT` 200 s | pool.rs:47, 52 | Already progress-based. Restate the bound (below). |
| 10 | park space wait "ends at the request deadline" | retry.rs module doc, `RetryPark::park` | Follows #4 (sliding deadline). |

Not changed: `STEP_TRIES`-like guards that protect memory (`REBASE_TRIES` 2, `FINAL_TRIES` 8). They never give EIO.

**Restated pool bound (pool.rs:43-46).** Today the 200 s limit relies on a sum: `REQUEST_MAX` 120 s + one store wait 10 s + throttle 0.2 s = 130.2 s. With sliding deadlines no sum exists. The new invariant: each wait of a request job ends at most `stall_limit` after its last progress, and each wait that sees progress ticks `pool::tick()`. So `SUBMIT_WAIT > 3 x stall_limit` (200 s > 180 s). Config validation asserts it. A pool with no tick for 200 s then means a wait that does not see progress, which is a bug, and the abort is right.

## Standard Architecture

### System overview

```
FUSE request thread / pool worker                      Other callers (no park)
  throttle_write (no lock)  ──────────────┐             seed, CLI, harness, replay,
  serve: gate SHARED ─ cell lock(unlock    │             commit timer, ctl, destroy
          during steps) ─ chunk store put  │                        │
                                           ▼                        ▼
            ┌──────────────────────── ChunkStore (chunk-store) ───────────────────────┐
            │ with_writer: engine slot READ lock (held across the put)                │
            │ progress(): store-wide count (NEW)   busy mark set at the source (NEW)  │
            └─────────────────────────────────┬──────────────────────────────────────┘
                                              ▼
            ┌──────────────────────── Writer (storage-engine) ────────────────────────┐
            │ store_in: wait on Core.slot condvar; flight lock released while it waits │
            │ Core.done (NEW, +1 per upload end, ok or error)  Stall (NEW, pure)       │
            └──────────────────────────────────────────────────────────────────────────┘

Parked requests (retry.rs): one thread, per-inode FIFO, payload <= QUEUE_BYTES 8 MiB.
  Each item holds a Stall (NEW) instead of limit_at; each attempt runs serve() again
  (gate released between attempts).
```

### Component responsibilities

| Component | Responsibility | New / modified |
|-----------|----------------|----------------|
| `storage_engine::Stall` | Pure no-progress detector: `new(now, seen)`, `observe(progress, now) -> bool`, `left(now)`. Same shape as `pool::Watch` (pool.rs:120), but in the crate that has `Clock`. | NEW (storage-engine) |
| `Core.done` counter + `Writer::progress()` | Monotonic count; `Core::upload` (writer.rs:3049) adds 1 under the flight lock before `notify_all` (3075). | NEW |
| `ChunkStore::progress()` | Passes the writer count up (chunk-store/engine.rs). | NEW |
| `chunk_store::note_busy()` / `take_store_busy()` | The thread-local busy mark moves from slicefs (filesystem.rs:338-370) into chunk-store, set where `timed_out` (lib.rs:56) builds the error. Slicefs functions stay as thin wrappers. | MODIFIED (moved) |
| `Tuning::slot_stall`, `Tuning::slot_yield` | `slot_stall` replaces `slot_wait`; `slot_yield: Option<Duration>` (default None; the mount sets 10 s). | MODIFIED (store.rs:322, 429) |
| `Writer::store_in` | One wait loop for all three branches (background large, backpressure, ordinary), each on `Stall`. | MODIFIED (writer.rs:1798-1867) |
| `request::Deadline` | `at` becomes a shared atomic; `extend()` moves it forward; `request::progress()` extends the current scope. | MODIFIED (request.rs:36-80) |
| `CellGuard::wait_step` | Delete `STEP_WAIT_MAX`; input of `Stall` = step token progress + `content.progress()`; on seen progress call `request::progress()` and `pool::tick()`. | MODIFIED (filesystem.rs:712) |
| `retry::Item` | `limit_at` replaced by a `Stall`; the park clock reads `fs.content().progress()`. | MODIFIED (retry.rs:111-141, 659) |
| `handlers::retry_busy<R>` | One generic blocking retry (merges `handle_write_retrying` and `busy_retrying`). | MODIFIED (handlers.rs:558-630) |
| `SliceFsFilesystem::finalize_released(ino)` + `release_detach(fh)` | Splits `release_logged` into a once-only detach and a repeatable finalize. | NEW (filesystem.rs near 4333) |
| `commit_timer::commit_retrying` | Whole-commit retry on `Stall`; the gate and head lock per attempt rules below. | NEW (commit_timer.rs) |
| `StepPolicy` trait + `Optimistic` / `Fallback{after}` | The #655 strategy (DI, owner rule). | NEW (filesystem.rs, config) |
| `Admission` trait + `SoftThrottle` / `CreditGate` | The #170 write throttle strategy (DI). | NEW (flush ctl) |
| `stats` counters | `steps_dropped`, `step_fallbacks`, `busy_waits`, `stall_exits`, EIO source counters, gate-hold timers. | MODIFIED (stats.rs) |
| Config key `stall_limit` | One key (flag, env, TOML) with default 60 s. It feeds `slot_stall`, the park, the request deadline, throttle and the retry loops. | NEW (config.rs, app.rs) |

## Shared primitive: `Stall`

```rust
// storage-engine, next to Clock/SliceScope (store.rs:133). Pure, no I/O, no atomics.
pub struct Stall { seen: u64, since: Duration, limit: Duration }
impl Stall {
    pub fn new(progress: u64, now: Duration, limit: Duration) -> Stall;
    /// A change of `progress` moves `since` to `now`. True only when `limit` has
    /// passed since `since`.
    pub fn observe(&mut self, progress: u64, now: Duration) -> bool;
    pub fn left(&self, now: Duration) -> Duration; // for the condvar slice
}
```

`pool::Watch` (pool.rs:134) can delegate to it later; do not touch it in v2.10 (it has loom models).

**Progress sources (all monotonic counts; a watch adds the ones it needs):**

| Source | What moves it | Who reads it |
|--------|---------------|--------------|
| `Core.done` (store-wide) | An upload ends, ok or error (writer.rs:3049-3076). One pack per end. | engine `store_in`; park items; `wait_step`; gate wait; throttle. |
| Step token progress (`StepToken::progress`, filesystem.rs:625) | Puts and reads of the holder thread (thread-local `with_progress`, chunk-store lib.rs:112). | `wait_step`. |
| `FlushCtl::freed_bytes`, `save_steps` (filesystem.rs:3255) | The flusher or a writer publishes a step. | throttle (Phase G). |
| `pool::Progress` ticks | A job ends, a step wait sees movement. | pool watch (unchanged). |

Why a store-wide count is needed: `with_progress` is thread-local, so it counts only the puts of the calling thread. A put that waits for a slot needs the uploads of other threads (writer.rs:1838 counts packs of all putting threads).

**Granularity limit (MEDIUM).** `write_shared` (writer.rs:3111, storage-s3/src/shared.rs:233) is one call per pack, so `Core.done` moves only when a pack is fully written. One pack of 8-16 MiB that needs more than `stall_limit` looks stuck (about 130-270 KiB/s at 60 s). Mitigation: document the key; validate it is above the slowest supported pack time; optional later work is a part-level tick from the backend (S3 multipart parts, chunked local write). Do not add it in v2.10 unless Phase A shows a real case.

## Design 1: #734, the writer's slot wait (storage-engine)

**Answer to the question.** The 10 s limit is not needed for lease or crash safety. It is the old-store rule that plan 41-28 ported (41-28-PLAN.md line 151: "maps every upload slot busy for the limit to the same StoreWaitTimeout"). Evidence:

- Large packs with `background_uploads` (writer.rs:1852), `wait_for_slots` (writer.rs:1280) and `flush` already wait with no limit.
- The wait drops the `opens` lock (1839) and waits on the `Core.slot` condvar, which releases the flight lock (2007). Nothing the lease needs is held.
- Renewal is a separate thread (`RenewThread`, lease.rs:4-5) that takes `held` and calls `swap` (writer.rs:2209-2222), and `with_writer`'s read lock (engine.rs:501), a shared lock. It does not wait for a slot.
- If the lease is lost, each upload ends with `LeaseLost`, which wakes the waiters (`notify_all`, 3075); a waiter claims the failed pack and returns the error (1999-2004).
- The pack number sits in `writing` only until its write ends (2106 area, 3112); a long wait changes only `State::floor`, which keeps more data, never less.
- One real effect: the put holds the engine slot read lock (engine.rs:501) while it waits, so `close()` (unmount, engine.rs:849 `slot.write()`) waits for it. With the stall limit that wait ends.

**Design.**

1. `store_in` (writer.rs:1816-1866): replace the `deadline` variable by `let mut stall = Stall::new(core.done(), now, t.slot_stall)`. In each turn read `core.done`, call `observe`, and return `Error::Busy(t.slot_stall)` only when it says stalled. Use the same loop for the `background` and `slot_backpressure` branches (today unlimited, 1853-1856), so no call hangs on a hung backend call. Slice length is `stall.left(now)`, through `SliceScope` as now (1865 area), so a `ManualClock` test advances it.
2. `Tuning::slot_stall` replaces `slot_wait` (store.rs:322, 429). Default 60 s from `Config::stall_limit`. Migrate the tests that set `slot_wait`.
3. `Tuning::slot_yield: Option<Duration>` (default `None`). With `Some(d)`, a put that waited `d` for a slot returns `Error::Busy(d)` even though progress is seen, so a caller that has a park gives its thread and its commit gate back. The mount sets it to 10 s (today's value) in `Options` through `App`. This is not a failure: the park keeps waiting while the store makes progress. Without it, `--workers 1` (macOS default before v2.7, still the Linux/low-CPU case) would block the only reader thread for up to 60 s.
4. `chunk_store::map_err` (engine.rs:229) is unchanged. `timed_out` (lib.rs:56) now also sets the thread-local busy mark.

**Tests (virtual time, ManualClock).** A fake backend in the style of `conformance/counting.rs:190` whose `write_shared` blocks on an event: (a) uploads that end every 59 s for 10 rounds: no `Busy`, total time 590 s; (b) no upload ends: `Busy` at exactly `slot_stall`; (c) lease lost: waiter returns `LeaseLost`; (d) `slot_yield` returns `Busy` at 10 s with progress. Each fails on today's code (a fails at 10 s).

## Design 2: #422, release, replay, commit

**Premise.** After Design 1, a `Busy` from the engine means "stalled for `stall_limit`" or "yielded after `slot_yield`". Release, replay and commit need: (a) a way to try again after a yield, (b) a stop rule that is the same `Stall`, (c) a retry that is correct for their state.

### 2a. The wait primitive (decision: one shared function, two forms)

- Blocking form: `handlers::retry_busy<R: Retry>(fs, what, attempt)`. It merges `handle_write_retrying` (handlers.rs:558) and `busy_retrying` (598). It uses `Stall` over `fs.content().progress()`, starts the `Stall` before the first attempt, sleeps with `request::pause` on the mount clock, and holds no lock while it sleeps (the debug assert at handlers.rs:582 stays). Users: replay, the S7 harness, the commit timer, ctl commit, the destroy path.
- Park form: `retry_or_park` (retry.rs:659) keeps its shape. `Item.limit_at` becomes a `Stall`; `Item::deadline` becomes the sliding deadline. The park already holds the attempt in a closure and sends the reply from the retry thread. Reuse it for release.

Why not one function: the park is for request threads (reply must go out after the thread returns, memory bound by `QUEUE_BYTES`). Replay and commit have their own thread and no reply, and a park would add a queue with no benefit. Both forms share `Stall` and the busy mark, so there is one stop rule and one set of counters.

### 2b. Release (the hard part)

`release_logged` (filesystem.rs:4333) does `take_handle(fh)` (4352), then `release_write` -> `leave` decrements `write_handles` (2223) -> `finalize` (2259). A second call finds no handle and returns `Ok(())` with the cell still dirty (the cell then waits for the next open, a commit cut, or destroy). Wrapping `handle_release` the way `handle_flush` is wrapped (`busy_retrying`, handlers.rs:344) is therefore wrong.

Design: split into
- `release_detach(fh) -> Option<Handle>`: `take_handle` and, at the end of the finalize, `uncount` (done once, in the first attempt).
- `finalize_released(ino) -> (Result<(), i32>, Option<Lsn>)`: lock the cell; if `retired` -> `Ok`; if `write_handles > 0` -> `Ok` (a new writer owns it; the next last release finalizes, as `finalize_steps` already does at 2291); else run `finalize` (2259). `finalize_steps` is already restartable: an error leaves a dirty cell in the map, "no unstored byte is lost" (2253-2258), and each pass starts from the state.

`release_request` (fuse_callbacks.rs:143) becomes `retry_or_park(fs, park, "release", ino, 0, first, make_retry, done)`. First attempt: `serve(detach + finalize_released)`. Park attempt: `serve(finalize_released(ino))`. The gate is released between attempts. The request keeps `without_deadline` (PR #408), so the park item has `deadline = None` and only the `Stall` ends it. `done` ignores the result for the kernel (release reply is not seen by the app) and prints a line on a final failure; the dirty cell stays (data safe in RAM, write log replays).

Memory: a parked release has weight 0 and holds `Arc<Fs>` + ino; the count is bounded by open file handles. It is ordered in the per-inode FIFO (retry.rs rules), so a later `write` on the same inode waits behind it.

### 2c. Replay

Replay runs on the mount thread before the request threads (oplog.rs:221, mount.rs:315), no pool, no park. Use the blocking form:
- `Op::Write` (oplog.rs:386) -> `retry_busy(fs, "replay write", || handle_write(..))`. A busy `write_logged` applied nothing (the apply and the log record come after the step errors; write_in_cell swallows later step errors with `after_err`, filesystem.rs:3992), so a repeat is safe. `replaying` ignores `O_APPEND` (3790), so offsets are fixed.
- `Op::Release` (398) and `Replayer::finish` (293): use `release_detach` once, then `retry_busy(finalize_released)`. `finish` today ignores the error (`let _ =`); keep `Err` only after a stall and print the inode.
- `Op::Flush` already retries; give it the shared function so it gets the same stop rule.
- `bad("write")` / `bad("release")` stay for a real error (not busy) and for a stall.
- Do not use `without_deadline`: `request::deadline()` is `None` here already (no scope).

### 2d. Commit

Where the busy error is lost today:
- `commit_cut_begin_with` (filesystem.rs:4628-4633) maps a failed prefix flush to `MetaError::Corrupted(format!("cut: flush of open file {} failed: errno {e}"))`. The error text loses the type, but `note_store_busy` (filesystem.rs:2904) set the thread-local mark on the same thread, so `take_store_busy()` still works.
- Puts of the metadata crate (`begin_commit_with`, `finish_commit_outcome`) are not marked at all, because `note_store_busy` lives in slicefs. Fix: set the mark at the source in chunk-store (Design 1, item 4). Then every caller on that thread can ask `take_store_busy()` after an `Err`, whatever type the error became.

Retry unit = the whole `commit()` (commit_timer.rs:91). It is safe to run again: `begin_commit_with` failing, or the relog failing, drops `prepared` and "the commit is not made" (filesystem.rs:4722 comment); the timer already tries again at the next tick (30 s). So `commit_retrying`:

```
loop { take head lock?; commit(); on Err with busy mark -> release everything, pause, repeat while Stall says progress }
```

- Commit timer thread (commit_timer.rs:155): per attempt `hold_head` inside the loop; between attempts nothing is held.
- ctl `root commit` (ctl.rs:574-608): it holds the head lock across the request and the later tag (ctl.rs:584). Keep it, and retry only the `commit_now` call. The head lock is `Rank::Head` 0 and blocks only operations that move a ref; they wait at most one `stall_limit`. State this in `docs/user/limits.md`.
- Final commit at unmount (mount.rs, via `commit_now`): same function. Note `mount.unmount_limit` (v2.9) does not bound the final commit (#760); this design does not change that.

**Verification needed in Phase E (MEDIUM).** Whole-commit retry after a failed `commit_cut_finish_outcome` (gate already released, cut already made). The code comment says the commit is not made, but the second cut happens after relog records were written to the new log generation. Test with the in-process crash suite (`slicefs-cli/tests/crash_inproc/fault.rs:279` injects `write_shared` faults) before this phase ends.

### 2e. Exclusive-gate sections must put little

`commit_cut_begin_with` runs `flush_cell(FlushIo::Locked)` for each cell (4628) and `begin_commit_with` (4675) under the exclusive gate. A put there that needs a slot waits with the gate exclusive, and every request waits behind it (std `RwLock`, writer first). This is the leading suspect for the 45.6 s commit (LOW until Phase A measures `gate_wait_ms`, `hold_ms`, `begin_ms`, which the log already prints, commit_timer.rs:158, filesystem.rs:4742). Mitigation that is cheap and already half there: the pre-gate `content().sync()` (commit_timer.rs:104). Phase A adds a counter `slot_waits_under_exclusive_gate`. Phase G adds a pre-flush pass of the stream prefixes under the shared gate (as the flusher does) only if Phase A shows such waits.

## Design 3: #655, pessimistic fallback

**What can drop a step (verified from the code).** The comment at filesystem.rs:3817-3822 says only a forced drop, a retire or one fsync can drop 16 in a row. The full table:

| Mover of the state a step checks | Waits for the step token? | Drops which step |
|----------------------------------|---------------------------|------------------|
| Stream writer publish (`stream_step_in`, 3082; generation) | Yes (3828) | none (serialized) |
| Pending insert (3952) | Yes (only runs with no step in flight) | none |
| `to_overlay` publish (2964) | Yes | none |
| `setattr` size (5056) | Yes (5027) | none |
| `flush_cell` Phase C changes `last_committed_root` / `last_published_gen` (4829) | **No** (flush never waits for the token, doc at 4385, 655-660) | `to_overlay` Phase C (2946) and the `append` size step (3850) when a fsync or flusher flush installs meanwhile. Repeated fsyncs on other handles of the inode can drop many in a row: this is the real source of 16 drops, not only "once". |
| Overlay writers (`ov.write` moves `Overlay::generation`, overlay.rs:122-230) | **No**, unless `cap_writers > 0` (3869) | `rebase_unlocked` publish (3347). Harmless: `rebase_cell` stops after `REBASE_TRIES` 2 and returns `Ok` (3178). |
| Retire (last release) | n/a | any step; the writer then returns `EBADF` (3812), which is correct |
| Test hooks `drop_every`, `drop_steps` (1978) | n/a | any step |

So the EIO source in production is: `to_overlay` or the `append` step dropped by repeated flush installs (3816 `STEP_TRIES`), plus the wait case (`wait_step`, 741).

**Options compared.**

| Option | Mechanism | Verdict |
|--------|-----------|---------|
| A. Locked step | After K drops, run the same step with the cell lock held (`stream_step_locked` exists at 3022 for `destroy`; add `to_overlay_locked` and a locked size read). | **Choose.** Cannot livelock (the flush also needs the cell lock). No new protocol with the flusher or fsync. Bounded work: one step is at most the last 1 MiB block plus tree nodes (`overlay_base` 2977 puts no file data). Holds `Cell` (rank 4) and calls the store (rank 7): legal by the rank order (sync.rs:209-237); the engine front only forbids ranks >= `Store` (`assert_none_at_least`). |
| B. Priority ticket (generalize `cap_writers`, CR-01, 3869-3877) | Other mutators wait for the ticket holder's token. | Rejected: flush and fsync "never wait for the step token" (a stated property); changing it adds a new lock-order edge (fsync would wait for a step) and can block fsync behind a slow put. |
| C. One global publish token | One step in flight in the whole fs. | Rejected: serializes all files; the S7 writers scale today. |

**Design (A).**

1. `trait StepPolicy { fn mode(&self, drops: usize) -> StepMode /* Unlocked | Locked */ }`. Implementations: `Optimistic` (today: always `Unlocked`; at 16 drops the caller gives EIO; the "plain" implementation the issue asks for) and `Fallback { after: usize }` (default `after = 3`; a drop count K far below 16). Chosen once in `App`/`Config` (ADR 0002): key `write.step_fallback` = `off | <n>`. No globals, no `cfg`.
2. In `write_in_cell`, `drain_lined_up`, `setattr` size and `finalize_steps`, the step helper takes the mode. Locked mode skips `forced_drop` (as `as_step == false` already does, 3064) and counts `step_fallbacks`. It cannot be dropped: the cell lock excludes every mover in the table (retire needs the cell lock too).
3. The wait case: delete `STEP_WAIT_MAX` (284, 741). The remaining rule is the `Stall` on token progress plus store progress (Design 4, Phase C), and a waiter on a holder that makes progress never fails. The no-progress slice stays; it equals `stall_limit`.
4. Stats (done-when of #655): `steps_dropped`, `step_fallbacks`, `wait_step_stalls` in `stats.rs`.
5. Tests (ManualClock): `drop_steps(n)` forces `n` drops (the hook exists; Locked mode ignores it): with `after = 3` a write with `drop_steps = 100` succeeds and counters read 3 drops and 1 fallback. A holder whose token progress moves every 59 s: the waiter waits 10 rounds and succeeds; a holder with no progress: EIO at exactly `stall_limit`.

**Lock-order risk of the locked step.** The cell lock is held across a store wait (up to the stall limit if all slots are busy). Effects: reads of that file (they lock the cell briefly) and the flusher's step on that cell wait. The commit cut waits for the gate, not the cell, and the writer holds the gate shared, so there is no cycle (order Gate -> Cell, same as `commit_cut_begin_with`, which takes the gate first). Mitigation: the fallback runs after K drops only (rare), and the engine wait is the same stall wait as everywhere. Phase F adds a loom-free deadlock test with the debug rank checker (`sync::rank`) and the existing stress harness with `drop_every`.

## Design 4: #170, throttle against the dirty budget

**Why 124 MiB is above the 64 MiB budget (HIGH for the arithmetic, LOW for the exact run).** The budget is soft by design:

1. `throttle_wait` (filesystem.rs:2495) waits at most `THROTTLE_WAIT` 200 ms (188, 2524-2528), then returns `pay = true`.
2. `pay_budget` (4050) frees at most `max(added, REBASE_STEP)` per write, and only if it can step: `rebase_cell` skips when a step is in flight or `cap_writers > 0` and gives up after 2 tries (3178-3185), and `free_dirty` returns `Ok` with nothing freed (4294-4301). `after_err` swallows failures (3992). So the total can stay above the budget, and grows until the per-file hard cap.
3. The hard bound is per file: `hard_cap_of(limit) = limit + limit/GROW_DIV + 2 x REBASE_STEP` (filesystem.rs:807). With `--dirty-limit` min(32 MiB, budget) and 4 writers, the bound is about 4 x 31 MiB = 124 MiB. This matches `max_dirty_mib=124` of the S7 run (s7-memory-diagnosis-NOTES.md line 75).

So "dirty stays under 64 MiB" is not a property of the code. The bound today is `N_files x hard_cap`.

**What #170 already fixed:** PR #278 added the background write-log sync (Linux), which removed the `fsync` EIO on the io.max disk. The issue stays open for the slow-disk check and for the unexplained S7 items (4 EIO, 3 flusher errors, 45.6 s commit).

**Design.**

1. **Credit gate (replaces the soft throttle as an alternative implementation).** `trait Admission { fn admit(&self, cost: usize) -> Result<Admit, i32> }` with `SoftThrottle` (today's `throttle_write`, 4095; the "plain" one) and `CreditGate` (new; chosen by key `dirty.admission = soft | credit`; default `credit` after Phase G passes the A/B).
   - `CreditGate::admit`: with no lock held, wait while `dirty_total + reserved + cost > budget` (admit if `dirty_total == 0`, so a write above the budget cannot starve). On admit, `reserved += cost`; the cell guard subtracts it when `sync_dirty` moves the cost into `dirty_total` (filesystem.rs:765), so the sum is conservative for a short moment.
   - The wait is a `Stall` over (`freed_bytes`, `save_steps`, `content.progress()`). Progress -> wait again and `pool::tick()`. Stall (no byte freed, no store progress for `stall_limit`) -> `Err(EIO)` (a stuck store; documented in limits.md). `flags.pass_stuck` (2520) stays as an immediate "no room" signal and also returns `EIO` only after the stall, not at once, because a pass can be stuck for one failed step.
   - Bound after the change: `dirty_total <= budget + (workers x max write 1 MiB)` plus the unchanged per-file cap for one file that exceeds its limit by a single write. Memory per file stays bounded (the owner rule).
2. **Where it is called:** `write_job` (fuse_callbacks.rs:278-281) and the parked attempt (299) already call `throttle_write` before `serve`, with no lock held (the debug assert at 4096 stays). Replay and the harness use `Admit { pay: true }` as now.
3. **Flusher errors.** `flush_pass` (flusher.rs:218) counts a failed step as `pass_stuck`. With Design 1 a busy store gives a flusher error only after a stall, so the 3 flusher errors of S7 should disappear. Phase A must show their source first (a counter per source: slot `Busy`, step-wait, `request::expired`, gate deadline).
4. **Commit 45.6 s.** See 2e. Phase A measures it. If the gate-exclusive section waits for slots, Phase G adds the pre-flush pass.

**Deadlock check.** The waiting writer holds nothing (before the gate, rank stack empty). It needs the flusher to free bytes. The flusher takes the gate shared per step, then a cell lock. A commit waiting for the exclusive gate blocks the flusher only until the shared holders end, and those never wait for admission. So the chain writer -> flusher -> gate -> shared holders -> store ends without a cycle. The risk is starvation, not deadlock: the pool worker is blocked in `admit`. `--workers 1` blocks the only reader; that is the same as today's 200 ms wait but longer, so the wait ticks `pool::tick()` while progress is seen, and reads of other files stay blocked behind one worker only on `--workers 1`. State this in the limits page.

## Lock ordering and what each wait holds

Order (sync.rs:209-237): `Head 0 < Gate 1 < Rename 2 < Stripe 3 < Cell 4 < Short 5 < Apply 6 < Store 7`.

| Wait | Holds while it waits | Who frees it | Risk and rule |
|------|----------------------|--------------|---------------|
| Engine slot wait (`store_in`) | engine slot READ lock (`with_writer`, engine.rs:501); whatever the caller holds (gate shared on a request; gate exclusive in `commit_cut_begin_with`; `Apply` 6 under `begin_commit`; cell lock in a `Locked` flush) | an upload end on another thread (`Core.done`) | The `opens` and `flight` locks are dropped before it waits (1839, condvar at 2007). `close()` waits for the read lock to go (engine.rs:849): ends at the stall. **Rule:** no exclusive-gate section may wait on slots without a measurement (2e). |
| `wait_step` | nothing (cell unlocked, `unlocked()` 680) | holder's step end | Gate shared is held by the request (a commit that is queued blocks new requests, not this one). Rule from v2.2 stays: release the gate before any wait applies to *parked* waits; `wait_step` is an in-request wait, as today. |
| Park (retry thread) | nothing between attempts; each attempt re-takes the gate shared in `serve` | store progress | One retry thread: a blocked attempt (<= `slot_yield` 10 s) delays other parked items. Keep. |
| Replay / commit timer / ctl commit | no lock between attempts (ctl: head lock, rank 0, by design) | store progress | Pauses via `request::pause` with the rank-stack assert. |
| Throttle `admit` | nothing | flusher | See Design 4. |
| Locked fallback step | gate shared + cell (4) + store (7) | store | Rank-legal. Covered by the rank checker in debug builds. |

New rule to add to the lock doc: no wait of this milestone is allowed while holding `Rename`, `Stripe` or `Short` (none does today).

## Build order (phases and dependencies)

```
A evidence ──┐
B primitive ─┼─► C patient waiters ─► D engine wait (#734) ─► E release/replay/commit (#422)
             │                         │                        
             │                         └──────────────► G admission + commit put-light (#170)
             └────────────► F pessimistic fallback (#655)  (needs C only for the wait case)
```

| Phase | Content | Issues | Depends on | Why this order |
|-------|---------|--------|------------|----------------|
| A. Evidence and counters | Counters for each EIO source (slot Busy, `wait_step` stall or max, `request::expired`, gate deadline, `STEP_TRIES`), gate-hold timers, `slot_waits_under_exclusive_gate`, step stats. Rerun S7 (4 x 2 GiB, seed 1795492903707110156) in Docker Linux and keep the logs. No behavior change. | #170 (1, 2), #655 stats | none | Settles the 45.6 s and flusher-error causes before the fixes; the counters are the "done when" stats of #655 and the proof for every later test. |
| B. Primitive | `Stall`; `Core.done`, `Writer::progress`, `ChunkStore::progress`; busy mark moved to chunk-store; `Config::stall_limit` and validation (`SUBMIT_WAIT > 3 x`; waiter limit >= engine limit). Pure additions. | all | none | Everything else reads these. |
| C. Patient waiters in slicefs | Sliding `Deadline`; `wait_step` on `Stall` (delete `STEP_WAIT_MAX`); `retry_busy` generic; park items on `Stall`; gate wait on a progress count; `pool::tick()` where progress is seen. Engine not yet changed. | #655 (wait case), #422 (stop rule) | B | Must land before D: with engine waits up to 60 s, today's 15 s no-progress slice (filesystem.rs:731) would give a false EIO to every waiter of a slow holder. |
| D. Engine wait | `store_in` on `Stall`, all three branches; `slot_stall`, `slot_yield`; wire `slot_yield` 10 s in the mount `Options`. Docs: limits.md. | #734 | B, C | One cause, one code change, DST tests on a fake backend. |
| E. Release, replay, commit | `release_detach` + `finalize_released` + park; replay on `retry_busy`; `commit_retrying`; whole-commit retry crash test. | #422 | C, D | Needs the stop rule and the source mark. |
| F. Pessimistic fallback | `StepPolicy`, `after` key, locked variants of `to_overlay` and size read, stats, rank test. | #655 | A (stats), C (wait case) | Independent of D and E: can run in parallel with E. |
| G. Admission and close of #170 | `Admission` trait, `CreditGate`, A/B against `SoftThrottle`; pre-flush pass only if A shows gate-exclusive slot waits; the slow-disk Docker check (not `io.max`; a real or throttled device) and S7 rerun; close #170. Docs via `af:plain`. | #170 | A, C, D | Last, because it needs the measured causes and a store that waits properly. |

Phases D, E, F, G each add a test that fails before the change and uses `ManualClock` or events (the time-inventory gate `scripts/time-inventory.sh --gate` stays green).

## Patterns to follow

**Pattern: the wait loop takes its limit from progress, not from its start.**
```rust
let mut stall = Stall::new(core.progress(), clock.now(), limit);
loop {
    if stall.observe(core.progress(), clock.now()) { return Err(busy()); }
    wait_on_condvar(stall.left(clock.now()).min(SLICE));   // SliceScope: a ManualClock test steps it
}
```
**Pattern: DI strategy with a plain implementation** (`StepPolicy::Optimistic`, `Admission::SoftThrottle`): chosen once in `App`, counting fake in tests, A/B swaps the implementation (owner rule in #655).
**Pattern: restartable attempts** (flush, finalize, whole commit): the attempt leaves state as it was or finished; the wait wrapper never needs to know the step.

## Anti-patterns to avoid

- **Raising a number** (`STORE_BUSY_RETRY_MAX`, `slot_wait`, `STEP_TRIES`). Cause: a wait counts time from its start. Instead: `Stall`.
- **Wrapping `handle_release` in a retry** (second attempt returns `Ok` and the cell stays dirty). Instead: split detach and finalize.
- **Waiting with the exclusive gate** for slots (2e). Instead: pre-sync, pre-flush, measure.
- **Holding a lock across the pause** of a retry loop (except the documented head lock of ctl commit).
- **Counting store progress by the calling thread only** (`with_progress`) for a slot wait.
- **A second fixed bound under a progress rule** (for example keeping `STEP_WAIT_MAX`): it fails a writer that waits for a slow, live step.

## Scalability and memory

| Concern | Bound |
|---------|-------|
| Parked payload | `QUEUE_BYTES` 8 MiB (pool.rs:61), unchanged |
| Parked releases/flushes | weight 0; one per open handle; bounded by the fd table |
| Engine slots | `seals_in_flight` packs + `large_slots()` x (`max_object` + 102), unchanged (store.rs:240-262) |
| Dirty data (new) | `budget + workers x 1 MiB` with `CreditGate`; per-file `hard_cap` stays |
| Locked fallback step | one step: <= 1 MiB tail + nodes; no file-size term |
| `Stall` / counters | 3 words per wait; 1 atomic per store |

## Risks that need a human decision

1. **`stall_limit` default 60 s vs a slow single pack.** `Core.done` moves only at the end of a pack (8-16 MiB). At 60 s that is a floor of about 130-270 KiB/s. If a supported link is slower, part-level progress from the backend is needed (S3 parts, chunked local write). Owner call: accept 60 s as the documented floor, or add the part tick.
2. **EIO at a stall in `CreditGate`.** Today a writer never fails at the throttle (it pays and goes on). The credit gate needs an error at a true stall, or memory is unbounded. EIO is consistent with the other stalls; owner to confirm.
3. **`slot_yield`.** It keeps a 10 s number in the engine, but as a hand-back, not as a failure. If the owner wants no wall-clock number at all, drop `slot_yield` and accept a blocked request thread (mount unresponsive on `--workers 1` up to `stall_limit`).
4. **Format 11 and compat.** No on-disk change in this design. `Tuning`, `Config` and `limits.md` change only.

## Research flags for the roadmap

| Phase | Flag |
|-------|------|
| A | Needs a Docker Linux S7 run with the seed; the cause of the 45.6 s commit is unknown (LOW). Needs `/gsd-research-phase`-level measurement. |
| D | Check the backends (`storage/src/shared.rs:155`, `storage-s3/src/shared.rs:233`) for any hidden wait that the stall rule would hide; the part-tick option. |
| E | Whole-commit retry after a made cut: crash-suite proof required. |
| F | Standard patterns (locked variants exist at 3022); needs the stress harness with `drop_every` and the rank checker. |
| G | `CreditGate` semantics (reserve/release, fairness, `--workers 1`) need a short design review before code; A/B on a busy machine (owner rule: interleaved, no quiet-machine gate). |

## Sources

All HIGH (read from the repository at the commit `78f5d227`):
- crates/slicefs/src/filesystem.rs (steps 3015-3330; write_in_cell 3772-4037; wait_step 712; release 2222-2268, 4333; commit cut 4578-4745; throttle 2495, 4095; ranks via chunk-store sync.rs:209)
- crates/slicefs/src/retry.rs, handlers.rs:326-630, fuse_callbacks.rs:126-310, request.rs, pool.rs:36-230, oplog.rs:221-416, commit_timer.rs:63-166, ctl.rs:574-625, flusher.rs
- crates/storage-engine/src/writer.rs:1274-1286, 1798-2014, 2195-2223, 3044-3130; store.rs:240-335, 429
- crates/chunk-store/src/lib.rs:53-133, engine.rs:217-232, 493-504, 795-852, 915-925
- .planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis-NOTES.md (row 6, line 75)
- .planning/milestones/v2.5-phases/41-mount-slicefs-on-the-new-store/41-28-PLAN.md (line 151)
- GitHub issues #170, #655, #422, #734 (`gh issue view`)
