---
phase: "35"
slug: "root-commit-and-live-operations"
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-12-01"
---

# Phase 35 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (libtest); `tempfile`; in-process mounts through `slicefs_cli::mount::start` and `Started::stop` (no FUSE mount on the host); the binary (`env!("CARGO_BIN_EXE_slicefs")`) as the client of an in-process mount (cross-process flocks); a real GC held with a `Park` pacer (`gc_online_paced`); Docker `roots-smoke.sh` for the live Linux mount |
| **Config file** | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| **Shell setup** | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"` before every command; `</dev/null` on every command |
| **Quick run command** | one call per command, each capped with `timeout 480`: `cargo test -p slicefs-cli --test <file> </dev/null` (or `--lib <filter>`, or `-p metadata --test <file>`) |
| **Client deadline** | a binary that talks to a mount has no time limit of its own: the test spawns it with stdout and stderr to files, polls `try_wait`, and kills it and fails after 30 s (10 s in the GC tests) |
| **Crash method** | crash with a log: `started.fs.meta().flush_wal()`, then `started.stop()` with no `shutdown`. Durability of a reply: `started.stop()` with no `shutdown` and NO `flush_wal`, under `flush-on-fsync` (the strategy that loses an unflushed record at a stop), `per-op` and `no-wal`. Tests that crash use `commit_interval_secs: 0` |
| **Clean unmount** | `started.fs.shutdown()`, then `started.stop()` |
| **GC hold** | `Park` (`chunk_store::GcPacer`): on its first safe point it signals "parked" and blocks until "go"; in the mark slot or the sweep slot of `gc_online_paced`; always released by a guard |
| **Plan gate** | one background job per plan, run in `bash -c`: `scripts/safety/clippy.sh`, host `cargo test --workspace`, and, in every plan of this phase (each one changes the mount, the commit core or the smoke script), Docker `scripts/docker-linux-test/run.sh test` and `run.sh roots-smoke`. Each step writes `target/35-NN-gate-<name>.log` with an `EXIT=` line. Wait for the job's exit notice; poll only as a fallback |
| **Merge rule** | each plan's final tree is mergeable alone into `develop`: tests green, and no state between two plans in which data can be lost (each objective states the state after its merge) |

Never mount on the macOS host. Docker `kill -9` crash rounds with the new commands are Phase 36 (OPS-02).

---

## Sampling Rate

- **After every task commit:** the quick command(s) of the task, each as its own call
- **After every plan (one plan per wave, 8 waves):** the plan gate in the background
- **Before `/gsd-verify-work`:** the plan gate of 35-08 green
- **No sleeps in Rust tests:** ended refs are planted with the library; a parked GC is a channel, not a timer; a client wait is bounded by a deadline only

---

## Per-Requirement Verification Map

| Requirement / criterion | Behavior | Test file | Plan |
|-------------------------|----------|-----------|------|
| ROOT-06 (core) | a commit carries its message and gives its caller its own key; an equal tree gives the head and no new commit; a message over `MAX_MESSAGE` is refused, not a panic | `metadata/tests/commit_tests.rs` `a_commit_with_a_message_stores_it`, `an_unchanged_tree_gives_the_head_and_no_new_commit`, `a_message_over_the_limit_is_refused` | 35-01 |
| ROOT-06 / SC2 | a crash log of the ref is replayed and committed by `root commit`; the hash holds the writes; `-m` stored | `tests/root_commit_tests.rs` `offline_commit_replays_the_log_of_the_ref_then_commits` | 35-01 |
| ROOT-06 / SC1 | offline with nothing to do: the target, nothing written (also with `-m`, with a note) | `root_commit_tests.rs` `offline_commit_with_nothing_to_do_writes_nothing` | 35-01 |
| ROOT-06 | default branch; no default; tag and pin refused; limit before any write; empty message; a log of another ref; JSON one line after a replay (F15); the pass only for an ended ref | `root_commit_tests.rs` `commit_without_a_ref_takes_the_default_branch`, `commit_refuses_a_tag_and_a_pin`, `a_message_over_the_limit_is_refused_before_any_write`, `offline_commit_of_another_ref_replays_its_owner_first`, `commit_json_stays_one_line_after_a_replay`, `commit_runs_the_expiry_pass_only_for_an_ended_ref` | 35-01 |
| ROOT-06 / SC1 (`--snapshot`) | a tag at the printed commit (also with no change); `--name` needs `--snapshot`; a bad name before any write; JSON `tag` | `root_commit_tests.rs` `snapshot_makes_a_tag_at_the_printed_commit`, `snapshot_with_no_change_tags_the_target`, `name_needs_snapshot`, `a_bad_snapshot_name_is_refused_before_any_write`, `snapshot_json_has_the_tag` | 35-02 |
| F10 | the pass returns its notes; callers print them | unit `expiry::tests::notes_are_returned_not_printed`, `a_clock_behind_gives_one_note`; `pin_expiry_tests` | 35-02 |
| LIVE-01 / SC3 (transport) | `ctl/` 0700, `server.lock`, list online; the client stops when the server is gone; stale files removed at start; the thread joined inside `shutdown()`; a crash stop joins it; tag mount: only the request thread; ro_compat: no `ctl/` | `tests/ctl_spool_tests.rs` `list_on_a_mounted_store_goes_to_the_mount`, `the_client_stops_when_the_server_is_gone`, `stale_spool_files_are_removed_at_mount_start`, `shutdown_stops_the_server_before_the_final_commit`, `a_stop_with_no_shutdown_joins_the_server`; unit `mount::tests::a_tag_mount_starts_only_the_request_thread`, `ro_compat_mount_writes_nothing` | 35-03 |
| LIVE-01 (protocol) | bad names, symlinks, body cap, bad JSON, unknown schema, ID order, no claim after shutdown, server-gone at the first poll | unit `ctl::tests` (serve_once, send) | 35-03 |
| LIVE-02 / SC4 (choice) | offline when free (no `ctl/` made); in-use text when an offline command holds the lock; a leftover `mount.lock` never decides; the interim text for each command not yet online | `ctl_spool_tests.rs` `mode_is_offline_when_the_store_is_free`, `mode_is_in_use_when_an_offline_command_holds_the_lock`, `a_crash_leftover_mount_lock_does_not_decide`, `every_changing_command_on_a_mounted_store_gives_the_interim_text` | 35-03 |
| ROOT-06 / SC1 online, LIVE-02 SC4 (no-wal) | durable at the reply under flush-on-fsync, per-op, no-wal; `commit_now` after shutdown is none | `root_commit_tests.rs` `online_commit_is_durable_at_the_reply` (two strategies), `online_commit_under_no_wal_is_durable`; unit `commit_timer::tests::commit_now_after_shutdown_gives_none` | 35-04 |
| ROOT-06 online (F3, F5, F10) | no change writes nothing; a cancelled change keeps the hash; an open file's writes are in the commit; another ref writes nothing; tag mount refusals; the snapshot at the reply commit; the notes of the pass reach the client | `root_commit_tests.rs` `online_commit_with_no_change_writes_nothing`, `online_commit_of_a_cancelled_change_keeps_the_hash`, `online_commit_takes_the_writes_of_an_open_file`, `online_commit_of_another_ref_writes_nothing`, `online_commit_on_a_tag_mount`, `online_snapshot_tags_the_reply_commit`, `online_commit_returns_the_notes_of_the_pass` | 35-04 |
| F12 | `update_ref` applies to the entry of now | `metadata/tests/ref_race_tests.rs` `update_ref_applies_to_the_entry_of_now` | 35-05 |
| LIVE-01 / SC3, LIVE-02 / SC4 (set, unset, clone) | online with the offline output; clone takes the last commit; no-wal changes survive a crash; tag mount refusals | `ctl_spool_tests.rs` `set_on_a_mounted_store_goes_to_the_mount`, `set_on_a_tag_mount_is_refused`, `unset_and_clone_on_a_mounted_store_go_to_the_mount`, `clone_of_the_mounted_ref_takes_its_last_commit`, `registry_changes_under_no_wal_survive_a_crash`, `unset_and_clone_on_a_tag_mount_are_refused` | 35-05 |
| F13 | a temp ref promoted while mounted stays at the clean unmount and after a crash; the promoted line | `tests/temp_branch_tests.rs` `promoted_while_mounted_stays`, `promoted_then_crash_stays`; unit `mount::tests::temp_end_line_text_and_json` | 35-05 |
| LIVE-01 / SC3 (create), F14 | create online; the scratch commit never takes the mount's put error; tag mount refusal | `ctl_spool_tests.rs` `create_on_a_mounted_store_goes_to_the_mount`, `create_does_not_take_the_put_error_of_the_mount`, `create_on_a_tag_mount_is_refused` | 35-06 |
| F1 | create during a GC parked in the mark and in the sweep (branch A: made and kept; branch B: refused with `GcRunning`); between two parts of a partitioned GC (kept); a GC between the puts and the publish (branch A) | `ctl_spool_tests.rs` `create_during_a_gc_parked_in_the_mark`, `create_during_a_gc_parked_in_the_sweep`, `create_between_two_parts_of_a_partitioned_gc`, `create_retries_when_a_gc_runs_between_its_puts_and_its_publish`; `ref_race_tests.rs` `a_fresh_target_during_a_gc`, `a_gc_between_the_fresh_puts_and_the_publish_refuses_the_ref` | 35-06 |
| LIVE-01 / SC3 (delete, pins), F9 | delete online; the mounted ref refused also with `--force`; `--gc` through the mount's GC; pin add (also a hash that no ref names) and pin rm online; tag mount refusals | `ctl_spool_tests.rs` `delete_on_a_mounted_store_goes_to_the_mount`, `delete_of_the_mounted_ref_is_refused_also_with_force`, `delete_with_gc_on_a_mounted_store_asks_the_mount`, `delete_on_a_tag_mount_is_refused`, `pin_add_and_rm_on_a_mounted_store_go_to_the_mount`, `pin_add_of_a_hash_that_no_ref_names_on_a_mounted_store`, `pin_add_and_rm_on_a_tag_mount_are_refused` | 35-07 |
| LIVE-01 / SC3 (GC) | every command returns within 10 s while a GC is parked in the mark and in the sweep; every new ref reads after the GC and one more; scrub clean | `ctl_spool_tests.rs` `every_command_returns_while_a_gc_is_parked_in_the_mark`, `every_command_returns_while_a_gc_is_parked_in_the_sweep` | 35-08 |
| SC1, SC3 (live) | under the Linux kernel: `root commit -m live`, `root create --name live2`, `root list`, `root log`; `ctl/` clean after the unmount | `scripts/docker-linux-test/roots-smoke.sh`, mode `run.sh roots-smoke` (also in `smoke` and `all`) | 35-08 |
| Docs (F11) | each plan's user-visible change in `docs/user/roots.md` and every doc, help text and message that it made false; exact texts; plain words | the doc gates of each docs task; the phase-wide sweep and F11 grep of 35-08 T3 | all |

---

## Per-Task Verification Map

Each command is its own call with `timeout 480`. The regressions and the build of every target run in the plan gate.

| Plan-Task | Requirement | Command | Status |
|-----------|-------------|---------|--------|
| 35-01-T1 (tracer) | ROOT-06 | `cargo test -p slicefs-cli --test root_commit_tests`; `-p metadata --test commit_tests`; `--lib cli` | ⬜ |
| 35-01-T2 | ROOT-06 | `cargo test -p slicefs-cli --test root_commit_tests` (8 or more); `--test pin_expiry_tests` | ⬜ |
| 35-01-T3 | docs | doc gates (`## slicefs root commit` in roots.md; `root commit` in write-log.md) | ⬜ |
| 35-02-T1 (tracer) | ROOT-06 | `cargo test -p slicefs-cli --test root_commit_tests` (13 or more); `--lib cli` | ⬜ |
| 35-02-T2 | F10 | `cargo test -p slicefs-cli --test pin_expiry_tests`; `--lib expiry` | ⬜ |
| 35-02-T3 | docs | doc gate (`--snapshot [--name N]` in roots.md) | ⬜ |
| 35-03-T1 (tracer) | LIVE-01 | `cargo test -p slicefs-cli --test ctl_spool_tests`; `--lib mount::tests`; `--test mount_roots_tests` | ⬜ |
| 35-03-T2 | LIVE-02 | `cargo test -p slicefs-cli --test ctl_spool_tests`; `--lib ctl`; `--test root_commands_tests` | ⬜ |
| 35-03-T3 | docs | doc gates (`## On a mounted store`; `server.lock` in roots.md and store-format.md; no-flock text in limits.md; help texts) | ⬜ |
| 35-04-T1 (tracer) | ROOT-06, LIVE-02 | `cargo test -p slicefs-cli --test root_commit_tests online_`; `--lib commit_timer` | ⬜ |
| 35-04-T2 | ROOT-06 | `cargo test -p slicefs-cli --test root_commit_tests` (23 or more); `--test ctl_spool_tests` | ⬜ |
| 35-04-T3 | docs | doc gates (read-only text and ending text in roots.md; 7 help sentences left) | ⬜ |
| 35-05-T1 (tracer) | LIVE-01, F12 | `cargo test -p slicefs-cli --test ctl_spool_tests`; `-p metadata --test ref_race_tests`; `--test root_commands_tests` | ⬜ |
| 35-05-T2 | LIVE-01, LIVE-02, F13 | `cargo test -p slicefs-cli --test ctl_spool_tests`; `--test temp_branch_tests`; `--lib mount::tests::temp_end_line` | ⬜ |
| 35-05-T3 | docs | doc gates (promoted line in roots.md; no future-release text in roots.md; 4 help sentences left) | ⬜ |
| 35-06-T1 (tracer) | LIVE-01, F14 | `cargo test -p slicefs-cli --test ctl_spool_tests create_`; `--test root_commands_tests` | ⬜ |
| 35-06-T2 | F1 | `cargo test -p slicefs-cli --test ctl_spool_tests create_during`; `-p metadata --test ref_race_tests`; `--test ctl_spool_tests` | ⬜ |
| 35-06-T3 | docs | doc gates (`### root create during a GC`; 3 help sentences left) | ⬜ |
| 35-07-T1 (tracer) | LIVE-01, F9 | `cargo test -p slicefs-cli --test ctl_spool_tests delete_`; `--test root_commands_tests` | ⬜ |
| 35-07-T2 | LIVE-01 | `cargo test -p slicefs-cli --test ctl_spool_tests`; `--test pin_expiry_tests`; `--lib cli` | ⬜ |
| 35-07-T3 | docs | doc gates (no unmounted-store rule in roots.md, README, limits.md; `GC: <outcome>` in roots.md) | ⬜ |
| 35-08-T1 (tracer) | LIVE-01 | `cargo test -p slicefs-cli --test ctl_spool_tests every_command_returns_while_a_gc_is_parked_in_the_mark` | ⬜ |
| 35-08-T2 | LIVE-01 | `cargo test -p slicefs-cli --test ctl_spool_tests every_command_returns_while_a_gc_is_parked`; doc gate (`### How long a request waits`) | ⬜ |
| 35-08-T3 | SC1, SC3 live; docs | `bash -n` of `roots-smoke.sh`; the F11 grep finds nothing; one background Docker run of `run.sh roots-smoke` with every live step `ok` | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/slicefs-cli/tests/root_commit_tests.rs` — created by 35-01 T1, extended by 35-02 and 35-04
- [ ] `crates/slicefs-cli/tests/ctl_spool_tests.rs` — created by 35-03 T1 (with the binary helper with a deadline), extended by 35-04..35-08; the `Park` pacer comes in 35-06 T2
- [ ] `crates/slicefs-cli/src/ctl.rs` — created by 35-03 T1 (unit tests of `serve_once` and `send` in 35-03 T2)
- [ ] `begin_commit_with`, `CommitOutcome`, `finish_commit_outcome` — 35-01 (35-04 `commit_now` uses them)
- [ ] `PassReport.notes` — 35-02 (35-04 sends them in a reply)
- [ ] `StoreIo::test_keep_put_error` — 35-06 T1
- [ ] Shared test helpers are copied per file (the Phase 33 pattern); `tests/common/mod.rs` is not changed

---

## Manual-Only Verifications

None. The live Linux check is the automated `roots-smoke` mode (35-08), run in Docker only, never on the macOS host. Power-loss durability (loss of the page cache) is covered by the `sync_all` calls of the commit path (code reading, research Pitfall 2), and the `kill -9` rounds of Phase 36.

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [x] Each foreground command is capped well under 600 s; the long runs are in the background gate
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
