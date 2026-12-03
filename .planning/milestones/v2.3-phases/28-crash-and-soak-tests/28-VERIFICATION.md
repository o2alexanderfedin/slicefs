---
phase: 28-crash-and-soak-tests
verified: 2026-11-29T12:00:00Z
status: gaps_found
score: 4/5 must-haves verified
covered_files:
  - ".github/workflows/crash.yml"
  - ".planning/phases/28-crash-and-soak-tests/28-01-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/28-01-SUMMARY.md"
  - ".planning/phases/28-crash-and-soak-tests/28-02-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/28-02-SUMMARY.md"
  - ".planning/phases/28-crash-and-soak-tests/28-03-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/28-03-SUMMARY.md"
  - ".planning/phases/28-crash-and-soak-tests/28-04-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/28-04-SUMMARY.md"
  - ".planning/phases/28-crash-and-soak-tests/28-05-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/28-05-SUMMARY.md"
  - ".planning/phases/28-crash-and-soak-tests/28-06-PLAN.md"
  - ".planning/phases/28-crash-and-soak-tests/runs/crash/crash-kill-50.log"
  - ".planning/phases/28-crash-and-soak-tests/runs/crash/crash-stop-50.log"
  - ".planning/phases/28-crash-and-soak-tests/runs/soak/soak-2h.log"
  - "crates/slicefs-cli/examples/crash_load/check.rs"
  - "crates/slicefs-cli/examples/crash_load/content.rs"
  - "crates/slicefs-cli/examples/crash_load/journal.rs"
  - "crates/slicefs-cli/examples/crash_load/load.rs"
  - "crates/slicefs-cli/examples/crash_load/main.rs"
  - "crates/slicefs-cli/examples/crash_load/model.rs"
  - "docs/design/write-log.md"
  - "scripts/docker-linux-test/crash-host.sh"
  - "scripts/docker-linux-test/crash.sh"
  - "scripts/docker-linux-test/run.sh"
covered_digest: "v4:sha256:83a7e39e89e2cc6e47110a0184ca4236b7e744c4dd33237b3a705258c1a25624"
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "SC3 / CRSH-02: the test runs by hand and nightly on ci/** branches, not on each PR"
    status: partial
    reason: >-
      The schedule exists in .github/workflows/crash.yml (cron "17 2 * * *", checks out develop),
      but GitHub fires a schedule only from the default branch (main). crash.yml is not on main
      (GitHub API contents?ref=main returns 404; origin/main is 268 commits behind develop), and
      `gh run list --workflow crash.yml --event schedule` is empty. So no nightly run has
      happened and none can until develop is merged to main. The Actions "Run workflow" button
      also needs the file on the default branch. By hand through run.sh works; the ci/** push
      trigger works (run 46230116484 was a push run on ci/crash-28); not on PRs is true.
    artifacts:
      - path: ".github/workflows/crash.yml"
        issue: "present on develop only; not on the default branch, so the schedule is not live"
    missing:
      - "crash.yml on main (the release merge of develop to main)"
      - "one green scheduled (nightly) run of crash.yml"
audit_acknowledged:
  milestone: v2.3
  at: 2026-11-29
  status: gaps_found
---

# Phase 28: Crash and soak tests Verification Report

**Phase Goal:** Random crashes and long runs of a live mount on a prolly store show that synced data survives and that memory stays under its cap (#157)
**Verified:** 2026-11-29
**Status:** gaps_found (one partial gap: the nightly schedule is not live yet)
**Re-verification:** No, initial verification

## Goal Achievement

The core goal is met. The 50-round `kill -9` run, the 50-round container-stop run and the
2-hour soak all pass in CI, on store format 8, with the checks the roadmap asks for. The only
gap is the "nightly" part of CRSH-02: the schedule is configured but cannot fire yet.

### Observable Truths

| # | Truth (ROADMAP success criteria) | Status | Evidence |
|---|---|---|---|
| 1 | Docker Linux test: mixed load from several processes on a live mount of a prolly store, `kill -9` of the daemon at a random time, remount; checks: scrub exits 0, every fsynced file has its synced content, no content that was never written | VERIFIED (see deviation) | `crash.sh` `kill_round` (line 269ff): `kill -9 $MP` after a random `kill_after_ms` (3 to 75 s), remount, `crash_load check` per subtree, then `slicefs scrub` must exit 0 and print `Status : clean` (line 352-355). The load (`load.rs` WEIGHTS) has create, write, append, truncate, rename, unlink, mkdir, rmdir, fsync, fsyncdir from 4 processes. Check rule (`check.rs`): tree must equal model(k) for lo <= k <= hi (lo = last fsync reply), or model(hi-1) plus a prefix of the in-flight write; anything else fails. 45/45 `crash_load` unit tests pass now (run by the verifier), including `fail_when_a_synced_change_is_missing`, `fail_on_a_path_that_no_operation_made`, `fail_on_one_changed_byte`, `fail_on_a_size_that_no_operation_made`. `crash-kill-50.log`: `format: slicefs-store 8`, 50/50 round lines `result=PASS`, all `scrub=clean`, no failed check line. |
| 2 | A second mode stops the container instead, with the same checks | VERIFIED | `crash-host.sh` stop mode: a named container per round, `docker kill` (line 195), the check in the next container (`check_round`, shared with the kill mode). `crash-stop-50.log`: `mode=stop`, 50/50 PASS, all `scrub=clean`, `RESULT crash-stop: PASS rounds=50 time=4584s`. |
| 3 | N rounds with a recorded seed; a 50-round run passes; each run writes a short log (seed, rounds, result); runs by hand and nightly on `ci/**` branches, not on each PR | PARTIAL (gap) | Seed and rounds in the header (`base_seed=505c3ecb81c3cf9d rounds=50 ... dirty=no`), per-round seed, `RESULT` line: VERIFIED. 50-round kill and stop runs pass in CI run 46230116484 (`gh run view`: conclusion success, event push, branch `ci/crash-28`, rev `c25f268`). By hand: `run.sh crash kill|stop|soak`. Push on `main` and `ci/**`, no `pull_request` trigger: VERIFIED. Nightly: NOT LIVE. The cron is in `crash.yml`, but `crash.yml` is not on the default branch `main` (API 404), and there is no scheduled run. |
| 4 | Soak mode: same load for hours, periodic unmount and mount, VmHWM checked against the memory cap; a 2-hour run passes | VERIFIED | `crash.sh` `soak_cycle`: per 10-min cycle, mount and load, clean stop, clean check, clean unmount, VmHWM sampler until daemon exit, FAIL if no sample or `HWM > CAP`, scrub, stats. `soak-2h.log` (CI run 46304713880, success, branch `ci/soak/v2.3-debt`, rev `24406c5`): `soak_secs=7200 cycle_secs=600 cycles=12 cap_mib=512 dirty=no`, 12/12 cycles PASS, `vmhwm cycles=76,82,80,86,84,81,88,81,68,80,81,82 max=88 cap=512`, `RESULT soak: PASS cycles=12 time=7231s`. |
| 5 | `docs/design/write-log.md` has a "Crash tests" section: what the test checks and how to run it | VERIFIED (doc drift, warning) | Section at line 196 with subsections The load, The check rule, A round, The modes, The soak, How to run, How to re-run one round, Where the logs go, When it runs. Measured times match the logs (2154 s, 4584 s, 7231 s). Drift: see Anti-Patterns. |

**Score:** 4/5 truths verified (0 present, behavior-unverified)

**Deviation in truth 1 (snapshot):** the roadmap lists "snapshot" as part of the live mixed load.
`slicefs snapshot create` refuses a mounted store, so the driver takes an offline snapshot every
5 rounds and compares every earlier snapshot read-only in each later round (round 50 of both runs:
`snapshots=9/9`). This decision is recorded in `28-CONTEXT.md` (line 19, 34) and in the doc.
Live snapshots are listed as deferred there. I count truth 1 as verified because the product
cannot do a live snapshot. If the owner wants a formal record, add:

```yaml
overrides:
  - must_have: "mixed load (create, write in place, append, rename, unlink, fsync, snapshot) from several processes on a live mount"
    reason: "snapshot create needs an unmounted store; snapshots are taken offline every 5 rounds and compared in every later round (9/9)"
    accepted_by: "{owner}"
    accepted_at: "{ISO timestamp}"
```

**Override suggestion for the gap (if the owner accepts it until the release):**

```yaml
overrides:
  - must_have: "SC3 / CRSH-02: the test runs by hand and nightly on ci/** branches, not on each PR"
    reason: "the schedule is in crash.yml on develop; GitHub fires it only from main, which gets develop at the milestone release"
    accepted_by: "{owner}"
    accepted_at: "{ISO timestamp}"
```

### Required Artifacts

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `crates/slicefs-cli/examples/crash_load/` (6 files, 2126 lines) | load, journal, model, check rule, unit tests | VERIFIED | `verify.artifacts` 28-01: 7/7; 45 unit tests pass |
| `scripts/docker-linux-test/crash.sh` (660 lines) | in-container driver: kill rounds, check, soak | VERIFIED | used by `run.sh crash` and `run.sh soak` |
| `scripts/docker-linux-test/crash-host.sh` (204 lines) | host driver: seed, containers, stop mode, rev/code/dirty | VERIFIED | |
| `.github/workflows/crash.yml` (322 lines) | dispatch, push main and `ci/**`, nightly, soak on `ci/soak/**` | VERIFIED on develop; not on main | see gap |
| `runs/crash/crash-kill-50.log` | accepted 50-round kill run | VERIFIED | 50/50 PASS |
| `runs/crash/crash-stop-50.log` | accepted 50-round stop run | VERIFIED | 50/50 PASS |
| `runs/soak/soak-2h.log` | accepted 2-hour soak | VERIFIED | 12/12 PASS; plan 28-06 named `runs/crash/soak-2h.log`, the file is in `runs/soak/` |
| `runs/gate-28-06.log` | phase gate log of plan 28-06 | MISSING (info) | plan 28-06 was not run as a local plan; the long runs were done in CI (ROADMAP line). No roadmap criterion needs this log. |

`verify.artifacts`: 28-01 to 28-05 all pass; 28-06 2/4 (the two items above).
`verify.key-links`: all plans pass (11/11).

### Key Link Verification

| From | To | Via | Status | Details |
|---|---|---|---|---|
| `run.sh crash/soak` | `crash-host.sh` | case in run.sh | WIRED | doc and workflow call `run.sh crash kill` |
| `crash-host.sh` | `crash.sh` in the container | docker run | WIRED | |
| `crash.sh` | `crash_load run/check` | `$T run`, `$T check` | WIRED | |
| `crash.sh` | `slicefs scrub` | exit 0 and `Status : clean` | WIRED | lines 352-355, 574-577 |
| `crash.yml` | `run.sh crash kill/stop`, `run.sh soak` | job steps | WIRED | both CI runs green |
| run logs | `crash-host.sh` | `rev= code= dirty=` header | WIRED | `dirty=no` in all three logs |

### Data-Flow Trace (Level 4)

Not applicable (no rendered data). The evidence chain is: journal (`S`/`F`/`D`/`E` records,
synced before each op and after each fsync reply) -> model replay -> `check` against the real
tree after remount. Traced in `check.rs` and `journal.rs`.

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|---|---|---|---|
| Check rule accepts valid states and rejects missing synced data, foreign paths, wrong bytes, wrong sizes | `cargo test -q -p slicefs-cli --example crash_load` | 45 passed, 0 failed, 2.03 s | PASS |
| 50-round kill run | log `runs/crash/crash-kill-50.log` | 50 PASS, 35 rounds with `commits>0`, 2 rounds with an in-flight `+m` match, `RESULT crash-kill: PASS rounds=50` | PASS |
| 50-round stop run | log `runs/crash/crash-stop-50.log` | 50 PASS, 2 rounds with `+m`, `RESULT crash-stop: PASS rounds=50` | PASS |
| 2-hour soak | log `runs/soak/soak-2h.log` | 12 PASS, VmHWM max 88 MiB of 512 | PASS |
| CI runs are real and green | `gh run view 46230116484`, `gh run view 46304713880` | both `conclusion: success` | PASS |
| Nightly runs | `gh run list --workflow crash.yml --event schedule` | `[]` | FAIL (gap) |

The crash and soak runs were not re-run (each takes hours; rule of the task).

### Probe Execution

No `scripts/*/tests/probe-*.sh` declared for this phase. Step skipped.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|---|---|---|---|---|
| CRSH-01 | 28-01, 28-03 (runs in 28-06/CI) | Mixed load from several processes on a live mount, `kill -9` at a random time (and a container-stop mode), remount; scrub exits 0, fsynced content present, no content never written | SATISFIED | `crash.sh` kill_round and check_round; `crash-host.sh` stop mode; `check.rs` rule and 45 passing unit tests; kill and stop logs 50/50 PASS with `scrub=clean`, store format 8. Snapshot is offline between rounds (product limit, recorded in 28-CONTEXT). |
| CRSH-02 | 28-02, 28-05 (runs in 28-06/CI) | N rounds with a recorded seed; a 50-round run passes; short log (seed, rounds, result); by hand and nightly on `ci/**`, not on every PR | PARTIAL (BLOCKED on nightly) | Seed, rounds, result in logs; 50-round runs pass (CI run 46230116484); by hand via `run.sh`; push on `ci/**`; no PR trigger. Not satisfied: the nightly schedule cannot fire, because `crash.yml` is not on the default branch `main`; no scheduled run exists. |
| CRSH-03 | 28-04 (run in 28-06/CI) | Soak for hours with periodic unmount and mount; VmHWM against the memory cap; a 2-hour run passes | SATISFIED | `soak_cycle` in `crash.sh`; `soak-2h.log` CI run 46304713880: 12 cycles, VmHWM 68-88 MiB, cap 512, PASS, `dirty=no` |
| CRSH-04 | 28-05 | "Crash tests" section in `docs/design/write-log.md`: what it checks and how to run it | SATISFIED (with doc drift) | Section at line 196; checks and run steps present; measured times match the logs. Small drift listed below. |

No orphaned requirements: REQUIREMENTS.md maps only CRSH-01 to CRSH-04 to Phase 28.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| `crash_load/*.rs`, `crash.sh`, `crash-host.sh`, `crash.yml` | - | TBD / FIXME / XXX | none found | - |
| `docs/design/write-log.md` | ~472 | "When it runs" says a push of only `.planning/` or Markdown changes does not start a run; `crash.yml` has no path filter (its header says so, commit edb2745) | WARNING | doc is out of date with the workflow |
| `docs/design/write-log.md` | ~478 | "The soak runs only by hand"; `crash.yml` also runs the soak on a push to `ci/soak/**` (that is how run 46304713880 ran) | WARNING | doc is out of date |
| `docs/design/write-log.md` | ~465 | "The accepted logs of Phase 28 are in `runs/crash/` (plan 28-06 makes them)"; the soak log is in `runs/soak/`, and plan 28-06 was replaced by CI runs | INFO | stale pointer |
| `docs/design/write-log.md` | ~262 | "one round of the kill mode ... matched a `+m` value"; the kill log has 2 such rounds | INFO | count is wrong |
| run logs | header | kill/stop ran on `code=8a3d784` (rev c25f268); the soak on `code=f09da7a` (rev 24406c5). Later code (for example b84931c, the .idx window read at store open) is covered only by the soak. Plan 28-06 wanted all three on one final code hash. | INFO | no roadmap criterion needs one hash; later chunk-store changes (#207) are out of this phase |
| planted-fail Docker runs | - | the negative-control Docker runs (`CRASH_PLANT`) are claimed only in 28-01/28-03 SUMMARY text; no log is kept | INFO | the oracle negatives are covered by the passing unit tests |

### Human Verification Required

None for the verified truths. The gap needs an owner action (merge develop to main at the
release), then one scheduled run should be checked.

### Gaps Summary

One partial gap, in CRSH-02 / SC3: the nightly run. The schedule is written in `crash.yml`, but
GitHub runs a schedule only from the default branch, and `crash.yml` is not on `main` yet.
No nightly run has happened. The fix is not code: merge develop to main (the milestone release),
then confirm one green scheduled run. If the owner accepts this until the release, add the
override above, and the phase passes.

No later phase of the milestone covers this (Phases 29 and 30 are done and are about scrub and
the limits page), so it is not deferred.

The doc drift in "When it runs" is a warning for CRSH-04, not a blocker: the section still says
what the test checks and how to run it.

---

_Verified: 2026-11-29_
_Verifier: Claude (gsd-verifier)_
