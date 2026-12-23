---
phase: 64-unmount-time-limit-at-the-first-signal
plan: 02
subsystem: signals
status: complete
tags: [signals, unmount, store-process, config, linux-fuse]
requires:
  - "64-01: store_host::stop_all, StopOps, StopTimes, time_left, MountConfig.unmount_limit"
provides:
  - "unmount::soft_unmount_within / force_unmount_within: each unmount program with the time left to its deadline, killed at the cap"
  - "unmount::stdout_within gives the exit status (Ran::Out { out, ok })"
  - "store_host::UnmountWorker: a late mount runs force BEFORE its session stop"
  - "store_host::stop_all: the stop thread waits for the reports one poll at a time"
  - "mount::force_after_limit: Linux lazy unmount; macOS forced unmount, then end_own_server when the volume is still mounted"
  - "the key mount.unmount_limit (SLICEFS_MOUNT_UNMOUNT_LIMIT, no flag), a value of the whole store"
  - "multi-mount.sh: signal-busy-limit, second-signal-during-limit, no_table_entry"
affects: [plan 64-03 (docs: the order is now lazy unmount, then session stop)]
tech-stack:
  added: []
  patterns:
    - "bounded runner: read left() before each program, start nothing at zero, stdout_within(cmd, left) per program"
    - "Linux check of a dead mount from /proc/self/mountinfo field 5, read once with no wait"
key-files:
  created: []
  modified:
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs-cli/src/config_file.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - scripts/docker-linux-test/multi-mount.sh
decisions:
  - "A late mount runs the step after the limit before its session stop (late line, force, session stop). The end of a session can end the process, and nothing waits for the worker, so the lazy unmount is done before the exit."
  - "mount.unmount_limit is a value of the whole store: the store process stops every mount with its own limit, so a later mount that gives another limit is refused (D3 of Phase 60), not silently run with the limit of the store process."
  - "The stop thread of stop_all waits for the reports one poll at a time (not one wait to the bound), so a test clock cannot run past the last report by more than one poll."
metrics:
  duration: about 2 h (04:42 to the end of the second Linux runs; most of it Docker runs)
  completed: 2026-12-22
estimate:
  tokens: 150000
  tasks: 3
actuals:
  tokens: 9800
  tasks: 3
  commits: 4
plan_head_before: f7f4cb704e73ad99abb0cb167ffd72394d1d7d8f
plan_head_after: bcee53931c4d397bf2bec499f5a242429f81c2d8
---

# Phase 64 Plan 02: Bounded unmount commands, the key and the Linux check Summary

Each unmount program of the signal stop now has a hard time limit: the time left to the deadline of its step, on the injected clock, and it is killed at that limit. After the limit, Linux runs a bounded lazy unmount. macOS runs a bounded forced unmount, and when the volume is still mounted after it, ends the FUSE-T server of that mount point. A late mount now runs this step before its session stop, so the process cannot exit before the lazy unmount ran. The key `mount.unmount_limit` (file and `SLICEFS_MOUNT_UNMOUNT_LIMIT`, no flag) sets the limit for the whole store. On Linux FUSE, a busy mount ends after the limit with its final commit, no mount point stays in the mount table, and a second signal still exits at once.

## Tasks

| Task | Name | Commit |
|---|---|---|
| 1 | Bounded unmount programs; the step after the limit per platform; force before the session stop; the joined client shares one deadline | 53d3c2d3 |
| 2 | The key `mount.unmount_limit`; a value of the whole store | 26779a2c |
| 3 | Linux: signal-busy-limit, second-signal-during-limit, the mount table check | 1e93ec73 |
| fix | The stop thread waits for the reports poll by poll (the Linux flake below) | bcee5393 |

## The exit race of 64-01, and its cure

64-01 left this risk: a late worker called the session stop and then the lazy unmount. On Linux, the session stop lets the main thread make the final commit and exit, and nothing waits for the worker. So the process could exit before the lazy unmount, and a dead "Transport endpoint is not connected" entry could stay.

Cure (order, no new wait): `UnmountWorker::run` now does the late line, then `force`, then the session stop. The session of a late mount cannot end before `force` has returned, so the process cannot exit before it. `force` is capped by `left` to the bound (limit + 2 s), and `stop_all` still stops the session at the bound, so the stop stays bounded. On Linux the lazy unmount runs while the session still serves, so a kernel request during the unmount gets an answer.

After the session stop, the drop of the fuser mount tries its own unmount of the path. Our lazy unmount has already detached it, so that call fails with EINVAL. fuser only logs the failure (`warn!`), and SliceFS sets no logger, so no line is printed.

Test: the fake `force` of `store_host::tests` records whether the session stop of its mount was already set. `the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit` asserts that it was not. This failed with the 64-01 order (RED) and passes now.

Linux check: `no_table_entry` reads `/proc/self/mountinfo` once, right after the store process exited, with no wait. It fails when field 5 of a line is `$R/a` or `$R/b`. `wait_gone` (`mountpoint -q`) is no proof for a dead FUSE mount, because its `stat` fails there. Note: as root in Docker, the fuser drop also detaches the mount lazily while the kernel connection lives. So this run would perhaps not have failed with the old order either. The check proves the result (no mount point left), and the unit test proves the order.

## Tests

- RED evidence:
  - Task 1: `the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit` failed with "the force of b comes before its session stop". The three unmount tests did not compile before `run_within` and `Program` existed.
  - Task 2: `a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file` failed (no `mount.unmount_limit` in `store_options`) before the store value was added. The config key and its test were written together.
- New or changed tests:
  - `unmount::tests::the_bounded_runner_takes_the_first_program_that_works` (new)
  - `unmount::tests::a_command_over_its_limit_is_killed_and_counts_as_failed` (new; `sh -c 'exec sleep 60' sh`, cap 1 ms)
  - `unmount::tests::a_command_with_a_time_limit_gives_its_output_or_none` (now also the status: `printf` gives ok true, `false` gives ok false)
  - `store_host::tests::the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit` (the force comes before the session stop)
  - `mount::tests::a_mount_point_that_is_not_mounted_counts_as_gone_at_a_signal` (new; covers `unmount_or_gone_within` and `force_after_limit` with no mount)
  - `config_file::tests::the_unmount_limit_key_takes_whole_seconds` (new)
  - `config_file::tests::the_key_table_matches_the_names_and_the_flags` (27 keys)
  - `cmd::mount::tests::a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file` (the given value 7; the default 5 is not given)
- macOS (the first four counts are from before the fix bcee5393; after it, `store_host::` ran again on macOS: 40 passed; the Linux workspace run covers the final code):
  - `cargo test -p slicefs --lib -- unmount:: store_host:: signals::`: 78 passed.
  - `cargo test -p slicefs --lib`: 698 passed.
  - `cargo test -p slicefs-cli --lib`: 84 passed.
  - `cargo test -p slicefs-cli --test signal_tests`: 1 passed.
- clippy `-p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0 after each task.
- `scripts/time-inventory.sh --gate`: exit 0. No new RULES row: the wait line `recv_timeout(limit)` of `stdout_within` did not change.
- `docs-check.py commands target/debug/slicefs`: ok (no new flag).
- Linux, `run.sh multi-mount`: `RESULT multi-mount: PASS`, EXIT 0, 246 `ok` lines, on 1e93ec73 and again on the final code bcee5393. Every step of signal-busy-limit and second-signal-during-limit is `ok`, and so are signal-after-first-ended and the TERM/INT/HUP loop.
- **Measured stop time (signal-busy-limit): 2522 ms** from the SIGTERM to the end of A, with a limit of 2 s, on both runs. The time is measured after both `ended` polls (0.5 s steps), so it includes up to 1 s of polling.
- Linux, `run.sh test` (whole workspace + vendored fuser lib):
  - First run (at 1e93ec73): EXIT 101. The slicefs lib binary had 1 failure, the flake below, so the later binaries did not run.
  - Second run (at bcee5393): EXIT 0. 3408 passed, 0 failed, 31 ignored, in 212 test binaries (the vendored fuser lib: 129 passed).
- Coverage: not measured (no Docker coverage run in this plan). New lines with no unit test: the joined-client handler in `run_joined`, the `on_stop` closures in `run_mount`, and the macOS `end_own_server` call in `force_after_limit`.
- **Flake, seen once, fixed in this plan (bcee5393).**
  - What failed: in the first `run.sh test`, `store_host::tests::the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit` failed on Linux with "the stop returns after the limit and before the bound: 7s". The stop returned at the bound, not at 5 s. 64-01 never ran these tests on Linux. The new order assert of this plan, a few lines above that assert, passed.
  - Cause: the stop thread of `stop_all` waited for the reports in one `done.wait` to the bound, which is a wait in clock slices with a deadline of 7 s. The last worker calls `done.stop()` and ends its track. The ManualClock then counts the stop thread as waiting until it really runs. So the `drive` pump could move the clock to 7 s before that thread woke. `a_mount_that_becomes_free_unmounts_within_the_limit` had the same race.
  - Proof: I added a temporary 5 ms `std::thread::sleep` after the wake in `StopSignal::wait_on`, then reverted it. With the old wait, both tests failed with 7 s on 3 of 3 runs. With the cure, the 4 stop tests passed on 3 of 3 runs, with the delay still in place.
  - Cure: the stop thread waits one poll at a time (`done.wait(poll.min(left))` in a loop), as each worker does. The clock can then move at most one poll past the last report. The asserts now check that bound: `back <= limit + poll` in the healthy test, and `back <= 1 s + poll` in the becomes-free test. No bound was raised.

## Deviations from Plan

1. **[Rule 1 - Bug] Order of the step after the limit (store_host.rs, not in the plan's file list).** The plan's truth says "a bounded lazy unmount ... after the session stop". With that order, the process can exit before the lazy unmount (the open item of 64-01). The order is now late line, force, session stop. Doc comments of `signal_stop`, `stop_all`, `StopOps::force` and the wiring in `run_mount` say so. Plan 64-03 must describe the order as "lazy unmount, then the session stop" (its text says "Linux stops the session and does a lazy unmount").
2. **[Rule 2] The own mount point of the stop is canonical.** `run_mount` now canonicalizes the own mount point once, when it installs the handler (before the mount exists, so no FUSE call). `end_own_server` on macOS compares it with the last argument of the FUSE-T server, and the joined roots already have canonical points. On Linux in Docker the paths are already canonical.
3. **The ps call of `end_own_server` has a limit of 2 s (`PS_LIMIT`).** The plan says "a small constant limit". stderr of `ps` is now null (it was captured before and not used).
4. **Linux check, beyond the plan:** `no_table_entry` (the mount table, read once after the exit) and `limit-one-late-line` (exactly one late line). The stop time is measured in ms (`date +%s%N`), not with `SECONDS`.
5. **Docker logs** are in the session scratch folder, not `${TMPDIR:-/tmp}`. The commands are the same.
6. **Commit guard.** The executor guard allows only `agent-*` worktree branches. The launcher assigned `gsd/phase-64-unmount-limit` (not protected), and 64-01 committed there too. No re-home.

7. **[Rule 1 - Bug] The stop thread waits poll by poll (store_host.rs, commit bcee5393).** This is the cure of the flake above. In production the stop thread now wakes every 200 ms during a stop, not once. The two asserts of the stop time are tighter than before.

## Open items for plan 64-03

- Docs: the key `mount.unmount_limit` (no flag, 1 or more whole seconds, default 5, a value of the whole store). The order after the limit is: Linux lazy unmount, then the session stop. macOS: forced unmount, then the end of the FUSE-T server if the volume is still mounted.
- The macOS path (forced unmount, `end_own_server`) has no live test in this plan. 64-03 checks it on FSKit.
- The late line of the own mount now names the canonical mount point (deviation 2). On macOS a mount given as `/tmp/x` shows as `/private/tmp/x`, so the FSKit check must expect that path.
- The `mountpoint -q` behavior on a dead FUSE mount (its `stat` fails) is reasoned, not observed in the image. The mountinfo check does not depend on it.

## Known Stubs

None.

## Threat Flags

None. T-64-06: `a_command_over_its_limit_is_killed_and_counts_as_failed`. T-64-07: the points come from the registry and the canonical own mount point. The programs get them as `Command` arguments, with no shell. `end_own_server` ends only a `go-nfsv4` child of this process whose last argument is the point. T-64-08: `parse_secs_nonzero`. T-64-09: `mount.unmount_limit` is in `store_options`.

## State updates

- `roadmap.update-plan-progress 64`: updated (2 of 3 summaries).
- `state.record-metric`, `state.add-decision` (three decisions), `state.record-session`: done.
- `state.advance-plan`: refused (`plan_position_unreadable`), as in 64-01. `state.update-progress`: skipped (no `Progress:` line). STATE.md was not edited by hand.
- Requirements SIGU-01, SIGU-02 and SIGU-03 are not marked complete: plan 64-03 lists them too.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/unmount.rs (`fn soft_unmount_within` once), crates/slicefs-cli/src/config_file.rs (`SLICEFS_MOUNT_UNMOUNT_LIMIT`, `assert_eq!(KEYS.len(), 27)`), crates/slicefs/src/mount.rs (`"mount.unmount_limit"`), scripts/docker-linux-test/multi-mount.sh (`signal-busy-limit`; no `these mount points are busy` outside comments)
- FOUND: commits 53d3c2d3, 26779a2c, 1e93ec73, bcee5393 in HEAD; 4 commits from the ledger f7f4cb70
