---
phase: 28-crash-and-soak-tests
plan: 03
subsystem: testing
tags: [crash-test, fuse, docker, docker-kill, stop-mode]
status: complete

requires:
  - phase: 28-02
    provides: "the round loop, the steps after the check, snapshots, CRASH_ONLY, CRASH_PLANT"
provides:
  - "run.sh crash stop: one named container per round, docker kill at kill_after_ms after LOAD STARTED"
  - "crash.sh stop-round R, stop-final, note; the kill mode on the same round functions"
  - "CRASH_OUT/containers/r<R>.log for each round container"
  - "runs/gate-28-03.log"
affects: [28-04, 28-05, 28-06]

actuals:
  tokens: 8955
  tasks: 2
  commits: 2
plan_head_before: 732ce1a923b5205fe60d1bb101c053d526ea7ff7
plan_head_after: fea847bde0793db50664e477fe85d37be3a7f8e2

tech-stack:
  added: []
  patterns:
    - "Round data passes between containers in /work/run/round.env (synced before LOAD STARTED)"
    - "Times that cross containers are epoch seconds on the volume (run.t0, RT0), not SECONDS"

key-files:
  created:
    - .planning/phases/28-crash-and-soak-tests/runs/gate-28-03.log
  modified:
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh

key-decisions:
  - "One container per round does the check of the round before and the load of its own round (N + 1 waits of 45 s)"
  - "The stop mode uses the VOID rule of the kill mode (fsynced 0 for a process, or fewer than 10 operations)"
  - "time= of a stop round runs from its load start to the end of its check in the next container (it includes the kill, the new container and its 45 s wait)"
  - "The host line prints the planned kill_after_ms that the host slept after it saw LOAD STARTED; the poll adds up to 1 s"
  - "crash.sh note keeps failed-r<R>/ when the host sets CRASH_KEEP=R (LOAD ENDED and early-end paths)"

requirements-completed: []

duration: 50min
completed: 2026-11-28
---

# Phase 28 Plan 03: Stop mode (docker kill) Summary

**`run.sh crash stop` stops the whole container with `docker kill` at the planned time under load. The next container remounts and runs the same checks as the kill mode. A 4-round run with the default kill range (3 to 75 s) passes; a planted round fails with exit 1 and leaves no container.**

## Performance

- **Duration:** about 50 min
- **Tasks:** 2 of 2
- **Files modified:** 3 (1 new, 2 changed)

## Accomplishments

- `crash.sh` is split into functions: `setup`, `load_round R`, `check_round R`, `finish_round R` (the round line, and on a bad round `keep`, the RESULT line and exit 1), `end_run`. The kill mode is `kill_round R` = `load_round`, the `kill -9` part, then `check_round`. The kill smoke of 28-02 (run a) gives the same seeds, ops, store sizes and times as before the split.
- `crash.sh stop-round R`: build, the 45 s wait, then `setup` in the first round (R = 1 or R = `CRASH_ONLY`), or `load_env R-1`, `check_round R-1` and `finish_round R-1`. Then `load_round R`, `round.env` (round, seed, kill time, load start epoch, line count of `mount.log`) with `sync`, and `LOAD STARTED`. Then it watches the load. A load process that ends prints `LOAD ENDED p<I> rc=<rc>` and writes `load-ended`, and the next `check_round` fails with `load p<I> ended before the stop (...)`. If no stop comes within kill time + 600 s, the container exits 1.
- `crash.sh stop-final`: build, wait, `check_round` of the last round, `end_run`. `crash.sh note TEXT...`: appends the lines to `run.log`, copies the log to `/out`, and keeps `failed-r<R>/` when `CRASH_KEEP=R`.
- `crash-host.sh crash stop`: the containers `slicefs-crash-<seed>-r<R>` (`-d`, `--init`, no `--rm`), then `slicefs-crash-<seed>-final` (`--rm --init`, in the background with `wait`). Per round: up to 600 polls of `docker logs`, one per second, for `LOAD STARTED round=<R> `; `sleep` of kill_after_ms; a check that the container runs and has no `LOAD ENDED` line; `docker kill`, `docker wait`, the log to `containers/r<R>.log` (also printed to the host output), `docker rm`; the line `host: round <R> killed after <ms> ms`. The shared docker options are in one array. One trap kills and removes the current container (round, final or note). The check that no other `slicefs-crash-` container runs is kept.
- `CRASH_ONLY` and `CRASH_PLANT=R` work in the stop mode (the same `[ "$PLANT" = "$R" ]` test, now in `check_round`; run g). `CRASH_PLANT=snap<R>` uses the same `snap_compare` code, but it did not run in the stop mode.

## Task Commits

1. **Task 1: stop mode in crash.sh and crash-host.sh** - `8898a20` (feat)
2. **Task 2: gate log** - `fea847b` (docs)

## Runs

All runs: OrbStack, kernel 7.2.12, 32 CPUs, `workers=8(default)`, release build, 4 processes, 1024 KiB/s. One Docker run at a time.

| Run | Settings | Result | Notes |
|-----|----------|--------|-------|
| a | kill, seed `00000000000002a8`, 3 rounds, kill max 15 s | PASS, rc=0 | after the split: rounds 15, 14, 14 s; store_mib 25, 44, 30 (the same as 28-02 run a) |
| f | stop, seed `00000000000003b9`, 3 rounds, snap every 2, kill max 15 s | PASS, rc=0 | three `host: round R killed` lines; round 3 `snapshots=1/1`; `containers/` has r1.log to r3.log |
| g | same, `CRASH_PLANT=2` | FAIL at round 2, rc=1 | the check in the third container: `check p0: FAIL ... first planted`; `RESULT crash-stop: FAIL round=2 reason=FAIL: check p0`; `failed-r2/` kept; 0 `slicefs-crash-` containers afterwards |
| h | same seed, `CRASH_ONLY=2` | PASS, rc=0 | `round 2/1 seed=f12c144b87631d88 kill_after_ms=8232`, the same seed as round 2 of run f; NOTE line present |
| t | stop, 3 rounds, host stopped by `timeout 75` (extra) | rc=124 | the host trap killed and removed the round 2 container: 0 `slicefs-crash-` containers afterwards |
| l | stop, 4 rounds, every other setting at its default | PASS, rc=0, `dirty=no` | header `kill_ms=3000-75000 snap_every=5`; r1.log to r4.log |
| a2, f2 | runs a and f again on commit `8898a20` (the gate smokes) | PASS, rc=0, `dirty=no` | the gate log uses these two |

In the stop mode the same seed gives the same plan (seed and kill time), but not the same ops counts. The host starts its sleep when its poll sees `LOAD STARTED`, so the real load time varies by up to 1 s. Run f and run f2 had other ops counts in each round.

### Run l, per round (for plans 28-05 and 28-06)

Base seed `ba2cd93ddab85e5e`, code `2bd532f7f6d7`, `dirty=no`.

| Round | kill_after_ms | time= | time= minus the kill | commits / gcs | store_mib (after gc) | ops per process |
|-------|---------------|-------|----------------------|---------------|----------------------|-----------------|
| 1 | 4337 | 53 s | 49 s | 0 / 0 | 12 | 156, 188, 257, 184 |
| 2 | 12105 | 60 s | 48 s | 0 / 0 | 16 | 294, 177, 315, 232 |
| 3 | 52221 | 101 s | 49 s | 1 / 0 | 48 | 847, 824, 812, 877 |
| 4 | 69404 | 119 s | 50 s | 2 / 1 | 42 | 1135, 1094, 1126, 956 |

- `time=` of a stop round runs from the load start in container R to the end of its check in container R+1. It includes the poll lag, `docker kill`, `docker wait`, the start of the next container, the cargo no-op build, the 45 s wait and the check.
- Total `time=333s` for 4 rounds. The longest round was 119 s (kill at 69.4 s).
- Above the kill time, each round takes 48 to 50 s. The 45 s wait is most of it; the check steps take 1 to 3 s, as in the kill mode.
- Rounds with commits before the stop: 2 of 4. Rounds with an online GC before the stop: 1 of 4 (round 4, `gcs=1`). This is the first online GC in a crash round of this phase: 28-02 run k had none.
- `store_mib` after the gc: at most 48.

### Estimates for 28-06 and 28-05

- 50 stop rounds with the default kill range: mean kill 39 s plus about 49 s per round = about 88 s per round, so about 50 x 88 s = 73 min. Add about 1 min for the final container and up to 9 snapshot compares of under 1 s in the late rounds. Expect about 75 min. A run limit of 150 min leaves room for twice that.
- The stop run takes about twice as long as the kill run (about 38 min), because each round has its own 45 s wait.

## Files Created/Modified

- `scripts/docker-linux-test/crash.sh` - the round functions, `stop-round`, `stop-final`, `note`, `round.env`, `load-ended`, `run.t0`
- `scripts/docker-linux-test/crash-host.sh` - `crash stop`: the round containers, the LOAD STARTED handshake, `docker kill`, the container logs, the note path, one trap for the current container
- `.planning/phases/28-crash-and-soak-tests/runs/gate-28-03.log` - the gate log

## Decisions Made

Recorded under rule 15 (reversible):

- **One container per round** (the plan discretion choice): it checks round R-1 and loads round R. This gives N + 1 waits of 45 s.
- **Names and logs:** `slicefs-crash-<seed>-r<R>` with no `--rm`; `-final` and `-note` with `--rm`. The host prints each saved round log to its own output, so a CI log and run g's tail show the RESULT line. At the start of a stop run the host removes old `containers/r*.log` in CRASH_OUT, so the folder holds only this run.
- **VOID:** the stop mode uses the kill-mode rule (a process with `fsynced` 0, or fewer than 10 operations). The plan's "same checks" truth asks for this. The interfaces block of 28-01 has no other stop-mode rule. A load process that ends before the stop is a FAIL, not a VOID (as in the kill mode).
- **Round time:** epoch seconds on the volume. `RT0` (the load start) is in `round.env`; `run.t0` (the run start) is written by `setup`. The kill mode uses the same values now; its numbers did not change (run a).
- **Host kill time:** the host line prints the planned `kill_after_ms`, which the host sleeps after its poll sees `LOAD STARTED`. macOS bash 3.2 and BSD `date` have no millisecond clock. The real time from the line to the kill is up to about 1 s more (poll lag and `docker logs`).
- **`note` keeps files:** `CRASH_KEEP=R` makes `note` keep `failed-r<R>/` (the store as the kill left it, the journals, the models, `load-ended`). The host sets it on the `LOAD ENDED` path and on the "container ended before the stop" path. On the HANG path at load start it keeps nothing, because the hang can be in the check of round R-1; the container log shows the step.
- **Container end before LOAD STARTED:** exit status 1 or 2 is passed on (crash.sh wrote the RESULT or SETUP FAILED line). Any other status (for example 137) writes a `RESULT crash-stop: FAIL` line through `note` and exits 1, so the run log always ends with a RESULT line.
- **The watch of the load:** when a load process is gone, the container waits 0.5 s before it writes `LOAD ENDED`. A `docker kill` ends the script during that wait. So a load process that dies as part of the stop is not reported as an early end.
- **A late stop:** if the host does not stop the container within kill time + 600 s (`LIM_STOP_WAIT`), the container exits 1. Then the host sees the end before the stop, and the run fails.

## Deviations from Plan

- **`note` signature:** the plan says `note TEXT`. It is `note TEXT...` (one argument per log line), and `CRASH_KEEP=R` adds the kept files. The reason is in Decisions Made.
- **`round.env` is removed at the start of `load_round`**, with the other files of the round before. `check_round` reads it first, through `load_env`, which fails with `SETUP FAILED` (exit 2) when the file is missing or names another round.
- **Extra run t** (not in the plan): it shows that the host trap removes the running round container (the mitigation of threat T-28-08).
- **Gate smokes run twice:** runs a and f ran first on the uncommitted tree (`dirty=yes`). I ran them again on commit `8898a20` (runs a2 and f2, `dirty=no`), and the gate log uses those.
- **Rule 5:** all Docker runs ran in the background with `timeout`. The waits were foreground until-loops with `timeout` that read the log for the `rc=` line, as in 28-02. One Docker run at a time.

### Other notes

- **No Rust change.** No file under `crates/`, `vendor/`, `Cargo.toml` or `Cargo.lock` changed, so `cargo test --workspace` and the clippy gate were skipped (rule 9).
- **Commit guard:** the generic executor guard allows only `agent-*` branches in a worktree. As in 28-01 and 28-02, this plan committed on `exec/28-03`, the branch that rule 1 assigns. The protected-branch and detached-HEAD checks passed.
- STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (the orchestrator asked for that).

## Issues Encountered

None. Every planned run gave the expected result at the first try.

## Not yet seen in a live run

- The `LOAD ENDED` path, the "container ended before the stop" path, the HANG at load start (600 polls), the late-stop exit, and a container end with a status other than 1 or 2. Only the FAIL path of a check (run g) and the host trap (run t) ran live. The code paths are short, but plan 28-06 must not count them as proven.
- `CRASH_PLANT=snap<R>` in the stop mode (it ran only in the kill mode, 28-02 run e).
- The in-flight partial-write branch had no live match here either: no `+m` in any `matched=` field. In the stop mode `matched` is mostly hi (the started operation is there), sometimes hi-1.

## Deferred Issues

None.

## Known Stubs

None.

## For plan 28-04

- The round functions are separate now: `setup`, `load_round R` (reset, plan, mount, start the P load processes; it does not print `LOAD STARTED`), `check_round R` (with `--mode crashed`), `finish_round R`, `end_run`, `keep R`, `stop_all`, `snap_compare R`, `mnt`, `umnt`. The soak needs a clean-mode check: `check_round` passes `--mode crashed` and copies the store to `crashed/`, so the soak needs its own check step or a mode argument for `check_round`.
- `crash.sh` dispatches on `CMD` at the bottom (`kill`, `stop-round`, `stop-final`, `note`). `RM` is the run-mode name in the log name and the RESULT line (`kill` or `stop`); the soak uses `soak-<seed>.log` and `RESULT soak:`, so `copy_log` and the RESULT line need a case for it.
- The top-level checks reject any other command with exit 2. `crash-host.sh` accepts `crash kill` and `crash stop`; `run.sh soak` calls `crash-host.sh soak`, which the usage check rejects now.
- `crash-host.sh` has `run_last NAME CMD...`: it runs one container in the background with `--rm`, waits for it and exits with its status. The kill mode uses it; the soak can use it too.
- Times that cross a container are epoch seconds (`run.t0`, `RT0`). The soak runs in one container, so `SECONDS` also works there.
- `load_round` starts the load with no `--stop-file`; the soak needs `--stop-file` for a clean stop at an operation boundary.

## For plans 28-05 and 28-06

- The 600 polls for `LOAD STARTED` also cover the cargo build of each round container. With a warm build (here) the first container needs about 50 s. On a cold CI runner the build can take more than 600 s (the build limit is 2400 s), so plan 28-05 should build once before the round loop, or allow more polls for the first container.
- The 50-round stop run needs about 75 min here (see the estimates); a limit of 150 min is two times that.
- **A possible cut journal record in the stop mode (not seen).** In the kill mode the load processes exit by themselves, so each journal ends on a full record. `docker kill` ends them at any point. `crash_load` writes each record with one `write_all` of the full line (`journal.rs`, `Writer::line`). But Linux can end a write that crosses a 4 KiB page boundary at that boundary when SIGKILL comes, and `journal::parse` rejects a journal whose last record has no line end. Then `check` exits 2, and the round fails with `check p<I>: input error (status 2)` (the check output says `the last record has no line end`). This needs a record across a page boundary and the kill in that short time, so it is rare. The 13 checked stop rounds of runs f, g, h, l and f2 had 52 journals with no such case; the 50-round stop run has 200. If it happens, it is an oracle issue (rule 12), not a product bug: a cut last `S` record means that the operation did not start, and a cut `D` or `F` record only lowers what the check can claim. A fix would treat a cut last record as absent, with a unit test.

## Threat Flags

None. No network endpoint, no auth path. The host starts, kills and removes only containers with the prefix `slicefs-crash-<seed>-`. The new files (`round.env`, `load-ended`, `run.t0`) are on the named work volume.

## Self-Check: PASSED

- Files: `crash.sh`, `crash-host.sh`, `runs/gate-28-03.log` exist.
- Commits: 8898a20, fea847b are ancestors of HEAD.
- Gate log: no `rc=[1-9]` line, no host or scratch path.
