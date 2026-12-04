---
phase: 41-mount-slicefs-on-the-new-store
plan: 03
subsystem: test-harness
tags: [docker-compose, fuse, s3, coverage, storage-cli]
requires: []
provides:
  - "scripts/docker-linux-test/two-machine.yml and two-machine.sh probe (FUSE under Compose works on OrbStack)"
  - "slicefs-store make-bucket"
  - "scripts/coverage-delta.py and the cov-tests.json export"
  - "41-COVERAGE-BASE.md (baseline 95.41 and three predictions)"
affects: [41-05, 41-07, 41-13, 41-25]
tech-stack:
  added: []
  patterns: ["driver script that doubles as its own in-container step runner (/dk/two-machine.sh guest-*)"]
key-files:
  created:
    - scripts/docker-linux-test/two-machine.yml
    - scripts/docker-linux-test/two-machine.sh
    - scripts/coverage-delta.py
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-COVERAGE-BASE.md
  modified:
    - crates/storage-cli/src/main.rs
    - crates/storage-cli/tests/s3.rs
    - scripts/docker-linux-test/coverage.sh
decisions:
  - "m2 reads through a tag mount (--root v1): that is the read-only mount path of today's SliceFS"
  - "target and cargo volumes are external in the Compose file, so down -v never removes the build cache"
  - "make-bucket for a directory store is refused in main (status 2); other bad-input errors keep status 1"
metrics:
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: a015c6aa6a3865bcd5c3989457cfcb7b58ec7e38
plan_head_after: 34d5f19fa57f264731329e30cc24fdcb4c56978b
actuals:
  tokens: 35000
  tasks: 3
  commits: 4
---

# Phase 41 Plan 03: Wave 0 harness Summary

FUSE runs inside Compose-managed containers on OrbStack: m1 writes 51 files through a mount, m2 reads the same hash through a read-only tag mount, and both reach an S3 emulator by service name; `slicefs-store make-bucket` makes the emulator bucket, and the coverage baseline (workspace 95.41) with three deletion predictions is on file.

## What was built

- **Task 1 (tracer), f54f6ad.** `two-machine.yml` has `m1`, `m2` (image `slicefs-fusetest`, `/dev/fuse`, `SYS_ADMIN`, `apparmor=unconfined`, own `/local` volume, shared `/shared` volume), and the emulators `s3v` (VersityGW) and `s3r` (RustFS) by profile, with the digests of `emulator.sh`. `two-machine.sh probe` builds the image, starts the project `slicefs2m`, builds `slicefs-cli`, waits until the containers are 45 s old, writes in m1, reads in m2, and removes every container in a trap. Output: `PROBE ok hash=<h>`.
- **Task 2, 6431a16.** `Command::MakeBucket` in `storage-cli` calls `S3Store::create_bucket`; a second run is no error; a directory store prints "make-bucket needs an s3:// store" and exits 2. New test `make_bucket_runs_twice_and_refuses_a_directory_store`. The probe now makes the bucket on VersityGW from m1, puts a directory, gets it in m2 and compares (`PROBE s3 ok`).
- **Task 3, ac73e32 and a follow-up wording commit.** `coverage.sh` keeps `cov-tests.json` in `$CARGO_TARGET_DIR/coverage/` (that is `/target/cov/coverage/` in the container). `coverage-delta.py` (with `--self-test`) predicts the workspace number after a removal. `41-COVERAGE-BASE.md` holds the numbers.

## Results

- `two-machine.sh probe`: `PROBE s3 ok`, `PROBE ok hash=...`; no `slicefs2m` container left afterwards.
- `cargo +1.100.0 test -p storage-cli`: all pass (new test included). `cargo clippy -p storage-cli --all-targets -D warnings -D clippy::allow_attributes_without_reason`: clean. `check-daemon.sh`: `DAEMON ok`.
- `python3 -I scripts/coverage-delta.py --self-test`: `DELTA self-test ok`.
- Coverage (clean run):
  - `COVERAGE tests workspace=95.41 ... storage-cli=74.05 storage-s3=92.11 ...`
  - `COVERAGE floor=95.00 result=ok`
  - 41-05: `DELTA workspace_now=95.41 workspace_after=95.46 removed_lines=1345`
  - 41-07: `DELTA workspace_now=95.41 workspace_after=95.44 removed_lines=2278`
  - 41-13: `DELTA workspace_now=95.41 workspace_after=95.32 removed_lines=5839`
  - No prediction is below 95.00, so no plan must add tests only for its deletion.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] `openssl ... | head -c` under `pipefail` failed the write step**
- **Found during:** Task 1 first probe run.
- **Fix:** read the openssl stream through a process substitution; added `-nosalt` so the file bytes (and the hash) are repeatable.
- **Files modified:** scripts/docker-linux-test/two-machine.sh
- **Commit:** f54f6ad

**2. [Rule 1 - Bug] The in-container EXIT trap changed the exit status**
- **Found during:** Task 1 second probe run (`umount -l` failed inside the trap under `set -e`, so a good run exited 1).
- **Fix:** trap now calls `guest_cleanup`, where every command ends in `|| true`.
- **Commit:** f54f6ad

### Plan interpretation notes

- The plan lists only `two-machine.sh`; the in-container steps (`guest-write`, `guest-read`, `guest-s3-put`, `guest-s3-get`) live in the same file and run from `/dk`.
- `make-bucket` test uses the in-process stub S3 server (as the other tests of `s3.rs`), not a Docker emulator; the Docker emulator is covered by the probe.
- The coverage JSON path is `$CARGO_TARGET_DIR/coverage/cov-tests.json` with `CARGO_TARGET_DIR` as `coverage.sh` sets it (`/target/cov`).
- The coverage run used its own target volume (`slicefs-target-41-03`) so that parallel plans do not rebuild each other's cache.

## Deferred Issues

Two timing tests failed once each in coverage runs while other Docker jobs ran on the host, and passed on the next run: `commit_timer::tests::timer_commits_changes_and_waits_for_the_gate` and `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait`. Neither is touched by this plan. A failed `cargo test --workspace` stops the coverage run before the report.

## Known Stubs

None.

## Threat Flags

None. The emulator keys are the fixed test keys; `--allow-http` is used only toward `http://s3v:7070` on the private Compose network; the trap removes every container of the project (T-41-05).

## Self-Check: PASSED

- two-machine.yml, two-machine.sh, coverage-delta.py, 41-COVERAGE-BASE.md exist.
- Commits f54f6ad, 6431a16, ac73e32 are on the branch.
