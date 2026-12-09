---
phase: 37-baseline-and-pre-registration
plan: 05
subsystem: testing
tags: [baseline, boost, docker, fuse, linux, ld-preload, vmhwm]
status: complete

requires:
  - phase: 37-03
    provides: "run-all.sh driver (the boost-linux cell), syncshim.c, the volumes slicefs-boost-data and slicefs-target-p37"
provides:
  - "scripts/docker-linux-test/boost.sh: the Linux port of the Boost mount run (copy, compare, remount, delete, GC mounted and offline, gc-freed check) with metrics.txt"
  - "scripts/docker-linux-test/boost-docker.sh: host launcher (fetch into a volume, run in a named FUSE container, daemon sync counter on request)"
  - "runs/boost-workload.txt: the baseline Boost workload (full run, skip_tree=0), pilot time, rule and input hash"
  - "runs/boost-pilot/: tracer (tar only) and full pilot records"
affects: [37-08, 37-09]

actuals:
  tokens: 6000
  tasks: 2
  commits: 2

plan_head_before: 893d33aeeb614cbf71645fc7d6b03fe78b43fc31
plan_head_after: 96959dc7cbd59e0f6f75ee35bef90136e80a5049

tech-stack:
  added: []
  patterns:
    - "the launcher repeats the RUN options of run.sh with a comment to change both together; run.sh, crash.sh and crash-host.sh stay unchanged, so the CRASH_CODE hash stays the same"
    - "the sync shim goes to the daemon only (LD_PRELOAD on the mount command), so the copy, compare and GC commands are not counted"
    - "one named container per run; a stop of the launcher runs docker kill by that name"
    - "every step has a time limit (timeout -s KILL) and an outer backstop"

key-files:
  created:
    - scripts/docker-linux-test/boost.sh
    - scripts/docker-linux-test/boost-docker.sh
    - .planning/phases/37-baseline-and-pre-registration/runs/boost-workload.txt
    - .planning/phases/37-baseline-and-pre-registration/runs/boost-pilot/tracer/
    - .planning/phases/37-baseline-and-pre-registration/runs/boost-pilot/full/
  modified: []

key-decisions:
  - "Baseline Boost workload is the full run (tar and tree, skip_tree=0): the full pilot took 242 s wall, far under the 1200 s limit of the rule"
  - "boost.sh times each step in milliseconds (the macOS script had whole seconds), so the rates of short steps are not rounded"
  - "logical_after_copy_bytes and cas_after_copy_bytes are read after the first unmount: on a mounted store the stats command shows only the committed files (Logical bytes 2 B after the copy)"
  - "A failed copy of the result files to BOOST_OUT makes the launcher exit with 3, so a missing result cannot pass as success"
  - "The tar-only pilot was not run, because the rule picks the full run"

requirements-completed: [BASE-01]

coverage:
  - id: D1
    description: "boost-docker.sh run mounts SliceFS inside a named Docker container and runs the full Boost round trip with 0 failures; the last line is RESULT boost-linux: 0 failure(s)"
    requirement: BASE-01
    verification:
      - kind: integration
        ref: "BOOST_OUT=<dir> BOOST_SYNC_SHIM=1 SLICEFS_TARGET_VOL=slicefs-target-p37 boost-docker.sh run 1_85_0 (failures_count=0 in runs/boost-pilot/full/metrics.txt)"
        status: pass
    human_judgment: false
  - id: D2
    description: "metrics.txt carries step times, rates, store bytes, store file counts, daemon peak RSS and failures; syncs.log is counted per op and role"
    requirement: BASE-01
    verification:
      - kind: integration
        ref: "grep '^daemon_hwm_bytes=[1-9]' runs/boost-pilot/full/metrics.txt; grep -c ' pack ' runs/boost-pilot/full/syncs.summary"
        status: pass
    human_judgment: false
  - id: D3
    description: "The baseline Boost workload is fixed by the written rule from a timed pilot, with the input hash"
    requirement: BASE-01
    verification:
      - kind: other
        ref: "grep -n -e '^skip_tree=[01]$' -e '^pilot_full_wall_s=[0-9]' -e '^boost_tar_sha256=' runs/boost-workload.txt"
        status: pass
    human_judgment: false
---

# Phase 37 Plan 05: The Linux Boost mount run in Docker Summary

**A Boost mount run for Linux in a named Docker FUSE container, with step times, store counts, daemon peak RSS and a daemon sync count; the timed pilot (242 s, 0 failures) fixes the baseline workload to the full run.**

## Performance

- **Duration:** about 15 min
- **Tasks:** 2 of 2
- **Files:** 2 scripts, 1 workload file, 2 pilot record sets

## Accomplishments

- `boost.sh` is the port of `scripts/macos-mount-test/boost-test.sh`. It keeps every check (cmp, diff, modes, daemon-exit, empty-after-rm, gc-freed). The macOS-only parts are replaced (`stat -c`, `/proc/loadavg`, GNU `ps`, `mountpoint -q`; no backend option; no `.fseventsd` rule; no `column`).
- `boost-docker.sh fetch` puts Boost into the volume `slicefs-boost-data` and prints the tar sha256. The volume already had the input (filled by the driver tracer in plan 37-03), so the fetch was a no-op that only hashed the tar.
- `boost-docker.sh run` runs one named container with the RUN options of `run.sh`, the data volume read only, a work volume and a result folder. It waits until the container is 45 s old before the first mount, and copies the result files to `BOOST_OUT`.
- With `BOOST_SYNC_SHIM=1` only the daemon gets `LD_PRELOAD`. `daemon_hwm_bytes` is the larger `VmHWM` of the two mount sessions.
- Pilot numbers (full run, 1_85_0, 786 MB tar and 900 MB tree with 77655 files): tar-to 20 s (39 MB/s), tar-from 4 s, tree-to 62 s (1250 files/s), tree-from 56 s, rm-all 15 s; store 365 MiB for 1508 MiB of data (4.13x); store files 20 (12 packs, 2 index, 2 segments); daemon peak RSS 179863552 bytes (about 172 MiB); after the GCs the store holds 2 logical bytes (gc-freed ok). Wall time of the whole run: 242 s.
- Sync counter of the full pilot (daemon only, 811 lines): fsync pack 96, fsync index 33, fsync segment 23, fdatasync segment 190, fsync other 94, rename 348, fallocate pack 27.
- Rule result: 242 s is at most 1200 s, so `runs/boost-workload.txt` has `skip_tree=0`.

## Task Commits

1. **Task 1 (tracer): the Linux port, the launcher and the tar-only tracer run** - `f69e9c1`
2. **Task 2: the sync counter, the peak RSS, the full pilot and the workload file** - `96959dc`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Result files were not copied and the launcher still exited 0**
- **Found during:** Task 1 (first tracer run)
- **Issue:** The copy of the result files to `/out` failed ("No such file or directory"). The cause is most likely a stale host-folder entry in the Docker file sharing, after the folder with the same name was removed and made again a few seconds before. The launcher exit status was still 0, because the copy loop ignored the failure.
- **Fix:** A failed copy now prints a line and sets the exit status to 3. The tracer was run again with a new result folder name and passed.
- **Files modified:** `scripts/docker-linux-test/boost-docker.sh`
- **Commit:** `f69e9c1`

**2. [Rule 1 - Bug] `logical_after_copy_bytes` was 2 on a mounted store**
- **Found during:** Task 1 (first tracer run)
- **Issue:** `stats` on a mounted store shows only the committed files (Logical bytes 2 B after a copy of 786 MB). The key would have been useless.
- **Fix:** boost.sh reads the two "after copy" values after the first unmount. The tracer was run again (logical 823613442 bytes).
- **Files modified:** `scripts/docker-linux-test/boost.sh`
- **Commit:** `f69e9c1`

**Total deviations:** 2 auto-fixed (2 bugs). **Impact:** none on the plan scope.

### Choices (reversible)

- Step times use milliseconds and `timeout -s KILL` inside the step, with the outer wait as a backstop, in place of the poll loop with a 1 s sleep of the macOS script.
- The tracer data in `runs/boost-pilot/tracer/` is the second tracer run (the first run passed its checks, but its result files were lost, see deviation 1).
- `pilot_full_wall_s` is the wall time of the whole launcher run (45 s wait, a cached build check, and the Boost steps). The Boost steps alone took about 190 s.

## Issues Encountered

- The host was loaded by two other containers that are not part of this work: load average about 31 before the pilot and about 33 after it (VM view). The pilot time is therefore an upper bound for a quiet host. The rule result does not change: 242 s is far under 1200 s.
- The baseline needs 16 Boost runs, so the full workload is about 65 min of Boost time in all (16 x about 4 min).

## Known Stubs

None.

## Threat Flags

None. The launcher adds no network path: the only fetch is the existing `fetch-boost.sh` (HTTPS, sha256 recorded). The container options are those of `run.sh`; the repo and the data are read only.

## Next Phase Readiness

The `boost-linux` cell of `run-all.sh` can use `boost-docker.sh run 1_85_0` with `BOOST_WORKLOAD_FILE=runs/boost-workload.txt`. The owner reads the rule and the pilot numbers at the freeze (plan 37-09).

## Self-Check: PASSED

- boost.sh, boost-docker.sh, boost-workload.txt, boost-pilot/tracer and boost-pilot/full exist.
- Commits `f69e9c1` and `96959dc` are on the branch.
- All acceptance criteria of both tasks pass; `run.sh`, `crash.sh`, `crash-host.sh` and the Dockerfile are unchanged since 30dca0f; no `/Users/` or `/home/` text in the committed logs or scripts.
