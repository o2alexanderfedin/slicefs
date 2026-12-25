# Phase 68: Stall primitive and progress sources - Research

**Researched:** 2026-12-24
**Domain:** Rust, SliceFS internals (storage-engine, chunk-store, slicefs, slicefs-cli). No external packages.
**Confidence:** HIGH for what the code does today (read this session, file:line below). MEDIUM for the designs (nothing is built).
**Branch:** `gsd/phase-68-stall` (= develop with Phase 67 and the #830 fix). Line numbers below are of this tree. The line numbers in CONTEXT.md and in `.planning/research/ARCHITECTURE.md` are stale (for example `Core::upload` is at `writer.rs:3144`, not 3049). Use the lines in this file.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

**Public setting**
- The setting is `mount.stall_limit`: TOML `mount.stall_limit`, env `SLICEFS_MOUNT_STALL_LIMIT`, flag `slicefs mount --stall-limit <SECONDS>`. Whole seconds, 1 to 66, default 60. It is an option of the whole store, like `mount.unmount_limit`: a later mount of the same store process with a different value is refused, and the message names the option and both values. A value outside 1..=66 is refused at start, and the message names the bound `SUBMIT_WAIT > 3 x stall_limit` (200 s). — **Reversibility:** costly — a public CLI flag, env name and TOML key that scripts and config files use.

**Decided autonomously**
- [Stall] Q: "Where does `Stall` live and what shape?" → Selected: "`storage_engine::Stall { seen, since, limit }` with `new(progress, now, limit)`, `observe(progress, now) -> bool` (true = no progress for `limit`), `left(now)`; pure, no lock, no clock inside; the same shape as `pool::Watch`" — an internal type.
- [Progress] Q: "What counts as progress?" → Selected: "`Core.done`, a monotonic `AtomicU64`, +1 at each end of a pack upload (ok or error) in `Core::upload` under the flight lock before `notify_all`; `Writer::progress()` and `ChunkStore::progress()` read it" — internal; the research names one pack per end as the granularity limit.
- [Busy mark] Q: "Where is the busy mark set?" → Selected: "Move the thread-local mark from slicefs (`filesystem.rs`, `note_store_busy` / `take_store_busy`) into chunk-store, set where the store-wait timeout error is built; the slicefs functions stay as thin wrappers" — internal move, the callers keep their names.
- [Stop flag] Q: "Where does the stop flag live?" → Selected: "One `AtomicBool` per store process, injected through `App` (no globals), set by the signal handler at the first signal and at `destroy` entry; `Stall` users read it through a small handle" — internal.
- [Tests] Q: "How are the parts tested?" → Selected: "Manual clock only: `Stall` boundary (no progress at exactly `limit`, not before; progress restarts the count); progress count read from another thread; config precedence flag > env > TOML > default and the 1..=66 check; busy mark for a non-io error type; stop flag ends a wait with no clock advance" — test code only.

### Claude's Discretion
- The Rust names of the stop-flag handle and the progress accessor, provided that the public names above stay.
- Whether `stall_limit` is also passed to `Tuning` now or only in Phase 70, provided that no wait changes behavior in this phase.

### Deferred Ideas (OUT OF SCOPE)
- A part-level progress tick from the backend (S3 multipart parts, chunked local write), for one pack that takes longer than `stall_limit`. Research: do not add in v2.10 unless evidence shows a real case.
- `store.stall_limit` naming and a TOML/env-only variant were considered and not chosen.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| STALL-01 | One no-progress detector (`Stall`) on the injected `Clock`, with a store-wide progress count that goes up at each finished pack upload. | Sections "Part 1: Stall" and "Part 2: progress count". |
| STALL-02 | `stall_limit` through `Config` (flag, env, TOML), default 60 s. A start check refuses values that break `SUBMIT_WAIT > 3 x stall_limit`. | Section "Part 3: stall_limit". |
| STALL-03 | The busy mark is set where the store wait ends, so the commit and other callers can still tell "busy" from a real error. | Section "Part 4: busy mark". |
| STALL-04 | A stop signal (first signal, or `destroy`) ends each wait at once. | Section "Part 5: stop flag". |
</phase_requirements>

## Summary

This phase adds five small parts and changes no wait. Each part has an exact place in the tree, and the places are listed below. There are three findings that change what the plan must say, and each one needs an owner or planner decision (see Open Questions): (1) the progress count should live in `Store`, not in `Core`, because a writer can be replaced; (2) one stop flag for the whole store process is wrong for several mounts, because the `destroy` of one mount would end the waits of all other mounts; (3) the busy mark at the source adds retries in a few places that did not retry before (bounded by the existing limits).

No external package is needed. The new code is plain Rust on `std` atomics. The phase is pure addition, plus one move (the busy mark) and the config key.

**Primary recommendation:** Add `crates/storage-engine/src/stall.rs` with `Stall`, `StallVerdict` and `StopFlag`. Put the progress counter (`Arc<AtomicU64>`) and the stop flag on `Store`, next to `busy`, and fill them in `App::open_store` the way `store.busy` is filled. Move the busy mark into `chunk_store::timed_out`. Add one validated key `mount.stall_limit` with one parse function used by clap, the key table and `ConfigBuilder::build`.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| No-progress detector (`Stall`) | storage-engine (pure type) | slicefs (users in Phases 69-72) | Same crate as `Clock`; the engine wait in Phase 70 needs it. |
| Progress count (+1 per upload end) | storage-engine (`Core::upload`) | chunk-store (`ChunkStore::progress`), slicefs (readers) | The upload ends in `Core::upload`; every thread reads one atomic. |
| Busy mark (thread-local) | chunk-store (set at `timed_out`) | slicefs (thin wrappers for the retry loops) | The error is built in chunk-store; metadata and slicefs both sit above it. |
| `stall_limit` key | slicefs `Config` (data, check) | slicefs-cli (flag, env, TOML parse, docs) | `Config` is data only; the CLI owns flags and files. |
| Store-wide option check | slicefs `mount::store_options` + `store_host::check_store_options` | — | Existing mechanism; one more row. |
| Stop flag | storage-engine (type, held on `Store`) | slicefs (`App`, signal closure, `destroy`) | The engine wait (Phase 70) must read it; slicefs sets it. |

## Standard Stack

### Core
No new package. Everything uses `std::sync::atomic` and types already in the tree.

| Item | Version | Purpose | Why |
|------|---------|---------|-----|
| `std::sync::atomic::{AtomicU64, AtomicBool}` | std | progress count, stop flag | Same as `BusyCounters` (`storage-engine/src/busy.rs`). |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| `Stall` as a new type | make `pool::Watch` generic | `pool::Watch` has loom models. CONTEXT and ARCHITECTURE say: do not touch it in v2.10. |

**Installation:** none. **Version verification:** not applicable (no package).

## Package Legitimacy Audit

No external package is installed in this phase. Packages removed (SLOP): none. Packages flagged (SUS): none. The package-legitimacy gate and the web search seams were skipped on purpose: there is nothing to look up. `git diff -- Cargo.lock crates/*/Cargo.toml` must stay empty (Phase 67 used the same check).

## Architecture Patterns

### System architecture diagram

```
 first signal ──► signals thread ──► on_stop closure (mount.rs:1980)
                                         │ 1. process stop flag := true  (NEW)
                                         ▼
                                  signal_stop → unmount each mount → FUSE session ends
                                                                          │
 destroy entry (fuse_callbacks.rs:365) ◄──────────────────────────────────┘
        │ 1. own stop flag of this mount := true  (NEW)
        ▼ 2. pool drain, park drain, shutdown(), final commit   (unchanged)

 request / flusher / commit thread
        │ put ──► ChunkStore::with_writer ──► Writer::store_in ── slot full, wait ──► Err(Busy)
        │                                                                              │
        │            chunk_store::map_err ──► timed_out()  ── sets thread-local busy mark (NEW, moved)
        ▼
   caller: clear_store_busy() ... call ... take_store_busy()   (slicefs wrappers, same names)

 upload thread or putting thread ──► Core::upload ──► write_pack (backend write_shared)
        └─ under the flight lock, both Ok and Err: store.progress += 1  (NEW) ──► notify_all
 any thread: ChunkStore::progress() / Writer::progress()  = one atomic load (no lock)

 Stall (pure): new(progress, now, limit) / observe(progress, now) / check(progress, now, &StopFlag)
 used from Phase 69 on; in this phase only the tests use it.
```

### Recommended file changes

```
crates/storage-engine/src/stall.rs       NEW: Stall, StallVerdict, StopFlag (+ unit tests)
crates/storage-engine/src/lib.rs         mod stall; pub use stall::{Stall, StallVerdict, StopFlag}
crates/storage-engine/src/store.rs       Store: + progress: Arc<AtomicU64>, + stop: StopFlag  (Store::new, 651 area)
crates/storage-engine/src/conformance/model.rs:109   the Store literal needs both new fields
crates/storage-engine/src/writer.rs      Core::upload (3144-3172), Unwound::drop (443-458), Writer::progress()
crates/chunk-store/src/engine.rs         ChunkStore::progress(), ChunkStore::stop_flag()
crates/chunk-store/src/lib.rs            busy mark moves here; timed_out sets it
crates/slicefs/src/app.rs                App holds the process stop Arc; App::stop_flag()
crates/slicefs/src/opener.rs:66          store.stop = ... next to store.busy
crates/slicefs/src/filesystem.rs         wrappers; stop_flag() accessor; delete note_store_busy
crates/slicefs/src/mount.rs              on_stop closure sets process flag; stall_limit(config); store_options row
crates/slicefs/src/fuse_callbacks.rs:365 destroy: first line sets own flag
crates/slicefs/src/config.rs             MountConfig.stall_limit; setter; check in build()
crates/slicefs-cli/src/cli.rs            --stall-limit flag + parse_stall_limit; help text
crates/slicefs-cli/src/config_file.rs    Key row; KEYS.len() test 27 -> 28
crates/slicefs-cli/src/cmd/mount.rs:81   exhaustive Cmd::Mount pattern gets stall_limit
docs/user/config.md, docs/user/commands.md, docs/design/adr/0002-composition-root.md (key table)
```

### Part 1: `Stall` (STALL-01)

Shape to copy: `pool::Watch` (`crates/slicefs/src/pool.rs:120-160`). Its rule, verbatim: `if (ticks, store_ticks) != self.seen || uninterruptible > 0 { self.seen = ...; self.since = now; }` then `if now.saturating_sub(self.since) >= limit { Verdict::Abort }`. So "no progress" is `>= limit`, the count restarts on any change (`!=`), and `left` is `limit.saturating_sub(now.saturating_sub(self.since))`.

```rust
// crates/storage-engine/src/stall.rs   (pure: no lock, no clock read, no sleep)
pub struct Stall { seen: u64, since: Duration, limit: Duration }
impl Stall {
    pub fn new(progress: u64, now: Duration, limit: Duration) -> Stall { Stall { seen: progress, since: now, limit } }
    /// True when `limit` has passed since the last change of `progress`.
    pub fn observe(&mut self, progress: u64, now: Duration) -> bool {
        if progress != self.seen { self.seen = progress; self.since = now; }
        now.saturating_sub(self.since) >= self.limit
    }
    pub fn left(&self, now: Duration) -> Duration { self.limit.saturating_sub(now.saturating_sub(self.since)) }
    /// The one call a wait loop makes: the stop flag first, then `observe`.
    pub fn check(&mut self, progress: u64, now: Duration, stop: &StopFlag) -> StallVerdict { /* Stopped | Stalled | Wait */ }
}
pub enum StallVerdict { Wait, Stalled, Stopped }
```

- Name the enum `StallVerdict`. `storage_engine::Verdict` already exists (`lib.rs`: `pub use liveness::{Alive, HostIds, Verdict, judge}`), and `pool::Verdict` exists.
- `check` is the small API that the criterion-5 test uses. No production wait uses `Stall` in this phase, so without `check` the criterion has nothing to test. `check` tests the stop flag first, so a set flag gives `Stopped` before any clock read matters.
- `observe` must keep the locked signature `observe(progress, now) -> bool`.
- Do not touch `pool::Watch`.

### Part 2: progress count (STALL-01)

Where the upload ends (read `writer.rs:3144-3172`): `Core::upload` runs `write_pack`, then in one block takes `lock(&self.flight)`, matches `Ok` / `Err`, drops the lock at the end of the block (line 3169), and calls `self.slot.notify_all()` (line 3170). The add goes in that block after the `match`, so it covers both ends, still under the flight lock and before `notify_all`:

```rust
        {
            let mut fl = lock(&self.flight);
            match &done { /* Ok(()) => ... , Err(e) => ... unchanged */ }
            // The end of an upload, ok or error: the store made one step. A waiter that
            // sees the new count under the lock also sees the pack list as the end left it.
            self.store.progress.fetch_add(1, Ordering::Release);
        }
        self.slot.notify_all();
```

Every upload path ends in `Core::upload` (checked: all `.upload(` calls in `storage-engine/src`): `store_in` large pack (`writer.rs:1975`), `store_in` full ordinary pack (`:2006`), `wait_slot` claim (`:2099`), `flush` detach (`:2264`), `flush` claim (`:2279`), and the upload threads (`Core::serve`, `:3135`, with `background = true`). Only `write_pack` calls `write_shared` (`:3206`). So one add covers background large, backpressure, ordinary, seal and close (close goes through `finish_pending` and `flush`). The S3 backend is the same path: `write_shared` is one call per pack (`storage-s3/src/shared.rs`), so the count moves when the whole pack call returns. `write_pack` makes up to 4 tries (`for _ in 0..4`) with a 20 ms clock sleep between tries; they count as one end.

**Place the counter on `Store`, not in `Core`** (decision for the planner, see A1 and Open Question 1):
- `ChunkStore::set_zstd_level` replaces the writer on a non-branch front: `Writer::open(&store)` then `held.replace(new)` (`chunk-store/src/engine.rs`, in `set_zstd_level`). A counter in `Core` goes back to 0 then. A counter in `Store` is shared by every writer opened from clones of that `Store` (`Store` derives `Clone`, `store.rs:523`; `Arc` fields are shared), so it only goes up.
- `ChunkStore::progress()` can then read `self.store.progress` with no lock. `with_writer` takes `slot.read()`, and `close()` and `set_zstd_level` take `slot.write()`; a `Stall` user must not block behind them.
- `ChunkStore::progress()` returns the same atomic for `Engine::Read`, `Engine::HashOnly` and a closed store (value 0 or the last value; it never takes a lock and never panics). `Writer::progress()` reads `self.core.store.progress`.
- Phase 67 precedent: `Store.busy: Arc<BusyCounters>` is filled in `opener.rs:66` (`store.busy = self.busy_counters();`) and `Store::new` makes a private one (`store.rs:651`). Difference: `busy` is shared by every store of an `App`; `progress` must be one per `Store` value (each `App::open_store` call makes a new `Store::new`, so it gets its own). Do NOT copy the `App` into it.
- `Store { .. }` literals to fix: `storage-engine/src/store.rs:651` (`Store::new`) and `storage-engine/src/conformance/model.rs:109` (`busy: Default::default(),`). Phase 67 hit the second one.

**The panic path.** `Unwound::drop` (`writer.rs:443-458`) also ends an upload (the pack is not busy, waiters wake, `slot.notify_all()`). Recommend: add the same `progress.fetch_add(1)` there, so every end that wakes the slot waiters counts. CONTEXT says "ok or error"; a panic is an error end. This is optional and has no test cost beyond one case. See A2.

**Cross-thread read.** A test that starts an upload on one thread (a held backend, `MemShared::hold_writes`) and reads `progress()` from another is enough for "a thread that did not start the upload can read it".

### Part 3: `stall_limit` (STALL-02)

Files and exact edits (all read this session):

| Edit | Place | Detail |
|------|-------|--------|
| Field | `slicefs/src/config.rs` `MountConfig` (after `unmount_limit`, line 97) | `pub stall_limit: Option<u64>` (seconds) |
| Setter | `config.rs` `setters!` (line 191 area) | `mount_stall_limit: mount.stall_limit: u64;` |
| Check | `ConfigBuilder::build()` | `if let Some(s) = self.config.mount.stall_limit { check_stall_limit(s).map_err(\|why\| ConfigError { key: "mount.stall_limit", why })?; }` so library users get it too |
| One check function | `config.rs` | `pub const STALL_LIMIT_DEFAULT: Duration = 60 s`; `pub const STALL_LIMIT_MAX: u64 = (pool::SUBMIT_WAIT.as_secs() - 1) / 3;` (= 66); `pub fn check_stall_limit(secs: u64) -> Result<u64, String>` |
| Getter | `mount.rs` next to `unmount_limit(config)` (line 2079) | `pub(crate) fn stall_limit(config: &Config) -> Duration` |
| Key row | `slicefs-cli/src/config_file.rs` after line 95 | see code below |
| Flag | `slicefs-cli/src/cli.rs` `Cmd::Mount` | see code below |
| Parse | `cli.rs` near `parse_secs_nonzero` (line 102) | `parse_stall_limit(s)` = `parse_secs(s)` then `slicefs::config::check_stall_limit` |
| Store option | `mount.rs` `store_options` (after line 903) | `v("--stall-limit", stall_limit(c).as_secs().to_string(), c.mount.stall_limit.is_some())` |
| Pattern | `slicefs-cli/src/cmd/mount.rs:81` | the exhaustive `Cmd::Mount { .. }` destructure of `with_config` needs `stall_limit` (pass it through unchanged). The destructure at line 41 already ends in `..`. |
| Test count | `config_file.rs:526` | `assert_eq!(KEYS.len(), 27);` becomes 28; the doc comment above it says "there are 27 keys" |

Existing key row to copy (`config_file.rs:95`, verbatim):
`Key { name: "mount.unmount_limit", env: "SLICEFS_MOUNT_UNMOUNT_LIMIT", sub: Some("mount"), arg: NO_FLAG, set: |b, v| put(b, text(v).and_then(parse_secs_nonzero), ConfigBuilder::mount_unmount_limit) },`

New row (arg is the clap id, as for `mount.workers`, `arg: "workers"`):
`Key { name: "mount.stall_limit", env: "SLICEFS_MOUNT_STALL_LIMIT", sub: Some("mount"), arg: "stall_limit", set: |b, v| put(b, text(v).and_then(parse_stall_limit), ConfigBuilder::mount_stall_limit) },`
The test `the_key_table_matches_the_names_and_the_flags` also checks the env name and that `arg` is a real clap argument at the `mount` level.

Flag (shape of `--workers`, `cli.rs` `Cmd::Mount`): `#[arg(long, value_name = "SECONDS", value_parser = parse_stall_limit)] stall_limit: Option<u64>,`. It has no `default_value`: `load_with` copies a flag into `Config` only when `value_source == CommandLine` (`config_file.rs` flag loop), so the flag value reaches `Config` with no change to `with_config`. Do not add it to `with_config` merge logic. The default (60) comes from `stall_limit(config)` like `unmount_limit(config)` (5 s from `store_host::UNMOUNT_LIMIT`).

The bound. `pool.rs:47` (verbatim): `pub const SUBMIT_WAIT: Duration = Duration::from_secs(200);`. `3 x 66 = 198 < 200`, `3 x 67 = 201 >= 200`. Derive the maximum from the constant so a later change of `SUBMIT_WAIT` moves it. Message (names the bound, both the clap path and `build()` use it): `"{secs} s is not in 1-66: the pool watchdog needs SUBMIT_WAIT > 3 x stall_limit, and SUBMIT_WAIT is 200 s"` (compute 66 and 200 from the constants). A bad flag value fails in clap before `load` runs, so the message from `parse_stall_limit` must be the one that names the bound; `load` wraps the same text for the file (`the config file ...: the key mount.stall_limit: ...`) and the variable (`the variable SLICEFS_MOUNT_STALL_LIMIT: ...`).

Existing parse for comparison (`cli.rs:102-108`): `parse_secs_nonzero` gives `"{n} seconds is not in 1-{max}"`. Test precedent: `the_unmount_limit_key_takes_whole_seconds` (`config_file.rs:599`). The `KEYS` loop applies file, then env, then flag, so precedence flag > env > TOML > default needs no new code; the test only proves it.

Store-wide check. `store_options` (`mount.rs:874`) is the one list; `store_host::check_store_options` (`store_host.rs:90`) compares by name and prints `"{name}: the store process has {o}, this mount has {g}"`. So a row named `--stall-limit` gives: `--stall-limit: the store process has 60, this mount has 30` plus the standard advice line. Name the row `--stall-limit` (it has a flag), not `mount.stall_limit`: flag-named rows are the convention (`mount.unmount_limit` is key-named only because it has no flag; its comment at `mount.rs:900-902` says so). Test precedent: `a_join_with_another_whole_store_value_is_refused` (`mount.rs:4959` area; uses `host_with(.., StartArgs{..})` and `join_with(.., vec![given(name, value)])`) and `check_store_options_names_each_value_that_differs` (`store_host.rs:1321`). CLI-level precedent: `a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file` (`cmd/mount.rs:241`), which already checks `mount.unmount_limit` at its end; add the same three-source check for `--stall-limit`.

`Tuning`: do not pass `stall_limit` to `Tuning` in this phase. No wait reads it yet, and an unread field is dead code. Phase 70 adds `slot_stall`. The getter `stall_limit(config)` is used by `store_options`, so it is not dead.

Docs for this phase (CONTEXT: only the key, text through af:plain):
- `docs/user/config.md` key table: add `| \`mount.stall_limit\` | \`SLICEFS_MOUNT_STALL_LIMIT\` | \`--stall-limit\` | \`60\` |` after the `mount.unmount_limit` row (line 83), and one short paragraph (range 1-66, the bound, store-wide, a different value on a later mount is refused).
- `docs/user/commands.md` is generated from `--help`: `python3 -I scripts/docs-check.py commands --write target/debug/slicefs` after `cargo build -p slicefs-cli`. CI runs the check without `--write` (`.github/workflows/ci.yml:179`). Also the doc comment of `Cmd::Mount` in `cli.rs` (lines ~200-228) lists the options of the whole store; add `--stall-limit` there so help and docs agree.
- `docs/design/adr/0002-composition-root.md` has a key table (line 362 shows the `mount.dirty_expire` row): add the row.
- CI doc checks (`ci.yml:174-179`): `docs-check.py selftest`, `pages docs/user/*.md README.md`, `index`, `facts ...`, `commands target/debug/slicefs`.

### Part 4: busy mark (STALL-03)

Today (read this session): `filesystem.rs:338` has `static STORE_BUSY: Cell<bool>` in a `thread_local!`; `note_store_busy(e)` (`:348`) sets it when `chunk_store::is_store_busy(e)`; `manifest_err` (`:358`) calls it only for `MetaError::Io(e)`; `mark_store_busy_for_test` (`:369`, `#[cfg(test)]`), `clear_store_busy` (`:374`), `take_store_busy` (`:380`). chunk-store's `timed_out` (`lib.rs:56`) builds the error:
`fn timed_out(what: &str, limit: Duration) -> Error { ... Error::Io(io::Error::new(io::ErrorKind::TimedOut, StoreWaitTimeout(msg))) }`. It is called from `engine.rs` `map_err` for `E::Busy(wait)` (`engine.rs:229`, `crate::timed_out("a free upload slot of a pack", wait)`).

Callers of the mark (full list, no cut, this session): `note_store_busy`: `filesystem.rs:2951, 3032, 3107, 3343` and `manifest_err` (`:361`; used at `:2423, 2460, 3045, 4898, 5060, 5082, 5154, 5730`). `clear_store_busy` / `take_store_busy`: `retry.rs:638/640` (park attempt), `retry.rs:724/726` (first attempt), `handlers.rs:580/582` and `636/638` (write and flush retry loops), `filesystem.rs:4351/4359` (`flush_step`, flusher). `mark_store_busy_for_test`: 20 uses in `handlers.rs`, `retry.rs`, `fuse_callbacks.rs` tests. `is_store_busy` (error test, not the mark): `filesystem.rs:349`, `mount.rs:4563`, `slicefs-cli/tests/store_busy_tests.rs:409`. No `slicefs-cli` test uses the mark functions (they are `pub(crate)`).

Design:
- In `chunk-store/src/lib.rs`: add the `thread_local! STORE_BUSY`, `pub fn clear_store_busy()`, `pub fn take_store_busy() -> bool`, and `pub fn note_store_busy()` (sets the mark; NOT `#[cfg(test)]`, because `slicefs` tests call it across the crate boundary; `#[cfg(test)]` code of chunk-store is invisible to the slicefs test build). `timed_out` calls `note_store_busy()` before it returns the error.
- In `filesystem.rs` keep `clear_store_busy` and `take_store_busy` as one-line wrappers (the callers keep their `use crate::filesystem::...` lines). Keep `mark_store_busy_for_test` as `#[cfg(test)]` wrapper over `chunk_store::note_store_busy()`.
- Delete `note_store_busy(e)` and its four direct calls, and drop the `if let MetaError::Io(e)` branch in `manifest_err`. The source now sets the mark for any error type. Keep the `eprintln!` and `libc::EIO` in `manifest_err`. If the planner prefers the smaller diff, keep the four calls as they are (they become redundant, not wrong).

Where the mark is lost today on the commit path (this is what criterion 4 means):
- `metadata/src/store.rs:1337`: `w.result().map_err(|e| MetaError::Corrupted(format!("commit: node write failed: {e}")))?;` The node puts of a commit run on the commit thread through `NodeWriter` (`metadata/src/store_io.rs:143-178`), which keeps the first put error as `io::Error::other(e)`. The error text goes into `MetaError::Corrupted(String)`, and no slicefs code sees the chunk-store error, so `note_store_busy` never runs. Same shape at `store.rs:1359-1364` (`begin_put_sync`, `begin_commit_sync`, `cs.sync()` all become `Corrupted(format!(..))`) and `store.rs:1371` (`content sync failed`).
- `filesystem.rs:4715-4716`: `commit_cut_begin_with` turns a failed prefix flush into `MetaError::Corrupted(format!("cut: flush of open file {} failed: errno {e}", cell.ino))`. The flush steps there call `note_store_busy` at some sites, so the mark often survives today; the source mark covers the sites that do not.
- With the mark set at `timed_out`, all of these work on the commit thread: after `commit()` returns `Err(MetaError::Corrupted(_))`, `chunk_store::take_store_busy()` is true.

Not fixed by a thread-local (out of scope; Phase 71 decides): `DictMetadataStore::begin_put_sync` (`store.rs:1010-1016`) returns `self.put_error.lock().take()`. That error was kept by a put on another thread (a request thread puts a node, `StoreIo::put_with` / `NodeWriter::put_with` keep the first error), so the mark was set on that other thread. The commit thread cannot see it. Say this in the plan; criterion 4 is "a caller on the same thread". Also note for Phase 71: `take()` consumes the kept error, so a second commit does not see it again.

**Behavior-change check (owner rule: no wait changes).** Every retry loop asks `r.is_eio() && take_store_busy()` (`retry.rs:640, 726`; `handlers.rs:582, 638` also `!matches!(r, ..Error(EIO)) || !take_store_busy()`), and the flusher asks `Err(_) if take_store_busy()` (`filesystem.rs:4359`). Each loop calls `clear_store_busy()` first, so a stale mark from before the attempt does not count. What changes: a `Busy` put inside an attempt that did not note the mark before (any put whose error is turned into an errno without `note_store_busy`), and that attempt then ends in EIO, now looks like "busy" and is tried again. No new loop, no new limit, no longer limit: the retry stays inside `store_busy_limit` (60 s, `filesystem.rs:297`) and the request deadline. That is the intended fix class of #830, but it is a change; list it in the plan and in the commit text. The flusher change: a step that ends in any error with a mark set reports `FlushStep::Busy` (try later) instead of `Failed`. Verification: the existing tests must pass unchanged: `store_busy_tests.rs` (all), `handlers.rs` and `retry.rs` unit tests, `a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again`.

### Part 5: stop flag (STALL-04)

Shape (storage-engine, `stall.rs`):

```rust
#[derive(Clone, Default)]
pub struct StopFlag { process: Arc<AtomicBool>, own: Arc<AtomicBool> }
impl StopFlag {
    pub fn is_set(&self) -> bool { self.process.load(Acquire) || self.own.load(Acquire) }
    pub fn stop_process(&self) { self.process.store(true, Release) }   // first signal
    pub fn stop_own(&self)     { self.own.store(true, Release) }       // destroy of this mount
    pub fn for_store(&self) -> StopFlag { StopFlag { process: self.process.clone(), own: Arc::default() } }
}
```

Why two levels (confirmed in the tree): each mount root opens its own `Store` through `App::open_store` (`open.rs:123, 149, 204`), and several mounts share one store process (Phase 60/61, `store_host.rs`); `destroy` runs once per mount session. One `AtomicBool` for the whole `App`, set at `destroy` entry, would be set when ONE mount unmounts and would end the `Stall` waits of every other live mount at once (Phases 69-72). The first signal is different: it stops every mount, so the process level is right there. See Open Question 2.

Where it is held and set:
- Held on `Store` as `pub stop: StopFlag` (like `busy`; engine waits in Phase 70 read it through `self.store.stop`). `Store::new` makes a fresh `StopFlag::default()`. `App` owns one process `StopFlag`; `App::open_store` sets `store.stop = self.stop_flag().for_store();` next to `store.busy = self.busy_counters();` (`opener.rs:66`). Add `App::stop_flag()` (public: a program that embeds SliceFS and does its own signal handling needs it).
- `ChunkStore::stop_flag()` and `SliceFsFilesystem::stop_flag()` accessors, as `busy_counters()` (`filesystem.rs:2524`, `engine.rs:905`).
- First signal: in the store-process `on_stop` closure at `mount.rs:1980`, as its first statement, `stop.stop_process()` with a `StopFlag` clone taken before the closure (`started.fs.content().stop_flag()`; every store of the `App` shares the same process atomic, so one call reaches all roots). The C signal handler only writes to a pipe (`signals.rs:46-60`, async-signal-safe; it can only reach the static `PIPE_WRITE`), and the `signal-stop` thread runs `on_stop`; so setting the flag there is correct and needs no static. Better for tests: pass `&StopFlag` into `store_host::signal_stop` (`store_host.rs:616`, 3 callers: `mount.rs:1997` and two tests at `store_host.rs:1500, 1534`) and call `stop_process()` as its first line, so the existing `signal_stop` tests cover it. The client-side `on_stop` at `mount.rs:2490` runs in a process that has no engine; leave it.
- `destroy` entry: `fuse_callbacks.rs:365` (`fn destroy(&mut self)`, first line is `eprintln!("[{}][FUSE] destroy: ENTRY", ts());`). Put `self.fs.stop_flag().stop_own();` right after it, BEFORE `pool.drain_and_join` and `park.close_and_drain`, not in `shutdown()` (research PITFALLS 13: `is_shut_down()` is set after both drains). The second `destroy` (`tar/mount.rs:234`, `TarViewFs`) only calls `on_destroy`, which calls `fs.shutdown()` (`mount.rs:1556`) of a read-only tar view: no write wait exists there; leave it. `crates/slicefs-cli/examples/s1_probe.rs:129` is an example, leave it.
- Test shape for destroy entry: the test `destroy_drains_before_shutdown` (`fuse_callbacks.rs:1405`) runs a job in flight while `destroy` drains; inside the job read `f.stop_flag().is_set()` (true) while `f.is_shut_down()` is still false.

What "ends at once, no advance of the clock" means in a test: a `StopFlag` set, a `Stall` with a `ManualClock`, `check(...)` returns `Stopped` while `clock.now()` has not changed (record `now` before and after; no `advance`). A wait loop in Phase 69+ must call `check` before it sleeps.

Notes for Phases 69/70 (write them into the plan as "do not forget", not as work now):
- `SystemClock::slice` returns the full `left` (`store.rs:187-189`), so a real-time condvar wait does not wake when the flag is set. A wait that must end at a stop needs a wake source (the `notify_all` of `Core.slot`, or a slice cap). The flag alone is only read at the next wake.
- Final commit hazard (Open Question 3): `destroy` sets the flag, then `shutdown()` runs the final commit (`test_destroy`), whose puts can wait for a slot. If the engine wait in Phase 70 ends at once on the flag, the final commit can fail on a full slot list. Phase 70 must decide which waits read the flag.

### Anti-patterns to avoid
- A new `static` for the stop flag or the progress count (owner rule: no globals). `thread_local!` for the busy mark is the one existing exception and moves as it is. `LOG_SYNCS` in chunk-store is an old static; do not copy it.
- Touching `pool::Watch` (loom models).
- Passing `stall_limit` into `Tuning` before a wait reads it.
- A second time rule (a new fixed `Duration`) anywhere. Phase 68 adds no `sleep`, no timed wait, no clock read.
- Setting the process-wide flag from a mount's `destroy`.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Range check of seconds | a new check in each of clap, key table, builder | one `check_stall_limit` in `config.rs` | Three sources, one message that names the bound. |
| Store-wide option refusal | a new compare | one more row in `mount::store_options` | `check_store_options` already prints the option and both values. |
| Virtual time in tests | `thread::sleep` | `ManualClock::advance` (`storage-engine/src/manual_clock.rs:250`) or a pure `Duration` argument | Owner rule; `time-inventory.sh --gate`. |
| Counter plumbing | a new injection path | copy `BusyCounters` (`busy.rs`, `opener.rs:66`, `engine.rs:905`, `filesystem.rs:2524`) | Phase 67 did exactly this; same tests style. |

## Runtime State Inventory

Not a rename or migration phase. No runtime state is touched. The new key is read from a file or environment at start; nothing is stored on disk (no format change, no ctl wire change: the store options already travel as `Vec<StoreOption>` with free names, `ctl.rs:142-152`). The store-compat rule (format 11) is not touched.

## Common Pitfalls

### Pitfall 1: the progress count resets when the writer is replaced
**What goes wrong:** `Core.done` goes back to 0 after `ChunkStore::set_zstd_level` (non-branch fronts: seed, import, tools). A `Stall` sees a change, which is a false "progress" once.
**How to avoid:** counter on `Store` (shared `Arc<AtomicU64>`); one test that opens a writer from a clone of the same `Store`, ends an upload on each, and reads one count.
**Warning signs:** a `progress()` that goes down in a test.

### Pitfall 2: one stop flag stops all mounts
See Part 5 and Open Question 2. Test: two `StopFlag`s from one process flag; `stop_own` on one leaves the other not set; `stop_process` sets both.

### Pitfall 3: `#[cfg(test)]` helper across crates
`chunk_store::note_store_busy` (or any helper the slicefs tests call) must be a normal `pub fn`. A `#[cfg(test)]` item of chunk-store does not exist when slicefs tests build.

### Pitfall 4: the mark now has more sources
See "Behavior-change check". Run all busy tests; do not raise a limit to make one pass.

### Pitfall 5: exhaustive pattern and test counts
`cmd/mount.rs:81` lists every field of `Cmd::Mount` (no `..`), so a new flag field fails the build there. `KEYS.len()` is asserted (`config_file.rs:526`). `commands.md` must equal `--help` (CI `docs-check.py commands`). Run all three locally.

### Pitfall 6: `Store` literals
`conformance/model.rs:109` builds a `Store` literal (Phase 67 deviation 1). Two new fields mean two edits there.

### Pitfall 7: granularity
The count moves once per finished pack. A pack that takes longer than `stall_limit` to upload looks stuck (about 130-270 KiB/s at 60 s for 8-16 MiB packs, from ARCHITECTURE.md; the 4 retries inside `write_pack` count once). This is the documented floor; the part-level tick is deferred. Say it in the key paragraph of `config.md` only briefly (full text is Phase 73, DOC-02).

## Code Examples

Progress count test (storage-engine, new file `crates/storage-engine/tests/progress.rs`, patterns from `tests/seal.rs`: `store(&m, t)`, `branch(&s)`, `noise(n, len)`, `MemShared`, `fail_next_writes`, `hold_writes`):

```rust
// ok end: one flush of one open pack = +1
let m = Arc::new(MemShared::new());
let s = store(&m, Tuning::default());
let w = branch(&s);
let before = w.progress();
w.put(&noise(1, OBJECT)).unwrap();
w.flush().unwrap();
assert_eq!(w.progress(), before + 1);

// error end: the write fails, the count still moves
m.fail_next_writes(1);
w.put(&noise(2, OBJECT)).unwrap();
assert!(w.flush().is_err());
assert_eq!(w.progress(), before + 2);

// another thread reads it
std::thread::scope(|sc| assert_eq!(sc.spawn(|| w.progress()).join().unwrap(), before + 2));
```
(Check in the test that `fail_next_writes(1)` fails the single try: `write_pack` retries an `unclear` error up to 4 times (`writer.rs` `for _ in 0..4`); use a non-unclear error kind or `fail_next_writes(4)`. The planner's test author must read `unclear(e.kind)` first.)

`Stall` boundary on a manual clock (test file under `storage-engine/tests/` or unit tests in `stall.rs`):

```rust
let clock = ManualClock::new();
let limit = Duration::from_secs(60);
let mut s = Stall::new(7, clock.now(), limit);
clock.advance(limit - Duration::from_nanos(1));
assert!(!s.observe(7, clock.now()), "one tick before the limit");
clock.advance(Duration::from_nanos(1));
assert!(s.observe(7, clock.now()), "exactly at the limit");
assert!(!s.observe(8, clock.now()), "a progress step restarts the count");
clock.advance(limit);
assert!(s.observe(8, clock.now()));
```

Stop with no clock advance:
```rust
let stop = StopFlag::default();
stop.stop_process();
let before = clock.now();
assert_eq!(s.check(7, clock.now(), &stop), StallVerdict::Stopped);
assert_eq!(clock.now(), before);
```

Busy mark, any error type (chunk-store unit test; no I/O):
```rust
chunk_store::clear_store_busy();
let e = crate::engine::map_err(storage_engine::Error::Busy(Duration::from_secs(1))); // sets the mark
let wrapped = format!("commit: node write failed: {e}");            // the type is gone, as in MetaError::Corrupted
assert!(chunk_store::take_store_busy(), "{wrapped}");
assert!(!chunk_store::take_store_busy(), "take clears");
```
Integration (criterion 4, `slicefs-cli/tests/store_busy_tests.rs`, base on `a_busy_manifest_page_put_installs_no_zero_digest`: `rig_with(|t| t.pack_objects = 64)`, `with_slow_disk`, `fill_to_the_cap`): inside the held disk, call `r.fs.meta().commit()`, expect `Err(MetaError::Corrupted(_))` and `chunk_store::take_store_busy()` true on the same thread. Check first that a commit under `fill_to_the_cap` really puts a new node (it needs at least one dirty entry; add a `create` before), and that the put waits on `STORE_WAIT` of the ManualClock (use `with_slow_disk`, which drives the clock). If this rig is hard to bend, the chunk-store unit test plus a `slicefs` unit test with `mark_store_busy_for_test` replaced by the real source (a `ChunkStore` on `MemShared` with held writes) is the fallback.

## State of the Art

Nothing external. Internal: `pool::Watch` (Phase 21/45) is the existing no-progress watch for the pool; `Stall` is the same rule for waits in other crates.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The progress count lives on `Store` (`Arc<AtomicU64>`) and `Core::upload` adds to `self.store.progress`; CONTEXT says `Core.done`. | Part 2 | If the owner wants `Core.done` literally: the count resets on `set_zstd_level` and `ChunkStore::progress()` must take the slot read lock. Low risk; an internal choice. |
| A2 | A panicked upload (`Unwound::drop`) counts as an upload end. | Part 2 | If not counted, a waiter sees no change for a panicked pack; the daemon aborts on a worker panic anyway (`pool::install_abort_hook`). Very low. |
| A3 | The stop flag has two levels (process at first signal, own per mount at `destroy`). CONTEXT says one flag per process. | Part 5 | If the owner keeps one level, an unmount of one mount ends the waits of the other mounts in Phases 69-72. Needs confirmation (Open Question 2). |
| A4 | The several-mount behavior (a mount's `destroy` while other mounts run) is as read in `store_host.rs` and `open.rs`; not run in this session. | Part 5 | The two-level design is cheap either way; the risk is only an unneeded field. |
| A5 | `StopFlag`, `StallVerdict`, `Stall::check` are the right names/API for the criterion-5 test. | Part 1 | Planner may rename (Claude's discretion). |
| A6 | The extra retries from the source mark are acceptable under "no behavior change of any wait". | Part 4 | If the owner wants zero change, keep the four `note_store_busy` calls and set the mark in chunk-store only where the commit path needs it (not in `timed_out`), but then criterion 4 ("set where the store wait ends") is not met. Needs confirmation (Open Question 4). |
| A7 | The criterion-4 integration test can be built on the `store_busy_tests.rs` rig; not tried. | Code Examples | The chunk-store unit test still proves the mark. |
| A8 | `cargo test` timings and the coverage number were not measured (cargo is not on PATH in the researcher shell; `~/.cargo/bin/cargo` exists). | Validation | None for the design. |

## Open Questions

1. **Counter on `Store` or in `Core`?**
   - Known: a writer is replaced by `set_zstd_level` on non-branch fronts; `Store` is a clone-shared value.
   - Unclear: nothing technical; CONTEXT wording is `Core.done`.
   - Recommendation: `Store.progress`; `Writer::progress()` and `ChunkStore::progress()` read it. Say so in the plan as a refinement of the CONTEXT decision.

2. **One stop flag or two levels? (needs the owner or planner to confirm)**
   - Known: each mount has its own `Store` and its own `destroy`; the first signal stops all mounts.
   - Unclear: whether the owner meant "per store process" to also cover the unmount of one mount.
   - Recommendation: process flag set at the first signal, own flag set at `destroy`, one handle (`StopFlag`) that reads both. If the owner says "one flag": keep the type, make `stop_own` set the process atomic, and accept the multi-mount effect (not recommended).

3. **Final commit after the flag is set (a Phase 70 design point, state it now).**
   - Known: `destroy` sets the flag, then drains, then `shutdown()` makes the final commit (`filesystem.rs` `shutdown`, `test_destroy`). The same holds after a first signal: the unmount ends, `destroy` runs, the final commit follows.
   - Unclear: whether the engine slot wait (Phase 70) may end at once on the flag. If it does, a final commit with full slots fails.
   - Recommendation for Phases 69/70: the flag ends waits of requests, park items and the drain. The final commit's puts do not read it, or `destroy` clears the own flag after the drains and before `shutdown()` (`StopFlag::resume_own` would be one more method). Decide in Phase 70. Not needed in Phase 68.

4. **Source mark adds a few retries (confirm).**
   - Known: see Part 4, "Behavior-change check". Limits are the existing ones.
   - Recommendation: accept; record it in the PR text; keep all busy tests green.

5. **Key `waiter limit >= engine limit` check (SUMMARY.md Phase 2 lists it).**
   - Known: there is only one limit in this phase, so the check has no second side yet.
   - Recommendation: do not add in Phase 68; it belongs where the second limit appears (Phase 69/70).

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | all tests | yes, `~/.cargo/bin/cargo` (not on PATH in the research shell) | not read | add `~/.cargo/bin` to PATH |
| Python 3 | `docs-check.py` | yes | 3.9.6 | — |
| Docker | `scripts/docker-linux-test/run.sh test` / `coverage` (Linux FUSE tests, coverage floor) | yes | 29.8.2 | — |
| `scripts/time-inventory.sh` | gate | yes (bash) | — | — |

No dependency blocks the phase.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | `cargo test` (libtest); CI coverage through `cargo nextest` with `scripts/docker-linux-test/run.sh coverage` |
| Config file | `scripts/docker-linux-test/nextest.toml` (coverage only) |
| Quick run command | `cargo test -p storage-engine --lib stall` / `cargo test -p storage-engine --test progress` / `cargo test -p chunk-store --lib` / `cargo test -p slicefs --lib <name>` / `cargo test -p slicefs-cli --lib config_file` |
| Full suite command | `scripts/docker-linux-test/run.sh test`; coverage: `COVERAGE_FLOOR=95.00 scripts/docker-linux-test/run.sh coverage` (floor in `scripts/safety/coverage-floor.txt`, line 2: `95.00`) |

### Phase Requirements to Test Map

| Req / criterion | Behavior | Test Type | Automated Command | File Exists? |
|-----------------|----------|-----------|-------------------|-------------|
| STALL-01 / 1 | `Stall` is "no progress" at exactly `limit`, not before; progress restarts the count; `left` | unit, ManualClock | `cargo test -p storage-engine --lib stall::` | no, Wave 0 (`stall.rs`) |
| STALL-01 / 2 | count +1 at each pack upload end (ok, error); read from another thread; paths: ordinary, large background, backpressure/claim, flush, close | integration | `cargo test -p storage-engine --test progress` | no, Wave 0 |
| STALL-01 / 2 | a count that survives a writer replaced from the same `Store` | integration | `cargo test -p storage-engine --test progress -- same_store` | no, Wave 0 |
| STALL-01 / 2 | `ChunkStore::progress()` is the same count (no slot lock) | unit | `cargo test -p chunk-store --lib progress` | no, Wave 0 |
| STALL-02 / 3 | `check_stall_limit`: 1 and 66 ok; 0 and 67 refused; message names `SUBMIT_WAIT > 3 x stall_limit` | unit | `cargo test -p slicefs --lib config::tests` | extend |
| STALL-02 / 3 | flag > env > TOML > default; bad value from each source names its source and the bound; `KEYS.len() == 28` | unit | `cargo test -p slicefs-cli --lib config_file` | extend |
| STALL-02 / 3 | store-wide: `--stall-limit` row in `store_options`; a join with another value is refused, message names option and both values | unit | `cargo test -p slicefs --lib a_join_with_another_whole_store_value_is_refused` (extend) and `cargo test -p slicefs-cli --lib a_whole_store_value_is_given_by_a_flag` (extend) | extend |
| STALL-02 / 3 | clap rejects `--stall-limit 0` and `67` before load | unit | `cargo test -p slicefs-cli --lib cli::` | extend |
| STALL-02 | docs match `--help` and pages | script | `python3 -I scripts/docs-check.py commands target/debug/slicefs` and `pages docs/user/config.md` and `index` | existing scripts |
| STALL-03 / 4 | `timed_out` sets the mark; the mark survives an error that lost its type | unit | `cargo test -p chunk-store --lib store_busy` | no, Wave 0 |
| STALL-03 / 4 | a commit on a busy store: `Err(MetaError::Corrupted(_))` and `take_store_busy()` true on the same thread | integration (ManualClock) | `cargo test -p slicefs-cli --test store_busy_tests -- a_commit_that_meets_a_busy_store_keeps_the_busy_mark` | no, Wave 0 |
| STALL-03 | no wait changed: the busy tests still pass | regression | `cargo test -p slicefs-cli --test store_busy_tests` and `cargo test -p slicefs --lib handlers retry` | existing |
| STALL-04 / 5 | `check` returns `Stopped` with no clock advance; `stop_own` of one store leaves another; `stop_process` sets all | unit | `cargo test -p storage-engine --lib stall::` | no, Wave 0 |
| STALL-04 / 5 | the first signal sets the process flag (`signal_stop`) | unit | `cargo test -p slicefs --lib store_host::` (extend the two `signal_stop` tests) | extend |
| STALL-04 / 5 | `destroy` entry sets the own flag before the drain | unit | `cargo test -p slicefs --lib destroy_sets_the_stop_flag_before_the_drain` | no, Wave 0 (copy `destroy_drains_before_shutdown`, `fuse_callbacks.rs:1405`) |
| All | no time rule added; no real wait | script | `bash scripts/time-inventory.sh --gate` (exit 0) | existing |
| All | no dependency change | git | `git diff --quiet <base> -- Cargo.lock crates/*/Cargo.toml` | — |
| All | build, clippy, fmt | build | `cargo check --workspace --all-targets`; `scripts/safety/clippy.sh` (Phase 67 notes it exited 101 at HEAD on `tasks.rs:17`, not this phase's change; check first) | existing |

### Sampling Rate
- **Per task commit:** the named test of the task, plus `bash scripts/time-inventory.sh --gate` when a test file is new.
- **Per wave merge:** `cargo test -p storage-engine`, `cargo test -p chunk-store --lib`, `cargo test -p slicefs --lib`, `cargo test -p slicefs-cli --lib` and the touched integration files (`store_busy_tests`).
- **Phase gate:** `scripts/docker-linux-test/run.sh test` green, coverage floor 95.00 held, docs checks pass, `gh pr checks N` exits 0 (merge-gate rule) on an up-to-date head.

### Wave 0 Gaps
- [ ] `crates/storage-engine/src/stall.rs` with unit tests (criteria 1 and 5)
- [ ] `crates/storage-engine/tests/progress.rs` (criterion 2)
- [ ] chunk-store unit test for the mark and `progress()` (criteria 2, 4)
- [ ] `a_commit_that_meets_a_busy_store_keeps_the_busy_mark` in `store_busy_tests.rs` (criterion 4)
- [ ] `destroy_sets_the_stop_flag_before_the_drain` in `fuse_callbacks.rs` tests (criterion 5)
- [ ] no framework install; no new fixture crate

Existing tests that this phase can affect: the `Store` literal in `conformance/model.rs`; `the_key_table_matches_the_names_and_the_flags` (27 to 28); `cmd/mount.rs` tests that list `Cmd::Mount` fields; the two `signal_stop` tests in `store_host.rs` (new argument); all tests that call `mark_store_busy_for_test` (20 uses; the wrapper keeps the name); `docs/user/commands.md`.

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json` (the key is absent), so this section applies. The phase adds no network, file or crypto surface.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | no | — |
| V5 Input Validation | yes | one range check (1..=66) on a number from a flag, a variable or a TOML key; the same function for all three; refuse at start |
| V6 Cryptography | no | — |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A huge or zero `stall_limit` makes the daemon wait for ever or abort at once | Denial of service | the check; the bound comes from `SUBMIT_WAIT`; refused before anything starts |
| A later mount gives another limit and changes the store process | Tampering | the store-wide refusal (`check_store_options`) |
| A text of an error repeats a secret | Information disclosure | the new messages name a number and a bound only |

## Project Constraints (from CLAUDE.md and owner rules)

There is no `./CLAUDE.md` in the repo. The user's global instructions (`~/.claude/CLAUDE.md`) say: use the graphify skill on `/graphify`; avoid work of little or no value. Owner rules from memory that bind this phase:
- No raised timeout and no added retry; no wait changes behavior here (see Open Question 4 for the one place where it can).
- Virtual time in tests (injected `Clock`, no real sleeps); `scripts/time-inventory.sh --gate` stays green.
- Dependency injection through `App` and `Config`; no globals.
- Coverage floor 95.00; merge only when `gh pr checks N` exits 0 and the head contains current develop.
- Every docs page written or changed goes through `af:plain` (STE). Commit trailer from the system reminder on every commit. No work-side project names, no e-mail, no license talk in repo text.
- Store compat: no format change here (none made).
- Long-running background waits need a timeout.

## Sources

### Primary (HIGH: read from this tree, this session)
- `crates/storage-engine/src/writer.rs` (Core 348-370, Unwound 432-459, store_in 1880-2010, wait_slot 2088-2109, flush 2240-2285, serve 3120-3140, upload 3144-3172, write_pack 3185-3235)
- `crates/storage-engine/src/store.rs` (Clock trait 49-75, SystemClock 176-190, Store 521-575, Store::new 637-655)
- `crates/storage-engine/src/busy.rs`, `lib.rs`, `manual_clock.rs`, `tests/seal.rs`, `tests/stop.rs`
- `crates/chunk-store/src/lib.rs` (timed_out 56, is_store_busy 86, with_progress), `engine.rs` (map_err 217-232, with_writer 495, close 843-868, set_zstd_level 925-960, busy_counters 905, on_branch 355)
- `crates/metadata/src/store.rs` (1010, 1337, 1359-1371, 1500-1515), `store_io.rs` (143-200, 340-375), `crates/slicefs-traits/src/metadata.rs` (MetaError 15-55)
- `crates/slicefs/src/filesystem.rs` (270-385, 1590-1625, 2520-2527, 4286-4310, 4342-4364, 4704-4718), `retry.rs` (636-750), `handlers.rs` (callers), `signals.rs`, `mount.rs` (874-905, 1940-2005, 2470-2505), `store_host.rs` (87-106, 594-633), `fuse_callbacks.rs` (365-400, 1405-1452), `tar/mount.rs` (234), `app.rs`, `opener.rs`, `config.rs`, `pool.rs` (28-60, 100-160), `stop.rs`
- `crates/slicefs-cli/src/cli.rs` (72-108, 200-420), `config_file.rs` (70-135, 200-230, 515-545), `cmd/mount.rs` (1-130, 225-300), `tests/store_busy_tests.rs`
- `docs/user/config.md`, `docs/user/commands.md`, `scripts/docs-check.py`, `scripts/time-inventory.sh`, `.github/workflows/ci.yml:174-179`, `scripts/safety/coverage-floor.txt`
- `.planning/research/ARCHITECTURE.md`, `SUMMARY.md`, `PITFALLS.md` (13), Phase 67 `67-01-SUMMARY.md`, `67-VALIDATION.md`

### Secondary / Tertiary
None. No web source was needed.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no package; std only).
- Architecture: HIGH for places and call paths; MEDIUM for the two design refinements (Store-level counter, two-level stop flag), which need a confirm.
- Pitfalls: HIGH (read from the tree); the extra-retry effect (Part 4) is reasoned from the loop conditions, not run.

**Research date:** 2026-12-24
**Valid until:** until the next merge into develop that touches `writer.rs`, `filesystem.rs`, `mount.rs` or `config_file.rs` (line numbers move); the design holds longer.
