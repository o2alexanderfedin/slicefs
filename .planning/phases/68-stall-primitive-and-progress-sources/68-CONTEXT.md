# Phase 68: Stall primitive and progress sources - Context

**Gathered:** 2026-12-24
**Status:** Ready for planning

<domain>
## Phase Boundary

This phase only adds the parts. No wait moves onto them yet (Phases 69-72 do that), so no wait changes its behavior here.

It delivers:
- `Stall`: one pure no-progress detector on the injected `Clock` (STALL-01).
- A store-wide progress count that goes up at each finished pack upload (ok or error), readable by any thread (`Writer::progress()`, `ChunkStore::progress()`) (STALL-01).
- `mount.stall_limit` in `Config` (TOML, env, flag), default 60 s, with a start check of the pool watchdog bound `SUBMIT_WAIT > 3 x stall_limit` (`SUBMIT_WAIT` is 200 s, so the maximum is 66 s) (STALL-02).
- The busy mark set where the store wait ends (in chunk-store, where the timeout error is built), so a caller on the same thread can tell "busy" from a real error for an error of any type (STALL-03).
- A stop flag, set at the first stop signal and at the entry of `destroy`. A wait on `Stall` that sees the flag ends at once, with no advance of the clock (STALL-04).

</domain>

<decisions>
## Implementation Decisions

### Public setting
- The setting is `mount.stall_limit`: TOML `mount.stall_limit`, env `SLICEFS_MOUNT_STALL_LIMIT`, flag `slicefs mount --stall-limit <SECONDS>`. Whole seconds, 1 to 66, default 60. It is an option of the whole store, like `mount.unmount_limit`: a later mount of the same store process with a different value is refused, and the message names the option and both values. A value outside 1..=66 is refused at start, and the message names the bound `SUBMIT_WAIT > 3 x stall_limit` (200 s). — **Reversibility:** costly — a public CLI flag, env name and TOML key that scripts and config files use.

### Decided autonomously
- [Stall] Q: "Where does `Stall` live and what shape?" → Selected: "`storage_engine::Stall { seen, since, limit }` with `new(progress, now, limit)`, `observe(progress, now) -> bool` (true = no progress for `limit`), `left(now)`; pure, no lock, no clock inside; the same shape as `pool::Watch`" — an internal type.
- [Progress] Q: "What counts as progress?" → Selected: "`Core.done`, a monotonic `AtomicU64`, +1 at each end of a pack upload (ok or error) in `Core::upload` under the flight lock before `notify_all`; `Writer::progress()` and `ChunkStore::progress()` read it" — internal; the research names one pack per end as the granularity limit.
- [Busy mark] Q: "Where is the busy mark set?" → Selected: "Move the thread-local mark from slicefs (`filesystem.rs`, `note_store_busy` / `take_store_busy`) into chunk-store, set where the store-wait timeout error is built; the slicefs functions stay as thin wrappers" — internal move, the callers keep their names.
- [Stop flag] Q: "Where does the stop flag live?" → Selected: "One `AtomicBool` per store process, injected through `App` (no globals), set by the signal handler at the first signal and at `destroy` entry; `Stall` users read it through a small handle" — internal.
- [Tests] Q: "How are the parts tested?" → Selected: "Manual clock only: `Stall` boundary (no progress at exactly `limit`, not before; progress restarts the count); progress count read from another thread; config precedence flag > env > TOML > default and the 1..=66 check; busy mark for a non-io error type; stop flag ends a wait with no clock advance" — test code only.

### Claude's Discretion
- The Rust names of the stop-flag handle and the progress accessor, provided that the public names above stay.
- Whether `stall_limit` is also passed to `Tuning` now or only in Phase 70, provided that no wait changes behavior in this phase.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `pool::Watch` (`crates/slicefs/src/pool.rs` about line 120): the shape to copy for `Stall`.
- `mount.unmount_limit` (`crates/slicefs/src/config.rs`, `crates/slicefs-cli/src/config_file.rs` key table, `store_host.rs` store-option check): the pattern for a store-wide option with env and TOML. `mount.stall_limit` also gets a flag (see the `Key` rows with `arg:` set).
- `pool::SUBMIT_WAIT` = 200 s (`pool.rs:47`).
- The Phase 67 `BusyCounters` path (App -> opener -> Store -> ChunkStore -> filesystem): the pattern for injecting the stop flag.
- `ManualClock` and the store-busy test rigs (`crates/slicefs-cli/tests/store_busy_tests.rs`).

### Established Patterns
- DI through `App` and `Config`; no globals (owner rule).
- Tests on virtual time; `scripts/time-inventory.sh --gate` stays green.
- No timeout is raised and no retry is added (owner rule). `stall_limit` replaces fixed limits only in later phases.

### Integration Points
- `crates/storage-engine/src/writer.rs` (`Core::upload` about 3049-3076).
- `crates/chunk-store/src/engine.rs`, `crates/chunk-store/src/lib.rs` (`timed_out`, `is_store_busy`).
- `crates/slicefs/src/filesystem.rs` (busy mark today), `signals.rs`, `mount.rs` (`destroy`).

</code_context>

<specifics>
## Specific Ideas

- Milestone research: `.planning/research/ARCHITECTURE.md` ("Shared primitive: `Stall`", the component table) and `SUMMARY.md` Phase 2.
- The pool bound is restated in the research: each wait of a request job ends at most `stall_limit` after its last progress, so `SUBMIT_WAIT > 3 x stall_limit` must hold.
- Docs for the new key (`docs/user/`) go through af:plain. The full user text about waits is Phase 73 (DOC-02); this phase adds only the key to the commands and config pages.

</specifics>

<deferred>
## Deferred Ideas

- A part-level progress tick from the backend (S3 multipart parts, chunked local write), for one pack that takes longer than `stall_limit`. Research: do not add in v2.10 unless evidence shows a real case.
- `store.stall_limit` naming and a TOML/env-only variant were considered and not chosen.

</deferred>
