---
phase: 28-crash-and-soak-tests
plan: 05
subsystem: testing
tags: [ci, github-actions, crash-test, soak, docs]
status: complete

requires:
  - phase: 28-04
    provides: "the final crash.sh and crash-host.sh (kill, stop, soak), the cut-record rule of crash_load"
provides:
  - ".github/workflows/crash.yml: kill, stop and soak jobs; push to main and ci/**, nightly on develop, dispatch"
  - "docs/design/write-log.md: the section ## Crash tests (CRSH-04)"
  - "runs/gate-28-05.log"
affects: [28-06]

actuals:
  tokens: 11300   # chars/4 of the diff from plan_head_before, this SUMMARY included
  tasks: 3
  commits: 6
plan_head_before: ace0e9463122b3837a2521a7303fa36ce166d90c
plan_head_after: (the commit of this SUMMARY update; 6 commits from plan_head_before, both SUMMARY commits included)

tech-stack:
  added: []
  patterns:
    - "A build step before the test runs the same two cargo calls as crash.sh, so the test container builds nothing"
    - "Workflow inputs only through step env, checked by a bash regex step first in each job"

key-files:
  created:
    - .github/workflows/crash.yml
    - .planning/phases/28-crash-and-soak-tests/runs/gate-28-05.log
  modified:
    - docs/design/write-log.md

key-decisions:
  - "The cold-build risk of the stop mode is fixed in the workflow (a build step), not in the scripts; no tested code changed"
  - "No env override of the 60 s step limits; they stay fixed in crash.sh"
  - "Time limits: kill 100 min, stop 200 min, soak 360 min"
  - "paths-ignore .planning/** and **/*.md on push; rounds 1 to 50, soak hours 1 to 5"

requirements-completed: [CRSH-04]

duration: 35min
completed: 2026-11-28
---

# Phase 28 Plan 05: crash.yml and the Crash tests doc Summary

**`.github/workflows/crash.yml` runs the kill and the stop mode (50 rounds each) on a push to `main` or `ci/**` and each night on `develop`. It also runs any mode, or the soak, by hand. A build step runs before the test, so a cold build on a runner does not use up the 600 s wait of the stop mode. `docs/design/write-log.md` has a "Crash tests" section with the check rule, what neither mode tests, the soak, the settings, how to re-run one round, the logs and the CI schedule. No file of the tested code changed.**

## Performance

- **Duration:** about 35 min
- **Tasks:** 3 of 3
- **Files:** 3 (2 new, 1 changed)

## Accomplishments

- `crash.yml`:
  - Triggers: `workflow_dispatch` (`mode`: both, kill, stop, soak; `rounds`, default `"50"`; `seed`, default empty; `soak_hours`, default `"2"`), `push` to `main` and `"ci/**"` with `paths-ignore: [".planning/**", "**/*.md"]`, and `schedule` `17 2 * * *`. No `pull_request`.
  - `permissions: contents: read`. Only `actions/checkout@v4`, `actions/cache@v4` and `actions/upload-artifact@v4`.
  - Three jobs with job-level `if:` conditions: `kill` and `stop` (not dispatch, or dispatch with `both` or that mode) and `soak` (dispatch with `soak` only). The jobs are written out in full, with no YAML anchors.
  - Each job: the input check step first (`IN_ROUNDS`, `IN_SEED`, `IN_HOURS` from step env; the seed must be empty or `^[0-9a-f]{16}$`, the rounds `1` to `50`, the hours `1` to `5`, with no leading zero; else exit 2). Then checkout (`ref: develop` on `schedule`) and the cache (`linux-crash-<job>-<hash>-<sha>`, with the restore keys of the plan). Then the build step, the run step (`CRASH_OUT: ${{ runner.temp }}/crash-out`, `CRASH_SEED` only when set, `CRASH_ROUNDS` = input or 50, `SOAK_SECS` = hours x 3600, and `set -o pipefail; run.sh ... | tee`). Then a `chown` of the output, the upload (`crash-kill-<attempt>`, `crash-stop-<attempt>`, `soak-<attempt>`, `if: always()`) and the cache prepare step of `ci.yml`.
  - Job env: `SLICEFS_TARGET_VOL`, `SLICEFS_CARGO_VOL`, `CARGO_INCREMENTAL: "0"` as in `ci.yml`, plus `CRASH_WORK_VOL: /home/runner/crash-work`. No `SLICEFS_WORKERS`.
- The "Crash tests" section of `docs/design/write-log.md` (after "## Tests"). It has these subsections: the parts, the load, the check rule, a round, the modes (with the page-cache statement and the four result kinds), the soak, how to run (the commands, the settings table, the exit status, the time table marked as estimates), how to re-run one round (with a `docker run` shell for a kept store), where the logs go, and when it runs.

## Task Commits

1. **Task 1: crash.yml** - `a434479` (ci)
2. **Task 2: the Crash tests section** - `787dd13` (docs)
3. **Task 3: gate log** - `0a8c8e1` (docs)
4. **SUMMARY** - `4b2e10b` (docs)
5. **Doc fix after review** - `c850ed2` (docs): the full `crash_load check` flags of a replay, the mount in the background, "when hi > lo" for the first part of a write, and the pass-through of `CARGO_INCREMENTAL` and `CARGO_BUILD_JOBS`. The gate log was written again on this tree (same result).
6. **SUMMARY update** - the last commit (docs)

## Time limits (Task 1 step 6)

| Job | Source | Formula | Value |
|-----|--------|---------|-------|
| kill | 28-02 run k, longest round 57 s | 50 x 57 s = 47.5 min, x 2 = 95, up to 10 min | 100 min |
| stop | 28-03 run l, longest round 119 s | 50 x 119 s = 99 min, x 2 = 198, up to 10 min | 200 min |
| soak | 28-04 run m, about 604 s per cycle | the GitHub maximum; 5 h = 30 x 604 s = 302 min plus the build | 360 min |

The values come from a 32-CPU host with a warm build. The cold build of a first run sits in the margin (the build step has its own limit of 50 min). Plan 28-06 replaces the kill and the stop value with values from the accepted logs.

## Checks run

- `ruby -ryaml` parse of `crash.yml`: `yaml-ok`. actionlint is not on the host, so it did not run.
- The token checks of Task 1: no `missing` line. `pull_request` lines: 0. `${{ inputs.` outside env and `if:` lines: 0.
- The input check logic with test values under `/bin/bash` 3.2 and bash 5: empty and `0123456789abcdef` pass; upper-case hex, a short seed, rounds `0`, `51`, `07`, `1;rm` and hours `0`, `6` and `"1 "` are refused.
- The build step command, run once by hand in Docker with the default volumes (`slicefs-target`, `slicefs-cargo`): exit 0 in 21 s, and both `/target/release/slicefs` and `/target/release/examples/crash_load` were there. No mount.
- After it, a fresh container with the env of `DOPT` (`CARGO_TARGET_DIR`, `CARGO_INCREMENTAL=0`, `CARGO_BUILD_JOBS`) ran the two cargo calls of `build_wait` in `/src`: 0.12 s and 0.08 s, and a third call without `-q` showed no `Compiling` line. So the build in the test container is a no-op after the build step. This is on the host; the first CI run should show the same.
- The doc facts of the load and the check rule were checked against the tool source (`load.rs`: `SYNC_EVERY` 20, `MAX_FILE` 8 MiB, writes up to 4 MiB, 30 % of tags from `POOL` 16; the bucket starts with 8 MiB; `check.rs`: ENOTCONN 107, ECONNABORTED 103, the first part of a write only for hi with hi - 1 >= lo) and against the 28-01 decisions.
- The replay procedure of the doc (a shell, a mount of a copy of `store-crashed`, `crash_load check`) was not run in this plan: no round failed, so there is no kept store.
- The doc checks of Task 2: one `## Crash tests` heading, no `missing` token, 0 lines with `/Users/` or `/home/`.
- The names check (Task 3): the doc section and `crash.yml` use only names that `crash-host.sh` has, and the doc names all 17 `CRASH_*` and `SOAK_*` names of `crash-host.sh`. `CRASH_REV`, `CRASH_CODE`, `CRASH_DIRTY` and `CRASH_KEEP` are named as set by the host.
- `/bin/bash -n` on `run.sh` and `crash-host.sh`: rc=0.
- Tested code unchanged: `git diff --name-only <merge-base>..HEAD -- crates vendor Cargo.toml Cargo.lock crash.sh crash-host.sh` prints nothing.
- `cargo test --workspace` and clippy: skipped (no change under `crates/`, rule 9). shellcheck: not available.
- The gate log has no `rc=[1-9]` line and no host or scratch path.

## Decisions Made

Recorded under rule 15 (reversible):

- **Cold build (the point from 28-03):** a build step in each job runs the two cargo calls of `build_wait` in `crash.sh` (rule 18: two calls, never one), with the same `/src`, `/target` and registry mounts and the same `CARGO_TARGET_DIR` and `CARGO_INCREMENTAL`. The cargo build in each test container then has nothing to do, and the 600 polls of the stop mode cover only the 45 s wait and the check. This keeps the scripts as they are, so no smoke run was needed and the code hash did not change. Only the stop mode needs it, but it is in all three jobs, so the time of the test step never includes the build.
- **Step limits:** no env override. The `LIM_*` values are fixed at 60 s (120 s for the soak stop and unmount) in `crash.sh`. The measured values are 30 times or more below them. An override for CI would change the tested code, and rule 12.6 forbids a raise to hide a finding. If a CI run gives a HANG, that is a finding to look at, not a limit to raise.
- **Input names:** `IN_ROUNDS`, `IN_SEED`, `IN_HOURS`. A name like `IN_SOAK_HOURS` would contain `SOAK_HOURS` and fail the names check.
- **Seed check:** lower-case hex only, as `crash-host.sh` accepts.
- **Rounds and hours:** no leading zero, the same as `num` in the scripts. Empty is accepted (push and schedule have no inputs).
- **Artifact names** carry `github.run_attempt`, so a re-run of a job does not hit a name that exists.
- **`chown` before the upload:** the containers write `CRASH_OUT` as root, and `failed-r<R>/` has `cp -a` copies of the store.
- **`paths-ignore`** `.planning/**` and `**/*.md` on push, as in `macos-mounts.yml` (plan discretion choice).
- **Input limits** rounds 1 to 50 and soak hours 1 to 5 (plan discretion choice).
- **Cron** `17 2 * * *` (02:17 UTC).
- **Doc replay command:** `run.sh` has no shell case, so the doc gives the `docker run` options of `run.sh`, with the output folder at `/out` and `unshare -m --propagation private bash`. It says to wait until the container is 45 s old and to mount a copy of `store-crashed`.

## Deviations from Plan

- **The build step** is an addition to the steps of Task 1 step 5. It comes from the 28-03 note (cold build inside the 600 polls). It uses only `docker` commands in the workflow, so it adds no action and changes no script.
- **The `chown` step** before the upload is an addition, so that the upload can read root-owned files.
- **The input check step** is the first step of each job, before checkout. It needs no repo files.
- Otherwise, the plan was executed as written.

### Other notes

- **Commit guard:** the generic executor guard allows only `agent-*` branches in a worktree. As in 28-01 to 28-04, this plan committed on `exec/28-05`, the branch that rule 1 assigns. The protected-branch and detached-HEAD checks passed.
- STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (the orchestrator asked for that). `requirements-completed` lists only CRSH-04 (the doc; its times are marked estimates). CRSH-02 stays open: the workflow has not run yet, and the 50-round logs are plan 28-06.

## Open items (owner steps)

1. **The first run of `crash.yml`.** Executors do not push, so the workflow has not run yet. Run it once by hand (Actions, "Crash tests", "Run workflow") or push a branch named `ci/<anything>` (this also starts `macos-mounts.yml`). Check in that run: that the test step builds nothing (the build step ran before it), the build step time, the time of the test step against 100 and 200 min, the `du` line of the cache step, and that the artifact has the run log.
2. **The nightly run** starts only when `crash.yml` is on `main` (the next release). It runs the scripts of `develop`, so they must be on `develop` too.
3. **Cache space:** each job saves its own cache key per commit (three keys per run, plus the key of `ci.yml`). Watch that the cache does not push out the cache of `ci.yml`.

## Issues Encountered

- The first form of the gate script ran in zsh, so `PIPESTATUS` was empty and the names did not split. It ran again under `bash`, and the gate log was written from that run. No file was committed from the first form.

## Known Stubs

- The time table of the doc ("The usual time of each run") and the `timeout-minutes` of the kill and the stop job are estimates. They are marked as estimates, and plan 28-06 puts in the values of the accepted logs. This is planned, not a gap.

## For plan 28-06

- Replace the kill (100 min) and stop (200 min) `timeout-minutes` and the three rows of the time table in the doc with values from the accepted logs (rule 11 allows this after the runs: neither file is in the code hash). Keep the comment above each value: the source and the formula (twice the run time, up to 10 min, at least 60 and at most 360).
- The accepted runs on the host need no build step. They use `run.sh` as before; the build in the container is warm after the first run.
- The doc says the accepted logs are in `runs/crash/` (`crash-kill-50.log`, `crash-stop-50.log`, `soak-2h.log`).
- If the 50-round logs show a `+m` value in `matched=`, the doc's "Known gap" paragraph is no longer true: remove or change it.
- If a stop round shows a `NOTE p<I>:` line, the doc already says it is expected.
- On the first CI run, watch the slowest steps of round 50 (scrub and gc on the larger store) against the 60 s limit. A HANG there is a finding (rule 12), not a reason to raise the limit.

## Threat Flags

None new. T-28-13: the inputs reach the shell only through step env, and the check step accepts only the given forms (the grep shows `${{ inputs.` only in env and `if:` lines). T-28-14: `contents: read`, no secrets, only the three `@v4` actions. T-28-16: no home path in the doc; the gate log went through the `sed` of rule 10.

## Self-Check: PASSED

- Files: `.github/workflows/crash.yml`, `docs/design/write-log.md`, `runs/gate-28-05.log` exist.
- Commits: a434479, 787dd13, 0a8c8e1, 4b2e10b, c850ed2 are ancestors of HEAD.
- Gate log: no `rc=[1-9]` line, no host or scratch path.
