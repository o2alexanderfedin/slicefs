---
phase: "34"
slug: "mount-write-log-owner-and-temporary-branches"
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-11-30"
---

# Phase 34 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (libtest); `tempfile`; in-process mounts through `slicefs_cli::mount::start` and `Started::stop` (no FUSE mount); binary tests through `env!("CARGO_BIN_EXE_slicefs")` for the offline commands |
| **Config file** | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| **Shell setup** | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"` before every command (`timeout` is in `~/.local/bin`); `</dev/null` on every command |
| **Quick run command** | `timeout 900 cargo test -p slicefs-cli --test <file> </dev/null` (or `--lib <filter>`), plus `cargo check --workspace --all-targets </dev/null` |
| **Crash method** | `started.fs.meta().flush_wal()`, then `started.stop()` with no `shutdown` (assumption A5, confirmed first in 34-01 Task 1). A library-built file system: `flush_wal`, then drop it with no commit. Never leak a `Started` or a file system (the store flock would stay held in the test process). Tests that crash keep `commit_interval_secs: 0` |
| **Clean unmount** | `started.fs.shutdown()`, then `started.stop()` |
| **Plan gate** | one background job per plan, run in `bash -c` (the zsh login shell stops on an unmatched glob): `cargo test --workspace` (more than 10 minutes), then `scripts/safety/clippy.sh`, then `scripts/docker-linux-test/run.sh test`, each into `target/34-NN-gate-<name>.log` with an `EXIT=` line; wait for the job's exit notice (poll with `timeout 590` only as a fallback); a job that ended with no `EXIT=` line in the Docker log died and is started again after a fix |
| **Estimated runtime** | under 60 s per quick command after the build (a test binary can take about 16 s to start in the large `target/`); the plan gate takes more than 10 minutes |

Never mount on the macOS host. Docker `kill -9` crash rounds with refs are Phase 36 (CONTEXT [Tests]).

---

## Sampling Rate

- **After every task commit:** the quick command(s) of the task (listed below)
- **After every plan (one plan per wave, 8 waves):** the plan gate (workspace tests, clippy, Docker Linux tests), in the background
- **Before `/gsd-verify-work`:** the plan gate of 34-08 green
- **Max feedback latency:** 60 seconds for the quick commands
- **No sleeps:** past and future end times are planted with the library; a test reads the clock only to bracket a start (`t0`, `t1`)

---

## Per-Requirement Verification Map

| Requirement / criterion | Behavior | Test file | Plan |
|-------------------------|----------|-----------|------|
| A5 (assumption) | `stop()` with no `shutdown` leaves the write log of a crash | `tests/mount_roots_tests.rs` `stop_without_shutdown_leaves_the_write_log` | 34-01 T1 (first) |
| MNT-01 / SC1 | `--root <branch>` mounts writable; owner, ref lock, head owner after the start | `mount_roots_tests.rs` `mounts_the_named_branch` | 34-01 |
| MNT-01 / SC1 | no `--root`: the default branch; a store with no refs: its head | `mount_roots_tests.rs` `mounts_the_default_branch`; `root_commands_tests.rs` `delete_of_the_only_ref_leaves_a_store_that_still_mounts` | 34-01 |
| MNT-01 | one mount per store: a second mount of another ref is refused | `mount_roots_tests.rs` `a_second_mount_of_another_ref_is_refused` | 34-01 |
| MNT-03 | the switch record before the first operation: a crash on A scans as owner A with a log | `mount_roots_tests.rs` `the_log_after_a_switch_belongs_to_the_new_owner` | 34-01 |
| MNT-03 | no switch with a pending log (guard) | `mount_roots_tests.rs` (34-01), then unit `mount_target::tests::switch_refuses_a_pending_log` (34-03) | 34-01, 34-03 |
| WR-02 | a detached head is kept as a temp ref with a 24 h TTL; none on a store with no refs or a named head; it survives `gc` | `mount_roots_tests.rs` `a_detached_head_is_kept_as_a_temp_branch`, `no_rescue_*`; unit `rescue_note_text` | 34-01 |
| TMP-03 / SC4 | `root set <temp> kind branch` promotes and clears `expires`; other kind changes and `unset kind` refused | `tests/temp_branch_tests.rs` `promote_*`, `unset_kind_is_refused`, `the_rescued_head_can_be_promoted_and_mounted` | 34-02 |
| MNT-01 (OQ2) | `--root <temp>` refused with the promote hint; ambiguous selector refused; nothing written | `mount_roots_tests.rs` `root_temp_is_refused_with_the_promote_hint`, `an_ambiguous_root_is_refused` | 34-02 |
| MNT-03 / SC2 | crash on B, mount A: B's log replayed onto B and committed first; A unchanged | `mount_roots_tests.rs` `crash_on_b_then_mount_a_replays_onto_b` | 34-03 |
| MNT-03 | crash matrix (B->A, B->B, B->default, A->B, detached head with a log) | `mount_roots_tests.rs` `crash_matrix`, `a_detached_head_with_a_log_is_replayed_then_kept` | 34-03 |
| MNT-03 | crash points (after the recovery commit, torn switch, right after the switch), offline ref beside a log, no-wal | `mount_roots_tests.rs` `crash_after_the_recovery_commit`, `a_torn_switch_leaves_the_old_head`, `crash_right_after_the_switch`, `an_offline_ref_beside_a_log_then_mount_another_ref`, `the_switch_runs_under_no_wal` | 34-03 |
| MNT-01 / SC1 (EROFS) | every mutating handler gives EROFS on a read-only file system; reads work | unit `handlers::tests::read_only_*`; `mount::tests::ro_compat_mount_writes_nothing` | 34-04 |
| MNT-01 / SC1 | a tag or pin mounts read-only: `RO`, EROFS, no thread, segments unchanged, no switch | `mount_roots_tests.rs` `a_tag_mounts_read_only`, `a_pin_mounts_read_only`; unit `mount::tests::a_tag_mount_starts_no_thread` | 34-05 |
| MNT-01 (OQ1) | a crash log, then a tag mount: replay onto the owner and commit, then the tag read-only | `mount_roots_tests.rs` `a_tag_mount_replays_a_crash_log_first` | 34-05 |
| MNT-01 | `--root` on a ro_compat store; its refusals stay | unit `mount::tests::ro_compat_mount_of_a_named_ref` | 34-05 |
| TMP-01 / SC3 | `--commit H --temp`: temp ref (target and parent H, no `expires`) is the owner; writes change only it | `temp_branch_tests.rs` `temp_mount_writes_to_a_new_temp_branch`, `a_temp_mount_writes_its_switch_first`; unit `cli::tests::test_mount_commit_temp_parse` | 34-06 |
| TMP-01 | bad hashes and flag mixes refused with no record; ro_compat store refuses | `temp_branch_tests.rs` `temp_refusals_write_nothing`; unit `mount::tests::ro_compat_refuses_a_temp_mount` | 34-06 |
| TMP-01 / SC3 | clean unmount: one switch record to the default, temp ref gone, final hash reported and kept by `pin add`; a stop with no shutdown keeps the ref | `temp_branch_tests.rs` `temp_mount_cleans_up`, `a_temp_mount_with_no_write_cleans_up`, `a_temp_mount_that_did_not_shut_down_keeps_its_ref` | 34-07 |
| TMP-01 | the stdout line and the JSON line | unit `mount::tests::temp_end_line_text_and_json` | 34-07 |
| TMP-02 / SC4 | a crashed temp ref is replayed, then gets `expires` = now + 24 h; reaped after it unless held; orphan temp gets a TTL; promote before the next mount | `temp_branch_tests.rs` `crashed_temp_is_replayed_then_gets_a_ttl`, `ended_temp_is_reaped_unless_held`, `orphan_temp_gets_a_ttl`, `the_sweep_leaves_held_and_timed_refs`, `a_crashed_temp_can_be_promoted_before_the_next_mount` | 34-08 |
| Docs | each plan's user-visible change in `docs/user/roots.md` (and README, `limits.md`, `docs/design/*` where they became false); exact texts; plain words | the doc gates of each docs task; the phase-wide check of 34-08 T2 | all |

SC4 note: the roadmap says a crashed temp branch is "replayed and then reaped at the next mount". The locked TTL rule (CONTEXT [Temp TTL], [Research OQ5]) replays it and gives it 24 h; the pass reaps it once its `expires` has passed. The tests check that rule.

---

## Per-Task Verification Map

| Plan-Task | Requirement | Command | Status |
|-----------|-------------|---------|--------|
| 34-01-T1 (tracer, A5 first) | MNT-01, MNT-03 | `cargo test -p slicefs-cli --test mount_roots_tests` (7 or more); `--lib cli`; `--test root_commands_tests --test pin_expiry_tests --test commit_object_tests --test store_header_tests` | ⬜ |
| 34-01-T2 | MNT-03 (WR-02) | `cargo test -p slicefs-cli --test mount_roots_tests` (10 or more); `--lib mount_target`; `--test root_commands_tests --test pin_expiry_tests` | ⬜ |
| 34-01-T3 | docs | doc gates (old mount sentence gone from roots.md and limits.md; `--root`, `Ref: `, `named by no ref` in roots.md; `write_switch_segment` in write-log.md) | ⬜ |
| 34-02-T1 | TMP-03 | `cargo test -p slicefs-cli --test temp_branch_tests` (4 or more); `--test root_commands_tests --lib cli` | ⬜ |
| 34-02-T2 | MNT-01 | `cargo test -p slicefs-cli --test mount_roots_tests` (12 or more) | ⬜ |
| 34-03-T1 | MNT-03 | `cargo test -p slicefs-cli --test mount_roots_tests`; `--lib mount_target`; `--test pin_expiry_tests --test root_commands_tests --test write_log_replay_tests` | ⬜ |
| 34-03-T2 | MNT-03 | `cargo test -p slicefs-cli --test mount_roots_tests crash_matrix`; `... a_detached_head_with_a_log` | ⬜ |
| 34-03-T3 | MNT-03 | `cargo test -p slicefs-cli --test mount_roots_tests` (19 or more); doc gates | ⬜ |
| 34-04-T1 | MNT-01 | `cargo test -p slicefs-cli --lib handlers::tests::read_only`; `--test write_log_replay_tests --test crash_recovery_tests` | ⬜ |
| 34-04-T2 | MNT-01 | `cargo test -p slicefs-cli --lib mount::tests::ro_compat`; doc gates | ⬜ |
| 34-05-T1 | MNT-01 | `cargo test -p slicefs-cli --test mount_roots_tests`; `--lib mount`; `--test pin_expiry_tests --test root_commands_tests --test store_header_tests` | ⬜ |
| 34-05-T2 | MNT-01 | `cargo test -p slicefs-cli --test mount_roots_tests a_tag_mount_replays`; `--lib mount::tests::ro_compat`; `--test store_header_tests --test root_commands_tests` | ⬜ |
| 34-05-T3 | docs | doc gates (README tag sentence replaced; `tag, read-only` in roots.md; limits.md updated) | ⬜ |
| 34-06-T1 (tracer, temp path) | TMP-01 | `cargo test -p slicefs-cli --test temp_branch_tests`; `--lib cli`; `--test mount_roots_tests` | ⬜ |
| 34-06-T2 | TMP-01 | `cargo test -p slicefs-cli --test temp_branch_tests`; `--lib mount::tests::ro_compat`; doc gate | ⬜ |
| 34-07-T1 | TMP-01 | `cargo test -p slicefs-cli --test temp_branch_tests`; `--test mount_roots_tests --test root_commands_tests --test pin_expiry_tests --test chunk_profile_tests --test store_header_tests` | ⬜ |
| 34-07-T2 | TMP-01 | `cargo test -p slicefs-cli --lib mount::tests::temp_end_line`; doc gate | ⬜ |
| 34-08-T1 | TMP-02 | `cargo test -p slicefs-cli --test temp_branch_tests` (15 or more); `--test pin_expiry_tests --test mount_roots_tests` | ⬜ |
| 34-08-T2 | docs | doc gates and the phase-wide text check | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/slicefs-cli/tests/mount_roots_tests.rs` — created by 34-01 T1 (the A5 test first), extended by 34-02, 34-03, 34-05
- [ ] `crates/slicefs-cli/src/mount_target.rs` — created by 34-01 T1 (`Target`, `resolve_target`, `switch_head`, `TEMP_TTL_SECS`), extended by every later plan
- [ ] `StartArgs.root` — 34-01; `StartArgs.commit`, `StartArgs.temp` — 34-06
- [ ] `crates/slicefs-cli/tests/temp_branch_tests.rs` — created by 34-02, extended by 34-06, 34-07, 34-08
- [ ] `recover_pending_log`, `RecoverOpts` — 34-03 (Phase 35 `root commit` reuses it)
- [ ] `StopReport`, `TempEnd`, `temp_end_line` — 34-07
- [ ] Shared test helpers are copied per file (the Phase 33 pattern); `tests/common/mod.rs` is not changed

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| A live Linux FUSE mount of a tag refuses a write through the kernel | MNT-01 (research A2) | the in-process tests bypass the kernel; never on the macOS host | optional, inside Docker only (`scripts/docker-linux-test`); not a gate of this phase. The kill -9 rounds with refs are Phase 36 |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [x] Feedback latency < 60s for the quick commands
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
