---
phase: 64-unmount-time-limit-at-the-first-signal
verified: 2026-12-22T14:40:49Z
status: passed
score: 12/12 must-haves verified
covered_files:
  - ".github/workflows/macos-mounts.yml"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-01-PLAN.md"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-01-SUMMARY.md"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-02-PLAN.md"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-02-SUMMARY.md"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-03-PLAN.md"
  - ".planning/phases/64-unmount-time-limit-at-the-first-signal/64-03-SUMMARY.md"
  - "crates/slicefs-cli/src/cli.rs"
  - "crates/slicefs-cli/src/cmd/mount.rs"
  - "crates/slicefs-cli/src/config_file.rs"
  - "crates/slicefs-cli/tests/signal_tests.rs"
  - "crates/slicefs/src/config.rs"
  - "crates/slicefs/src/fuset_watch.rs"
  - "crates/slicefs/src/mount.rs"
  - "crates/slicefs/src/signals.rs"
  - "crates/slicefs/src/store_host.rs"
  - "crates/slicefs/src/unmount.rs"
  - "docs/user/README.md"
  - "docs/user/commands.md"
  - "docs/user/config.md"
  - "docs/user/install.md"
  - "docs/user/troubleshooting.facts"
  - "docs/user/troubleshooting.md"
  - "scripts/docker-linux-test/multi-mount.sh"
  - "scripts/macos-mount-test/multi-mount.sh"
covered_digest: "v4:sha256:969f2bd1f1eb476647f283a2e518187c5ebc87db7b172ac81f35a8d0d9da181e"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 64: Unmount time limit at the first signal Verification Report

**Phase Goal:** At the first stop signal, a store process with several mounts ends in bounded time, also when one mount cannot unmount.
**Verified:** 2026-12-22T14:40:49Z
**Status:** passed
**Re-verification:** No, initial verification

## Goal Achievement

### Observable Truths

Roadmap success criteria (contract) plus the plan truths. Plan truths that restate an SC are merged into it.

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | SC1 / SIGU-01: with two mounts and one busy, the first signal ends the healthy mount with a final commit and stops the stuck session after the limit | VERIFIED | `store_host::stop_all` (store_host.rs:683) runs one `UnmountWorker` per mount; a mount that unmounts gets `stop.stop()` at once (line 779); a busy one is tried every `poll` until `deadline`, then late line, `force`, session stop (lines 786-794). Tests run by me: `the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit`, `a_busy_joined_mount_is_stopped_after_the_limit` (real StoreHost with 3 sessions), `a_mount_that_becomes_free_unmounts_within_the_limit`. Final commit on a real kernel: Linux step `limit-final-commit-a/b` (multi-mount.sh:558-559, `alone ... no` = no `Replayed` line) and FSKit round 8 (macos multi-mount.sh:236); runs reported PASS by the executor (64-02 SUMMARY on bcee5393; 64-03 SUMMARY two runs after aeae9733), not re-run here as instructed. |
| 2 | Parallel per mount (D-04): a hanging or busy unmount does not delay the other mounts; stop time is about one limit, not N | VERIFIED | `a_hanging_unmount_does_not_delay_the_other_mounts`: a and c unmount at clock 0 while b's unmount sleeps 3600 s; the stop returns at exactly `limit + force`. Passed in my run. |
| 3 | Bounded stop (D-07): the stop thread never joins a worker; returns by `limit + force`; each unmount program is killed at the time left | VERIFIED | stop_all waits only on `done.wait(poll.min(left))` until `bound` (lines 719-726). `run_within` (unmount.rs:373) reads `left()` before each program, starts nothing at zero, and uses `stdout_within` (kill at cap, child reaped on its own thread). Tests: `the_unmount_gets_the_time_left_to_its_deadline`, `a_command_over_its_limit_is_killed_and_counts_as_failed`, `the_bounded_runner_takes_the_first_program_that_works`, `time_left_is_zero_after_the_deadline`. `slicefs unmount` (CLI) keeps unbounded `try_soft_unmount`/`try_force_unmount`: the `_within` functions are called only from mount.rs:2072/2083. |
| 4 | After-limit step then session stop; Linux lazy unmount, macOS forced unmount (+ end of the own FUSE-T server when still mounted) (D-01) | VERIFIED | Worker order: `name_late` -> `ops.force` -> `stop.stop()` (store_host.rs:791-793). The healthy-mount test asserts `!force[0].3` (force comes before the session stop). `force_after_limit` (mount.rs:2082) = `force_unmount_within` + macOS `end_own_server` when `in_mount_table == Some(true)`. Linux `no_table_entry limit-no-mount-left` (multi-mount.sh:549) checks no dead mountinfo entry after exit. Note: plan truths 64-01 #2 and 64-02 #2 state the opposite order ("session stop, then after-limit step"); they are superseded by deviation 1 of 64-02 (exit race), which matches this truth and the docs. |
| 5 | SC2 / SIGU-02: one line per mount that did not unmount in time, with its mount point (printable form), before its session stop | VERIFIED | `signals::late_text` (signals.rs:113) uses `roots::printable`. `name_late` holds a per-mount Mutex over the call, so the line is printed at most once and before the stop on both the worker path and the bound path. Tests: `the_line_of_a_late_mount_names_it` (control chars printable), healthy test asserts `late == [(b, false)]` (once, before stop), hanging test asserts no second line. Linux step `limit-one-late-line` (exactly one line). |
| 6 | Final commit for each ended root (SIGU-02) | VERIFIED | The session stop ends `serve_root`, `destroy()` does the commit (unchanged path; mount.rs comment 1935-1958). Every session is stopped in all unit stop tests (`mounts.iter().all(is_stopped)`). Real-kernel proof: Linux `limit-final-commit-a/b` and FSKit round 8 `busy-$m-alone` (no `Replayed`), as cited in row 1. |
| 7 | SC3 / SIGU-03 + D-03: the limit is a Config value of the composition root, default 5 s, from TOML and env, no flag, whole-store value | VERIFIED | `MountConfig.unmount_limit: Option<u64>` (config.rs:97), `ConfigBuilder::mount_unmount_limit`; `mount::unmount_limit(config)` defaults to `UNMOUNT_LIMIT` = 5 s; `run_mount` passes it and `started.fs.clock()` to `signal_stop` (mount.rs:1968-1981). CLI key row config_file.rs:95 (`NO_FLAG`, `parse_secs_nonzero`); `store_options` lists it (mount.rs:903), so a later mount with another value is refused. Tests run by me: `the_unmount_limit_comes_from_the_config`, `the_builder_sets_each_key`, `the_unmount_limit_key_takes_whole_seconds`, `the_key_table_matches_the_names_and_the_flags`, `a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file`. |
| 8 | SC3 / D-06: a second signal still ends the process at once (128 + sig), also while the limit runs | VERIFIED | `on_stop` runs on its own `signal-stop` thread; the reader exits on the next byte (signals.rs:168-204). Test `signals::tests::a_second_signal_exits_while_the_first_stop_still_runs` passed in my run (t1 log line 49). Linux step `second-signal-exits-at-once 143` with a 60 s limit (multi-mount.sh:562-572), reported PASS by the executor. |
| 9 | SC3 / D-08: tests use virtual time, no real sleeps | VERIFIED | All stop tests run on `storage_engine::ManualClock` via `drive`/`advance`; the hang uses `clock.sleep`. `bash scripts/time-inventory.sh --gate` exit 0 (my run). |
| 10 | 64-01 truth 5: the store process prints `Signal N: unmount, then a final commit.` at once (byte-identical), and each late line before the session stop of its mount | VERIFIED | `on_stop` prints `stop_text(sig, &[])` as its first statement (mount.rs:1971); the late line goes through `StopOps.late` under `name_late` (truth 5). Test `the_first_signal_names_each_busy_mount_point` asserts the literal; Linux step `limit-signal-line` (multi-mount.sh:552) and FSKit round 8 (macos multi-mount.sh:215) grep it with `-qx`. |
| 11 | 64-02 truth 4: the joined client keeps its behavior (one unmount try, the busy line), with one deadline (signal + limit) for all its unmount programs | VERIFIED | mount.rs:2350-2358: `deadline = now + limit` on a `SystemClock`, `left = time_left(&clock, deadline)`, one `unmount_or_gone_within`, then `stop_text(sig, &busy)`. troubleshooting.md:228 says the busy line comes only from a later `slicefs mount`. No unit test of this closure (Info row below). |
| 12 | 64-03 truths 3-6: help, commands, config, troubleshooting (F55), README and install state the rule, the default 5 s, the key, no flag, whole-store value | VERIFIED | commands.md:118-125 (from the help; `docs-check.py commands`: ok), config.md:83 (row: no flag, default 5) and :97 (paragraph: whole store, later mount refused), troubleshooting.md:215-219 (late line, F55; `facts: ok`), README.md:154, install.md:122 (Docker stop within 10 s; #608). |

**Score:** 12/12 truths verified (0 present, behavior-unverified)

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/store_host.rs` | `stop_all`, `time_left`, `signal_stop`, `StopOps`, `StopTimes` | VERIFIED | gsd verify.artifacts 64-01: 3/3 passed; wired from mount.rs:1981 |
| `crates/slicefs/src/signals.rs` | `late_text`, `install(FnOnce(c_int))` | VERIFIED | used at mount.rs:1978, 1986, 2360 |
| `crates/slicefs/src/config.rs` | `MountConfig.unmount_limit` | VERIFIED | read by `mount::unmount_limit` |
| `crates/slicefs/src/unmount.rs` | `soft_unmount_within`, `force_unmount_within`, `run_within` | VERIFIED | gsd verify.artifacts 64-02: 3/3; callers mount.rs:2072, 2083 |
| `crates/slicefs-cli/src/config_file.rs` | key `mount.unmount_limit`, `SLICEFS_MOUNT_UNMOUNT_LIMIT` | VERIFIED | KEYS row 95 |
| `scripts/docker-linux-test/multi-mount.sh` | `signal-busy-limit`, `second-signal-during-limit` | VERIFIED | lines 535-576 |
| `scripts/macos-mount-test/multi-mount.sh` | mode `signal-limit`, round 8 | VERIFIED | gsd verify.artifacts 64-03: 3/3; CI step "Signal limit check (fskit)" (6 min); "Multi-mount check (fskit)" keeps 24 min |
| `docs/user/config.md`, `troubleshooting.facts` | key row + paragraph, F55 | VERIFIED | config.md:83, 97; facts F55 token = format literal at signals.rs:117 |
| `crates/slicefs/src/fuset_watch.rs` | watcher keeps a volume hidden by a failed unmount | VERIFIED | `mounted_fsid`, `fsid_listed`, `still_mounted`; 6 fuset_watch tests passed |

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| mount.rs | store_host.rs | `on_stop` -> `signal_stop(host, own, &ops, &clock, StopTimes::with_limit(limit))` | WIRED |
| mount.rs | signals.rs | `stop_text` first, `StopOps.late` prints `late_text` | WIRED |
| mount.rs | unmount.rs | `unmount_or_gone_within`, `force_after_limit` | WIRED |
| config_file.rs | mount.rs | KEYS -> `mount_unmount_limit` -> `unmount_limit(config)`; `store_options` | WIRED |
| troubleshooting.facts | signals.rs | F55 token = format literal (2 hits of "did not unmount in" in signals.rs: the literal and one test assert) | WIRED |
| cli.rs | commands.md | `docs-check.py commands target/debug/slicefs`: `commands: ok` (my run) | WIRED |

gsd `verify.key-links`: 6/6 verified across the three plans (exit 0 each).

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| `on_stop` in run_mount | `limit` | `Config.mount.unmount_limit` from TOML/env via the one Config | yes | FLOWING |
| `on_stop` in run_mount | `clock` | `started.fs.clock()` (App clock) | yes | FLOWING |
| joined client `on_stop` | `limit` | `opts.config` | yes; clock is `SystemClock` (no App clock on that path, documented) | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Stop engine, signals, bounded unmount, watcher | `cargo test -p slicefs --lib -- store_host:: signals:: unmount:: fuset_watch::` | 84 passed, 0 failed (52 s), EXIT 0 | PASS |
| install closure + ignored signals | `cargo test -p slicefs-cli --test signal_tests` | 1 passed, EXIT 0 | PASS |
| Config and wiring helpers | `cargo test -p slicefs --lib -- mount::tests::the_unmount_limit_comes_from_the_config mount::tests::a_mount_point_that_is_not_mounted_counts_as_gone_at_a_signal config::tests::the_builder_sets_each_key` | 3 passed | PASS |
| CLI key | `cargo test -p slicefs-cli --lib -- unmount_limit whole_store_value key_table_matches` | 4 passed | PASS |
| Time inventory gate | `bash scripts/time-inventory.sh --gate` | exit 0 | PASS |
| Facts table | `docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md` | `facts: ok` (52 rows; old line-hint NOTE of F49 only) | PASS |
| Help vs commands page | `docs-check.py commands target/debug/slicefs` | `commands: ok` | PASS |
| Linux FUSE busy mount + second signal | `scripts/docker-linux-test/run.sh multi-mount` | Not re-run (Docker excluded by the launcher). 64-02 SUMMARY: PASS on 1e93ec73 and final bcee5393, 246 ok lines, stop time 2522 ms with limit 2 s; `run.sh test` 3408 passed | CITED |
| FSKit busy mount | `scripts/macos-mount-test/multi-mount.sh signal-limit` | Not re-run (FSKit excluded by the launcher). 64-03 SUMMARY: two PASS runs after aeae9733 (2810 ms, 3034 ms); default mode rounds 1-7 PASS | CITED |

### Probe Execution

No `probe-*.sh` declared by the plans. Step skipped.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| SIGU-01 | 64-01, 64-02, 64-03 | Limit per unmount at the first signal; session stop after it; other mounts go on | SATISFIED | Truths 1-4 |
| SIGU-02 | 64-01, 64-02, 64-03 | One line per late mount with its mount point; final commit of each ended root | SATISFIED | Truths 5-6 |
| SIGU-03 | 64-01, 64-02, 64-03 | Limit from the composition root; virtual-time tests; second signal exits at once | SATISFIED | Truths 7-9 |

No orphaned requirements: REQUIREMENTS.md maps only SIGU-01..03 to Phase 64.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all changed files) | - | TBD / FIXME / XXX / TODO / HACK in added lines | none found | - |
| crates/slicefs/src/mount.rs | 2072 | `unmount_or_gone_within` counts `in_mount_table == Some(false)` as unmounted; on macOS `in_mount_table` is still `getfsstat` only, which hides a mount while another unmount of it runs (the cause fixed in fuset_watch by aeae9733) | Warning | Only with a second, concurrent unmounter of the same mount (for example a signal to the whole process group). The worker would then stop the session without the force step, and on FUSE-T the session stop does not end the session. The executor ran that case by hand 3 times (`kill -TERM "$PA" "$PB"`), all PASS (64-03 SUMMARY, Notes). Not a must-have failure; a follow-up can use the fsid rule in `in_mount_table` too. |
| crates/slicefs/src/store_host.rs | 642 | indentation of `with_limit` is 8 spaces, not 4 | Info | Style only (cargo fmt is forbidden in this repo; fix by hand). |
| crates/slicefs/src/signals.rs | 97-99 | doc comment of `stop_text` still says "(E3 of Phase 61)" | Info | The busy form is now used only by the joined client; the docs say so. |
| crates/slicefs/src/mount.rs | 1968-1987, 2350-2361 | the production `on_stop` closures have no unit test | Info | Covered by the Linux and FSKit live checks; coverage was not measured in this phase (floor 95.00 is a CI gate). |

### Human Verification Required

None. The live Linux FUSE and FSKit runs are cited from the summaries, as the launcher instructed. CI runs the Linux check and the new "Signal limit check (fskit)" step.

### Gaps Summary

No gaps. The stop at the first signal is bounded by `limit + FORCE_LIMIT` on the injected clock, runs one worker per mount, names each late mount once before its session stop, runs the platform step before that stop, and every session ends, so `destroy()` makes each final commit. The limit flows from the one Config (TOML, env, whole-store value). The second signal still exits at once. The two plan truths that state the old order (session stop before the force step) are superseded by the documented exit-race fix of 64-02. They are not gaps.

---

_Verified: 2026-12-22T14:40:49Z_
_Verifier: Claude (gsd-verifier)_
