---
phase: 72-pessimistic-step-fallback-655
verified: 2026-12-30T09:36:13Z
status: gaps_found
score: 4/7 must-haves verified
covered_files: [".planning/phases/72-pessimistic-step-fallback-655/72-01-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-01-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-02-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-03-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-04-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-05-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-06-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-07-SUMMARY.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-PLAN.md",".planning/phases/72-pessimistic-step-fallback-655/72-08-SUMMARY.md","crates/slicefs-cli/src/cli.rs","crates/slicefs-cli/src/cmd/mount.rs","crates/slicefs-cli/src/config_file.rs","crates/slicefs-cli/tests/config_file_tests.rs","crates/slicefs-cli/tests/lock_free_io.rs","crates/slicefs-cli/tests/step_fallback.rs","crates/slicefs-cli/tests/stress_harness.rs","crates/slicefs/src/app.rs","crates/slicefs/src/config.rs","crates/slicefs/src/filesystem.rs","crates/slicefs/src/handlers.rs","crates/slicefs/src/lib.rs","crates/slicefs/src/mount.rs","crates/slicefs/src/mount_target.rs","crates/slicefs/src/patient_wait_tests.rs","crates/slicefs/src/stats.rs","crates/slicefs/src/step_policy.rs","crates/slicefs/src/store_host.rs","crates/storage-engine/src/busy.rs","docs/releases/whats-new.md","docs/user/README.md","docs/user/commands.md","docs/user/config.md"]
covered_digest: "v4:sha256:0c4bab63a41a0d6d47558bf0eba752d08baca3e804cc2fa623161c15d73937ec"
gaps:
  - truth: "SC1: a real store error still gives its honest errno (through a locked step)"
    status: failed
    reason: "Three locked twins added by this phase swallow a metadata read error and act on a wrong answer instead of giving an errno: the locked append size read is `self.meta.get_inode(ino).map_or(0, |m| m.size)` (filesystem.rs ~4381), and the locked content checks call `has_content` (filesystem.rs:3285), which is `get_inode(..).is_ok_and(..) && get_manifest(..).is_ok_and(..)` and returns a plain bool (write_in_cell ~4435, setattr_size_open ~5659, and `overlay_base` ~3390 through `to_overlay_fallback`). `get_inode` can fail with `MetaError::Io` on a cold node cache (metadata/src/store.rs:905-911 `load_meta`; test hook `test_fail_inode_reads`, store.rs:1098). Result: an O_APPEND write can land at offset 0, a switch can take no base (committed content dropped), a size extend can keep a file with no base. The unlocked twins have the same code at base 6bec6f9e (filesystem.rs 3160, 4129, 4176, 5342), so the root bug is older than the phase, but the phase copied it into three new sites while SC1 and docs/user/config.md:111 say 'A real error keeps its errno'. The SC1 errno test passes because the inode and manifest nodes are cached when fail_reads is on. Found by 72-REVIEW.md CR-01; confirmed by the verifier from the code (no test run: no source edits allowed)"
    artifacts:
      - path: "crates/slicefs/src/filesystem.rs"
        issue: "has_content returns bool; locked append size read uses map_or(0, ...); both hide store read errors (locked and unlocked twins)"
    missing:
      - "has_content -> Result<bool, i32> and a fallible append size read, NotFound mapped to false/0 and other errors to the errno"
      - "Red tests with DictMetadataStore::test_fail_inode_reads(ino, 1|2) on a cold cache for a locked and an unlocked append, random write (switch) and size extend of a reopened file: each gives EIO and leaves the file unchanged"
  - truth: "SC4a: a reader of another file is not blocked while file A falls back (docs: 'Other files do not wait')"
    status: partial
    reason: "A read of an already open file B is not blocked (spike b passes). But `with_inode_locked` (filesystem.rs:4079-4085) takes `stripe(A)` and then blocks in `lock_cell(A)`; it serves the fields part of setattr (~6801) and the xattr writes (~6695, ~6723). A locked step now holds cell A across store I/O (up to the stall limit, 60 s default). So a chmod/touch/xattr of A waits holding stripe(A), and an open/close of any file B, or a create/unlink in a directory, whose stripe equals stripe(A) (1 of 256) waits behind it. Before the phase the cell was held only for memory phases, and locks.rs:12-14 says a stripe is never held across content I/O. The flusher also waits behind the locked step (flush_step takes lock_cell, filesystem.rs ~4867), so other files are not flushed meanwhile. No test covers either path. Found by 72-REVIEW.md WR-01 and IN-01; confirmed by the verifier from the code"
    artifacts:
      - path: "crates/slicefs/src/filesystem.rs"
        issue: "with_inode_locked waits for a cell under a stripe; flush_step blocks on lock_cell"
      - path: "docs/user/config.md"
        issue: "'Other files do not wait' (also commands.md:328, whats-new.md:5, cli.rs:401) is not true in these cases"
    missing:
      - "Do not wait for a cell under a stripe (try_lock, drop the stripe, wait, retake in order), and a test: A parked in a locked step, chmod of A in flight, open of an inode in the same stripe ends at once"
      - "Or keep the behavior and say the cost in the docs"
      - "flush_step: try_lock and Skipped when the cell is held, or document the wait"
  - truth: "72-05 PLAN artifact: stress_harness.rs contains short_one_file_drop_every_3_after_1 (one file, writer plus fsync and release, drop_every 3 with After(1))"
    status: partial
    reason: "verify.artifacts on 72-05-PLAN.md: 'Missing pattern: short_one_file_drop_every_3_after_1'. Plan 72-07 replaced the case with short_one_file_small_limit_drop_every_1_after_1, because drop_every 3 on one file with the default dirty limit made 0 counted steps (72-05-SUMMARY 'runs almost no step', 72-07-SUMMARY, WINDOWS entry 9). The replacement asserts >= 3 dropped and >= 3 locked steps from the workers; M42 turns it red; 72-07-tdd-red.log shows the drop_every 3 body fails. The deviation looks intentional, but only the owner can accept it"
    artifacts:
      - path: "crates/slicefs-cli/tests/stress_harness.rs"
        issue: "planned case name absent; replaced by short_one_file_small_limit_drop_every_1_after_1 (stress_harness.rs ~1690-1718)"
    missing:
      - "An accepted override (suggested in the report body), or a plan edit that names the replacement case"
behavior_unverified: 0
overrides_applied: 0
human_verification:
  - test: "Owner decision on the public names of Phase 72"
    expected: "The owner approves or renames: config key write.step_fallback; env SLICEFS_WRITE_STEP_FALLBACK; flag --step-fallback (a whole-store option: store_options lists it, a later mount with another value is refused); JSON keys live.steps_dropped and live.step_fallbacks; text rows 'Steps dropped' and 'Step fallbacks'; the steps_line fields steps_dropped= and step_fallbacks=; new public Rust items (slicefs::step_policy module with StepPolicy, StepDecision, Off, After, STEP_TRIES, STEP_FALLBACK_AFTER_DEFAULT, policy_of; Config.write / WriteConfig / StepFallback / STEP_FALLBACK_DEFAULT / check_step_fallback; AppBuilder::step_policy; SliceFsFilesystem::set_step_policy; BusyCounters/BusySnapshot steps_dropped and step_fallbacks; LiveStats.steps_dropped and step_fallbacks; slicefs-cli parse_step_fallback)"
    why_human: "Names become a public contract at release; CONTEXT D-05/D-08 and planning decision 4 list them as owner questions"
  - test: "Linux run.sh all gate under the shared-volume lock"
    expected: "One clean 'scripts/docker-linux-test/run.sh all' exit 0 under /tmp/slicefs-linux-run.lock, or an owner decision that run 1 (exit 0 at 80c9ab9a, before the lock existed, monitor max 1 container) is enough and the failures of runs 3 and 4 are the flakes #897 and #899"
    why_human: "Runs 3 and 4 under the lock failed (run 3: store_host::tests::commit_of_a_does_not_stop_b real-time timeout, #897; run 4: all cargo targets ok, mt-linux.sh unmount over 15 s, #899). Neither test was changed by this phase (store_host.rs diff is one added test) and run 1 passed on the same crates, but the phase changed the write path those checks use, so independence from the phase is not shown; the gate has no clean run under the lock"
  - test: "SC4 clause 'a writer plus an fsync loop on one file gives no EIO': accept the evidence or ask for a dedicated test"
    expected: "Owner accepts the evidence listed under truth 5 (planning decision 1: a real fsync drops a step at most once per file state, so no real contender can reach the old 16-drop EIO and no red record is possible), or asks for an in-tree test that runs a writer and an fsync loop on one file concurrently (serialize off) with forced drops and asserts step_tries 0 and step_fallbacks > 0"
    why_human: "The executor says the one-file stress cases cover it. They do not as stated: the new one-file cases run with serialize on (check_short asserts max_inflight == 1), so a write never overlaps an fsync, and every drop is forced. The concurrent coverage is the older serialize_off_target (no drops asserted) and by-hand runs"
---

# Phase 72: Pessimistic step fallback (#655) Verification Report

**Phase Goal:** Contention on one file never fails a write: after K dropped steps the write runs its step with the cell locked and finishes, unless the store has a real error.
**Verified:** 2026-12-30T09:36:13Z
**Status:** gaps_found (one FAILED truth: store read errors through the locked twins; one partial: other files can wait through the namespace stripe; one mechanical gap: a renamed stress case; plus three owner items)
**Re-verification:** No (initial verification)
**Tree:** /Users/alexanderfedin/projects/slicefs-wt-72, code at c48e2ed2 (HEAD later moved to 7ebceadf and 747072e2, which change only 72-REVIEW.md), base develop 6bec6f9e. No file under crates, scripts, docs or Cargo.lock changed after the gate head 80c9ab9a (only planning docs commits after it).

## Goal Achievement

### Observable Truths

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1a | SC1 / STEP-01: with `test_drop_steps` 15, 16, 17 and 1000 the write (and the size change) returns success at all four `STEP_TRIES` sites; red before the change | VERIFIED (notes below) | Per-site table below. `step_fallback.rs` 57/57 pass (re-run by the verifier). Base-red records in 72-01-red-site-a.log, 72-04-red-site-a.log, 72-05-red-sites.log |
| 1b | SC1 / STEP-01: a real store error still gives its honest errno | FAILED (BLOCKER) | Holds for content-store write errors and a content read error: `patient_wait_tests::step_fallback_locked_steps_keep_the_errno_of_a_store_error` (in-order, switch, committed switch), `policy_always_locked_cap_step_store_error_gives_eio`, `policy_always_locked_cap_step_failure_gives_eio`, M40 red. Fails for metadata read errors: the locked append size read (`get_inode(..).map_or(0, ..)`) and the locked `has_content` checks (bool, `is_ok_and`) turn an inode or manifest read error into "size 0" / "no content", so the write acts on wrong data (wrong offset, dropped base) and returns success. Same code in the unlocked twins at base 6bec6f9e (older bug, copied into three new sites). See gap 1 and 72-REVIEW.md CR-01 |
| 2 | SC2 / STEP-01: after K dropped steps (default 3, `write.step_fallback` in `Config`, `off` or a number, injected through `App`) the step runs with the cell locked; `off` keeps the old behavior | VERIFIED | `step_policy.rs` (`Off`, `After`, `policy_of`); `config.rs` `WriteConfig`, `StepFallback`, `check_step_fallback` (0 refused); `app.rs` `AppBuilder::step_policy`, `Inner.step_policy`, `HostPlaces::step_policy`; production wiring `mount.rs:1456` (`fs.set_step_policy(app.step_policy())`) and `mount.rs:295` (`recovery_fs`); `mount_target.rs:85`. Other `SliceFsFilesystem::new` calls are in `#[cfg(test)]` modules; `follow.rs:241` is read-only. Tests: `mount::tests::the_step_fallback_of_the_config_reaches_the_file_system`, `the_recovery_file_system_gets_the_step_policy_of_its_settings`, `recovery_settings_take_the_step_policy_of_the_app`, `config::tests::the_step_fallback_of_zero_is_refused_and_the_rest_is_kept`, five `policy_off_*` tests (re-run: 5/5 pass), `lock_free_io::sixteen_dropped_stream_steps_give_eio` (Off) and `sixteen_dropped_stream_steps_fall_back_by_default`. Mutations M3, M13, M13b, M14, M17, M21-M24, M26, M27 red. Per call (D-07): `policy_fallback_is_per_call`, M20 red |
| 3 | SC3 / STEP-02: `slicefs stats` shows the dropped steps and the fallbacks, and a test sees both counters go up | VERIFIED | `busy.rs` two new `BusyCounters`/`BusySnapshot` fields; `stats.rs` `LiveStats.steps_dropped/step_fallbacks`, `LiveStats::of`, two text rows; served by `ctl.rs:547` and `store_host.rs:498`; `run_stats` (`stats.rs:338`) fills `stats.live` from `live_stats`. Test `store_host::tests::a_stats_request_reads_the_step_counters_of_a_fallback_write` (re-run: pass) drives 16 drops, sees 3 and 1 through `Op::Stats`, `live_stats`, JSON and `human_stats`. Mutations M15, M16, M36, M37 red |
| 4 | SC4a / STEP-03: a reader of another file is not blocked while file A falls back | PARTIAL (gap) | A read of an open file B: `patient_wait_tests::step_fallback_spike_b_a_parked_locked_step_blocks_only_its_own_file` (re-run: pass; red evidence M19). Not covered and not true in general: a setattr-fields or xattr request of A waits for cell A while it holds `stripe(A)` (`with_inode_locked`, filesystem.rs:4079-4085), so an open/close of a file B or a create/unlink in a directory in the same stripe (1 of 256) waits up to the stall limit; the flusher also blocks on cell A. See gap 2 and 72-REVIEW.md WR-01, IN-01 |
| 5 | SC4b / STEP-03: a writer plus an fsync loop on one file gives no EIO | UNCERTAIN (WARNING, human decision) | The no-EIO behavior holds in every run seen, but no in-tree test does what the clause says while the fallback runs. See "Judgment on SC4b" below |
| 6 | SC4c / STEP-03: the rank checker and the stress harness (`drop_every`) show no deadlock | VERIFIED | In-tree debug cases (rank checker on) re-run by the verifier: `short_one_file_drop_every_1` (3 dropped, 2 locked), `short_one_file_small_limit_drop_every_1_after_1` (workers 4 dropped, 5 locked), `short_many_files_drop_every_3_after_1` (8 dropped, 15 locked), all `step_tries=0`, no mismatch. `short_one_file_drop_every_1` was red on the base (72-01-red-stress.log: `MISMATCH ... op=write errno 5`). Concurrent: 72-07-stress.log deadlock.sh runs (parking_lot cycle detector; one-file serialize off 144 dropped / 145 locked; many-files 302 / 555), and the verifier's own debug `long_run` (one-file, 8 threads, serialize off, `drop_every` 1, After(1), 64 KiB limit: max_inflight 8, 123 fsyncs, 71 dropped, 72 locked, step_tries 0, ok) |

**Score:** 4/7 truths verified (1a, 2, 3, 6); 1 FAILED (1b); 1 PARTIAL (4); 1 UNCERTAIN (5); 0 present-behavior-unverified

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

Store-error note: the errno tests cover site A shapes and the cap step (shared by A and C), and only content-store errors with the metadata nodes cached. No test injects a store error into a locked step at site B or D, and none injects a metadata read error (see truth 1b). Site D's locked twins call the same `stream_step_fallback` / `to_overlay_fallback` / `locked_step_done` that the site A errno test covers, and a `prepare_manifest` error of a truncate to 0 propagates with `?` (filesystem.rs ~5695). The content check `has_content` returns a plain bool, so it has no error to pass on. Site B prints its error and the write returns Ok by design (WR-01). Info, not a gap.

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

### PLAN must-have truths mapped to the roadmap truths

| Plan | Truths | Maps to | Result |
|------|--------|---------|--------|
| 72-01 | in-order 16/17/1000; Off keeps EIO; locked step cannot be dropped, `Ok(false)` is EIO; per call; spike (b); two counters; injected trait, no global, no cfg | 1, 2, 3, 4 | VERIFIED |
| 72-02 | key in `Config`, 0 refused; one policy in `App`; mount end to end (off / default / After(1) / injected wins); spike (a) | 2, 4 | VERIFIED |
| 72-03 | flag / env / TOML precedence; bad values refused with source; whole-store option; binary exit 1; docs | 2 | VERIFIED (refusal via generic `check_store_options`) |
| 72-04 | locked twin for each site A step; switch / cap / gap 16/17/1000; cap accounting; no exit in After(K); `AlwaysLocked` new file and append | 1 | VERIFIED |
| 72-05 | sites B, C, D; After(20) at B and D; Off keeps old results; one-file stress `drop_every` 1 and 3 with After(1) | 1, 6 | VERIFIED except the one-file `drop_every 3 After(1)` case (gap above) |
| 72-06 | flat JSON keys and text rows; store-host end to end; old/new client parse; steps line; docs | 3 | VERIFIED |
| 72-07 | real fsync in a step drops once; errno part is a declared control; store error keeps errno; `AlwaysLocked` broad regression; by-hand release stress and deadlock.sh | 1, 5, 6 | VERIFIED as stated (the by-hand runs are logs only; see truth 5) |
| 72-08 | all targets pass; Linux suite and coverage; mutation tally (45, not 41); no old EIO comment; SUMMARY content | gate | Linux under the lock: owner item; rest VERIFIED from logs |

### Code review findings checked by the verifier (72-REVIEW.md, committed as 7ebceadf during this verification)

| Finding | Checked | Effect on this report |
|---------|---------|-----------------------|
| CR-01 locked twins turn a store read error into "empty file" | Confirmed in code: filesystem.rs:3285-3288 `has_content` is a bool with `is_ok_and`; locked append size read `map_or(0, ..)`; `load_meta` can return `MetaError::Io` (metadata/src/store.rs:905-911). Same code at base 6bec6f9e in the unlocked twins | Truth 1b FAILED; gap 1 |
| WR-01 a locked step of A blocks other files through the namespace stripe | Confirmed in code: `with_inode_locked` takes the stripe, then `lock_cell` (filesystem.rs:4079-4085); locks.rs:12-14 rule | Truth 4 PARTIAL; gap 2 |
| IN-01 the flusher waits behind a locked step | Confirmed: `flush_step` calls `lock_cell` (filesystem.rs ~4867) | Part of gap 2 |
| WR-02 `store_options` reports the config key, not an injected policy | Confirmed: `step_fallback(c)` reads `c.write.step_fallback` (mount.rs:2146); `AppBuilder::build` lets an injected policy win (app.rs ~530) | WARNING for embedders; truth 2 still holds for the CLI path |
| WR-03 new public field `Config.write` breaks struct literals | Not re-checked beyond the diff (`pub write: WriteConfig` added, config.rs:18) | Owner names item |
| WR-04, IN-02..IN-06 | Not re-checked | Info only |

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/step_policy.rs` | Policy trait, Off, After, policy_of | VERIFIED | 138 lines, 6 unit tests, used by filesystem.rs, app.rs, mount.rs |
| `crates/slicefs/src/filesystem.rs` | `Tries`, locked twins, four sites | VERIFIED | `Tries` 280-317, `locked_step_done` 335, `stream_step_fallback` 3437, `to_overlay_fallback` 3317, `rebase_step_counted` in `cap_step` |
| `crates/slicefs/src/config.rs`, `app.rs`, `mount.rs`, `mount_target.rs` | key and injection | VERIFIED | see truth 2 |
| `crates/slicefs-cli/src/cli.rs`, `config_file.rs`, `cmd/mount.rs` | flag, env, TOML row | VERIFIED | `cli.rs:121` `parse_step_fallback`; KEYS row in `config_file.rs`. Re-run by the verifier: `config_file_tests` 6/6 (incl. `a_bad_step_fallback_exits_1_and_names_its_source`), `cli::tests::the_step_fallback_text_is_off_or_a_whole_number_of_1_or_more`, `cli::tests::the_step_fallback_flag_goes_into_the_mount_command`, `config_file::tests::the_step_fallback_key_comes_from_a_flag_a_variable_or_the_file`, `mount::tests::the_step_fallback_comes_from_the_config_and_is_a_whole_store_option` (all pass). M14, M17, M26, M27 red. The refusal of a later mount with another value comes from the generic `check_store_options` (store_host.rs:90) once `--step-fallback` is in `store_options`; there is no step-fallback-specific refusal test (M14 proves the listing) |
| `crates/slicefs/src/stats.rs`, `crates/storage-engine/src/busy.rs` | counters, rows, JSON | VERIFIED | see truth 3 |
| `crates/slicefs-cli/tests/step_fallback.rs` | site tests | VERIFIED | 57 tests, all pass |
| `crates/slicefs-cli/tests/stress_harness.rs` | `drop_every` cases | STUB by the tool rule (gap; intentional replacement, override suggested) | `verify.artifacts` on 72-05-PLAN: missing pattern `short_one_file_drop_every_3_after_1`. Replaced in 72-07 by `short_one_file_small_limit_drop_every_1_after_1` (old case made 0 steps; recorded in 72-05/72-07 SUMMARY and WINDOWS entry 9). Intentional |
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
| STEP-01 | 72-01..05, 07, 08 | After K drops the write runs locked and finishes, unless the store has a real error; default 3; Config -> App; four sites | PARTIAL | Truths 1a, 2 verified; truth 1b failed (metadata read errors are hidden, not given as an errno) |
| STEP-02 | 72-01, 06, 08 | `slicefs stats` shows dropped steps and fallbacks | SATISFIED | Truth 3 |
| STEP-03 | 72-01, 02, 05, 07, 08 | Reader of another file not blocked; real contender (writer + fsync loop) gives no EIO | PARTIAL | Truth 4 partial (stripe and flusher waits); truth 5 uncertain (see judgment); truth 6 verified |

No orphaned requirements: REQUIREMENTS.md maps only STEP-01..03 to Phase 72.

### Mutation tally

45 red records (72-08-gates.log:1121, 1171), cross-checked against the seven mutation logs: 72-01 10 (M1-M3, M8-M11, M18-M20), 72-02 7 (M13, M13b, M21-M25), 72-03 4, 72-04 7, 72-05 8 (incl. M6b, MS1), 72-06 4, 72-07 5. Not red, not counted: first M40 run (0 tests ran; rerun red) and the information probes B5, B5m, D7, D7m (stress cases do not reach sites B and D; the site tests do).

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all 23 changed files) | - | No TBD/FIXME/XXX in the whole files; no TODO/HACK in added lines | - | none |
| crates (hot path) | - | No `cfg` switch for the policy; only `#[cfg(debug_assertions)]` on an existing CLI field and `#[cfg(test)]` modules | Info | D-04 holds |
| coverage | 72-08-coverage.log:133 | workspace 95.59 >= floor 95.00; crates slicefs 94.84 and slicefs-cli 94.47 are below 95 | Info | the floor is a workspace floor; result=ok |

### Known Open Items (recorded, not fixed)

- Linux `run.sh all`: run 1 exit 0 at 80c9ab9a (before the run lock existed; monitor max 1 container). Under the lock: run 3 failed on `store_host::tests::commit_of_a_does_not_stop_b` (real-time timeout, #897); run 4 had all cargo targets ok and failed in `mt-linux.sh` (unmount over 15 s, daemon still running 10 s after unmount, #899). The phase did not change either test (store_host.rs: one added test only), and run 1 passed on the same crates. But the phase changed the write path that both failing checks use, so independence from the phase is not shown; both are real-time limits under a loaded shared Docker VM. No clean `run.sh all` run under the lock exists.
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

**Test:** Get one clean `scripts/docker-linux-test/run.sh all` under `/tmp/slicefs-linux-run.lock`, or accept run 1 and treat #897 and #899 as flakes (not shown to be independent of the phase).
**Expected:** exit 0, or an explicit owner decision.
**Why human:** The gate result depends on shared Docker VM load and on flakes outside the phase.

### 3. SC4b evidence

**Test:** Decide if the evidence for "a writer plus an fsync loop on one file gives no EIO" is enough (see Judgment on SC4b), or ask for an in-tree serialize-off one-file test with forced drops that asserts `step_tries == 0` and `step_fallbacks > 0`.
**Expected:** Owner accepts (add the override above) or opens a follow-up.
**Why human:** The behavior holds in every run, but the executor's "one-file stress cases cover it" is not accurate (those cases are serialized).

### Gaps Summary

Mechanical gap: the 72-05 PLAN artifact names the stress case `short_one_file_drop_every_3_after_1`, which Plan 72-07 replaced with `short_one_file_small_limit_drop_every_1_after_1` for a recorded reason. It needs an owner override or a plan edit, not new code:

```yaml
overrides:
  - must_have: "stress_harness.rs contains short_one_file_drop_every_3_after_1"
    reason: "Replaced in Plan 72-07 by short_one_file_small_limit_drop_every_1_after_1: drop_every 3 on one file made 0 counted steps (WINDOWS entry 9); the replacement asserts >= 3 dropped and >= 3 locked worker steps and M42 turns it red"
    accepted_by: "<owner>"
    accepted_at: "<ISO timestamp>"
```

Two goal gaps found after the code review:

1. **BLOCKER (truth 1b):** a metadata read error (inode or manifest node, cold cache) is hidden by the locked append size read and the locked `has_content` checks, so a write can return success with wrong data instead of an errno. The root bug is older (the unlocked twins at the base have it), but the phase copied it into three new sites and its SC1 and docs promise the errno. Owner rule "possible bug: act now" applies.
2. **Partial (truth 4):** a locked step of A can make other files wait through the namespace stripe (setattr/xattr of A in flight) and through the flusher. The docs say "Other files do not wait".
3. **Mechanical (72-05 artifact):** the renamed stress case above.

What holds: after K drops the step runs locked and the write finishes at all four sites, with red-first tests, 45 red mutation records and passing re-runs by the verifier; the key, the injection and the counters work. Three items need the owner: the public names, the Linux gate under the lock (#897, #899), and the SC4b evidence (the in-tree one-file fallback stress cases are serialized, so they do not run a writer and an fsync loop at the same time). Notes, not gaps: site C's default-policy tests were green on their base (red evidence is After(17/20) and M6/M6b); site D's pending shape has only 16 and 1000; store-error injection is tested at site A and the cap step only, and only for content-store errors.

---

_Verified: 2026-12-30T09:36:13Z_
_Verifier: Claude (gsd-verifier)_
