---
phase: 28-crash-and-soak-tests
plan: 04
subsystem: testing
tags: [soak, fuse, docker, vmhwm, memory-cap, crash-load]
status: complete

requires:
  - phase: 28-03
    provides: "the round functions of crash.sh (setup, load_round, mnt, umnt, keep, stop_all) and crash-host.sh run_last"
provides:
  - "run.sh soak: SOAK_SECS / SOAK_CYCLE_SECS cycles in one container, slicefs-crash-<seed>-soak"
  - "each cycle: load with a stop file, the clean check, clean unmount, scrub, stats, daemon VmHWM against CRASH_CAP_MIB"
  - "cycle, steps, vmhwm and NOTE lines; RESULT soak:; failed-c<C>/"
  - "crash_load: a cut last journal record counts as absent in a crashed check (NOTE line); a clean check still refuses it"
  - "runs/gate-28-04.log"
affects: [28-05, 28-06]

actuals:
  tokens: 9300
  tasks: 2
  commits: 6
plan_head_before: c8e752bac920f6ae6c387322146323ed546a6b8e
plan_head_after: (the commit of this SUMMARY update; 6 commits from plan_head_before, the 2 SUMMARY commits included)

tech-stack:
  added: []
  patterns:
    - "VmHWM sampler in a subshell that runs until the daemon exits, so the final commit at the unmount is counted"
    - "Step times in ms from EPOCHREALTIME on a separate steps line"

key-files:
  created:
    - .planning/phases/28-crash-and-soak-tests/runs/gate-28-04.log
  modified:
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh
    - crates/slicefs-cli/examples/crash_load/journal.rs
    - crates/slicefs-cli/examples/crash_load/check.rs
    - crates/slicefs-cli/examples/crash_load/main.rs

key-decisions:
  - "No offline gc and no snapshots in the soak; the online GC runs (9 GCs per 600 s cycle)"
  - "Leak NOTE when the last cycle VmHWM is more than 10 % above the first"
  - "A cut last journal record counts as absent only in --mode crashed; --mode clean still exits 2 on it"
  - "Extra steps line per cycle with stop, check, unmount, scrub and stats times in ms"
  - "The soak refuses CRASH_ONLY and CRASH_PLANT (exit 2): it has no rounds and no plant"
  - "check_round counts ops and fsynced from whole journal lines only, so a cut F record cannot make a round VOID"

requirements-completed: []

duration: 95min
completed: 2026-11-28
---

# Phase 28 Plan 04: Soak mode Summary

**`run.sh soak` runs the crash load in cycles on one store: a clean stop through the stop file, the clean check of every subtree, a clean unmount, scrub and stats, and the daemon VmHWM read until the daemon exits and compared with the 512 MiB cap. A 20-minute soak with two 600 s cycles passes with a VmHWM of 92 and 97 MiB. A 1 MiB cap fails the run with exit 1. The crash check now treats a cut last journal record as absent.**

## Performance

- **Duration:** about 95 min (most of it Docker runs)
- **Tasks:** 2 of 2, plus the orchestrator task (cut journal record)
- **Files modified:** 6 (1 new, 5 changed)

## Accomplishments

- `crash.sh soak`: build, the 45 s wait, `setup` (a fresh store of format 8), then `NC = SOAK_SECS / SOAK_CYCLE_SECS` cycles (at least 1). Each cycle removes the stop file and `hwm.last`, runs `load_round` with `--stop-file /work/run/stop`, starts the VmHWM sampler (0.1 s, until the daemon exits), watches the load each second for `SOAK_CYCLE_SECS` (each process and the daemon must run), writes the stop file, waits up to 120 s for each process to exit with status 0, checks that the mount is live and that the root holds only the process folders, runs `crash_load check --mode clean` for each process, unmounts (limit 120 s), waits for the sampler, then the cap check, scrub and stats. The models carry over only when the whole cycle passes.
- The header `crash-test mode=soak base_seed= soak_secs= cycle_secs= cycles= cap_mib= procs= rate_kib= build=release rev= code= dirty=`, then the `env` and `format:` lines.
- Per cycle: a `steps cycle=<C> stop_ms= check_ms= unmount_ms= scrub_ms= stats_ms=` line and the line `cycle <C>/<n> seed= ops= check=pass commits= gcs= scrub=clean stats=ok vmhwm_mib= store_mib= time=<s>s result=PASS`. Above the cap: `result=FAIL reason=vmhwm <n> MiB > cap <cap> MiB`. An empty or bad sample is `result=FAIL reason=no VmHWM sample of the daemon` (T-28-11). A process with 0 operations makes the cycle VOID (T-28-12). Each step has a time limit (HANG).
- A cycle that is not PASS stops everything, keeps `failed-c<C>/` (store, journals, model-in files, run outputs, `mount.log`, `check.out`, `scrub.out`, `stats.out`, `hwm.last`), writes `RESULT soak: FAIL cycle=<C> reason=<RES>: <why>` and exits 1.
- At the end: `vmhwm cycles=<v1,...> first= last= max= cap=`, the NOTE line on a rise of more than 10 %, the stats of the last cycle, `RESULT soak: PASS cycles=<n> time=<s>s`. The log is `CRASH_OUT/soak-<seed>.log`.
- `crash-host.sh soak`: one container `slicefs-crash-<seed>-soak` through `run_last` (the same options, `--init`, the leftover check and the trap as the kill mode).
- `check_round` (both crash modes) counts `ops=` and `fsynced=` from whole journal lines only (`whole`), so a cut last record does not change them. Before this, a last line cut to `F` gave `fsynced=0`, and the VOID rule failed a round that passed the check.
- `crash_load` (orchestrator task): `journal::parse` drops a last record with no line end and keeps its text in `Journal.cut`. `cmd_check` prints `NOTE p<I>: the last journal record has no line end (cut by the stop); it counts as absent: "<text>"` before the check lines. `check --mode clean` returns an input error (status 2) on a cut record.

## Task Commits

1. **Orchestrator task: a cut last journal record counts as absent (TDD)** - `43d6ef9` (fix)
2. **Task 1: soak mode in crash.sh and crash-host.sh** - `b92e104` (feat)
3. **Task 2: gate log** - `c2cf1e8` (docs), refreshed after the fix below
4. **SUMMARY** - `17e98b0` (docs)
5. **Fix: ops and fsynced from whole journal lines** - `2148ab1` (fix)
6. **SUMMARY and gate log update** - the last commit (docs)

## Runs

All runs: OrbStack, kernel 7.2.12, 32 CPUs, `workers=8(default)`, release build, 4 processes, 1024 KiB/s. One Docker run at a time. `time=` does not include the build and the 45 s wait.

| Run | Settings | Result | Notes |
|-----|----------|--------|-------|
| dbg | `SOAK_SECS=60 SOAK_CYCLE_SECS=30` (extra, uncommitted tree) | PASS, rc=0 | 2 cycles, VmHWM 53, 59 MiB; the NOTE line came (59 > 53 x 1.1); no GC in 30 s; store 150, 283 MiB |
| j | `CRASH_CAP_MIB=1 SOAK_SECS=60 SOAK_CYCLE_SECS=60` (planted) | FAIL, rc=1 | `cycle 1/1 ... vmhwm_mib=94 ... result=FAIL reason=vmhwm 94 MiB > cap 1 MiB`; `RESULT soak: FAIL cycle=1 reason=FAIL: vmhwm 94 MiB > cap 1 MiB`; `failed-c1/` kept; no container left |
| i | `SOAK_SECS=480 SOAK_CYCLE_SECS=120`, `dirty=no`, on `b92e104` | PASS, rc=0 | 4 cycles, each `gcs=2`, VmHWM 83, 88, 81, 81 MiB, no NOTE; `RESULT soak: PASS cycles=4 time=493s` |
| a | kill smoke (28-02 run a: seed `...02a8`, 3 rounds, kill max 15 s), on `b92e104` | PASS, rc=0 | the same seeds and store_mib (25, 44, 30) as 28-02 and 28-03 |
| f | stop smoke (28-03 run f: seed `...03b9`, 3 rounds, snap every 2, kill max 15 s), on `b92e104` | PASS, rc=0 | three `host: round R killed` lines; round 3 `snapshots=1/1`; no cut journal record (no `NOTE p` line) |
| m | `SOAK_SECS=1200`, all else default, `dirty=no`, on `b92e104` | PASS, rc=0 | see below |
| a2 | run a again on `2148ab1` (gate smoke) | PASS, rc=0 | the same ops, fsynced and matched values as run a |
| f2 | run f again on `2148ab1` (gate smoke) | PASS, rc=0 | `RESULT crash-stop: PASS rounds=3 time=162s`; round 3 `snapshots=1/1` |
| i2 | run i again on `2148ab1` (gate smoke) | PASS, rc=0 | VmHWM 78, 79, 82, 95 MiB; the NOTE line came live (`NOTE vmhwm rose from 78 to 95 MiB over 4 cycles`); store_mib 174, 49, 50, 47 |

The gate log uses runs a2, f2 and i2. The fix of `2148ab1` changes only `check_round` and adds `whole`; the soak does not call `check_round`, so run m stays valid evidence for this plan (it is not an accepted log; that is 28-06).

### Run m (for plans 28-05 and 28-06)

Base seed `31ff357b8308cbbd`, code `f3e328aef965`, `dirty=no`, header `cycle_secs=600 cap_mib=512`.

| Cycle | ops per process | commits / gcs | vmhwm_mib | store_mib | stop | check | unmount | scrub | stats | time= |
|-------|-----------------|---------------|-----------|-----------|------|-------|---------|-------|-------|-------|
| 1 | 8483, 10264, 8378, 9251 | 20 / 9 | 92 | 441 | 2.5 s | 0.29 s | 0.05 s | 0.06 s | 0.01 s | 603 s |
| 2 | 10494, 10598, 9045, 10243 | 20 / 9 | 97 | 309 | 2.8 s | 0.27 s | 0.07 s | 0.05 s | 0.01 s | 604 s |

- `vmhwm cycles=92,97 first=92 last=97 max=97 cap=512`. No NOTE (97 is 5 % above 92). Total `time=1208s`.
- The steps after the load take about 3 to 4 s per cycle together. The stop (0.8 to 4.1 s in all runs) is most of it: a process can sleep in the rate bucket before its next write (up to 4 s for a 4 MiB write at 1024 KiB/s), and it sees the stop file only after that write.
- At the end the live data was 79 MiB and the packs 307 MiB. In the two 600 s cycles the store was 441 and 309 MiB after the unmount (20 commits, 9 GCs per cycle).

### Estimates for 28-06 and 28-05

- A cycle of the default length takes `600 s + about 4 s`. The 2-hour soak (12 cycles) takes about 12 x 604 s = 121 min, plus about 1 min for the build and the 45 s wait. A run limit of 150 min leaves 25 % room; 180 min leaves 50 %.
- The step limits (load stop 120 s, check 60 s, unmount 120 s, scrub 60 s, stats 60 s) are 30 times or more above every measured value.
- Store size: two 600 s cycles gave 441 and 309 MiB. That is too few cycles to say there is no rise. In the 2-hour log, watch `store_mib` and `scrub_ms` over the 12 cycles (the scrub limit is 60 s; it took 0.06 s here).

## Files Created/Modified

- `scripts/docker-linux-test/crash.sh` - the soak: `soak_cycle`, `finish_cycle`, `end_soak`, `hwm`, `ms`; `STOPF` in `load_round`; `keep R [name [what]]`; the sampler in `stop_all`; the soak header and log name
- `scripts/docker-linux-test/crash-host.sh` - the `soak` case and the env comment
- `crates/slicefs-cli/examples/crash_load/journal.rs` - `Journal.cut`, `cut_note`, the parse of a cut last record, 2 new tests
- `crates/slicefs-cli/examples/crash_load/check.rs` - a clean check refuses a cut record; 1 new test
- `crates/slicefs-cli/examples/crash_load/main.rs` - the NOTE line in `cmd_check`
- `.planning/phases/28-crash-and-soak-tests/runs/gate-28-04.log` - the gate log

## Decisions Made

Recorded under rule 15 (reversible):

- **No offline gc and no snapshots in the soak** (plan discretion choice). The online GC runs: 2 per 120 s cycle, 9 per 600 s cycle.
- **Rise rule of the NOTE line:** the last cycle VmHWM is more than 10 % above the first (`b * 10 > a * 11`). The debug run showed it (53 to 59 MiB over two 30 s cycles). It does not fail the run.
- **Cut journal record, mode scope:** only `--mode crashed` drops a cut last record. In `--mode clean` every process ends at the stop file with whole records, so a cut record there means something else went wrong; it stays an input error (status 2). This is stricter, not weaker.
- **Cut E record:** a cut `E` record also counts as absent. Its errno is lost, so the check treats operation k as in flight (the k range lo..hi still applies). This can hide a real errno only when the kill cuts the E write itself; a real E line with a line end is checked as before.
- **The NOTE line** starts with `NOTE p<I>:`, so the `^check p<I>: pass` parse in `crash.sh` does not see it. `crash.sh` copies `check.out` to the round log, so the note shows there.
- **Steps line:** a separate `steps cycle=<C> ...` line with ms values, so the cycle line keeps the plan format. `steps` does not start with `cycle`, so a grep for `^cycle` counts only the cycle lines.
- **Models** carry over only when the whole cycle passes (as in `check_round`). On a failed cycle the run ends and `failed-c<C>/` holds the model-in files.
- **commits= and gcs=** count the `mount.log` lines of the load mount after the unmount, so a commit at the unmount is counted too.
- **CRASH_ONLY and CRASH_PLANT** are refused in the soak (exit 2), so an option is never ignored without a word.
- **The VmHWM test of a planted cap** is run j (1 MiB); there is no `CRASH_PLANT` form for the soak.

## Deviations from Plan

- **[Rule 8 - files outside files_modified] `crash_load` change.** The orchestrator task changed `journal.rs`, `check.rs` and `main.rs` under `crates/`. So `cargo test --workspace` and the clippy gate ran (rule 9) and their sections in the gate log are real (not `skipped`). RED: the two new journal tests failed by assertion (`the last record has no line end`, saved under the scratch folder, not committed). GREEN: 45 `crash_load` tests pass; the workspace has 1859 tests passed, 0 failed, in 94 test binaries. The old assertion `"no line end"` in `a_bad_head_or_a_torn_line_is_refused` was removed, because a cut last record is now accepted.
- **Kill and stop smokes ran** (Task 1 step 3): `load_round` and `keep` changed, and the parser change affects the crashed check. Both passed with `dirty=no`.
- **Extra debug run** (dbg, 2 cycles of 30 s) before runs j and i, to find script bugs without a long run. It found none.
- **Rule 5:** all Docker runs and the two cargo gates ran in the background with `timeout`. One wait for the workspace test was a foreground until-loop; it was moved to the background by the shell and ended with the test.
- **Commit order:** the scripts were committed after run j and the debug run, before run i, so that runs i, a, f and m have `dirty=no`. Run i then passed with no change.
- **[Rule 1 - Bug] ops and fsynced from a cut journal record** (found in review after the first SUMMARY, before any live case). `check_round` read `fsynced=` with awk over the raw journal. A last line cut to `F` has no number, so the value was 0, and the VOID rule (`fsynced` 0 for a process) failed a stop round that the check passed. A cut `S` line also made `ops=` one too high. Fix: the counts read only the lines that have a line end (`whole`), the same rule as `crash_load check`. Checked on the host with three journals (cut F, cut S, whole). Then the kill, stop and soak smokes ran again on `2148ab1` (runs a2, f2, i2) and the gate log was written again from them. Commit `2148ab1`.

### Other notes

- **Commit guard:** the generic executor guard allows only `agent-*` branches in a worktree. As in 28-01 to 28-03, this plan committed on `exec/28-04`, the branch that rule 1 assigns. The protected-branch and detached-HEAD checks passed.
- STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (the orchestrator asked for that).
- `retry_tests` did not fail; no rerun was needed (rule 6).

## Issues Encountered

None. Every planned run gave the expected result at the first try.

## Not yet seen in a live run

- VOID (a process with 0 operations), HANG of any soak step, the load-ended and daemon-exited paths of the load watch, and the empty-sample FAIL. Only the cap FAIL (run j) ran live.
- A cut journal record: no `NOTE p` line in any run of this plan (the stop smoke had 12 journals). Only the unit tests cover it.

## Deferred Issues

None.

## Known Stubs

None.

## For plans 28-05 and 28-06

- The 2-hour soak: `run.sh soak` with no env (defaults 7200 / 600 / 512), about 122 min. Use a run limit of 150 to 180 min. The accepted log is `CRASH_OUT/soak-<seed>.log` (save it as `runs/crash/soak-2h.log` through the rule 10 `sed`).
- CI soak job (28-05): the job time is the build (cold on a runner) + 45 s + 12 x about 604 s. Give the job at least 150 min plus the cold build time.
- Expect a VmHWM near 90 to 100 MiB per 600 s cycle here (cap 512). A NOTE line in the 2-hour log is a leak sign to report, not a failure.
- The `crash_load` change (`43d6ef9`) changes the code hash, so the 50-round logs of 28-06 must run on a tree that includes it (they do, if 28-06 starts after this merge).
- The doc (28-05) should say: a cut last journal record counts as absent in a crashed check, with a NOTE line; a clean check refuses it. The `ops=` and `fsynced=` fields of the round line skip it too.
- If a stop round shows a `NOTE p<I>: the last journal record has no line end` line, that is expected and not a finding.

## Threat Flags

None. No network endpoint, no auth path. The new files (`/work/run/stop`, `/work/run/hwm.last`) are on the named work volume. T-28-11 and T-28-12 are mitigated as the plan says (run j, the empty-sample FAIL, the load watch, the VOID rule).

## Self-Check: PASSED

- Files: `crash.sh`, `crash-host.sh`, `journal.rs`, `check.rs`, `main.rs`, `runs/gate-28-04.log` exist.
- Commits: 43d6ef9, b92e104, c2cf1e8, 17e98b0, 2148ab1 are ancestors of HEAD.
- Gate log: no `rc=[1-9]` line, no host or scratch path.
- Run m: 0 `vmhwm_mib` values above 512.
