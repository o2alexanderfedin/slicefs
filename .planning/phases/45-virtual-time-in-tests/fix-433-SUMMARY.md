---
plan: fix-433
phase: 45-virtual-time-in-tests
branch: fix/433-unmount-wait
pr: 435
head: a3005a6f16d75486e4880a693ce9ae03615e5aca
crash_run: 48640495115
issues: [433, 434]
---

# fix-433 Summary: unmount waits for the daemon of an embedding program (#433)

No phase owns #433; this file sits beside fix-429-SUMMARY.md.

## Root cause

Two parts:

1. `daemons_of` (`crates/slicefs/src/unmount.rs`) kept only a program named `slicefs`
   or `*/slicefs`. A program that embeds SliceFS (`slicefs_cli::run_main`) has its
   own name, so the list of daemons to wait for was empty. Red test before the fix:
   `unmount::tests::a_mount_daemon_of_this_program_under_another_name_is_selected`,
   `left: [] right: [301]` (the test binary is `slicefs-<hash>`).
2. The `ctl/mounted.lock` wait alone cannot cover the process: `Started::stop` drops
   the lock last of what the mount owns, but the `App` (backend) belongs to the caller
   of `run_mount` and lives until `run_main` returns and the process exits.

## Fix

- `MountOptions::record_pid` (true only in the CLI `options()`): `run_mount` writes
  `"<pid>\n"` into the held `ctl/mounted.lock` (`ctl::record_pid`). `ctl::prepare`
  clears the content when it takes the lock.
- `ctl::mount_pid` reads the pid only while the lock probes live and only with the
  line end. `unmount::daemons` merges it (minus the own pid) into the daemons found
  before the unmount; `wait_daemon` is unchanged.
- `daemons_of` takes `names`: `slicefs` plus the file names of `argv[0]` and
  `current_exe()` (no-`--store` fallback; also read-only and follow mounts, which
  take no `mounted.lock`).
- Rejected: hold `mounted.lock` to process exit (flock conflicts across two opens in
  one process; `fuse_mount_tests.rs` remounts one store in-process; does not cover
  the time after `run_mount` returns). Record pid in `prepare`/`start` for every
  mount (a long-lived host would make `unmount` in another process wait 30 s).

## Tests

- New unit tests (no waits, no clock): 2 in `unmount`, 2 in `ctl`, 1 in
  `slicefs-cli cmd::mount`. 7 mutants of the new code, each killed by a new test.
- E2E in Docker (Linux FUSE), scratch embedder `myfs` (holds an exclusive lock to
  exit, 1 s teardown after `run_main`), 20 rounds per case:
  develop 0/20 daemon gone at unmount return, 19/19 next mount refused (all 3 cases);
  this PR 20/20 gone, 0/19 refused (`myfs unmount --store`, `slicefs unmount --store`
  = pid only, `myfs unmount` = name only). The embedder is not committed.
- `cargo test -p slicefs`: all pass (522 lib).
- `cargo test --no-fail-fast -p slicefs-cli`: 1038 pass, 13 ignored, 1 fail:
  `store_busy_tests::a_parked_write_gives_up_on_the_manual_clock`, which fails on
  develop too (CI runs 48628543395, 48628792501; local on 3c921905). Filed #434.
- `scripts/storage-inventory.sh --gate`: pass (new hits host-local).
- `scripts/safety/clippy.sh`: pass.
- PR CI: macOS FUSE-T mount job pass; the cargo test jobs are red only by #434.

## Deviations

- Branch name from the task (`fix/433-unmount-wait`), not `feature/<PLAN>-<slug>`.
- origin/develop (`fe208c47`) merged into the branch at `a3005a6f`.
- Debug notes kept in the scratch folder, not in `.planning/debug/`.

## Follow-ups

Done in 54d37dbf (coordinator request): the test pid comes from `std::process::id() + 1`,
and the `ctl.rs` module header names the pid record. Then origin/develop was merged
(a3005a6f) and the crash gate ran on that head (48640495115; 48638358335 on 06a7494b
is superseded).

Still open:
- Without `--store`, `daemons_of` misses a daemon started with a global value flag
  before `mount` (for example `--branch b mount ...`), also for `slicefs`.
