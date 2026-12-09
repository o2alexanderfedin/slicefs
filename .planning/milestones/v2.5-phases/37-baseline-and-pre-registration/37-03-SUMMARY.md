---
phase: 37-baseline-and-pre-registration
plan: 03
subsystem: testing
tags: [baseline, driver, bash, docker, ld-preload, getrusage, host-state, cold-cache]

requires:
  - phase: 37-01
    provides: "tolerance.py (fixed columns, metric grammar, host-ok, MAX_RERUNS) and runs/c0.txt"
provides:
  - "scripts/baseline/run-all.sh: one serial, resumable driver for the 11 cells of the baseline, with host state, hashes and sanitized logs for every run"
  - "scripts/baseline/maxrss.py, hoststate.sh, dropcaches.sh, syncshim.c: wall, CPU and peak RAM wrapper; host and VM load probe; VM-wide cache drop; sync-type call counter with a path role"
  - "scripts/baseline/parsejob.py: metric parsers and the CSV row writer (not in the plan file list)"
  - "runs/tracer: chunk-macos and index1m-linux records (tracer data, not baseline data)"
affects: [37-05, 37-08, 37-09]

actuals:
  tokens: 16000
  tasks: 2
  commits: 2

plan_head_before: 44f403f7b12212576f5097a14d802b1a1fea9cca
plan_head_after: a569c37703085667b33dc42b67edb8e3e922a524

tech-stack:
  added: []
  patterns:
    - "one driver, one cell at a time; a run is resumable by (cell, cache, seq) and the last attempt"
    - "host state before and after each run, judged by tolerance.py host-ok on the raw values"
    - "the pinned build: clean detached worktree, product-code hash checked against C0, binary copied and hashed"
    - "LD_PRELOAD only on the bench command, never on the wrapper or the compiler"
    - "named containers only (slicefs-baseline-*); a stop is by name or by the PID that the driver started"

key-files:
  created:
    - scripts/baseline/run-all.sh
    - scripts/baseline/maxrss.py
    - scripts/baseline/hoststate.sh
    - scripts/baseline/dropcaches.sh
    - scripts/baseline/syncshim.c
    - scripts/baseline/parsejob.py
    - .planning/phases/37-baseline-and-pre-registration/runs/tracer/chunk-macos.csv
    - .planning/phases/37-baseline-and-pre-registration/runs/tracer/index1m-linux.csv
    - .planning/phases/37-baseline-and-pre-registration/runs/tracer/machine.txt
    - .planning/phases/37-baseline-and-pre-registration/runs/tracer/driver.log
  modified: []

key-decisions:
  - "The cache label of an index-bench step (warm or cold) is not part of the metric name; the cache class is the CSV column"
  - "The CSV header grows when a later run has a new metric name; older rows get empty cells"
  - "The warm-up open and the last check open of index-bench run (marked 'not in the summary') do not enter the median of the opens"
  - "Sync metrics always have the same 13 names, with 0 for a call that did not happen"
  - "The Boost volume for chunk-linux is filled from BOOST_DIR by a named container when it has no input"

requirements-completed: [BASE-01]

coverage:
  - id: D1
    description: "One cell (chunk-macos) runs through every layer: pinned worktree and binary, host state, wrapper, CSV row, tolerance.py spread"
    requirement: "BASE-01"
    verification:
      - kind: integration
        ref: "awk -F, 'NR>1{print $3}' runs/tracer/chunk-macos.csv | sort | uniq -c  (1 warmup, 2 warm, 1 cold); tolerance.py spread prints metric=tar_new_units_count"
        status: pass
    human_judgment: false
  - id: D2
    description: "The driver lists 11 cells in --dry-run and has a job for each"
    requirement: "BASE-01"
    verification:
      - kind: integration
        ref: "run-all.sh --dry-run | grep -c '^cell '  (11)"
        status: pass
    human_judgment: false
  - id: D3
    description: "A Linux index cell ran warm and cold with sync counts, and the cache drop reached the store"
    requirement: "BASE-01"
    verification:
      - kind: integration
        ref: "runs/tracer/index1m-linux.csv: cold syncs_count 55, open_major_faults_count 6 and open_read_bytes 82272256 (warm: 0 and 0)"
        status: pass
    human_judgment: false
  - id: D4
    description: "The jobs of tests-macos, tests-linux, coverage-linux, crash-linux and boost-linux were not run; boost-linux needs boost-docker.sh of plan 37-05"
    verification: []
    human_judgment: true
    rationale: "The commands are built and printed by --dry-run, but they ran for the first time only in the pilot of plan 37-08 or its own plan"

duration: 25min
completed: 2026-12-03
status: complete
---

# Phase 37 Plan 03: Baseline run machinery Summary

**`scripts/baseline/run-all.sh` runs the 11 baseline cells one at a time and can restart without loss. It writes one CSV row per run (host state, source rev, product-code hash, binary sha256, peak RAM, CPU, sync counts) that `tolerance.py` reads. `chunk-macos`, `index1m-linux` and (as a check) `chunk-linux` ran end to end.**

## Performance

- **Duration:** 25 min
- **Tasks:** 2 (1 tracer, 1 auto)
- **Files created:** 6 scripts and the tracer record (no product code changed)
- **Run times seen (loaded host, load 24 to 28):** chunk-bench 7 s on macOS, 3 s warm and 6.5 s cold on Linux; index-bench 1M objects on Linux 18 s warm and 33 s cold (including the 12 recovery steps of `run`)

## Accomplishments

- Task 1 (tracer): Boost 1.85 on the host, a detached worktree `SRC` at the C0 product code, the release binaries copied and hashed, `hoststate.sh`, `maxrss.py`, the CSV row writer, sanitized `.log.gz` files, and `tolerance.py spread` on the result. The tracer record holds 1 warm-up, 2 warm and 1 fresh-dir run of `chunk-macos`.
- Task 2: the Linux build step (named container, own target volume), the Boost volume fill, `dropcaches.sh`, `syncshim.c`, the job table of all 11 cells, per-cell time limits, `--dry-run` and `--pilot`. The smoke of `index1m-linux` ran warm-up, 1 warm and 1 cold.
- Smoke check of research assumption A2: the drop of one container reaches the pages that the next container reads. The cold open of `index1m-linux` has `open_major_faults_count` 6 and `open_read_bytes` 82 272 256; the warm open has 0 and 0. `blocks_in_count` of the cold `chunk-linux` run is 3.37 million against 0 warm.
- The shim saw the store: warm-up `syncs_count` 39 (pack 18, index 9, other 12), 28 renames, 13 fallocates, 6 truncates. The cold row has `syncs_count` 55: the 16 extra are `sync` calls of index-bench before each cache drop (role other; one cold run was seen, so a fixed count is not shown yet).
- `rustix` is in `Cargo.lock`, but the shim counted `fsync`, `rename`, `fallocate64` and `ftruncate64` of the store, so the store path goes through libc. A raw syscall in another crate is not seen; no such use was looked for.

## Task Commits

1. **Task 1: driver core, wrapper, host state, chunk-macos tracer (tracer)** - `3bf0107` (feat)
2. **Task 2: Linux layers, cache drop, sync counter, 11-cell job table, index1m-linux smoke** - `a569c37` (feat)

**Plan metadata:** the commit that holds this SUMMARY (docs: complete plan)

## Decisions Made

Reversible choices, decided here:

- **Cache label in metric names:** index-bench prints `cache=warm` or `cache=cold` in `open` and `lookup`. The label is left out of the name (`open_wall_s`, not `open_cold_wall_s`). The CSV column `cache` carries the class. Reason: the header comes from the first run, which is a warm run; with the label, every cold metric of a Linux cell would have a name that the header lacks. The macOS "cold" run (fresh directory) also prints `cache=warm`, so the label would be wrong there.
- **Header growth:** `parsejob.py row` writes the whole CSV again with a longer header when a run has a new name (older rows get empty cells). `tolerance.py` accepts empty cells. The `.extra` file now holds only keys with a value that is not a number.
- **Opens in the median:** the blocks that index-bench marks "not in the summary" (warm-up open, last check open) are left out, like in the tables of the tool. The R measured opens and the R recovery runs of each scope and mode give the median.
- **Count keys of index-bench:** `packs`, `index_runs*`, `*_faults` and `packs_punched|compacted|deleted` get the suffix `_count` and are judged as counts. A key that ends in `_per_object`, or a plain `objects`, `hits`, `misses` gets `_info`.
- **Fixed sync names:** `syncs_count`, ten `syncs_<role>_count`, `renames_count`, `fallocates_count`, `truncates_count` are always printed. `tolerance.py` stops with exit 2 when a judged name is missing in one row of a class, and a role with no call in one run would do that.
- **Shim use:** the shim is built in the container before the wrapper starts. Only the bench gets `LD_PRELOAD` (`python3 maxrss.py env LD_PRELOAD=... index-bench ...`), so the wrapper and gcc are not in the counts.
- **Boost volume:** `chunk-linux` needs `boost_1_85_0.tar` and `x/boost_1_85_0` in the volume `slicefs-boost-data`. The driver checks the volume and copies from `BOOST_DIR` in a container named `slicefs-baseline-boostvol` when it is empty. The layout is the layout that `fetch-boost.sh` makes, so the fetch of plan 37-05 finds it and does nothing.
- **Tests build step:** `tests-linux` and `tests-macos` get an untimed `cargo test --workspace --locked --no-run` before the runs, like the plan says for macOS. The vendored `fuser` test copy is built again in each run, because `run.sh test` copies it to `/tmp/fuser`. That time stays in `wall_s`.
- **Extra metrics:** `chunk_refs_count` (chunk-bench, deterministic) and `deps_entries_info` (tests-macos, Pitfall 7).
- **Time limits:** per cell as in the plan; a time-out kills the container by name and writes rc 124.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] A parser and row-writer file that is not in the plan list**
- **Found during:** Task 1
- **Issue:** The plan has five scripts. The CSV row, the index-bench blocks, the median and the sync summary are too long and too error-prone for awk in bash 3.2.
- **Fix:** Added `scripts/baseline/parsejob.py` (Python 3.9, standard library; it imports the grammar and the fixed columns from `tolerance.py`, so there is one source).
- **Files modified:** scripts/baseline/parsejob.py
- **Committed in:** 3bf0107, a569c37

**2. [Rule 1 - Bug] The cache label and the frozen header (plan step 4 and Task 2 step 4)**
- **Found during:** Task 2 design (before the first Linux run)
- **Issue:** As the plan words it, the cache value joins the prefix and a later key that is not in the header goes to `.extra`. Then no cold metric of a Linux index cell would reach the CSV, and `tolerance.py` could not judge the cold class.
- **Fix:** The label is not in the name, and the header grows (see Decisions).
- **Files modified:** scripts/baseline/parsejob.py
- **Committed in:** a569c37

**3. [Rule 2 - Missing critical] Fixed sync metric names**
- **Issue:** see Decisions. Without it, one run with a role at 0 can make `spread` exit 2.
- **Files modified:** scripts/baseline/parsejob.py
- **Committed in:** a569c37

**4. [Rule 3 - Blocking] Boost volume fill**
- **Issue:** The plan gives the volume to `chunk-linux` but nothing fills it before plan 37-05. 
- **Fix:** `ensure_boost_volume` (see Decisions). Checked once with a `chunk-linux` pilot (3 runs) into a scratch dir; that record is not committed.
- **Files modified:** scripts/baseline/run-all.sh
- **Committed in:** a569c37

**5. [Rule 3 - Process] Plan head ledger**
- The ledger `gsd-plan-head-before-37-03` was written before the first commit; `git rev-list --count` gives 2.

---

**Total deviations:** 5 (1 Rule 1, 1 Rule 2, 2 Rule 3, 1 process). **Impact:** none on scope. The CSV is richer than the plan text and `tolerance.py` reads it.

## Issues Encountered

- The host is loaded all the time: load 24 to 28, the Docker VM load 6 to 18, and 1 to 2 containers of other work. Every tracer and smoke row has status `loaded` and was kept through `--accept-loaded`. Without that flag, each run would repeat 2 times and then stay `loaded`. The baseline needs a quiet window, or the owner decision on the load limits (Open Question 1 of the research).
- `chunk-bench` prints CPU seconds with 1 decimal, so `tar_cpu_s` has a step of 0.1 s (0.7 to 0.9 in the tracer). Its spread is coarse. `cpu_s` of the wrapper (0.001 s) is the better CPU number of that job.
- The first Linux build on the new volume `slicefs-target-p37` was fast. The log has compiler warnings from the product; they are kept in the sanitized build log.
- The pilot and tracer rows used the pinned SRC at `44f403f`; `driver_tree_dirty=yes` in the tracer `machine.txt` only says that the scripts were not committed at that moment.

## Known Stubs

None.

## Not Run

- `tests-macos`, `tests-linux`, `coverage-linux`, `crash-linux`: the commands exist and print in `--dry-run`, but no run was made. The first runs are in the pilot of plan 37-08. The plan did not ask for a smoke of these cells.
- `boost-linux`: needs `scripts/docker-linux-test/boost-docker.sh` of plan 37-05. The driver calls `boost-docker.sh run 1_85_0` with the env of the plan and reads `metrics.txt` and `syncs.log` from `BOOST_OUT`; it was not tried.
- Left in place for the next plans (outside the repo, not committed): `slicefs-p37-src` (detached worktree at `44f403f`), `slicefs-p37-work` (binaries, scratch records, logs) and `slicefs-p37-boost` (Boost 1.85 tar and tree), next to the repository. Docker volumes `slicefs-target-p37`, `slicefs-index-p37` and `slicefs-boost-data` exist. Plan 37-08 must make `SRC` again at the commit of the driver and clear `slicefs-index-p37`.

## Threat Flags

None new. The privileged containers (`slicefs-baseline-drop`, the cold index container) are those of the threat model T-37-07: no bind mount for the drop container; the index cold container has the target volume read only, the index volume and the script directory read only. No log in `runs/tracer` has text that starts with `/Users/` or `/home/`, or the user name.

## Next Phase Readiness

Plan 37-05 can finish `boost-docker.sh` against the call in `job_boost_linux` (env names `BOOST_NAME`, `BOOST_OUT`, `BOOST_BIN`, `BOOST_SYNC_SHIM`, `BOOST_SKIP_TREE`, `BOOST_VOL`; output `metrics.txt` and `syncs.log` in `BOOST_OUT`). Plan 37-08 can start `run-all.sh` from a clean `SRC` that holds the scripts.

## Self-Check: PASSED

- `scripts/baseline/run-all.sh`, `maxrss.py`, `hoststate.sh`, `dropcaches.sh`, `syncshim.c`, `parsejob.py` exist; `runs/tracer/chunk-macos.csv` and `index1m-linux.csv` exist.
- Commits `3bf0107` and `a569c37` are in the history of HEAD.
- Acceptance: header starts with the fixed columns; `RUSAGE_CHILDREN`, `vm_load1=`, `RTLD_NEXT`, `drop_caches`, `slicefs-baseline-`, `crash kill`, `boost-docker.sh` are present; no `pkill`, `killall` or `pgrep` in the driver and probe scripts; no `/Users/` or `/home/` in the tracer logs; `--dry-run` prints 11 `cell` lines; cold `syncs_count` of `index1m-linux` is 55; `git diff` of `run.sh`, `crash.sh`, `crash-host.sh`, `crates`, `vendor`, `Cargo.toml`, `Cargo.lock` is empty; `check-phase37.sh scripts trailer product` pass.
