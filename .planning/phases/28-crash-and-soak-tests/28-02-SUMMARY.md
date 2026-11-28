---
phase: 28-crash-and-soak-tests
plan: 02
subsystem: testing
tags: [crash-test, fuse, docker, snapshots, kill-9, rounds]
status: complete

requires:
  - phase: 28-01
    provides: "crash_load (plan, init, run, check, manifest), crash.sh one kill round, crash-host.sh"
provides:
  - "crash.sh kill: CRASH_ROUNDS rounds from one base seed, the store and the models carried over"
  - "after each check: clean unmount, scrub, stats, the snapshot compares, offline gc"
  - "offline snapshots every CRASH_SNAP_EVERY rounds with a recorded manifest; read-only compare of each in every later round"
  - "VOID and HANG results, CRASH_ONLY=R, CRASH_PLANT=R and snap<R>"
  - "runs/gate-28-02.log"
affects: [28-03, 28-04, 28-05, 28-06]

actuals:
  tokens: 6280
  tasks: 3
  commits: 3
plan_head_before: 59b98e51c7d6c7400f1e3eab8c54ae26149aebb1
plan_head_after: 61a7daac8a11e0db8d5f4cee23bd4c175351089f

tech-stack:
  added: []
  patterns:
    - "Snapshot record = crash_load manifest of the mounted tree after a passing check, taken before the clean unmount"
    - "Steps that change the store (gc, snapshot create) run only on a round that passed so far"

key-files:
  created:
    - .planning/phases/28-crash-and-soak-tests/runs/gate-28-02.log
  modified:
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh

key-decisions:
  - "All step time limits are 60 s (5 x the 28-01 measurements is below the 60 s floor); this lowers remount from 300 s, check and scrub from 600 s, stats from 300 s"
  - "VOID is applied at the end of a round, only when the round would pass, so a real FAIL is never shown as VOID"
  - "gc and snapshot create run only when the round passed so far, so the kept store of a bad round is the store as the check left it"
  - "One log line per snapshot made: N, round, entries, sha256 of the record, time; the round line gets no new fields beyond snapshots= and gc="
  - "CRASH_PLANT=snap<R> with no record yet fails the round (not a silent no-op)"

requirements-completed: []

duration: 45min
completed: 2026-11-28
---

# Phase 28 Plan 02: Round loop and offline snapshots Summary

**`crash.sh kill` now runs N kill rounds from one recorded base seed on a carried-over store, with scrub, stats and an offline GC after each check, and offline snapshots every 5 rounds that each later round compares through a read-only mount. A 5-round run with the default kill range (3 to 75 s) passes.**

## Performance

- **Duration:** about 45 min
- **Tasks:** 3 of 3
- **Files modified:** 3 (1 new, 2 changed)

## Accomplishments

- The round loop: setup once, then rounds 1 to `CRASH_ROUNDS` (default 50). Each round gets its seed and kill time from `crash_load plan --base-seed <seed> --round R`. The store and the models carry over. The run stops at the first round that is not PASS, prints `RESULT crash-kill: FAIL round=<R> reason=<text>`, keeps `failed-r<R>/` in CRASH_OUT and exits 1.
- After the check: clean unmount, `slicefs scrub` (exit 0 and `Status : clean`), `slicefs stats` (exit 0), the snapshot compares, then `slicefs gc` (exit 0). A passing run ends with the stats output of the last round (prefix `stats: `) and the RESULT line.
- VOID (a process with `fsynced` 0, or fewer than 10 operations in all), HANG (`step=<name>` for each step over its limit), FAIL (a load process gone before the kill, with its last journal record).
- `CRASH_ONLY=R`: header `rounds=1 only=R`, the `NOTE round R alone: ...` line, the seed and kill time of round R.
- `CRASH_PLANT`: `R` plants the 28-01 file in round R; `snap<R>` appends `planted\tf\t1\t-` to the lowest-numbered record in round R; any other form exits 2 before the build. `CRASH_ROUNDS`, `CRASH_ONLY`, `CRASH_PROCS` and `CRASH_SNAP_EVERY` are checked too (positive numbers).
- Snapshots: in a round with `R % CRASH_SNAP_EVERY == 0` that passed the check, `crash_load manifest --dir <mount>` goes to `snap/pending.manifest` before the clean unmount; after the GC, `slicefs snapshot create --name crash-r<R>`; N comes only from the `Snapshot <N> created` line; the record moves to `snap/<N>.manifest`. Every round, after stats, each `snap/<N>.manifest` (numeric names only, `sort -n`) is compared with the manifest of a fresh `mount --snapshot N` at `/work/run/snapmnt`; the snapshot daemon must exit before the next step, because it holds the store lock. A difference fails the round with `snapshot <N> differs` and puts the first 20 lines of the diff into `check.out`.
- `crash-host.sh`: only the env comment changed (CRASH_ROUNDS, CRASH_ONLY, CRASH_SNAP_EVERY, the two plant forms). It already passed all these names into the container.

## Task Commits

1. **Task 1: Round loop, steps after the check, VOID, HANG, CRASH_ONLY, plant on any round** - `872993e` (feat)
2. **Task 2: Offline snapshots between rounds and their compares** - `687146e` (feat)
3. **Task 3: 5-round default kill run, gate log** - `61a7daa` (docs)

## Runs

All runs: OrbStack, kernel 7.2.12, 32 CPUs, `workers=8(default)`, release build, 4 processes, 1024 KiB/s. `time=` does not include the build and the 45 s FUSE wait.

| Run | Settings | Result | Notes |
|-----|----------|--------|-------|
| a | seed `00000000000002a8`, 3 rounds, kill max 15 s | PASS, rc=0 | rounds 15 s, 14 s, 14 s; store_mib 25, 44, 30 |
| b | same, `CRASH_PLANT=2` | FAIL at round 2, rc=1 | `check p0: FAIL ... first planted`; no round 3 line; `failed-r2/` kept (both stores, journals, models, logs) |
| c | same seed, `CRASH_ONLY=2` | PASS, rc=0 | `seed=f6d8b21247136abb kill_after_ms=10427`, the same as round 2 of run a; NOTE line present |
| x | `CRASH_PLANT=foo` | rc=2 | `SETUP FAILED: CRASH_PLANT must be R or snap<R>: foo` |
| d | seed `...02a8`, 4 rounds, snap every 2, kill max 15 s | PASS, rc=0 | `snapshots=0/0, 0/0, 1/1, 1/1`; snapshot 1 after round 2 (84 entries, sha256 `d0974c2c...`), snapshot 2 after round 4 (126 entries, sha256 `3ea6edba...`): the records differ |
| e | same, `CRASH_PLANT=snap3` | FAIL at round 3, rc=1 | `snapshots=0/1 ... reason=snapshot 1 differs`; diff `85d84 < planted f 1 -` in `check.out` |
| k | 5 rounds, every other setting at its default | PASS, rc=0, `dirty=no` | header `kill_ms=3000-75000 snap_every=5`; snapshot 1 after round 5 |
| f | seed `...02a8`, 5 rounds, snap every 2, kill max 15 s (extra run) | PASS, rc=0 | round 5 shows `snapshots=2/2`: two snapshot mounts one after the other in one round, in the order of N; store_mib 25, 44, 67, 89, 116 |

The same seed gave the same snapshot record in runs d and e (sha256 `d0974c2c2540f81e`): the load is repeatable.

### Run k, per round (for plans 28-05 and 28-06)

Base seed `5bde1f8c733b874d`, code `3dd4303271c7`, `dirty=no`.

| Round | kill_after_ms | time= | remount_s | commits / gcs | store_mib (after gc) | ops per process |
|-------|---------------|-------|-----------|---------------|----------------------|-----------------|
| 1 | 16225 | 18 s | 1 | 0 / 0 | 5 | 299, 339, 210, 152 |
| 2 | 40347 | 41 s | 0 | 1 / 0 | 41 | 499, 753, 599, 507 |
| 3 | 39221 | 43 s | 1 | 1 / 0 | 41 | 775, 843, 549, 667 |
| 4 | 19198 | 24 s | 1 | 0 / 0 | 48 | 386, 500, 514, 687 |
| 5 | 51570 | 57 s | 0 | 1 / 0 | 41 | 924, 1162, 1164, 708 |

- Total `time=184s` for 5 rounds; the longest round was 57 s (kill at 51.6 s).
- The time of a round above the kill time is 1 to 6 s (remount, four checks, unmount, scrub, stats, compares, gc, snapshot together).
- The snapshot create step: `time=0s` in runs d, e and k (under 1 s). One compare of one snapshot adds under 1 s (runs a and d have the same seeds: rounds 3 of each took 14 s and 15 s).
- No online GC ran in any round (`gcs=0`): it needs a mount of 60 s or more after a commit. The offline gc after each round keeps the store small: in run k the store before the gc of round 5 was 263 MiB on disk (the stats lines), and 41 MiB after it.
- With snapshots the GC frees less: in run d (snapshot every 2) the store grew 25, 44, 67, 91 MiB, against 25, 44, 30 in run a with no snapshot. Each snapshot pins its tree (at most 4 x 24 MiB of file bytes).

### Estimates for 28-06 and 28-05

- 50 rounds with the default kill range: mean kill 39 s plus about 4 s per round, plus up to 9 compares of under 1 s each in the late rounds. So about 50 x 45 s = 38 min, plus about 1 min for the build and the FUSE wait. A run limit of 90 min leaves room for twice that.
- Store size: about 40 to 50 MiB live after the gc, plus the pinned trees of up to 10 snapshots; expect some hundreds of MiB at round 50, well under 1 GiB. Watch `store_mib` in the 50-round log.

## Files Created/Modified

- `scripts/docker-linux-test/crash.sh` - the round loop, the named time limits, VOID and HANG, CRASH_ONLY, the plant forms, the gc step, the snapshot record, create and compare, `keep` with `gc.out` and `snap/`
- `scripts/docker-linux-test/crash-host.sh` - the env comment
- `.planning/phases/28-crash-and-soak-tests/runs/gate-28-02.log` - the gate log

## Decisions Made

Recorded under rule 15 (reversible):

- **GC after each round** (the plan discretion choice): an offline `slicefs gc` after scrub, stats and the compares, so scrub sees the store as the remount left it.
- **Snapshot interval** 5 (the plan default): at most 9 compares per round in a 50-round run.
- **Time limits:** every step limit is 60 s. The 28-01 measurements are all 2 s or less, so 5 times the measured value is below the 60 s floor of the plan. This lowers the 28-01 limits (remount 300 s, check 600 s, scrub 600 s, stats 300 s, load exit 30 s raised to 60 s). The limits are `LIM_*` names at the top of `crash.sh` with the measurement in a comment. The gc and snapshot limits were not measured in 28-01; the round overhead of run k (1 to 6 s for all steps) bounds them.
- **VOID order:** the VOID condition is found after the load, but applied at the end, only if the round would otherwise pass. A check FAIL in the same round wins.
- **Store-changing steps:** gc and `snapshot create` run only on a round that has passed so far (and is not VOID). So `failed-r<R>/store` is the store as the check left it.
- **Stale files:** each round first removes `crashed/`, `check.out`, `scrub.out`, `stats.out`, `gc.out`, the journals, the run outputs, the model-outs and the snapshot compare files, so `keep` never saves a file of the round before.
- **Compare loop:** after a difference the loop goes on through the other snapshots, so `snapshots=<equal>/<recorded>` counts all of them; the reason names the first that differs. A bad mount, manifest or unmount of a snapshot stops the loop (FAIL or HANG `step=snapshot-<step>-<N>`).
- **Plant with no record:** `CRASH_PLANT=snap<R>` with no record yet fails the round with a clear reason, so a planted run cannot pass by mistake.
- **Snapshot log line:** `snapshot <N> made after round <R>: name=crash-r<R> entries=<n> sha256=<16 hex> time=<s>s`. It is the evidence that the records exist and differ (the work volume is not visible from the host), and it gives the time of the snapshot step. The round line has only the two fields of the interfaces: `snapshots=` (printed in each round where the compare step ran, also `0/0`) and `gc=`.
- **Round line in CRASH_ONLY:** `round R/1` (N is the `rounds=` value of the header).
- **Final stats:** the stats output in the log is from the last round, taken before its gc and its snapshot. So after a snapshot round it shows `Snapshot count` one less than the store has at the end.

## Deviations from Plan

- **Rule 5 (long commands in the background):** runs a and k ran in the background, but the waits for them were a foreground loop that read the log for the `rc=` line. Runs b, c, d, e and x (each 1 to 3 min) ran in the foreground with `timeout 590`. One Docker run at a time in all cases (rule 6), and no run was started twice.
- **Extra run f** (not in the plan): no planned run compared more than one snapshot in one round (snapshot 2 of run d was made after the last round). Run f covers it.
- The other choices are the discretion items of the plan and rule 15 (Decisions Made).

### Other notes

- **No Rust change.** No file under `crates/`, `vendor/`, `Cargo.toml` or `Cargo.lock` changed, so `cargo test --workspace` and the clippy gate were skipped (rule 9); the gate log says so.
- **Commit guard:** the generic executor guard allows only `agent-*` branches in a worktree. As in 28-01, this plan committed on `exec/28-02`, the branch that rule 1 and the orchestrator assign. The protected-branch and detached-HEAD checks passed.
- **Gate log:** the header lines of the run log come before the last 40 lines of run k, so that `kill_ms=3000-75000`, `snap_every=5` and `dirty=no` are in the log.
- STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (the orchestrator asked for that).

## Issues Encountered

- bash prints `Killed $B mount ...` on stderr after the kill -9 of the daemon (as in 28-01). It is harmless and shows in the smoke section of the gate log.

## Not yet seen in a live run

- VOID and HANG: no real round hit them; only the FAIL stop path ran live (runs b and e). The code paths are short, but plan 28-06 must not count them as proven.

## Deferred Issues

None new. The 28-01 decision stands: the in-flight partial-write branch of the check rule had no live match here either (every `matched` item is hi-1 or lo, no `+m`). Only the unit tests cover it; plan 28-05 records it as a known gap in the doc.

## Known Stubs

None.

## For plans 28-05 and 28-06

- The 60 s step limits replace the values in the 28-01 interfaces text (remount up to 300 s, load exit 30 s). They come from a 32-CPU host. Plan 28-05 should check them on the CI runner: a slower runner and a larger store at round 50 (scrub, gc) can come nearer to 60 s.

## For plan 28-03

- `round` is the kill round. The parts around it can serve the stop mode as they are: the loop over `RLIST`, the round line builder, `keep`, `stop_all`, `snap_compare`, and the steps after the check (pending manifest, clean unmount, scrub, stats, compares, gc, snapshot create, model promotion). Consider moving the steps after the check into their own function so that the stop round calls the same code.
- `mnt <dir> <limit> [mount options]` sets `DPID`; the caller copies it to `MP` (main mount) or `SP` (snapshot mount). `umnt <dir> <pid>` waits for the daemon exit. `stop_all` kills `LP`, `MP` and `SP` and lazy-unmounts both mount points.
- The header still says `mode=kill`; `crash-host.sh` still accepts only `crash kill`. The usage check in `crash.sh` is `[ "$MODE" = kill ]`.
- `CRASH_PLANT=R` plants in round R by `[ "$PLANT" = "$R" ]`; reuse it for the stop mode.
- VOID: the stop mode has its own VOID rule in the interfaces (28-01 left VOID "for the stop mode"); the kill mode rule here is `fsynced` 0 for a process or fewer than 10 operations.
- Each Docker run of a few short rounds takes about 2 to 3 min with a warm build.

## Threat Flags

None. No network endpoint, no auth path. The new paths (`/work/run/snap`, `/work/run/snapmnt`) are inside the container on the named work volume.

## Self-Check: PASSED

- Files: `crash.sh`, `crash-host.sh`, `runs/gate-28-02.log` exist.
- Commits: 872993e, 687146e, 61a7daa are ancestors of HEAD.
- Gate log: no `rc=[1-9]` line, no host or scratch path.
