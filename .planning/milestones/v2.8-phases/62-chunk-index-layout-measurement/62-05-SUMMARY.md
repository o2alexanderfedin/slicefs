---
phase: 62-chunk-index-layout-measurement
plan: 05
subsystem: benchmarks
tags: [index-bench, chunk-index, layouts, shards, store-model, memory-pressure, linux, docker, measurement]

requires:
  - phase: 62-01
    provides: layouts mode, table.py
  - phase: 62-02
    provides: shards mode
  - phase: 62-03
    provides: run.sh index-bench run (free and capped cases, outcome lines)
  - phase: 62-04
    provides: store model, layouts.sh emulator
provides:
  - "layouts.sh linux OUT and layouts.sh all OUT: free, capped and shards cases per size and round, cap rule, resume, run.log, HOST.txt"
  - "index-bench layouts --shards none (no shard stage)"
  - "table.py: Outcomes, Method facts, pressure columns, memory condition in IDX-02"
  - "committed result runs at 10M and 100M: 12 Linux cases, 2 emulator runs, tables.md"
affects: [62-06, 57]

actuals:
  tokens: 6100
  tasks: 3
  commits: 3

plan_head_before: ca308fd108c5fedfa9c03f2d1e83457d1c1e50c7
plan_head_after: fba8188a67e46ef06164fa47a7558a5b0ff0088d

tech-stack:
  added: []
  patterns: [one case = one container with its own work volume, cap computed once per size from the free case of round 1, failed case = outcome without JSON = the script stops until the owner removes the outcome, host commit and host load logged at each case start]

key-files:
  created:
    - .planning/phases/62-chunk-index-layout-measurement/runs/tables.md
    - .planning/phases/62-chunk-index-layout-measurement/runs/HOST.txt
    - .planning/phases/62-chunk-index-layout-measurement/runs/run.log
  modified:
    - benchmarks/index-bench/layouts.sh
    - benchmarks/index-bench/table.py
    - benchmarks/index-bench/src/layouts.rs
    - benchmarks/index-bench/tests/layouts.rs

key-decisions:
  - "The capped cases run with --shards none: a 13 MiB cap (cap rule at 1M) killed the shard stage of S = 1; the cap rule itself is unchanged"
  - "A case with an outcome and no JSON is a recorded failure: the script stops there (it does not skip it) until the owner removes the .outcome file"
  - "IDX-01, IDX-02 and IDX-03 are not marked complete: plan 62-06 (the doc section) declares them too"

requirements-completed: []

duration: 92 min
completed: 2026-12-18
status: complete
---

# Phase 62 Plan 05: The 10M and 100M result runs Summary

**`layouts.sh all OUT` runs every case of the phase through Docker (free, capped by cgroup, shards), then the emulator confirmation at 10M, and writes tables.md. All 12 Linux cases (10M and 100M, 2 rounds) and both emulator runs ended with exit 0; no timeout, no OOM kill, no smaller size.**

## Accomplishments

- `layouts.sh linux OUT`: for each size and round, `<ids>-free-r<k>` (layouts current, mapped, mapped-checked on the S = 1 index, IDX-02 for S = 1, IDX-03 with the dir backend), `<ids>-capped-r<k>` (same layouts, cgroup cap, no shard stage) and `<ids>-shards-r<k>` (S = 16, 64, 256 at 10M; S = 64 at 100M; dir backend). One case at a time through `run.sh index-bench run`. `layouts.sh all` adds `emulator` and `table`.
- The cap of a size is computed once from the free case of round 1: ceil((anon after the passes + exe_bytes + side_bytes / 2) / MiB), written to `<ids>.cap`, used by round 2. The script stops if one of the three numbers is missing.
- run.log has, for each case, the UTC time, the host commit, the count of changed tracked files, the macOS host load and the other running containers (none at any case start), then the outcome line.
- `table.py` writes IDX-01 (new columns: resident side / side bytes, storage read B and major faults per lookup, hit and miss apart), IDX-02 (now with the memory condition in the row key), IDX-03 (dir and s3 rows side by side), Outcomes and Method facts.
- Result files in `runs/`: 12 case JSON files with `.outcome` and `.log`, `10000000.cap`, `100000000.cap`, 2 emulator JSON files, HOST.txt, run.log, tables.md. 16 JSON files are tracked (1 + 1 feasibility, 12 cases, 2 emulator).

## Tracer run (1M ids, round 1; scratch folder, not committed)

| Case | Outcome line |
|---|---|
| 1000000-free-r1 | `cap=free exit=0 oom_killed=false seconds=16` |
| 1000000-capped-r1 | `cap=13m cap_bytes=13631488 exit=0 oom_killed=false seconds=38` |
| 1000000-shards-r1 | `cap=free exit=0 oom_killed=false seconds=29` |

Cap: anon 10919936 + exe_bytes 1504112 + side_bytes 1781760 / 2 = 13 MiB. Resident side bytes of the mapped layout, as a share of `build.side_bytes`: 1 free, 0.832 capped. Storage read bytes per lookup of the mapped layout (hit): 0 free, 7117 capped (1.74 major faults per lookup).

## Result runs

Machine: macOS host 32 cores, 192 GiB; Docker VM (OrbStack, cgroup v2) 32 CPUs, 15.68 GiB, shared with other containers; the host was busy (load 20.6 to 55.7 at case starts and ends; VM load 0.6 to 2.1). MemAvailable of the VM at the start of each case: 14.8 to 14.9 GiB.

Wall time of each case (s) and caps:

| Size | free r1 / r2 | capped r1 / r2 | cap | shards r1 / r2 |
|---|---|---|---|---|
| 10M | 53 / 56 | 102 / 104 | 35 MiB (anon 25493504) | 142 / 184 |
| 100M | 506 / 490 | 512 / 669 | 114 MiB (anon 28368896) | 379 / 376 |

Emulator at 10M (host, shards 1 and 64, versitygw container): dir and s3 counts are equal (publish, batch GETs and bytes; the python check printed `ok`). The time of s3 differs a lot from dir: a 100000-id hit batch at S = 1 took 222.6 s locally on s3 (79348 GETs) against 6.4 s on dir.

Pressure evidence (the mapped layout, resident side bytes after the passes as a share of `build.side_bytes`; storage read bytes and major faults per lookup, hit; median [min-max] of both rounds):

| Size | Condition | resident side share | storage read B/hit | major faults/hit |
|---|---|---|---|---|
| 10M | free | 1 | 0 | 0 |
| 10M | 35 MiB | 0.159 [0.158-0.160] | 13268 [11347-17278] | 3.24 [2.77-4.22] |
| 100M | free | 0.986 | 0 [0-4794] | 0 [0-1.17] |
| 100M | 114 MiB | 0.447 [0.443-0.450] | 11644 [11435-12548] | 2.84 [2.79-3.06] |

The cap reached the filter and fence pages in all four capped cases (share below 1), so the `capped2` case of the plan was not needed. The `current` layout under the cap reads 7882 B (10M) and 20451 B (100M) per hit lookup from storage, against 0 free (100M free also has a round with 2536 B). In a free case at 100M some reads from storage happen in one round (the VM page cache is shared with other containers); the table shows the range.

"differs" marks: none in a number of the tables. The only difference is in Method facts: the host commit at case start is fa7ec613 for the 10M cases and the emulator, and ee23bd50 for the 100M cases (the commit of the 10M result files in between). `git diff fa7ec613 HEAD -- benchmarks/index-bench/src crates vendor Cargo.lock` is empty, so the bench code of all cases is the same. The `commit` key of the Linux JSON files is `unknown` (the container has no repository); run.log has the host commit for each case.

## Deviations from Plan

**1. [Rule 3 - Blocking] Capped cases run with `--shards none`, a new value of `--shards` in the layouts mode.**
- **Found during:** Task 1, tracer run.
- **Issue:** the plan says `--shards 1` for the capped case. The bench always runs the shard stage after the layouts (a second lookup pass and a full merge of shard 0). At 1M the cap of 13 MiB (the rule of the plan: it is computed from the memory after the layout passes) killed the process in that stage: exit 137, `oom_killed=true`, after the `ram layout=` lines of all three layouts and before the JSON. A cap sized for the layouts cannot cover the shard stage, and the stage is not part of what a capped case measures.
- **Fix:** `--shards none` skips the shard stage (JSON `shards` and `store` are empty lists). The cap rule is not changed and no cap was raised. The failed tracer outcome line was `INDEX-BENCH name=1000000-capped-r1 cap=13m cap_bytes=13631488 exit=137 oom_killed=true seconds=42`. A consequence: IDX-02 rows come only from free and shards cases, so capped cases never mix into them (the memory condition is also in the IDX-02 row key now).
- **Files modified:** benchmarks/index-bench/src/layouts.rs, benchmarks/index-bench/tests/layouts.rs (test `shards_none_runs_the_layouts_and_no_shard_stage`), benchmarks/index-bench/layouts.sh. 11 layouts tests pass; clippy with `-D warnings -D clippy::allow_attributes_without_reason` passes.
- **Commit:** fa7ec613

**2. [Process] A case that has an outcome and no JSON stops the script; it is not skipped.** The plan says a resumed run skips the cases that have a JSON or an outcome. Skipping a failed case would let the next case run after a failure. No failed result case occurred, so this was not used.

**3. [Process] Each case has a `.log` file** (bench console output, small); they are committed with the runs. Task 3 changed `table.py` (text of the load in Method facts) and appended a note to HOST.txt about the knobs of the 100M jobs.

**4. [Process] Plan-level bench change was needed in `src/` and `tests/`,** which are not in `files_modified`; no file under crates/ or vendor/ changed (guard prints present).

**Total deviations:** 1 auto-fixed (Rule 3), 3 process notes. **Impact:** none on the numbers; the capped case measures IDX-01 only, as the must-have says.

## Issues Encountered

None in the result runs. The Docker VM is shared; no other index-bench container was running at any case start, and no container or volume of ours was left (`docker ps -a` shows none with index-bench in the name). `slicefs-lab-versitygw`, `lpm-concx-*` and `lpm-ci-runner*` were not touched.

## Known Stubs

None.

## Threat Flags

None. T-62-13 to T-62-15 are mitigated as planned: inner timeout (5400 s) per case, bounded waits, one case at a time; raw JSON, outcomes, HOST.txt, run.log and the table script are committed; only `run.sh index-bench` and `layouts.sh emulator` made containers, removed by their own names.

## Self-Check: PASSED

Files found: the 12 case JSON and outcome files, `10000000.cap`, `100000000.cap`, `emu-10000000-dir.json`, `emu-10000000-s3.json`, HOST.txt, run.log, tables.md (with IDX-01, IDX-02, IDX-03, Outcomes and Method facts, and rows for 10000000 and 100000000). Commits found: fa7ec613, ee23bd50, fba8188a. Acceptance greps: `run.sh index-bench` 2, `after_passes` 2, `Outcomes` 2 in the sources; the product guard prints present; the runs folder has 16 tracked JSON files.
