---
phase: 60-several-mounts
plan: 03
subsystem: mount / store process
tags: [several-mounts, store-host, ctl, unmount, D1, D2, D3]
status: complete
requires:
  - phase: 60-02
    provides: StoreHost, start_in(.., HostRole), MountJoiner, ctl::join
provides:
  - line sink of start_in (LineSink, print_sink, collect_sink) and the end lines of a joined mount in .end
  - store_options / StoreValue / MountOptions::config and check_store_options (D3)
  - --read-only joins; choose_role; start_first (lost race); older-release text; host checks (uid, mount namespace, canonical mount point, 64 mounts, client gone)
  - ctl::mount_lock_of and the per-mount wait of unmount --store
affects: [60-04, 60-05, 60-07, 60-08]
actuals:
  tokens: 31000
  tasks: 3
  commits: 3
plan_head_before: 34816141d9d6113740e1986a506d22fc6d4f5e9e
plan_head_after: 055a6468
tech-stack:
  added: []
  patterns:
    - "A start prints through a LineSink: a mount of its own prints, a join collects the lines for its reply and .end"
    - "One function (store_options) gives the whole-store values for both sides of a join, so they cannot drift"
key-files:
  created: []
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/mount_target.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/unmount.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - scripts/docker-linux-test/multi-mount.sh
    - scripts/storage-inventory.sh
    - scripts/time-inventory.sh
    - docs/user/troubleshooting.facts
    - docs/user/reporting-bugs.facts
key-decisions:
  - "The line sink is a parameter of start_in, not a field of StartArgs: args_of copies the base StartArgs of the host, so a field would carry the print sink of the host into a join"
  - "'Given' (PD-11) is read from the one Config of the run: a key is Some only when a flag, a variable or a file key set it. s3.path_style and s3.allow_http are plain bools in Config, so they count as given when on. config_file.rs needed no change"
  - "MountOptions gets the Config of the run (field config); cmd::mount::options takes &Config. store_options(opts) gives the effective value of each whole-store option with a given flag; the client sends the given ones, the host keeps its full list"
  - "Values are compared as canonical text of the parsed value (16M and 16777216 are one value; paths are made absolute)"
  - "A lost race for ctl/ is the typed error ctl::LiveMount (also for a held server.lock or mounted.lock in take_lock); start_first holds the lines of the start and drops them on that error, so the join shows its own lines once"
  - "unmount --store finds the per-mount lock before the unmount, waits for it, and leaves out the pid of the store process while mounted.lock is still held after that; with one mount mounted.lock is already free then, so the wait for the process exit (#433) is unchanged"
  - "The uid check of PD-15 is only for Op::Mount (fstat of the opened request file)"
requirements-completed: []
duration: 120min
completed: 2026-12-21
---

# Phase 60 Plan 03: the join contract Summary

A joined `slicefs mount` now shows on its own terminal the lines and the exit status of a single mount. A join that gives another value for an option of the whole store is refused with a message that names each option and both values. A `--read-only` mount joins a running store process. The races and an older store process give clear texts. `unmount --store` of one mount of a store process returns when that one mount has ended.

## Message texts (for the fact table of plan 60-08), at 055a6468

| Text | Where |
|---|---|
| `this mount gives other values for options of the whole store than the store process of {} runs with:\n{}\ngive the same values, or leave these options out, or unmount the other mounts of the store first` (each line `{name}: the store process has {own}, this mount has {given}`) | crates/slicefs/src/store_host.rs:88 |
| `the store process of {} is ending now; run the mount again when it has ended` (`ending_text`; was `... is ending; run the mount again`) | crates/slicefs/src/store_host.rs:68 |
| `the mount point {} of the request is not an absolute path with no symlink in it; the store process mounts only such a path` | crates/slicefs/src/store_host.rs:100 |
| `this mount runs in another mount namespace ({c}) than the store process of {} ({o}), so it would not see the mount; run it in the mount namespace of the store process, or unmount the other mounts of the store first` | crates/slicefs/src/store_host.rs:114 |
| `the store process of {} serves {MAX_ROOTS} mounts, the most that it takes; unmount one of them first` | crates/slicefs/src/store_host.rs:386 |
| `request {id} belongs to another user (uid {owner}); the store process takes a mount request only from its own user (uid {euid})` | crates/slicefs/src/ctl.rs:752 |
| `the running store process of {} is an older SliceFS release; it cannot add a mount. Unmount its mount, then mount again with this release` | crates/slicefs/src/ctl.rs:1378 |
| `the client of this mount (pid {client_pid}) ended before the mount was made; the store process ended the mount` | crates/slicefs/src/mount.rs:2232 |
| `this root cannot join the store process: the store is read-only for this release` | crates/slicefs/src/mount.rs:1329 |
| `SliceFS unmounted.` (`UNMOUNTED_LINE`, now also the last line of `.end`) | crates/slicefs/src/mount.rs:1650 |

The F22 and F34 texts of unmount.rs did not change.

## What was built

- **Lines (Task 1).** `start_in(.., out: &LineSink)`; every line of a start goes there: the target line, the replay line, the tar view line, the read-only lines, the compression line, the expiry notes, the record warning, the set-aside note (`open_branch_io_with`) and the kept-temp note (`finish_temp`). `start()` passes `print_sink()`. A join collects the lines: the reply has the start lines and the mounted line; `.end` has the stop notes, the temp line (JSON with the client's `--json`, new field `MountRoot::json`), and `SliceFS unmounted.` when the session was served; then the error. A start that fails gives its lines as notes of the error. Runtime lease lines of a joined root go to the host stderr after `[<mount point>]`. The serve step of a join is a `ServeStep` (injectable, `serve_step` in a mount).
- **D3 (Task 2).** `pub fn store_options(&MountOptions) -> Vec<StoreValue>` (21 options: `--local-dir`, `--machine-id-file`, `--pools`, five `--s3-*`, `--noatime`, `--allow-other`, `--wal-strategy`, `--backend`, `--commit-interval`, `--gc-interval`, `--compression`, four `--dirty-*`, `--meta-cache-size`, `--workers`). `Op::Mount` gets `store_options` and `mnt_ns` (`#[serde(default)]`, schema 1 unchanged). `MountJoiner` keeps its own full list and calls `check_store_options` first.
- **Read-only joins, races, older release, host checks (Task 2).** `choose_role` (a `--read-only` mount joins a live server; alone it runs as before, also when the lock cannot be read). `start_first` and `ctl::LiveMount`. `older_release` in `ctl::join`. `check_request_owner` in `read_request`; `check_mountpoint`, `check_mnt_ns`, the 64-mount cap in `StoreHost::accept`; the client-pid check in the ready step of a join (uses `unmount::runs`, now `pub(crate)`; no new `unsafe`).
- **unmount (Task 3).** `ctl::mount_lock_of`, `ctl::lock_free`; `unmount::Waits` found before the unmount; `wait_lock_free`.

## Tests

- mount.rs `join_tests` (manual clock, real `MountJoiner`, serve step with no FUSE): `a_single_mount_gives_its_lines_to_its_sink`, `a_joined_temp_mount_gets_the_lines_of_a_single_mount` (text and `--json`), `a_joined_root_whose_final_commit_fails_ends_with_the_error`, `a_join_with_another_whole_store_value_is_refused`, `a_read_only_mount_joins_the_store_process`, `a_join_whose_client_is_gone_leaves_no_root`, `the_role_of_a_mount_follows_the_locks_of_ctl`, `a_first_mount_that_loses_the_race_shows_no_lines`.
- store_host.rs: `check_store_options_names_each_value_that_differs`, `a_client_in_another_mount_namespace_is_refused`, `the_host_refuses_a_bad_mount_point_and_a_65th_root`, `a_join_after_the_close_gets_the_ending_text`.
- ctl.rs: `an_older_store_process_gives_the_older_release_text`, `a_mount_request_of_another_user_is_refused`.
- unmount.rs: `the_lock_of_a_mount_is_found_by_its_mount_point`, `the_wait_for_one_mount_of_a_store_process_ends_with_its_lock`.
- slicefs-cli cmd::mount: `a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file`, `the_options_of_one_root_are_not_whole_store_values`.

## run.sh multi-mount (Linux FUSE, Docker), on the tree of 055a6468

```
  report-two-mounts: ok
  c-refused-commit-interval: ok
  c-not-mounted: ok
  a-commit: ok
  fuse fds: process A 3 (with the read-only mount)
  ro-joined-fuse-fds: ok
  ro-joined-line: ok
  ro-shows-a-commit: ok
  ro-no-write: ok
  ro-unmount-store: ok / ro-exit: ok / ro-status: ok
  b-unmount-store: ok / b-exit: ok / b-status: ok
  (all steps of 60-02 ok as before)
  ctl: mounted.lock server.lock
RESULT multi-mount: PASS
```

## Checks run

- `cargo test -p slicefs --lib`: 625 passed (whole lib).
- `cargo test -p slicefs-cli --lib -- cmd::mount`: 10 passed; `--test ctl_spool_tests --test report_tests --test mount_options_tests --test temp_branch_tests`: 12 + 5 + 8 + 17 passed.
- `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0 (macOS; the Linux arm compiled in Docker).
- `scripts/safety/unsafe-count.sh`: ok. Both inventory gates and self-tests: ok. Both facts checks: ok.
- `run.sh multi-mount`: PASS (first run).
- `SCHEMA: u32 = 1` and `FORMAT_NUMBER: u32 = 11` unchanged.

## Deviations from Plan

**1. [Rule 3] The spool test of Task 1 is a lib test, not in ctl_spool_tests.rs.** `ctl` and `store_host` are crate-private, so the integration test cannot call `ctl::join` or make a host with a joiner. The tests are in mount.rs `join_tests`, with the real `MountJoiner` and an injected serve step with no FUSE. The public API was not widened.

**2. [Plan PD-11] config_file.rs is not changed.** The given values come from the one `Config` (a key is `Some` only when a flag, a variable or a file key set it). Limit: `s3.path_style` and `s3.allow_http` are plain bools, so they count as given only when on.

**3. [Rule 2] A start of a join that fails gives the lines it made as notes of the error** (stderr), so the client still sees them.

**4. [Rule 1] The storage inventory gate failed after the commit of Task 2** (two new path calls in store_host.rs had no rule). Task 3 added the rules (`check_mountpoint`, `own_mnt_ns`) and the time rule for `wait_lock_free`.

**5. PD-16 side effect.** `unmount --store <first mount point>` while other mounts run now waits for the per-mount lock of the first mount and not for the store process, so it returns at once after that mount ended (the deferred item of 60-02, for the form with `--store`). Without `--store` the 30 s wait stays (Phase 61, MULTI-06).

**6. Fact rows moved:** F10, F11, F22, F34, F35, F37 (lines), F36 (token is now `json, record_pid: true, config: config.clone() }`, line 70), R12 (line). No quoted text changed, so no page changed in this plan.

## Known limits (not stubs)

- A temp branch that a first mount makes before it loses the race for `ctl/` stays until its expiry (as before Phase 60 for a failed `prepare`).
- A `--read-only` mount beside a program that embeds SliceFS (a private host) is refused with `this mount of <store> does not add mounts`.

## Known Stubs

None.

## Threat Flags

None new: T-60-06..T-60-09 are mitigated as the plan says (uid, mount namespace, 64 mounts, canonical mount point).

## Self-Check: PASSED

- 7dead6da, e6e36494, 055a6468: FOUND
- crates/slicefs/src/store_host.rs `fn check_store_options`: FOUND; crates/slicefs/src/ctl.rs `fn mount_lock_of`: FOUND
