---
phase: 72-pessimistic-step-fallback-655
verified: 2027-01-01T15:39:06Z
status: passed
score: 7/7 must-haves verified
covered_files: [".planning/phases/72-pessimistic-step-fallback-655/72-01-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-01-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-09-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-09-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-10-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-10-SUMMARY.md","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/cmd/mount.rs","crates/slicefs-cli/src/config_file.rs","crates/slicefs-cli/tests/config_file_tests.rs","crates/slicefs-cli/tests/lock_free_io.rs","crates/slicefs-cli/tests/step_fallback.rs","crates/slicefs-cli/tests/stress_harness.rs","crates/slicefs/src/app.rs","crates/slicefs/src/config.rs","crates/slicefs/src/filesystem.rs","crates/slicefs/src/handlers.rs","crates/slicefs/src/lib.rs","crates/slicefs/src/locks.rs","crates/slicefs/src/mount.rs","crates/slicefs/src/mount_target.rs","crates/slicefs/src/patient_wait_tests.rs","crates/slicefs/src/stats.rs","crates/slicefs/src/step_policy.rs","crates/slicefs/src/store_host.rs","crates/storage-engine/src/busy.rs","crates/storage-engine/src/lib.rs","crates/storage-engine/src/stall.rs","crates/storage-engine/src/writer.rs","crates/storage-engine/tests/upload_slots.rs","docs/releases/whats-new.md","docs/user/README.md","docs/user/commands.md","docs/user/config.md"]
covered_digest: "v4:sha256:b6abc6d4c7a542612fc28caf767dfabab96ca99c1e4d62f892fd99116c5944fd"
behavior_unverified: 0
overrides_applied: 0
re_verification:
  previous_status: gaps_found
  previous_score: 4/7
  gaps_closed:
    - "SC1: a real store error still gives its honest errno (through a locked step) - fixed by 72-09 (has_content, committed_size, has_manifest return Result; only NotFound is 'no content')"
    - "SC4a: a reader of another file is not blocked while file A falls back - fixed by 72-09 (with_inode_locked waits for a cell with no stripe held); one tracked exception, #900"
    - "SC4b: a writer plus an fsync loop on one file gives no EIO - the old UNCERTAIN item; 72-09 added a concurrent serialize-off test with forced drops"
    - "72-05 PLAN artifact short_one_file_drop_every_3_after_1 - 72-05-PLAN now names the replacement case short_one_file_small_limit_drop_every_1_after_1"
  gaps_remaining: []
  regressions: []
---

# Phase 72: Pessimistic step fallback (#655) Verification Report

**Phase Goal:** Contention on one file never fails a write: after K dropped steps the write runs its step with the cell locked and finishes, unless the store has a real error.
**Verified:** 2027-01-01T15:39:06Z
**Status:** passed
**Re-verification:** Yes. The report of 2026-12-30 had status gaps_found, 4/7. Plans 72-09 and 72-10 came after it.
**Tree:** branch gsd/v2.10-audit = develop dde06327 plus one audit docs commit (46eb9724). Phase 72 is merged into develop (#911). All tests below ran on this tree, debug build, toolchain 1.101.0, macOS, host load average about 250.

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1a | SC1 / STEP-01: with `test_drop_steps` 15, 16, 17 and 1000 the write (and the size change) returns success at all four `STEP_TRIES` sites; the tests fail before the change | VERIFIED | `step_fallback.rs` 58 of 58 pass (re-run now). Base-red records: 72-01-red-site-a.log, 72-04-red-site-a.log, 72-05-red-sites.log. Per-site table of the 2026-12-30 report is unchanged |
| 1b | SC1 / STEP-01: a real store error still gives its honest errno | VERIFIED | `committed_size`, `has_manifest`, `has_content` return `Result`; only `MetaError::NotFound` means "no content" or size 0; every other error goes through `meta_read_err` (EIO, busy mark) (filesystem.rs 3395-3418, 473-483). All callers use `?`: the append size read and the content check of `write_in_cell` (locked and unlocked, 4528-4533, 4584-4589), `setattr_size_open` (5964-5969), `overlay_base` (3519), `empty_rule` (2636), `destroy_steps` (2677). Tests pass now: 5 `cr01_*` cases in patient_wait_tests (28 fault cases: inode and manifest faults, locked and unlocked, call and handler), 2 `cr01_*` unit tests in filesystem.rs, `review72_cr01_an_unmount_...`, `step_fallback.rs::a_read_error_of_the_committed_state_gives_eio_and_keeps_the_file`, `step_fallback_locked_steps_keep_the_errno_of_a_store_error`. Red: 72-09-tdd-red.log (28 of 28), M43-M46; my own break of `has_manifest` (error to `Ok(false)`) made 4 of 8 cases of the content-check test fail |
| 2 | SC2 / STEP-01: after K dropped steps (default 3, `write.step_fallback` in `Config`, `off` or a number, injected through `App`) the step runs locked; `off` keeps the old behavior | VERIFIED | Wiring unchanged from the old report (`step_policy.rs`, `config.rs`, `app.rs`, `mount.rs`, `mount_target.rs`). Re-run now: 9 slicefs lib tests (`the_step_fallback*`, `recovery_settings_take_the_step_policy`, `wr02`, `in03`, `policy_of`), 3 slicefs-cli lib tests, `config_file_tests` 6 of 6, `lock_free_io::sixteen_dropped_stream_steps_give_eio` (Off) and `..._fall_back_by_default`, the `policy_off_*` site tests (in the 58). 72-09 adds the 0 check of an injected policy (M49, M50) |
| 3 | SC3 / STEP-02: `slicefs stats` shows the dropped steps and the fallbacks, and a test sees both counters go up | VERIFIED | `store_host::tests::a_stats_request_reads_the_step_counters_of_a_fallback_write` passes now (16 drops, 3 and 1 seen through `Op::Stats`, JSON and text). Mutations M15, M16, M36, M37 red (old logs) |
| 4 | SC4a / STEP-03: a reader of another file is not blocked while file A falls back | VERIFIED (one tracked limit, #900) | A read of another open file: `step_fallback_spike_b_a_parked_locked_step_blocks_only_its_own_file` passes. The stripe wait of the old report is fixed: `with_inode_locked` only tries the cell under the stripe; if the cell is held it drops the stripe, waits for the cell, and starts again (filesystem.rs 4217-4233). `review72_wr01_a_chmod_of_a_file_in_a_locked_step_holds_no_stripe_while_it_waits` passes (open, create and unlink of other files in the stripe of A end with no clock move). My own break (wait for the cell under the stripe) made it fail: all three other-file requests did not end. I checked every stripe holder in filesystem.rs (`uncount`, `with_inode_locked`, `new_entry` of create, `setattr_size_logged`, open, mkdir, link, unlink, rmdir, rename): only `reclaim_inode` (from `uncount` and `drop_last_link`, so from last close, unlink and rename over a last link) still waits for a cell with stripes held. Create calls `open_write` with the stripes held, but for a new inode (also a replay `at` number) no cell exists that a step can hold. That is issue #900 (open): it needs a failed last release, a size change by path that falls back, and an unlink of the last link at the same time; the wait is bounded by the stall limit and loses no data. The flusher can wait behind a locked step (IN-01); the docs say so |
| 5 | SC4b / STEP-03: a writer plus an fsync loop on one file gives no EIO | VERIFIED | `serialize_off_one_file_writers_and_an_fsync_loop_with_forced_drops` passes now: 8 threads, serialize off, `drop_every` 1, `After(1)`, 64 KiB limit; my run: steps_dropped 3, step_fallbacks 4, step_tries 0, 664 fsyncs, 478 fsyncs while other ops ran, 425 fsync and write overlaps, max_inflight 8, no EIO, no mismatch. `serialize_off_fsync_loop_replays_starvation_seed` also passes. Red: the test body changed after 72-09 (a31561fa, fair admission; `git diff 594c8b64 HEAD` adds asserts and removes none), so M53 is older than the current body. I ran it again with `Off` in place of `After(1)`: it failed with step_tries 198 and write errno 5 |
| 6 | SC4c / STEP-03: the rank checker and the stress harness (`drop_every`) show no deadlock | VERIFIED | Re-run now (debug, rank checker on): `short_one_file_drop_every_1`, `short_one_file_small_limit_drop_every_1_after_1`, `short_many_files_drop_every_3_after_1`, `serialize_off_target`, the two fsync-loop cases and `fsync_wave_prevents_virtual_budget_monopoly`: 7 of 7 pass. Old evidence (72-07-stress.log deadlock.sh runs) stands |

**Score:** 7/7 truths verified; 0 present-behavior-unverified. Every behavior truth has a named test that passed in this run.

### Closed since 2026-12-30

The report of 2026-12-30 (status gaps_found, 4/7) had these gaps and items. Each is closed now.

| Old item | What was wrong | Closed by | Checked now |
|----------|----------------|-----------|-------------|
| Gap 1, truth 1b (BLOCKER) | Locked twins read the size with `map_or(0, ..)` and `has_content` was a bool: a metadata read error became "size 0" or "no content" (review CR-01) | 72-09: `Result` at every reader, also the unlocked twins, `overlay_base`, `empty_rule`, `destroy_steps`; 72-10: `MetaError::Busy` sets the busy mark | Code read; cr01 tests pass; own red break |
| Gap 2, truth 4 (partial) | `with_inode_locked` waited for the cell while it held a stripe (review WR-01); the flusher waits behind a locked step (IN-01) | 72-09: try, drop the stripe, wait, start again (M47); IN-01 written in the docs | Code read; WR-01 test passes; own red break; all stripe holders checked; #900 is the one exception left |
| Gap 3 (mechanical) | 72-05 PLAN named `short_one_file_drop_every_3_after_1` | 72-09: 72-05-PLAN names `short_one_file_small_limit_drop_every_1_after_1` and the reason | 72-05-PLAN lines 30, 36, 37, 172, 189 |
| Human item: SC4b evidence | No in-tree concurrent writer plus fsync loop test with the fallback on | 72-09 test (above) | Test passes; own red break with `Off` |
| Human item: public names | Owner OK needed | Owner OK 2026-12-31 for six names (recorded in v2.10-MILESTONE-AUDIT.md "Approved public names": `write.step_fallback`, `SLICEFS_WRITE_STEP_FALLBACK`, `--step-fallback`, `live.steps_dropped`, `live.step_fallbacks`, hidden `StopEnds`). The text rows, the steps line fields and the public Rust items of the old list have no separate record; they went in with the merge of PR #911 (2027-01-01) | Record read |
| Human item: Linux gate under the lock | No clean `run.sh all` under the lock | 72-09-linux.log `# END all ... exit=0` (turn 4); 72-10-linux.log `# END run.sh all ... exit=0` and coverage `floor=95.00 result=ok` under the lock | Log lines read; not re-run (no Linux runs in this check) |

### Known Tracked Limits (not blocking)

| Item | Effect | Why not a gap |
|------|--------|---------------|
| #900 (open) | A reclaim of an unlinked inode can wait for a locked step of its cell with namespace stripes held. Then opens, closes, creates and unlinks in those stripes wait too | Needs three rare events at the same time (failed last release, a size change by path that falls back, unlink of the last link). Bounded by the stall limit. No data loss. Tracked. The fix changes the order of last-close and last-unlink decisions. The docs sentence "Requests for other files do not wait" does not name it |
| IN-01 | The background flusher can wait behind a locked step | Documented in config.md, commands.md, whats-new.md and `--help`: a write of another file over the dirty budget then waits at most 200 ms (`THROTTLE_WAIT`) |
| #897, #899, #901, #902, #903 (open) | Real-time flakes and a slow target on a loaded host or Linux VM | Not in Phase 72 code; clean reruns recorded |

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/step_policy.rs` | policy trait, `Off`, `After`, `policy_of` | VERIFIED | `#[non_exhaustive]` on `StepDecision` (step_policy.rs:57) and `StepFallback` (config.rs:154) since 72-10 |
| `crates/slicefs/src/filesystem.rs` | `Tries`, locked twins, four sites, read errors as errno, no cell wait under a stripe | VERIFIED | see truths 1a, 1b, 4 |
| `crates/slicefs/src/config.rs`, `app.rs`, `mount.rs`, `mount_target.rs` | key and injection | VERIFIED | truth 2 |
| `crates/slicefs-cli/src/cli.rs`, `config_file.rs`, `cmd/mount.rs` | flag, env, TOML row | VERIFIED | truth 2 |
| `crates/slicefs/src/stats.rs`, `crates/storage-engine/src/busy.rs` | counters, rows, JSON | VERIFIED | truth 3 |
| `crates/storage-engine/src/stall.rs`, `writer.rs`, `lib.rs` | `StopEnds` (72-10) | VERIFIED | `review72_a_stop_ends_the_slot_wait_of_a_locked_step_with_no_move_of_the_clock` passes now |
| `crates/slicefs-cli/tests/step_fallback.rs` | site tests | VERIFIED | 58 pass |
| `crates/slicefs-cli/tests/stress_harness.rs` | `drop_every` cases, concurrent SC4 case | VERIFIED | 7 pass; old gap 3 closed |
| docs: `config.md`, `commands.md`, `README.md`, `whats-new.md` | key, flag, counters, flusher wait | VERIFIED | config.md:111; whats-new.md:37 |

Tool checks: `verify.artifacts` passes on 72-05-PLAN (3 of 3; old gap 3 gone), 72-09-PLAN (3 of 3) and 72-10-PLAN (2 of 2). `verify.key-links` passes on 72-05-PLAN (1 of 1); 72-09 and 72-10 declare no key links. No PLAN has `must_haves.prohibitions`. The truths of the 72-09 and 72-10 PLANs map to truths 1b, 2, 4, 5 and the docs rows here; all are covered by the tests above.

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| filesystem.rs | step_policy.rs | `Tries::decide` | WIRED |
| filesystem.rs | busy.rs | `Tries` counts | WIRED |
| app.rs | mount.rs | `set_step_policy(app.step_policy())`, `recovery_fs` | WIRED |
| config_file.rs | config.rs | KEYS row, `check_step_fallback` | WIRED |
| stats.rs | busy.rs | `LiveStats::of` (called at ctl.rs and store_host.rs) | WIRED |
| write-step readers | `meta_read_err` | `committed_size` / `has_manifest` / `has_content` with `?` | WIRED |
| `Tries::fell_back` | `storage_engine::StopEnds` | scope kept for the locked step I/O | WIRED |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| `slicefs stats` live rows | `steps_dropped`, `step_fallbacks` | `BusyCounters` of the App, bumped by `Tries`, read by `LiveStats::of` | Yes (store-host test) | FLOWING |

### Behavioral Spot-Checks (run in this verification)

| Behavior | Command (all `cargo +1.101.0 test`, under `timeout 590`) | Result | Status |
|----------|---------|--------|--------|
| Read errors give EIO, WR-01, stop scope, unmount on read error | `-p slicefs --lib -- cr01 review72 meta_read_err a_busy_read_error_is_eio` | 13 passed (11 of Phase 72; 2 `cr01_a_root_commit_*` of Phase 71 match the filter) | PASS |
| Policy, spike b, errno of a store error, stats counters, IN-06 | `-p slicefs --lib -- step_fallback step_policy in06 a_stats_request_reads_the_step_counters locked_step_tests policy_always_locked` | 21 passed | PASS |
| Config and wiring | `-p slicefs --lib -- the_step_fallback recovery_settings_take_the_step_policy wr02 in03 policy_of`; `-p slicefs-cli --lib -- step_fallback`; `-p slicefs-cli --test config_file_tests` | 9, 3, 6 passed | PASS |
| All site tests | `-p slicefs-cli --test step_fallback` | 58 passed | PASS |
| Off vs default after 16 drops | `-p slicefs-cli --test lock_free_io -- sixteen_dropped` | 2 passed | PASS |
| Stress cases incl. concurrent SC4 | `-p slicefs-cli --test stress_harness -- serialize_off short_one_file_drop_every_1 short_one_file_small_limit_drop_every_1_after_1 short_many_files_drop_every_3_after_1 fsync_wave` | 7 passed | PASS |
| `#[non_exhaustive]` doc tests, engine stop scope | `-p slicefs --doc`; `-p storage-engine --test upload_slots -- stop` | 3 + 3 compile_fail passed; 3 passed | PASS |
| Red check SC4 (test edit `After(1)` to `Off`, then restored) | `--exact serialize_off_one_file_writers_and_an_fsync_loop_with_forced_drops` | FAILED: step_tries 198, write errno 5 | PASS (red as expected) |
| Red check WR-01 (cell wait under the stripe, then restored) | `--exact patient_wait_tests::review72_wr01_...` | FAILED: open, create, unlink of B did not end | PASS (red as expected) |
| Red check CR-01 (`has_manifest` error to `Ok(false)`, then restored) | `--exact patient_wait_tests::cr01_a_read_error_at_the_content_check_of_a_write_...` | FAILED: 4 of 8 cases wrong | PASS (red as expected) |

The tree was clean after each red check (`git status` empty), and the WR-01 test passed again after the restore.

### Probe Execution

Not applicable: the phase declares no `scripts/*/tests/probe-*.sh`.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| STEP-01 | 72-01..05, 07, 08, 09, 10 | After K drops the write runs locked and finishes, unless the store has a real error; default 3; Config to App; four sites | SATISFIED | Truths 1a, 1b, 2 |
| STEP-02 | 72-01, 06, 08 | `slicefs stats` shows dropped steps and fallbacks | SATISFIED | Truth 3 |
| STEP-03 | 72-01, 02, 05, 07, 08, 09 | Reader of another file not blocked; a writer plus an fsync loop gives no EIO | SATISFIED | Truths 4, 5, 6; #900 is a tracked, bounded exception |

No orphaned requirements: REQUIREMENTS.md maps only STEP-01..03 to Phase 72.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| 16 files changed by 72-09 and 72-10 (crates and docs) | - | No TBD, FIXME or XXX | - | none |
| filesystem.rs | 3516 | `get_manifest(..).ok()` for `old` in `overlay_base` | Info | Checked: `old` only decides if the switch installs the digest again; a failed read gives one extra install of the same digest, or EIO through `old.ok_or(EIO)` when the file has content |
| filesystem.rs | 5578, 6758 | `get_inode(..).ok()` / `Err(_)` (commit relog ctime, readdir file type) | Info | Not write-step readers; outside SC1 |

### Human Verification Required

None that blocks. The three owner items of the old report are closed (see "Closed since 2026-12-30").

Open info notes (owner questions from 72-09-SUMMARY with no answer on record; both are in the merged code):

- The `--step-fallback` value text `an injected policy (<Debug of the policy>)` in `store_options` (WR-02). Only an embedding program with an injected policy sees it.
- The concurrent SC4 case drives few locked steps of the workers (my run: 3 dropped, 4 locked), because the fsync loop keeps the dirty cost low. With `off` the same case gives EIO, so the test still proves the point.

### Gaps Summary

No gaps. The 2026-12-30 gaps are closed in code and by tests that I ran on develop dde06327: read errors of the committed state are EIO at every write-step reader, a setattr or xattr change no longer holds a stripe while it waits for a locked cell, and a concurrent one-file test with a writer set and an fsync loop shows no EIO with the fallback on (and EIO with `off`). One known limit stays open and is tracked: #900 (a reclaim of an unlinked inode can wait with stripes held; rare, bounded, no data loss). Info only: the docs sentence "Requests for other files do not wait" does not name #900.

---

_Verified: 2027-01-01T15:39:06Z_
_Verifier: Claude (gsd-verifier)_
