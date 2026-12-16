---
phase: 56-virtual-time-leftovers
plan: 05
subsystem: tests
tags: [virtual-time, manual-clock, stress-harness, VT-03]
status: complete
requires:
  - phase: 56-04
    provides: SPIKES table (s5_gate_fairness is test-spike) and the exit rule of an event poll
provides:
  - the stress harness of the default suite on a ManualClock through an App (common::manual_app)
  - commits at exact virtual times (StopSignal::wait on the clock of the file system, tracked)
  - no fixed record of time-inventory.sh in stress_harness.rs
affects: [56-08]
tech-stack:
  added: []
  patterns:
    - "the work moves the clock: Ctx::keep_going calls ManualClock::advance(OP_TIME) for each admitted op"
    - "two guards: virtual time below Tuning::default().slot_wait, and ManualClock::sleepers() == 0 in keep_going"
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/stress_harness.rs
decisions:
  - "The track of the commit loop is taken by the spawned closure in run() (before a channel tells run() to start the workers), not inside commit_loop_every"
  - "OP_TIME stays at the start value 4 ms: the whole default binary passes with it"
  - "The file system of a manual run uses App::open_store (the main form), not the store_busy_tests fallback"
metrics:
  duration: 14min
  completed: 2026-12-16
estimate:
  tokens: 90000
  tasks: 2
actuals:
  tokens: 6088
  tasks: 2
  commits: 2
plan_head_before: e8b89382be3a18a9ad3d37350c9e07e9e180edea
plan_head_after: 2ec5b9f3210d03709ececf6554b8e4bf9c2b694b
---

# Phase 56 Plan 05: The stress harness on the manual clock Summary

The default stress runs now open their file system through an `App` on a `ManualClock`. Each op that a worker starts moves the clock by `OP_TIME` (4 ms). The commit thread waits on a tracked `StopSignal` of that clock, so the commits fall at exact virtual times. No fixed real wait is left in `stress_harness.rs`.

## Commits

| Task | Commit | What |
|------|--------|------|
| 1 (tracer) | 3a98141b | `test(56-05): the stress harness runs on the manual clock; commits on virtual time` |
| 2 | 2ec5b9f3 | `test(56-05): no fixed wait is left in the stress harness` |

## What changed (crates/slicefs-cli/tests/stress_harness.rs)

- `Config::real_time`: false in `short_cfg` (so also in `serialize_off_target` and `crash_replay_matches_apply`). True in `Config::from_env` (`long_run`) and in `spike_ctx_with`.
- `new_fs_on(app, store, wal)`: the engine store comes from `app.open_store(&Location::Dir(..), &OpenMode { front: Some(opts), lease_proof: None, scratch: opts.scratch, local: None })`. The journal is `common::open_log` (`TEST_STORE_ID`). `run()` builds the `App` with `common::manual_app(manual, Tuning::default())` and asserts that `fs.clock()` is that `ManualClock`.
- `Ctx` has `clock: Arc<dyn Clock>` and `manual: Option<Arc<ManualClock>>`. `deadline` is an `Option<Duration>` of `clock`. `keep_going` asserts `manual.sleepers() == 0` and then calls `manual.advance(OP_TIME)` after `ops_done.fetch_add`.
- `commit_loop(&self, stop: &StopSignal)` and `commit_loop_every(&self, stop: &StopSignal, every)`: each round is `let stopped = stop.wait(every);`. The 10 ms sleep loop is gone. In `run()`, the commit thread takes `stop.track("stress commit loop")` and then drops a channel sender. `run()` receives on the channel before it spawns the workers. After the workers join, `stop.stop()`.
- `Report::virtual_time`. `print_report` prints `STRESS run mode=.. ops=.. commits=.. virtual_ms=..` above the `max_inflight=N` line (that line has not changed). `check_short` prints `STRESS commits ... commits=N want=M` and asserts `commits == ops x OP_TIME / COMMIT_EVERY + 1` and `commits >= 3`.
- `run()` asserts that the virtual time at the end of the workers is below `Tuning::default().slot_wait`. The assert is after the thread scope, so a failure cannot leave the commit thread waiting.
- S7: the committer uses `StopSignal::with_clock(ctx.clock)` (the system clock). `s7mem::sample(stop: &StopSignal)` loops `while !stop.wait(50 ms)`. `SetOnDrop` is now `StopOnDrop(&StopSignal)`.
- `start_deadlock_watchdog`: `let cycles = loop { sleep 1 s; if !cycles.is_empty() { break cycles; } };`, then the report and the `abort()`. The comment is now `// real time: event poll: a lock cycle that parking_lot::deadlock::check_deadlock finds (checked once each second)`.
- The six reason comments of `s5_gate_fairness` now start with `// spike S5 (by hand):` and keep their reason text.

## Baseline for 56-08

The unchanged file (HEAD e8b89382), debug build, macOS host. Plan 56-06 was running on the same host at the same time.

The unchanged binary does not print the `ops` of the timed tests (`ops=` is printed only by `long_run`). Thus I added one temporary `println!` at the end of `run()`, built the binary, copied it and restored the file with `git checkout -- <file>`. Then I ran that copy 3 times. The temporary line was never committed. I also ran the unchanged binary 3 times for the `finished in` times.

`finished in` of the whole binary:

| Binary | Run 1 | Run 2 | Run 3 | Median |
|--------|-------|-------|-------|--------|
| unchanged | 15.66 s | 16.82 s | 16.19 s | 16.19 s |
| unchanged + ops line | 15.30 s | 15.51 s | 22.99 s | 15.51 s |

`ops` (real time; all with `max_inflight=4`):

| Test / mode | secs | Run 1 | Run 2 | Run 3 | Median | On the manual clock at 4 ms |
|-------------|------|-------|-------|-------|--------|-----------------------------|
| serialize_off_target one-file | 2 | 165 | 155 | 168 | 165 | 500 |
| serialize_off_target many-files | 2 | 212 | 196 | 85 | 196 | 500 |
| serialize_off_target multi-handle | 1 | 488 | 450 | 288 | 450 | 250 |
| crash_replay_matches_apply many-files | 1 | 121 | 104 | 108 | 108 | 250 |
| crash_replay_matches_apply one-file | 1 | 121 | 77 | 38 | 77 | 250 |

After this plan (OP_TIME = 4 ms), the whole binary takes 21.06 s, 21.14 s, 21.25 s and 21.44 s in 4 runs. The 2 s timed modes now make about 2.5 to 3 times the real-time ops. Plan 56-08 calibrates OP_TIME from these numbers.

## Results

- `short_one_file` (tracer): `STRESS run mode=one-file ops=600 commits=10 virtual_ms=2400`, then `STRESS commits mode=one-file ops=600 commits=10 want=10`. Passed.
- `short_many_files`: `ops=160 commits=3 want=3` (virtual 640 ms, 2 mid-run commits).
- Whole default binary: `6 passed; 0 failed; 5 ignored` in 4 runs. The timed modes: one-file and many-files `ops=500 commits=9 virtual_ms=2000`, multi-handle `ops=250 commits=5 virtual_ms=1000`, each `max_inflight=4`. The crash replay has records 91 to 158 after the last cut.
- The `panicked at crates/chunk-store/src/sync.rs:255` line in the log is from `strict_gate_catches_a_request_without_the_gate` (`#[should_panic]`). That test still uses `new_fs` on the system clock.
- deadlock-detect `long_run` (`STRESS_SECS=2 STRESS_THREADS=4 STRESS_SERIALIZE=0 STRESS_MODE=both STRESS_FILE_MIB=4 STRESS_SEED=2102`): `rc=0 max_inflight_min=4 lines=2`. There was no `STRESS watchdog` line and no `STRESS deadlock detected` line. The run printed `STRESS run mode=one-file ops=1246 commits=5 virtual_ms=-` and `STRESS run mode=many-files ops=908 commits=3 virtual_ms=-` (system clock, real `STRESS_SECS`).
- `s7_budget_baseline` (`S7_THREADS=2 S7_FILE_MIB=4 S7_WRITE_MIB=2 S7_COMMIT_SECS=1`): passed in 1.26 s. Its heap line: `S7 heap peak_live_mib=37 rss_at_peak_live_mib=0 peak_rss_sample_mib=0 live_at_peak_rss_mib=0 anon_at_peak_rss_mib=0 file_at_peak_rss_mib=0 end_live_mib=22 end_mmap_mib=0 end_malloc_free_mib=128 end_rss_mib=0 end_anon_mib=0 end_file_mib=0`. The `S7 threads=2 ...` line is also there. The RSS fields are 0 because macOS has no `/proc/self/status`.
- `cargo test -p slicefs-cli --features deadlock-detect --test stress_harness --no-run`: exit 0.
- `bash scripts/time-inventory.sh --gate`: exit 0. There are 0 `fixed` records in `stress_harness.rs` (HEAD had 9 of them). These hits are left: `start_deadlock_watchdog` 1 x `test-event-poll`, `s5_gate_fairness` 6 x `test-spike`, and `s7_budget_baseline` 1 x `test-event-poll` (the flusher start poll, not changed). There are no hits in `commit_loop_every` or `sample`.
- Grep criteria: `common::manual_app(` 1, `StopSignal::with_clock(` 2, `advance(OP_TIME)` 1, `sleepers()` 1, `slot_wait` 1, `Instant::now() + Duration::from_secs(s)` 0, `break cycles` 1, `// spike S5 (by hand):` 6, `fixed wait (` 0.
- clippy, the plan's command `cargo clippy -p slicefs-cli --tests -- -D warnings`. On the default toolchain of this host (nightly 2026-02-11), the exit is 101 because of an error that was there before this plan (see deviation 1). With the pinned toolchain of the clippy gate (`RUST_STABLE: "1.100.0"`, `.github/workflows/safety.yml:42`, used by `scripts/safety/clippy.sh:22`), the exit is 0. No line names `stress_harness.rs` on either toolchain. `cargo +1.100.0 clippy -p slicefs-cli --features deadlock-detect --test stress_harness -- -D warnings`, which compiles the changed deadlock checker, also gives exit 0.
- Output parsers: `scripts/safety/deadlock.sh:47,48,67` reads `STRESS deadlock detected`, `STRESS watchdog` and `^max_inflight=N$`. `scripts/release/safety-report.sh:255` reads the `DEADLOCK long_run=ok` line of deadlock.sh. No script reads the new `STRESS run ...` or `STRESS commits ...` lines, and these lines match no pattern of those scripts.

## Clock-wait table (confirmed at 3a98141b)

| # | Clock wait | Reached by a manual run? | Evidence (file:line) |
|---|---|---|---|
| 1 | commit thread `StopSignal::wait(COMMIT_EVERY)` | yes, tracked; `advance` waits until the pass ends; `stop.stop()` ends it | `crates/slicefs/src/stop.rs:151` (`wait_on`), `:169` (sliced `wait_timeout`); `crates/storage-engine/src/manual_clock.rs:388` (a new track starts `Running`, so the first `advance` waits until the loop is in its first wait). The exact commit counts (10, 3, 9, 5) show it |
| 2 | lease renewal `RenewThread` / `keep_alive` | no | `crates/slicefs/src/lease.rs:288,312` (`while !stop.wait(every)`). Only `mount.rs:1177-1178`, `stats.rs:302`, `roots.rs:803` and `scrub.rs:737` start one. `keep_alive` (`crates/storage-engine/src/build.rs:511`) has no caller in slicefs, chunk-store or metadata. The harness uses `common::open_log` and `SliceFsFilesystem::new` |
| 3 | `CellGuard::wait_step` | yes; ends at the event `done` (real I/O of the stepping worker) | `crates/slicefs/src/filesystem.rs:712` (`token.done.wait_on(&*clock, slice)`), `:279` (`STEP_WAIT` 15 s). The run stays below 10 s (assert) |
| 4 | upload slot wait | yes; ends when a seal ends (seal thread, real I/O) | `crates/storage-engine/src/writer.rs:1225-1230` (`slot_wait` deadline on `store.clock`), `crates/storage-engine/src/store.rs:330` (`slot_wait` 10 s). The run stays below it (assert) |
| 5 | `request::pause` in `handle_write_retrying` / `busy_retrying` | no; a retry needs an EIO with the store-busy flag (row 4 at its limit). A `debug_assert!` comes first with the gate held | `crates/slicefs/src/handlers.rs:550` and `:590` (`if !matches!(r, ..Error(libc::EIO)) \|\| !take_store_busy() { return r; }`), `debug_assert!` at `:563,603`, pause at `:568,608`. In the harness, only S7 (system clock) calls `handle_write_retrying`. `busy_retrying` is reached through `handle_flush` (`:325`) |
| 6 | `hold_shared_until` pause | no; with no request deadline it is `hold_shared` | `crates/slicefs/src/filesystem.rs:2411-2412` (`let Some(deadline) = deadline else { return Some(hold_shared(gate)) }`), pause at `:2428`. The harness has 0 `RequestScope` |
| 7 | `Store::again` retry sleep | no; only `Transient`/`TimedOut` | `crates/storage-engine/src/store.rs:475`. `crates/storage/src/error.rs:78-87` (`io_err` gives `NotFound`, `AlreadyExists`, `NoSpace`, `Io`) |
| 8 | `throttle_wait` | no; only `throttle_write` calls it | `crates/slicefs/src/filesystem.rs:2349`, `:3839`. `throttle_write` callers: `fuse_callbacks.rs:280,298`, and in the harness only S7 with `S7_FLUSHER=1` (system clock), `stress_harness.rs` S7 `put` |
| 9 | flusher loop | no; the default runs start no flusher | `crates/slicefs/src/flusher.rs:60` (`run_flusher`). Callers: `fuse_callbacks.rs:1378`, `mount.rs:1157`, S7 only (system clock) |
| 10 | pool and retry-park waits | no; FUSE path only; the harness calls the handlers directly | `crates/slicefs/src/pool.rs:468,511`, `crates/slicefs/src/retry.rs:287,384,547`. The harness names `pool::` only for `DEFAULT_WORKERS_MAX` (S7) |
| 10a | collector loops | no; only `CollectorThread::start_with` (mount) and the `gc` command | `crates/slicefs/src/collector.rs:206` (`store.clock.sleep(store.t.poll)`), `:281` (`stop.wait(every)`); `crates/storage-engine/src/collect.rs:358,548,1033,1054,2150`; caller `mount.rs:1193` |
| 10b | slot wait with no limit (`slot_backpressure`) | no; only `wait_for_upload_slots` sets it (seed batch writer) | `crates/storage-engine/src/writer.rs:937,1218`; `crates/chunk-store/src/engine.rs:655`, caller `crates/slicefs/src/seed.rs:371` |
| 11 | write-log wait `metadata::wal::wait_for` | **no** (the plan's row says yes) | `crates/metadata/src/wal/mod.rs:245-246`: it is `#[cfg(test)] pub(crate)`, so it is only in the unit tests of `metadata`. It is not compiled into the harness, and it is real time if reached. This is not a blocker: it is not a clock wait in any case |

No pure clock sleep (rows 5, 6, 7, 10a) is reachable. The only tracked loop of a manual run is the commit thread. The `sleepers() == 0` assert in `keep_going` never fired in the runs above. The virtual time peaked at 2400 ms, below `slot_wait` (10 s).

## Cost: no new op during a queued commit (code review IN-04)

On the manual clock, each worker calls `manual.advance(OP_TIME)` in `keep_going` before each op. An advance that reaches a `COMMIT_EVERY` deadline holds the `driver` mutex of the clock (`manual_clock.rs` `advance` holds it through `settle`) until the tracked commit loop ends its whole pass: the wait for the exclusive gate, the commit and the release. While it waits, the `keep_going` of each other worker blocks on `driver`. So only the ops that are already in flight (at most `threads - 1`) overlap the wait of the commit for the gate. Before this plan, the workers sent new shared requests while the commit was queued for the exclusive gate.

- This is the cost of the choice of the plan (advance in `keep_going`, so that virtual time is ops x `OP_TIME` and the commit count is exact; no pump).
- The per-PR stress tests (`serialize_off_target`, `crash_replay_matches_apply`) no longer cover new requests that arrive at random while a commit is queued.
- What still covers it: fixed tests that queue a commit behind a held shared gate (`flusher_tests.rs` around lines 710-731 and 770-795, `commit_timer.rs:222`), and `long_run` on real time in the release safety gate (`scripts/safety/deadlock.sh`).
- Each op also goes through `driver`, so all admissions are serialized. This can be a part of the open slowdown of the binary (`deferred-items.md` item 2). That is not shown.
- To get the overlap back in the per-PR suite: one ticker thread moves the clock by `OP_TIME` for each counted op, so that the workers do not wait for the commit. Then the commit count assert must allow a range (the ops in flight), and the exact count is lost. Owner call.

## Deviations from Plan

### Auto-fixed / adjusted

**1. The plan's clippy command exits non-zero on this host, because of an error that was there before this plan**
- **Found during:** Task 2 verify
- **Issue:** `cargo clippy -p slicefs-cli --tests -- -D warnings` on the default toolchain (nightly 2026-02-11, rustc 1.95.0-nightly) exits 101. The cause is `crates/slicefs-cli/tests/multi_handle_posix.rs:58` (`leading irrefutable pattern in let chain`). This plan did not change that file (`git diff e8b89382 -- crates/slicefs-cli/tests/multi_handle_posix.rs` is empty). No error or warning names `stress_harness.rs`.
- **What I did:** I did not fix it, because it is out of scope. The same command on the pinned toolchain of the clippy gate (`1.100.0`, `.github/workflows/safety.yml:42`) exits 0. I did not write it to `deferred-items.md`, because plan 56-06 runs in parallel and can write that file too.

**2. [Rule 3 - Blocking] Baseline ops needed a temporary print line**
- **Found during:** Task 1 step 0
- **Issue:** The unchanged binary does not print `ops` for `serialize_off_target` or `crash_replay_matches_apply` (`ops=` only in `long_run`), so step 0 could not record them.
- **Fix:** I added one temporary `println!` at the end of `run()`, built the binary and copied it. Then I restored the file with `git checkout -- crates/slicefs-cli/tests/stress_harness.rs` and ran the copy 3 times. I used no stash, and the temporary line was never committed. I also kept the 3 `finished in` times of the binary with no change.
- **Commit:** none (measurement only)

**3. The track of the commit loop is taken by the caller, not inside `commit_loop_every`**
- **Found during:** Task 1 step 4
- **Issue:** The plan has `commit_loop_every` take `stop.track(..)`. It also says that `run()` must know that the track is there before it spawns the workers. With the plan's signature `(stop, every)`, `commit_loop_every` cannot tell `run()` that the track is ready.
- **Fix:** The scoped commit thread in `run()` takes `stop.track("stress commit loop")`, drops the sender of a channel, and then calls `ctx.commit_loop(&stop)`. `run()` does `tracked.recv()` before the workers start. `commit_loop_every` keeps the plan's signature, and its doc says that the caller takes the track on a manual clock. The S7 committer (system clock) takes no track, because a track is a no-op on the system clock.

**4. Clock-wait row 11 is not reached** (see the table). This is a documentation fix only.

None of the other steps changed: OP_TIME stays at the start value 4 ms (no load failure). The App form of the file system works with `common::reload_and_replay` (no fallback).

## Deferred Issues

- The nightly-only clippy error in `multi_handle_posix.rs:58` (deviation 1).

## Threat Flags

None. The changes are test code only, and they add no new surface.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/stress_harness.rs
- FOUND: 3a98141b (ancestor of HEAD)
- FOUND: 2ec5b9f3 (ancestor of HEAD)
