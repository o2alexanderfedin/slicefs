---
phase: 72-pessimistic-step-fallback-655
verified: 2026-12-30T10:05:00Z
status: human_needed
score: 5/6 must-haves verified
covered_files: [".planning/phases/72-pessimistic-step-fallback-655/72-01-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-01-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-SUMMARY.md","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/cmd/mount.rs","crates/slicefs-cli/src/config_file.rs","crates/slicefs-cli/tests/config_file_tests.rs","crates/slicefs-cli/tests/lock_free_io.rs","crates/slicefs-cli/tests/step_fallback.rs","crates/slicefs-cli/tests/stress_harness.rs","crates/slicefs/src/app.rs","crates/slicefs/src/config.rs","crates/slicefs/src/filesystem.rs","crates/slicefs/src/handlers.rs","crates/slicefs/src/lib.rs","crates/slicefs/src/mount.rs","crates/slicefs/src/mount_target.rs","crates/slicefs/src/patient_wait_tests.rs","crates/slicefs/src/stats.rs","crates/slicefs/src/step_policy.rs","crates/slicefs/src/store_host.rs","crates/storage-engine/src/busy.rs","docs/releases/whats-new.md","docs/user/README.md","docs/user/commands.md","docs/user/config.md"]
covered_digest: "v4:sha256:0c4bab63a41a0d6d47558bf0eba752d08baca3e804cc2fa623161c15d73937ec"
behavior_unverified: 0
overrides_applied: 0
human_verification:
  - test: "Owner decision on the public names of Phase 72"
    expected: "The owner approves or renames: config key write.step_fallback; env SLICEFS_WRITE_STEP_FALLBACK; flag --step-fallback (a whole-store option: store_options lists it, a later mount with another value is refused); JSON keys live.steps_dropped and live.step_fallbacks; text rows 'Steps dropped' and 'Step fallbacks'; the steps_line fields steps_dropped= and step_fallbacks=; new public Rust items (slicefs::step_policy module with StepPolicy, StepDecision, Off, After, STEP_TRIES, STEP_FALLBACK_AFTER_DEFAULT, policy_of; Config.write / WriteConfig / StepFallback / STEP_FALLBACK_DEFAULT / check_step_fallback; AppBuilder::step_policy; SliceFsFilesystem::set_step_policy; BusyCounters/BusySnapshot steps_dropped and step_fallbacks; LiveStats.steps_dropped and step_fallbacks; slicefs-cli parse_step_fallback)"
    why_human: "Names become a public contract at release; CONTEXT D-05/D-08 and planning decision 4 list them as owner questions"
  - test: "Linux run.sh all gate under the shared-volume lock"
    expected: "One clean 'scripts/docker-linux-test/run.sh all' exit 0 under /tmp/slicefs-linux-run.lock, or an owner decision that run 1 (exit 0 at 80c9ab9a, before the lock existed, monitor max 1 container) is enough and the failures of runs 3 and 4 are the flakes #897 and #899"
    why_human: "Runs 3 and 4 under the lock failed (run 3: store_host::tests::commit_of_a_does_not_stop_b real-time timeout, #897; run 4: all cargo targets ok, mt-linux.sh unmount over 15 s, #899). Neither test was changed by this phase (store_host.rs diff is one added test), but the gate has no clean run under the lock"
  - test: "SC4 clause 'a writer plus an fsync loop on one file gives no EIO': accept the evidence or ask for a dedicated test"
    expected: "Owner accepts the evidence listed under truth 5 (planning decision 1: a real fsync drops a step at most once per file state, so no real contender can reach the old 16-drop EIO and no red record is possible), or asks for an in-tree test that runs a writer and an fsync loop on one file concurrently (serialize off) with forced drops and asserts step_tries 0 and step_fallbacks > 0"
    why_human: "The executor says the one-file stress cases cover it. They do not as stated: the new one-file cases run with serialize on (check_short asserts max_inflight == 1), so a write never overlaps an fsync, and every drop is forced. The concurrent coverage is the older serialize_off_target (no drops asserted) and by-hand runs"
---

# Phase 72: Pessimistic step fallback (#655) Verification Report

**Phase Goal:** Contention on one file never fails a write: after K dropped steps the write runs its step with the cell locked and finishes, unless the store has a real error.
**Verified:** 2026-12-30T10:05:00Z
**Status:** human_needed
**Re-verification:** No (initial verification)
**Tree:** /Users/alexanderfedin/projects/slicefs-wt-72, HEAD c48e2ed2, base develop 6bec6f9e. No file under crates, scripts, docs or Cargo.lock changed after the gate head 80c9ab9a (only planning docs commits after it).

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 / STEP-01: with `test_drop_steps` 15, 16, 17 and 1000 the write (and the size change) returns success at all four `STEP_TRIES` sites; a real store error keeps its errno; red before the change | VERIFIED (notes below) | Per-site table below. `step_fallback.rs` 57/57 pass (re-run by the verifier). Base-red records in 72-01-red-site-a.log, 72-04-red-site-a.log, 72-05-red-sites.log. Store error: `patient_wait_tests::step_fallback_locked_steps_keep_the_errno_of_a_store_error` (in-order, switch, committed switch; control unlocked then `AlwaysLocked`; EIO, `steps_dropped` and `step_tries` unchanged, `step_fallbacks` up), `policy_always_locked_cap_step_store_error_gives_eio`, `policy_always_locked_cap_step_failure_gives_eio`; mutation M40 red |
| 2 | SC2 / STEP-01: after K dropped steps (default 3, `write.step_fallback` in `Config`, `off` or a number, injected through `App`) the step runs with the cell locked; `off` keeps the old behavior | VERIFIED | `step_policy.rs` (`Off`, `After`, `policy_of`); `config.rs` `WriteConfig`, `StepFallback`, `check_step_fallback` (0 refused); `app.rs` `AppBuilder::step_policy`, `Inner.step_policy`, `HostPlaces::step_policy`; production wiring `mount.rs:1456` (`fs.set_step_policy(app.step_policy())`) and `mount.rs:295` (`recovery_fs`); `mount_target.rs:85`. Other `SliceFsFilesystem::new` calls are in `#[cfg(test)]` modules; `follow.rs:241` is read-only. Tests: `mount::tests::the_step_fallback_of_the_config_reaches_the_file_system`, `the_recovery_file_system_gets_the_step_policy_of_its_settings`, `recovery_settings_take_the_step_policy_of_the_app`, `config::tests::the_step_fallback_of_zero_is_refused_and_the_rest_is_kept`, five `policy_off_*` tests (re-run: 5/5 pass), `lock_free_io::sixteen_dropped_stream_steps_give_eio` (Off) and `sixteen_dropped_stream_steps_fall_back_by_default`. Mutations M3, M13, M13b, M14, M17, M21-M24, M26, M27 red. Per call (D-07): `policy_fallback_is_per_call`, M20 red |
| 3 | SC3 / STEP-02: `slicefs stats` shows the dropped steps and the fallbacks, and a test sees both counters go up | VERIFIED | `busy.rs` two new `BusyCounters`/`BusySnapshot` fields; `stats.rs` `LiveStats.steps_dropped/step_fallbacks`, `LiveStats::of`, two text rows; served by `ctl.rs:547` and `store_host.rs:498`; `run_stats` (`stats.rs:338`) fills `stats.live` from `live_stats`. Test `store_host::tests::a_stats_request_reads_the_step_counters_of_a_fallback_write` (re-run: pass) drives 16 drops, sees 3 and 1 through `Op::Stats`, `live_stats`, JSON and `human_stats`. Mutations M15, M16, M36, M37 red |
| 4 | SC4a / STEP-03: a reader of another file is not blocked while file A falls back | VERIFIED | `patient_wait_tests::step_fallback_spike_b_a_parked_locked_step_blocks_only_its_own_file` (re-run: pass): read of B ends with no clock move while A's locked step is parked with the cell held; reader of A and a queued commit wait and then end. Cannot be red on the base (no locked step there); red evidence is M19 (locked step holds `readers`). Spike (a) `..._ends_at_the_stall_limit` + M25 |
| 5 | SC4b / STEP-03: a writer plus an fsync loop on one file gives no EIO | UNCERTAIN (WARNING, human decision) | The no-EIO behavior holds in every run seen, but no in-tree test does what the clause says while the fallback runs. See "Judgment on SC4b" below |
| 6 | SC4c / STEP-03: the rank checker and the stress harness (`drop_every`) show no deadlock | VERIFIED | In-tree debug cases (rank checker on) re-run by the verifier: `short_one_file_drop_every_1` (3 dropped, 2 locked), `short_one_file_small_limit_drop_every_1_after_1` (workers 4 dropped, 5 locked), `short_many_files_drop_every_3_after_1` (8 dropped, 15 locked), all `step_tries=0`, no mismatch. `short_one_file_drop_every_1` was red on the base (72-01-red-stress.log: `MISMATCH ... op=write errno 5`). Concurrent: 72-07-stress.log deadlock.sh runs (parking_lot cycle detector; one-file serialize off 144 dropped / 145 locked; many-files 302 / 555), and the verifier's own debug `long_run` (one-file, 8 threads, serialize off, `drop_every` 1, After(1), 64 KiB limit: max_inflight 8, 123 fsyncs, 71 dropped, 72 locked, step_tries 0, ok) |

**Score:** 5/6 truths verified (0 present, behavior-unverified; 1 uncertain)

### SC1 per site (drop counts 15, 16, 17, 1000)

| Site | Code | 15 (control) | 16 | 17 | 1000 | Red before change | Notes |
|------|------|--------------|----|----|------|-------------------|-------|
| A `write_in_cell` (in-order stream step) | filesystem.rs:4488-4504 | `sites_a_in_order_drop_15` | `_16` | `_17` | `_1000` | 72-01-red-site-a.log (base 6bec6f9e-derived: 16/17/1000 FAILED, 15 ok) | M1, M2, M8-M11 red |
| A (switch to overlay) | filesystem.rs:4531-4549 | `sites_a_switch_drop_15` | `_16` | `_17` | `_1000` | 72-04-red-site-a.log | M4 red |
| A (pre-apply cap step, `cap_step`) | filesystem.rs:3686-3708 | `sites_a_cap_drop_15` | `_16` | `_17` | `_1000` | 72-04-red-site-a.log | M12, M28, M42 red; accounting test `policy_always_locked_cap_step_keeps_the_step_accounting` |
| A (gap fill, size read, content check) | filesystem.rs:4370-4480 | `sites_a_gap_drop_15` | `_16` | `_17` | `_1000` | 72-04-red-site-a.log (+ `policy_after_20_in_order_drop_1000`) | M29, M30, M31, M32 red; size read and content check only drivable by `AlwaysLocked` (planning decision 2) |
| B `drain_lined_up` | filesystem.rs:3537-3570 | `sites_b_drain_drop_15` | `_16` | `_17` | `_1000` | 72-05-red-sites.log (16/17/1000 FAILED: pending bytes 16384 left) | Write returned Ok on the base too; red observable is the state (entry drained, no `step_tries`). M5, M35 red |
| C post-apply hard-cap loop | filesystem.rs:4580-4600 (via `cap_step`) | `sites_c_post_apply_drop_15` | `_16` | `_17` | `_1000` | Default-policy cases were GREEN on their base (72-05-red-sites.log probe: the loop already fell back through `cap_step` after 72-04). Red evidence: `policy_after_17/20_post_apply_drop_1000` FAILED before 72-05 (interim exit at 16, cost above cap); M6, M6b red | The loop shares `cap_step` and the `Tries` of the call with the pre-apply loop. On develop 6bec6f9e the loop exited at 16 with cost above the cap; the default-policy tests do not compile on that base (new `BusySnapshot` fields), so no literal base-red record exists for them |
| D `setattr_size_open` | filesystem.rs:5630-5745 | `sites_d_cut_drop_15` | `sites_d_cut_drop_16`, `sites_d_pending_drop_16` | `sites_d_cut_drop_17` | `sites_d_cut_drop_1000`, `sites_d_pending_drop_1000` | 72-05-red-sites.log (cut 16/17/1000 and pending 16/1000 FAILED with Err(5)) | Pending shape has only 16 and 1000. Content check and truncate-to-0 locked twins: `policy_always_locked_extension_of_a_fresh_stream_runs_locked`, `policy_always_locked_truncate_to_zero_runs_locked`; M7, M33, M34 red |

Store-error note: the errno tests cover site A shapes and the cap step (shared by A and C). No test injects a store error into a locked step at site B or D. Site D's locked twins call the same `stream_step_fallback` / `to_overlay_fallback` / `locked_step_done` that the site A errno test covers, and the content check and `prepare_manifest` errors propagate with `?`. Site B prints its error and the write returns Ok by design (WR-01). Info, not a gap.

### Judgment on SC4b ("a writer plus an fsync loop on one file gives no EIO")

The executor says the one-file stress cases cover it with no dedicated test. **This claim is only partly true.**

- The new one-file cases (`short_one_file_drop_every_1`, `short_one_file_small_limit_drop_every_1_after_1`) use `short_cfg`, which sets `serialize: true`, and `check_short` asserts `max_inflight == 1` (stress_harness.rs:1625). So a write never runs at the same time as an fsync, and every drop is forced by `drop_every`. They prove the fallback ends forced drops on one file. They do not prove a concurrent writer + fsync loop.
- `real_fsync_inside_a_switch_*` and `real_fsync_inside_a_truncate_to_zero_*` use a real fsync inside the step's I/O phase: a real contender, but one fsync, not a loop. `real_fsync_inside_a_switch_with_off_gives_no_eio` shows the old rule also gives no EIO there, so the test is not red on the base.
- In-tree concurrent coverage is the older `serialize_off_target` (one-file mode: 4 threads, writes and fsyncs, `max_inflight > 1`, default policy `After(3)`, no errno allowed). It passes, but it asserts no drop and no fallback.
- The verifier ran `long_run` in a debug build, one file, 8 threads, serialize off: (a) `drop_every` 1, After(1), 64 KiB limit: 123 fsyncs, 71 dropped, 72 locked, step_tries 0, ok; (b) `drop_every` 1, default policy: 43 fsyncs, 51 dropped, 18 locked, step_tries 0, ok; (c) no forced drops, default policy: 156 fsyncs, **0 dropped, 0 locked**, step_tries 0, ok. Run (c) agrees with planning decision 1: a real fsync loop almost never drops a step, so no EIO was possible on the old code either.

Verdict: the truth holds in every run (no EIO), and no red record is possible (planning decision 1). But no in-tree, gating test runs a concurrent writer and fsync loop on one file with the fallback active. This is a WARNING for the owner, not a BLOCKER. It is listed under Human Verification. If the owner accepts it, add an override:

```yaml
overrides:
  - must_have: "a writer plus an fsync loop on one file gives no EIO"
    reason: "Planning decision 1 (72-CONTEXT.md): a real fsync drops a step at most once per file state, so it cannot reach the old 16-drop EIO. Covered by serialize_off_target (concurrent writer + fsync on one file), the real-fsync-in-step tests, and serialize-off long runs with forced drops (72-07-stress.log, verifier debug runs)"
    accepted_by: "<owner>"
    accepted_at: "<ISO timestamp>"
```

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/step_policy.rs` | Policy trait, Off, After, policy_of | VERIFIED | 138 lines, 6 unit tests, used by filesystem.rs, app.rs, mount.rs |
| `crates/slicefs/src/filesystem.rs` | `Tries`, locked twins, four sites | VERIFIED | `Tries` 280-317, `locked_step_done` 335, `stream_step_fallback` 3437, `to_overlay_fallback` 3317, `rebase_step_counted` in `cap_step` |
| `crates/slicefs/src/config.rs`, `app.rs`, `mount.rs`, `mount_target.rs` | key and injection | VERIFIED | see truth 2 |
| `crates/slicefs-cli/src/cli.rs`, `config_file.rs`, `cmd/mount.rs` | flag, env, TOML row | VERIFIED | `parse_step_fallback`; KEYS row; M14, M17, M26, M27 red |
| `crates/slicefs/src/stats.rs`, `crates/storage-engine/src/busy.rs` | counters, rows, JSON | VERIFIED | see truth 3 |
| `crates/slicefs-cli/tests/step_fallback.rs` | site tests | VERIFIED | 57 tests, all pass |
| `crates/slicefs-cli/tests/stress_harness.rs` | `drop_every` cases | VERIFIED (deviation) | `verify.artifacts` on 72-05-PLAN: missing pattern `short_one_file_drop_every_3_after_1`. Replaced in 72-07 by `short_one_file_small_limit_drop_every_1_after_1` (old case made 0 steps; recorded in 72-05/72-07 SUMMARY and WINDOWS entry 9). Intentional |
| docs: `config.md`, `commands.md`, `README.md`, `whats-new.md` | key, flag, counters | VERIFIED | config.md:85,111; commands.md:320-334; README.md:230-234; whats-new.md:5,37 |

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| filesystem.rs | step_policy.rs | `Tries::decide` | WIRED | verify.key-links ok |
| filesystem.rs | busy.rs | `Tries` counts | WIRED | verify.key-links ok |
| app.rs | mount.rs | `set_step_policy(app.step_policy())`, `recovery_fs` | WIRED | mount.rs:295, 1456 |
| config_file.rs | config.rs | KEYS row -> `check_step_fallback` | WIRED | verify.key-links ok |
| stats.rs | busy.rs | `LiveStats::of` | WIRED | verify.key-links reported "not found" (tool looks only in stats.rs/busy.rs); calls are at ctl.rs:547 and store_host.rs:498; store-host test proves the path |
| filesystem.rs | step_fallback.rs | push hook seam in `overlay_base` / truncate | WIRED | M38 red |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| `slicefs stats` live rows | `steps_dropped`, `step_fallbacks` | `BusyCounters` of the App, bumped by `Tries::dropped`/`fell_back`, read by `LiveStats::of` in the host ctl `Stats` reply, `live_stats`, `run_stats` | Yes (3 and 1 seen end to end in the store-host test) | FLOWING |

### Behavioral Spot-Checks (run by the verifier, debug build)

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| All site tests | `cargo test -p slicefs-cli --test step_fallback` | 57 passed | PASS |
| Off keeps EIO / old state at each site | `... --test step_fallback -- policy_off_` | 5 passed | PASS |
| Policy, config, mount wiring, spikes, errno, stats | `cargo test -p slicefs --lib -- step_fallback step_policy locked_step_tests a_stats_request_reads_the_step_counters ...` | 20 passed | PASS |
| Stress cases | `cargo test -p slicefs-cli --test stress_harness -- short_one_file_drop_every_1 short_one_file_small_limit_drop_every_1_after_1 short_many_files_drop_every_3_after_1 serialize_off_target` | 4 passed, step_tries 0 | PASS |
| Concurrent one file, forced drops, After(1) | `STRESS_DROP_EVERY=1 STRESS_STEP_FALLBACK=1 STRESS_DIRTY_LIMIT_KIB=64 STRESS_SERIALIZE=0 STRESS_MODE=one-file STRESS_THREADS=8 STRESS_SECS=20 cargo test ... -- --ignored --exact long_run` | max_inflight 8, fsync n=123, dropped 71, locked 72, step_tries 0, ok | PASS |
| Concurrent one file, forced drops, default | same without STRESS_STEP_FALLBACK | fsync n=43, dropped 51, locked 18, step_tries 0, ok | PASS |
| Concurrent one file, no forced drops | `STRESS_DIRTY_LIMIT_KIB=64 STRESS_SERIALIZE=0 ...` | fsync n=156, dropped 0, locked 0, ok | PASS |

### Probe Execution

Not applicable: no `scripts/*/tests/probe-*.sh` is declared by the phase.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| STEP-01 | 72-01..05, 07, 08 | After K drops the write runs locked and finishes; default 3; Config -> App; four sites | SATISFIED | Truths 1, 2 |
| STEP-02 | 72-01, 06, 08 | `slicefs stats` shows dropped steps and fallbacks | SATISFIED | Truth 3 |
| STEP-03 | 72-01, 02, 05, 07, 08 | Reader of another file not blocked; real contender (writer + fsync loop) gives no EIO | PARTIAL | Truth 4 verified; truth 5 uncertain (see judgment); truth 6 verified |

No orphaned requirements: REQUIREMENTS.md maps only STEP-01..03 to Phase 72.

### Mutation tally

45 red records (72-08-gates.log:1121, 1171), cross-checked against the seven mutation logs: 72-01 10 (M1-M3, M8-M11, M18-M20), 72-02 7 (M13, M13b, M21-M25), 72-03 4, 72-04 7, 72-05 8 (incl. M6b, MS1), 72-06 4, 72-07 5. Not red, not counted: first M40 run (0 tests ran; rerun red) and the information probes B5, B5m, D7, D7m (stress cases do not reach sites B and D; the site tests do).

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all 23 changed files) | - | No TBD/FIXME/XXX/TODO/HACK in added lines | - | none |
| crates (hot path) | - | No `cfg` switch for the policy; only `#[cfg(debug_assertions)]` on an existing CLI field and `#[cfg(test)]` modules | Info | D-04 holds |
| coverage | 72-08-coverage.log:133 | workspace 95.59 >= floor 95.00; crates slicefs 94.84 and slicefs-cli 94.47 are below 95 | Info | the floor is a workspace floor; result=ok |

### Known Open Items (recorded, not fixed)

- Linux `run.sh all`: run 1 exit 0 at 80c9ab9a (before the run lock existed; monitor max 1 container). Under the lock: run 3 failed on `store_host::tests::commit_of_a_does_not_stop_b` (real-time timeout, #897); run 4 had all cargo targets ok and failed in `mt-linux.sh` (unmount over 15 s, daemon still running 10 s after unmount, #899). The phase did not change either test (store_host.rs: one added test only). No clean `run.sh all` run under the lock exists.
- `run.sh cli-test step_fallback --format pretty` under the lock: exit 0, 57 passed (72-08-linux.log RUN 2).
- Issue #892 (from 72-01): a non-reproducible exit of `scripts/time-inventory.sh --gate`.
- Issue #895 (from 72-08): `multi-mount.sh` 20 s mount wait too short when the Docker VM is busy.
- Public names that need the owner's OK (see Human Verification 1).

### Human Verification Required

### 1. Public names

**Test:** Review the config key `write.step_fallback`, env `SLICEFS_WRITE_STEP_FALLBACK`, flag `--step-fallback` (a whole-store option), JSON `live.steps_dropped` / `live.step_fallbacks`, text rows `Steps dropped` / `Step fallbacks`, and the new public Rust items (list in frontmatter).
**Expected:** Approve or rename before release.
**Why human:** One-way names at release; CONTEXT lists them as owner questions.

### 2. Linux gate under the lock

**Test:** Get one clean `scripts/docker-linux-test/run.sh all` under `/tmp/slicefs-linux-run.lock`, or accept run 1 plus the flake issues #897 and #899.
**Expected:** exit 0, or an explicit owner decision.
**Why human:** The gate result depends on shared Docker VM load and on flakes outside the phase.

### 3. SC4b evidence

**Test:** Decide if the evidence for "a writer plus an fsync loop on one file gives no EIO" is enough (see Judgment on SC4b), or ask for an in-tree serialize-off one-file test with forced drops that asserts `step_tries == 0` and `step_fallbacks > 0`.
**Expected:** Owner accepts (add the override above) or opens a follow-up.
**Why human:** The behavior holds in every run, but the executor's "one-file stress cases cover it" is not accurate (those cases are serialized).

### Gaps Summary

No BLOCKER. The goal (contention on one file never fails a write; after K drops the step runs locked and finishes; a store error keeps its errno) is in the code and proved by red-first tests at all four sites, with 45 red mutation records and passing re-runs by the verifier. Three items need the owner: the public names, the Linux gate under the lock (#897, #899), and the SC4b evidence, where the in-tree one-file fallback stress cases are serialized and so do not run a writer and an fsync loop at the same time. Notes, not gaps: site C's default-policy tests were green on their base (red evidence is After(17/20) and M6/M6b); site D's pending shape has only 16 and 1000; store-error injection is tested at site A and the cap step only.

---

_Verified: 2026-12-30T10:05:00Z_
_Verifier: Claude (gsd-verifier)_
