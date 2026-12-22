---
phase: 62-chunk-index-layout-measurement
plan: 03
subsystem: benchmarks
tags: [index-bench, docker, cgroup, memory-limit, oom, linux, measurement]

requires:
  - phase: 62-01
    provides: layouts mode with --work and --json, cgroup and major_faults keys in the JSON
  - phase: 62-02
    provides: shards mode (the Linux build and tests cover sharded.rs too)
provides:
  - "scripts/docker-linux-test/index-bench.sh: subcommands `test` and `run <free|CAP> OUT NAME -- layouts ...`"
  - "run.sh mode `index-bench` (by hand, not in CI)"
  - "OUT/NAME.json and OUT/NAME.outcome for one free or capped case; an OOM kill or a timeout is an outcome line"
affects: [62-04, 62-05, 62-06]

actuals:
  tokens: 2300
  tasks: 2
  commits: 1

plan_head_before: b808fbf5c797cab9741fb838b3e190a8f888529d
plan_head_after: 8a49b79b

tech-stack:
  added: []
  patterns: [one named run container with no --rm so OOMKilled can be read after the end, cleanup by exact name in an EXIT trap, inner timeout in the container, refuse to start while another index-bench container runs]

key-files:
  created:
    - scripts/docker-linux-test/index-bench.sh
  modified:
    - scripts/docker-linux-test/run.sh

key-decisions:
  - "The capped case (docker --memory and --memory-swap with the same value) is in the helper from Task 1, so Task 2 only checks it and has no commit of its own"
  - "The helper rejects --work and --json in the bench args (it sets both)"
  - "IDX-01 is not marked complete: this plan gives the Linux runner only; the runs at 10M and 100M (62-05) and the doc section (62-06) come later"

requirements-completed: []

duration: 20min
completed: 2026-12-18
status: complete
---

# Phase 62 Plan 03: Linux runner for the layouts mode (free and capped) Summary

**`run.sh index-bench run <free|CAP> OUT NAME -- layouts ...` builds the release bench in Docker and runs one case in its own container, free or under a cgroup v2 memory limit with no swap; an OOM kill is a recorded outcome (exit 137, oom_killed=true) and the helper leaves no container or volume.**

## Accomplishments

- `index-bench.sh test`: `cargo test -q --locked -p index-bench` in the build container. The bench tests pass on Linux (7 layouts tests, 2 smoke tests) with no change to the bench sources: the /proc and cgroup counters and `mincore` on Linux compile and run as they are. The macOS tests pass too.
- `index-bench.sh run`: arguments are checked before any docker command (CAP is `free` or digits with an optional `m` or `g`; NAME has only letters, digits, `.`, `_`, `-`; bench args start with `layouts`; a bad value gives usage and exit 2). It refuses to start (exit 2, names printed) when a container named `slicefs-index-bench-*` runs. Containers `slicefs-index-bench-$$-build` and `-run` and the volume `slicefs-index-bench-work-$$` are removed by exact name in an EXIT trap. The build container has no limit. The run container has `--memory CAP --memory-swap CAP` for a capped case, and `timeout $INDEX_BENCH_TIMEOUT` (default 5400) inside the container.
- Outcome line: `INDEX-BENCH name= cap= cap_bytes= exit= oom_killed= seconds= load_before= load_after=` in `OUT/NAME.outcome` and on stdout. Exit 0 only when the bench exit is 0, `OOMKilled` is false and the JSON exists. A failed build writes `step=build exit=1`.
- `run.sh`: mode `index-bench` (exec of the helper), header line and usage entry.

## Check runs (OrbStack, cgroup v2, host load about 40; checks of the helper, not measurements)

Args of the free and capped cases: `layouts --ids 200000 --in-ram 1024 --cache 65536 --lookups 2000 --passes 1 --layouts current,mapped,mapped-checked`.

```
INDEX-BENCH name=free-small cap=free cap_bytes=0 exit=0 oom_killed=false seconds=1 load_before=43.12,38.82,37.47 load_after=43.12,38.82,37.47
INDEX-BENCH name=capped-small cap=64m cap_bytes=67108864 exit=0 oom_killed=false seconds=1 load_before=41.28,39.15,37.67 load_after=40.54,39.03,37.63
INDEX-BENCH name=oom-check cap=32m cap_bytes=33554432 exit=137 oom_killed=true seconds=2 load_before=40.63,39.08,37.68 load_after=40.63,39.08,37.68
```

| Case | cgroup.memory_max | cgroup.memory_peak | after_passes anon / file |
|---|---|---|---|
| free-small | max | 16678912 | 1114112 / 11223040 |
| capped-small | 67108864 | 17793024 | 1150976 / 12460032 |

- The free JSON has non-null Linux counters (`major_faults` 0 and `read_bytes` 0 for the three layouts in this small case: the run files were in the page cache).
- The OOM case (`--ids 2000000 --in-ram 1000000 --layouts current`, 32 MiB) was killed by the kernel: exit 137, `oom_killed=true`; the helper exited 1. It is a check of the helper only, not a measurement.
- After every run: `docker ps -a --filter name=^slicefs-index-bench-` and `docker volume ls --filter name=^slicefs-index-bench-work-` print nothing. `slicefs-lab-versitygw` and `lpm-concx-*` were not touched.

## Deviations from Plan

**1. [Process] Task 2 has no commit of its own.** The `--memory` / `--memory-swap` flags, `cap_bytes` and the `OOMKilled` read are written in the helper in Task 1's commit, because they are part of one `run` code path. Task 2 ran only its checks (capped-small and oom-check), which passed.

**2. [Behavior] Bench args with `--work` or `--json` are refused (exit 2).** The helper adds both; a second value would hide the one that the helper needs.

No Linux build or test fix of the bench sources was needed. No product code changed: nothing under `crates/` or `vendor/` (guard prints present).

## Issues Encountered

None. No auth gates. No timeouts. `cargo` was not on PATH in the executor shell; `~/.cargo/bin` was added to PATH for the macOS tests.

## Known Stubs

None.

## Threat Flags

None. T-62-07 to T-62-09 are mitigated as planned: removal only by exact names with the pid, no pattern removal; refusal to start while another index-bench container runs, no swap in capped cases, inner timeout, OOM recorded; NAME and CAP are checked by pattern and all docker arguments are array elements.

## Self-Check: PASSED

`scripts/docker-linux-test/index-bench.sh` found; commit 8a49b79b found.
