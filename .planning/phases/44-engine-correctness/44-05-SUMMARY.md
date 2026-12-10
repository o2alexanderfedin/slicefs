---
phase: 44-engine-correctness
plan: 05
subsystem: ci
tags: [ci, timeout, issues, close-out, "#174", "#313", "#325", "#356", "#170"]
requires: [44-01, 44-02, 44-03, 44-04]
provides:
  - "Linux job of ci.yml: comment states the measured source of timeout-minutes 30 (21.5 min, run 47541659624, 691 runs, 2026-11-15..2026-12-10)"
  - "#313, #174, #325, #356 closed with evidence; #170 mapped (stays open: slow-disk check)"
  - "New issues #421 (IN-06) and #422 (busy store: release, replay, commit)"
affects: [.github/workflows/ci.yml]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - .github/workflows/ci.yml
key-decisions:
  - "Limit stays 30 min: above the slowest green Linux job (21.5 min); no newer job was slower (59 runs since 2026-12-09, slowest 18.4 min)"
  - "#170 left open: its own close check (heavy write load on a really slow Linux disk) was not done by any Phase 44 PR"
  - "#313 limit (a) written as the code and design doc say: row 1 needs no machine id; only a restart (row 2) needs one"
requirements-completed: [CORR-05, CORR-06]
status: complete
commits: 1
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: d54e2bb640bc9e570e1cb17902ee12821ee05448
actuals:
  tokens: 216   # chars/4 of git diff 54f2c6f6..d54e2bb6 (864 chars)
  tasks: 2
  commits: 1
metrics:
  completed: 2026-12-10
---

# Phase 44 Plan 05: CI limit source and Phase 44 issue close-out Summary

The Linux job of `ci.yml` keeps `timeout-minutes: 30`; its comment now names the measured source (slowest green Linux job 21.5 min, run 47541659624, 691 successful runs from 2026-11-15 to 2026-12-10). #313, #174, #325 and #356 are closed with their evidence; #170 has a full mapping comment and stays open; two follow-up issues hold the items that stay open.

## PR

- PR #420 into `develop`, branch `feature/44-05-ci-limit`, head `d54e2bb640bc9e570e1cb17902ee12821ee05448`. https://github.com/o2alexanderfedin/slicefs/pull/420
- Commit `d54e2bb6` ci(44-05): state the measured source of the Linux job limit (#174).
- No crash gate (CI config only, per plan).

## Re-measure (Task 1)

- Successful `ci.yml` runs created on or after 2026-12-09: 59. Slowest Linux job: 18.4 min (run 48517316018). No job above 21.5 min, none above 25 min, so no issue was needed.
- Window count: 691 successful `ci.yml` runs from 2026-11-15T20:27Z to 2026-12-10T09:42Z.
- Run 47541659624 re-checked: Linux job 16:22:40 to 16:44:11 on 2026-12-05 = 21.5 min.

## #313 evidence (Task 2)

- Local: `cargo test -p storage-engine --test takeover` on a worktree at `origin/develop` `54f2c6f6` (all Phase 44 merges) plus the ci.yml change: `test result: ok. 29 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.00s`; both `same_host_remount_after_a_crash_is_fast ... ok` and `a_restart_is_taken_over_on_a_dir_home ... ok`.
- CI: run 48279780999 (push, develop, `480b1400`, success) and the newer run 48517256242 (push, develop, `cd7c8568`, success; `d222d18e` = #411 merge is an ancestor). The macOS log of 48517256242 has `test same_host_remount_after_a_crash_is_fast ... ok`.

## Crash runs used as evidence (merged heads)

| PR | Issue | Merged head | crash.yml run | Result |
|----|-------|-------------|---------------|--------|
| #406 | #325 | d202cb52 | 48420507966 | success (kill + stop jobs) |
| #409 | #356 | e4d26990 | 48448183124 | success |
| #408 | #174 | ca10b57e | 48449928801 | success |
| #411 | #174 | dc5fd55b | 48500656272 | success |

Note: the 44-04 SUMMARY records run 48462605597 on `e618a496`; that run is a failure on an older head. The merged head `dc5fd55b` has the green run 48500656272. The 44-03 SUMMARY run 48438624213 is on `d59f1725`, not the merged head `ca10b57e` (green run 48449928801).

## Comment URLs

- #313: https://github.com/o2alexanderfedin/slicefs/issues/313#issuecomment-7583898476 (closed)
- #174: https://github.com/o2alexanderfedin/slicefs/issues/174#issuecomment-7583910141 (closed)
- #170: https://github.com/o2alexanderfedin/slicefs/issues/170#issuecomment-7583916194 (open)
- #325: https://github.com/o2alexanderfedin/slicefs/issues/325#issuecomment-7583927575 (closed)
- #356: https://github.com/o2alexanderfedin/slicefs/issues/356#issuecomment-7583929108 (closed)

## New issues

- #421 "Reply-after-locks scan cannot see a reply inside a serve closure" (IN-06, plus the `done` closures of `retry_or_park` added by #411). Label enhancement.
- #422 "Busy store: release, write-log replay and commit do not try again" (first title "... still give EIO"; title and body corrected after a code check: replay `Flush` records do retry via `handle_flush`; `Write` and `Release` records, `handle_release` and commit do not). Label bug.

## #170: unmapped / open item

Every item is mapped in the comment. #170 stays open because of its own close check from the earlier comment: a heavy write load on a really slow Linux disk (real HDD, network disk or busy shared disk) with no EIO on write or fsync and no "did not end in time" line. No Phase 44 PR did this check.

## Verification

- `awk '/^  linux:/,/^  macos:/' .github/workflows/ci.yml | grep -c "timeout-minutes: 30"` = 1
- `awk '/^  linux:/,/^  macos:/' .github/workflows/ci.yml | grep -c "47541659624"` = 1
- `awk '/^  macos:/,/^  release-scripts:/' .github/workflows/ci.yml | grep -c "timeout-minutes: 30"` = 1 (see deviation 2)
- `git log -1 --format=%B` has "21.5" and "47541659624"
- `gh pr list --head feature/44-05-ci-limit --base develop --json number --jq length` = 1
- Issues 313, 174, 325, 356: CLOSED
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`
- `scripts/storage-inventory.sh --gate`: not run (no change under crates/)
- PR #420 checks at report time: Release scripts success; Linux and macOS in progress (not waited for, not re-run).

## Deviations from Plan

1. **Branch name** `feature/44-05-ci-limit` instead of `chore/44-05-ci-limit`: the owner exec rules prescribe `feature/<PLAN>-<slug>`. The verify command was run with the real branch name.
2. **macOS guard check bound.** `awk '/^  macos:/,0' ... | grep -c "timeout-minutes: 30"` now prints 2, because the job `release-scripts` (commit cc6dd087, Phase 50-01) was added after the plan baseline with its own `timeout-minutes: 30`. The check bounded to the macos job (`/^  macos:/,/^  release-scripts:/`) prints 1; the macos job is unchanged.
3. **#313 limit (a) corrected.** The plan Facts said rows 1 and 2 both need a machine id. The design doc (`docs/design/storage-many-writers.md`, row 1: "No machine id is necessary") and the test body (`same_host_remount_after_a_crash_is_fast` uses a host with no machine id) say row 1 needs only a boot id. The comment states: only a restart (row 2) needs a machine id; without one a restart waits `expire`.
4. **Crash run ids for #174** taken from the merged heads, not from the 44-03 / 44-04 SUMMARYs (see the table above).
5. **#170 not closed** (plan allows this): the slow-disk close check is open.
6. **Plain-English pass.** The `af:plain` skill (and `writing-plainly`) was loaded once; all PR, issue and comment texts were written under its STE rules, with no separate rewrite pass for each text.
7. **Public text corrected after posting** (all via edit, same URLs): #174 comment (the crash-run sentence now names PRs #408 and #411 only, and says PR #420 is open; the #422 row says which replay records do not retry); #170 comment (the "next steps" row says PR #278 found the cause in another way and the seed run was not repeated; the docs row quotes what `limits.md` says); #422 title and body (see New issues). Rounds of all four crash runs were confirmed from their logs: `inputs ok: rounds=50`; kill and stop jobs both `success`.
8. STATE.md, ROADMAP.md, REQUIREMENTS.md not updated and no docs commit: forbidden by the owner rules and plan rule 1. This SUMMARY is written in the main checkout and not committed.

## Known Stubs

None.

## Self-Check: PASSED

- `.github/workflows/ci.yml` change is in commit d54e2bb6 (on `origin/feature/44-05-ci-limit`).
- PR #420 exists; issues #421 and #422 exist; #313, #174, #325, #356 are CLOSED.
