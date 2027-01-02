---
phase: 68-stall-primitive-and-progress-sources
verified: 2026-12-24T12:00:00Z
status: passed
score: 5/5 must-haves verified
covered_files:
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-01-PLAN.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-01-SUMMARY.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-02-PLAN.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-02-SUMMARY.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-03-PLAN.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-03-SUMMARY.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-04-PLAN.md"
  - ".planning/phases/68-stall-primitive-and-progress-sources/68-04-SUMMARY.md"
  - "crates/chunk-store/src/engine.rs"
  - "crates/chunk-store/src/lib.rs"
  - "crates/slicefs-cli/src/cli.rs"
  - "crates/slicefs-cli/src/cmd/mount.rs"
  - "crates/slicefs-cli/src/config_file.rs"
  - "crates/slicefs-cli/tests/store_busy_tests.rs"
  - "crates/slicefs/src/app.rs"
  - "crates/slicefs/src/config.rs"
  - "crates/slicefs/src/filesystem.rs"
  - "crates/slicefs/src/fuse_callbacks.rs"
  - "crates/slicefs/src/mount.rs"
  - "crates/slicefs/src/opener.rs"
  - "crates/slicefs/src/store_host.rs"
  - "crates/storage-engine/src/lib.rs"
  - "crates/storage-engine/src/stall.rs"
  - "crates/storage-engine/src/store.rs"
  - "crates/storage-engine/src/writer.rs"
  - "crates/storage-engine/tests/progress.rs"
  - "docs/user/commands.md"
  - "docs/user/config.md"
covered_digest: "v4:sha256:215f1ed4a024cee3db67433cd6949601770012f34d46a1cd6f27809ce4236a58"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 68: Stall primitive and progress sources - Verification Report

**Phase Goal:** One no-progress detector and one store-wide progress count exist on the injected clock, so each later wait can end by "no progress for the stall limit" and not by a fixed time. This phase only adds them; the waits move onto them in Phases 69-72.
**Verified:** 2026-12-24
**Status:** passed
**Re-verification:** No - initial verification

## Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `Stall` reports "no progress" at exactly `stall_limit` and not before; progress restarts the count; no real time (STALL-01) | VERIFIED | `crates/storage-engine/src/stall.rs`: `observe` uses `>= limit` and resets `since` on any change. Tests on `ManualClock` (`LIMIT - 1ns` false, `LIMIT` true; a change restarts). `cargo test -p storage-engine --lib stall`: 5 passed. Pure type: no lock, no clock read. |
| 2 | Store-wide count +1 at each finished pack upload; a thread that did not start the upload can read it (STALL-01) | VERIFIED | `Store.progress: Arc<AtomicU64>` (`store.rs`); `fetch_add(1, Release)` in `Core::upload` inside the flight-lock block before `notify_all`, and in `Unwound::drop` (panic only, guarded by `counted`). `Writer::progress()` and `ChunkStore::progress()` read with one `Acquire` load, no lock. Count lives on `Store`, so `set_zstd_level` does not reset it. `--test progress`: 4 passed (ok end, error end, upload thread, new writer, unwind counts once). `opener::a_finished_upload_and_a_stop_reach_each_store_of_an_app` reads the count from another thread: pass. `chunk-store --lib`: 79 passed. |
| 3 | `stall_limit` by flag, env, TOML; default 60 s; start check refuses a value that breaks `SUBMIT_WAIT > 3 x stall_limit`, message names the bound (STALL-02) | VERIFIED | `config.rs`: `STALL_LIMIT_MAX = (SUBMIT_WAIT-1)/3 = 66`, `check_stall_limit` is the single check, called by `parse_stall_limit` (clap and key table) and `ConfigBuilder::build`. Error text contains `1-66`, `SUBMIT_WAIT > 3 x stall_limit`, `200 s`. Key row `mount.stall_limit` / `SLICEFS_MOUNT_STALL_LIMIT` / `--stall-limit` in `config_file.rs`; `with_config` passes `c.stall_limit.or(stall_limit)`. Store-wide row `--stall-limit` in `store_options` (a join with another value is refused, tested). Docs rows in `config.md` and `commands.md`. `slicefs-cli --lib config_file`: 23 passed (precedence flag > env > file, 0 and 67 refused with the bound text). |
| 4 | Busy mark set where the store wait ends; for an error of any type, a same-thread caller (the commit) can still tell busy from a real error (STALL-03) | VERIFIED | `chunk-store/src/lib.rs`: `timed_out()` calls `mark_store_busy()` before it builds the error; it is the only place that builds the store-wait error (`engine.rs:229`, `map_err(E::Busy)`). The thread-local mark is independent of the error type. slicefs `note/clear/take_store_busy` are thin wrappers over chunk-store. Evidence by two tests together: (a) `a_store_wait_timeout_sets_the_busy_mark_for_any_error_type` (chunk-store unit): mark set via `map_err(Busy)`, text-only form is irrelevant to the mark; `LeaseLost` and `Stopped` do not set it; (b) `a_commit_that_meets_a_busy_store_keeps_the_busy_mark` (`store_busy_tests`): mark cleared right before `commit()`, commit errs after waiting >= `STORE_WAIT` on the manual clock, and `take_store_busy()` is true on the commit thread, then false. 10/10 `store_busy_tests` pass. Judgment: met. The commit error here is `MetaError::Io`, not `Corrupted(String)`, so the `String`-flattened path is shown at the chunk-store level only. This is sound because the mark is set at the source, not derived from the error type. |
| 5 | Stop flag set at the first stop signal and at the entry of `destroy`; a wait on `Stall` that sees it ends at once with no clock advance (STALL-04) | VERIFIED | `StopFlag` (process + own parts, `for_store`) in `stall.rs`; `Stall::check` returns `Stopped` before it reads the count. `signal_stop` calls `stop_flag.stop_process()` first (`store_host.rs`); `MountedFs::destroy` calls `stop_own()` at entry, before the pool drain (`fuse_callbacks.rs`); `--tar` mount hook also sets own flag (`tar_destroy_hook`). `App::stop_flag()` is the process part; `open_store` gives `for_store()` per store. Tests: stall unit test (clock unchanged, `next_deadline() == None`), `destroy_sets_the_stop_flag_before_the_drain` (process part stays clear), `a_signal_after_the_first_root_ended_stops_the_others`, `a_busy_joined_mount_is_stopped_after_the_limit`, `the_end_of_a_tar_mount_sets_the_own_stop_flag`: all pass. |

**Score:** 5/5 truths verified, 0 behavior-unverified.

### Requirements Coverage

| Requirement | Source Plan | Status | Evidence |
|-------------|-------------|--------|----------|
| STALL-01 | 68-01 | SATISFIED | Truths 1, 2 |
| STALL-02 | 68-02 | SATISFIED | Truth 3 |
| STALL-03 | 68-03 | SATISFIED | Truth 4 |
| STALL-04 | 68-01, 68-04 | SATISFIED | Truth 5 |

No orphaned requirements: REQUIREMENTS.md maps exactly STALL-01..04 to Phase 68. Note: the checkboxes and the traceability table in `REQUIREMENTS.md` still read "Pending"; the orchestrator updates them at phase close.

### Anti-Patterns

No `TBD`, `FIXME`, `XXX`, `todo!` or `unimplemented!` in added lines. `scripts/time-inventory.sh --gate`: unclassified=0, fixed-wait=0. No wait uses `stall_limit`, `Stall` or `StopFlag` yet: by design for this phase (CONTEXT, ROADMAP goal). The user-facing help and docs say so explicitly.

### Notes for later phases (not gaps; recorded in CONTEXT `deferred`)

- A mount whose start fails ends through `Started::stop` and skips `destroy`, so its own flag is not set (Phase 69).
- A real-time condvar wait does not wake on the flag alone; a wake source is needed (Phases 69-70).
- The final commit after `destroy` runs with the flag set (Phase 70).
- The commit loses the busy mark where `metadata` makes `Corrupted(String)` from errors kept on other threads (Phase 71).
- The "no wait uses it yet" user text must be removed when the first wait moves (Phase 69).

### Not run

The Docker Linux phase gate (`scripts/docker-linux-test/run.sh`) was not run by this verification. Local macOS runs of the targeted tests above all pass.

### Human Verification Required

None.

## Gaps Summary

No gaps. All four requirements and all five success criteria are met by code that exists, is wired from the `App` through the opener, `Store`, `ChunkStore`, filesystem, signal-stop and `destroy`, and is covered by tests on a manual clock.

---

_Verified: 2026-12-24_
_Verifier: Claude (gsd-verifier)_
