---
phase: 41-mount-slicefs-on-the-new-store
plan: 26
subsystem: test-harness
tags: [docker-compose, two-machine, s3, versitygw, rustfs, boost, kill-remount, follow, INT-05, INT-07]
requires: [41-25, 41-03, 41-24, 41-35]
provides:
  - "scripts/docker-linux-test/two-machine.sh versitygw|rustfs (TREE=boost|small); the probe mode is gone"
  - ".github/workflows/storage-s3.yml job two-machine (matrix versitygw, rustfs; push to main and by hand)"
  - "41-TWO-MACHINE.md: the final lines of both Boost runs"
affects: [41-27]
key-files:
  created:
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-TWO-MACHINE.md
  modified:
    - scripts/docker-linux-test/two-machine.sh
    - scripts/docker-linux-test/two-machine.yml
    - .github/workflows/storage-s3.yml
status: complete
actuals:
  tokens: 8000    # chars/4 over git diff plan_head_before..plan_head_after of scripts and .github (about 31,900 chars)
  tasks: 3
  commits: 4      # measured: git rev-list --count plan_head_before..plan_head_after (this SUMMARY commit follows)
plan_head_before: 6da3d15349a2626d14d8996212b24e10db25c282
plan_head_after: fcc6cb49de762006200daf362753203bcf366b38
---

# Phase 41 Plan 26: Two-machine Docker test on VersityGW and RustFS

Criterion 3 of Phase 41 holds on both emulators with the Boost 1.85.0 tree (77,655 files): machine 1 copies the tree through a mount of its branch on `s3://`, machine 2 mounts that branch read-only and reads the same tree hash, and a write on machine 2 fails. The Docker kill test of INT-05 (#313) and the follow step hold too. No Rust code changed. Branch `feature/41-26`. The PR is not merged here.

## What was built

1. **Task 1 (tracer), bd46e87.** `two-machine.sh versitygw|rustfs` replaces the `probe` mode. m1 makes the bucket (`slicefs-store make-bucket`) and the store `s3://slicefs-two/<run>` on the emulator, copies the tree through a mount of its branch (`m1`), compares the tree hash with the source and unmounts. m2 mounts `--read-only --branch m1`, compares the hash and checks the read-only write error. The script writes the last line to `target/two-machine/<server>-<tree>.result`. The compose file has the Boost data volume at `/boost`, read only.
2. **Task 2, e4a0df7.** Kill step: m1 mounts again (`--commit-interval 0`), writes 20 files with fsync, writes `follow/old.bin`, runs `root commit`, starts a throttled large write (1 MiB at a time), tells the host, and the host runs `docker kill` and `docker compose start m1`. After 45 s, m1 mounts the branch with no `--force-takeover` and the script times it. The 20 files, `old.bin` and the whole tree read back. Follow step: m2 mounts `--read-only --branch m1 --follow-interval 2` and keeps `old.bin` open; m1 rewrites it, adds `new.txt`, commits; m2 times the new file and checks that a new open reads the new bytes and the kept descriptor reads the old bytes at a block it never read. Pack count (`slicefs --json stats`, field `packs`) before the copy and at the end. The peak memory (VmHWM) of each daemon is read in the unmount wait loop; a value of 512 MiB or more fails the run.
3. **Task 3, cb32613 and fcc6cb4.** The job `two-machine` (matrix, `timeout-minutes: 60`) restores a build cache, makes two named Docker volumes on cached folders, fetches Boost and checks the SHA-256 of the tar, runs the script with `TREE=boost`, and keeps the result line as an artifact. `41-TWO-MACHINE.md` holds the date, the commit, the Docker CPU and memory, and the two result files (copied by command).

## Results

| Run | Final line |
|---|---|
| VersityGW, Boost | `remount_s=0.71 follow_s=1.5 packs_before=2 packs_after=29 m1_peak_rss_mib=149 m2_peak_rss_mib=54` |
| RustFS, Boost | `remount_s=1.28 follow_s=1.6 packs_before=2 packs_after=28 m1_peak_rss_mib=146 m2_peak_rss_mib=55` |
| VersityGW, small (50 MiB, debug build) | `remount_s=0.92 follow_s=0.6 packs_before=2 packs_after=9 m1_peak_rss_mib=88 m2_peak_rss_mib=40`; the whole run took 2:45 with `timeout 590` |
| RustFS, small | `remount_s=0.71 follow_s=0.9 packs_before=2 packs_after=9 m1_peak_rss_mib=88 m2_peak_rss_mib=39` |

- Both Boost runs give the tree hash `518ecdfb...c293d` on m1 (source), on the m1 mount, on m2, and after the kill and remount.
- Copy time of the Boost tree: 171 s (VersityGW) and 193 s (RustFS). Wall time of a whole run: about 12 min on VersityGW with a cold release build, about 14.5 min on RustFS with a warm build. The CI limit is 60 min.
- Every remount after the kill took the branch at once (`at_once=yes`, the mount log has "taking it at once") in a container with no machine id (`machine_id=no`).
- Peak daemon RSS: 149 MiB (m1) and 55 MiB (m2) at most, with the Boost copy on S3 (limit 512 MiB). The 41-25 margin concern (8 writers with 16 MiB chunks) does not apply to this path.
- Pack count (research pitfall 4): 2 packs after the seed, 29 (VersityGW) and 28 (RustFS) after the copy, the kill step and the follow step. The mount ran with `--gc-interval 0` (no merge of small packs); this is a measurement only.
- Gates (no Rust change on this branch):
  - Host `cargo +1.100.0 test --workspace --no-fail-fast`: 2249 passed, 0 failed, 29 ignored.
  - Docker `run.sh all`: 2363 passed, 0 failed, 29 ignored; the FUSE smoke scripts exit 0.
  - Docker `run.sh verify`: `ok kill-remount 60 ms`, `ok follow`, `RESULT verify-phases: PASS`, `RESULT panic-replay: PASS`; daemon VmHWM 104 MiB (cap 512 MiB).
  - Coverage `COVERAGE_FLOOR=95.00 run.sh coverage`: workspace 95.18 (merged 95.19), `floor=95.00 result=ok`.
  - `scripts/safety/clippy.sh` and `scripts/safety/clippy.sh --features s3`: `result=ok`, `UNSAFE files=35 tokens=137 result=ok`.
  - `fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`. `check-daemon.sh`: `DAEMON ok`.
  - The emulator lane for this plan is the two-machine run itself, on both emulators.

## Deviations from Plan

**1. Build profile.** The plan says "build once". The small tree builds in debug, the Boost tree in release (as `boost-docker.sh` does), in the target volume of the run. A release build is faster to copy 900 MB; the debug build keeps a quick run by hand short.
**2. Bucket name.** The plan text used the bucket `sf`. S3 servers refuse names shorter than 3 characters (`InvalidBucketName`). The bucket is `slicefs-two`.
**3. Plan fact that is stale: the machine id.** The plan fact says the test image has a machine id. Plan 41-35 (and its Dockerfile rule) keeps the image with none, on purpose. The kill-remount step prints `machine_id=no` and `at_once=yes`: row 1 of the liveness rule works with no machine id. I did not add one.
**4. Kill-write and commit interval.** The m1 mounts of the kill and follow steps use `--commit-interval 0`, so that no timer commit falls between the writes and the `root commit`. The mount of the Boost copy keeps the default interval (the pack count depends on it). The large write is a bounded loop of 1 MiB writes, so the kill always falls in the middle of a write and the journal to replay stays small.
**5. Peak memory is a gate.** The script fails the run at 512 MiB or more for m1 or m2 (the plan only asked to record it).
**6. Boost SHA-256 pin (T-41-SC).** `boost-docker.sh fetch` only prints the hash. The job compares it with a pin: `fda716c9...ff67ff71` is the SHA-256 of `boost_1_85_0.tar`. I checked it: the release archive `boost_1_85_0.tar.bz2` from archives.boost.io has the published SHA-256 `7009fe1f...f8617`, and its decompressed tar has the pinned hash (same as the local data volume).
**7. CI build volumes.** `external: true` volumes in Compose take a name, not a host path. The job makes two named volumes bound to folders under `/home/runner/ci-cache` (the folder the cache keeps), and sets `SLICEFS_TARGET_VOL` and `SLICEFS_CARGO_VOL` to their names.
**8. Branch and commit rules.** The branch is `feature/41-26` (the order), not `feature/41-26-two-machine`. The `agent-*` name check of the commit protocol was skipped (as in 41-21 to 41-25). The commit trailer is `Claude Opus 5.5` (owner rule). The PR is not merged (the order overrides the plan).
**9. Docs through the plain-writing skill.** I called `af:plain` with the exact prose of `41-TWO-MACHINE.md`. The skill returned its rule text and no rewrite, so I wrote the prose to ASD-STE100 myself. The result lines are not prose: they come from the result files by command.
**10. Docker volumes of the run.** The runs used the private target volume `slicefs-target-41-26` (removed at the end), not the shared `slicefs-target`.

## Known Stubs

None.

## Not done

- **The CI job `two-machine` did not run on a GitHub runner.** It runs only on a push to main and by `workflow_dispatch`, so `gh pr checks` for this PR does not cover it. I did not dispatch it. The cold release build on a 4-CPU runner is the open time risk against the 60 minute limit (here: about 12 min on 32 CPUs). FUSE in Docker on a GitHub runner is the same setup as `crash.yml`.
- The 45 s age wait before a mount is for OrbStack. It also runs on CI (about 90 s in all); I did not make it switchable.
- No run with a non-default `--gc-interval`; the pack count is measured only.
- No fault run of the script itself beyond one early failure (an invalid bucket name), which printed its `TWO FAILED` line and wrote the result file.

## Threat Flags

None. T-41-49: m2 mounts read-only and the script checks that a write fails (`Read-only file system`). T-41-50: the fixed test keys of the compose file only. T-41-SC: emulator images by digest; the Boost tar by the pinned SHA-256.

## Self-Check: PASSED

- `scripts/docker-linux-test/two-machine.sh`, `scripts/docker-linux-test/two-machine.yml`, `.github/workflows/storage-s3.yml`, `41-TWO-MACHINE.md` exist.
- `grep -c 'read-only --branch m1'` and `grep -c 'docker kill'` of `two-machine.sh` are 1 or more; `grep -c 'two-machine' .github/workflows/storage-s3.yml` is 1 or more; `grep -c 'tree=boost' 41-TWO-MACHINE.md` is 2.
- The verify command of Task 3 prints OK (both `.result` files have the `TWO ok ... tree=boost` line).
- Commits bd46e87, e4a0df7, cb32613 and fcc6cb4 are in `git log`. No `slicefs2m` container is left.
