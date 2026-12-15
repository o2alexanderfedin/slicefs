---
phase: 51-distribution-and-the-real-release
plan: 11
subsystem: release
tags: [release, homebrew, tap, issues, planning, rel-06, rel-07]
status: complete
requires: [51-10]
provides:
  - Formula/slicefs.rb of v2.6.0 on main (PR #617 into develop, PR #618 into main, merge commit 2aaef965)
  - the tap check on main by the full repository URL (run 49438807621, all 8 jobs success)
  - "#178 closed with its 16 sub-issues; #191 open and out of #178; #162 and #163 closed as duplicates"
  - Phase 50 and Phase 51 complete in ROADMAP.md, REQUIREMENTS.md and STATE.md
affects: [v2.6 milestone close, next milestone (#156)]
tech-stack:
  added: []
  patterns: [the executor prepares the closing comments; the orchestrator closes the issues]
key-files:
  created:
    - Formula/slicefs.rb
    - .planning/phases/51-distribution-and-the-real-release/51-11-SUMMARY.md
  modified:
    - README.md
    - docs/design/release-pipeline.md
    - .planning/milestones/v2.5-phases/42-reference-s3-backend/42-VERIFICATION.md
    - .planning/REQUIREMENTS.md
    - .planning/ROADMAP.md
    - .planning/STATE.md
decisions:
  - "Owner decision 2026-12-14: v2.6.0 (store format 11) is the base; each later release reads older formats or converts them (#156, the first item of the next milestone)"
  - "Owner decision 2026-12-14: tag ruleset 29175082 is disabled with no bypass actors; it stays off until the owner enables it"
metrics:
  completed: 2026-12-14
estimate:
  tokens: 85000
  tasks: 4
actuals:
  tokens: 9000     # chars/4 over the planning files of this PR; the formula, README and 42-VERIFICATION changes are in PR #617
  tasks: 4
  commits: 2       # this PR (planning/51-close); PR #617 had cb6f70f1 and deedca1a
plan_head_before: b0d317f02cc8b22dfb19627c87a566c6d9231c2d
plan_head_after: see the PR head (this file is in the second commit of the PR)
requirements-completed: [REL-06, REL-07, REL-01, REL-02, REL-03, REL-04, REL-05, DOCF-01]
---

# Phase 51 Plan 11: Homebrew formula on main, tap check and release records Summary

The Homebrew formula of v2.6.0 is on `main`. The tap command with the full repository URL installs v2.6.0 on four runners. #178 and its 16 sub-issues are closed with evidence comments. #191 stays open. Phase 50 and Phase 51 are complete in the planning files.

## Source of each fact

- "read back": an executor read it again on 2026-12-14 with `gh` or `git` (read-only).
- "record": from the record of the orchestrator or of an earlier executor; not read again.

Times from GitHub are UTC. The local date is 2026-12-14.

## Task 1: the formula and the README lines (PR #617)

- `Formula/slicefs.rb` is made by `formula.sh make v2.6.0` from the published `SHA256SUMS` (commit `cb6f70f1`, record).
- `formula.sh verify Formula/slicefs.rb`: `FORMULA ok urls=3` (record, also in 51-10-SUMMARY.md).
- `README.md` says that v2.6.0 is the first published release. `docs/design/release-pipeline.md` records the HTTP 422 on the bypass and the disabled ruleset (commit `cb6f70f1`, record).
- PR #617 merged into `develop` as `b0d317f0` at 2026-12-15T01:04:08Z (read back).
- PR check `brew-install.yml`, run 49432161684 on head `99ad1960`, conclusion success (read back). Lines of the job `tap`:

```
tap-macos-latest     BREW ok mode=tap os=Darwin arch=arm64 version=v2.6.0
tap-macos-15-intel   BREW ok mode=tap os=Darwin arch=x86_64 version=v2.6.0
tap-ubuntu-24.04     BREW ok mode=tap os=Linux arch=x86_64 version=v2.6.0
tap-ubuntu-24.04-arm BREW ok mode=tap os=Linux arch=aarch64 version=v2.6.0
```

## Task 2: the second merge into main and the ruleset

- PR #618 ("Release v2.6.0: the Homebrew formula on main"), base `main`, state MERGED at 2026-12-15T01:30:17Z (read back).
- Merge commit `2aaef9655b243801782a5c60550201e79c4b24af`, parents `c257befd` (the old `main`) and `b0d317f0` (`develop`): a merge commit (read back).
- `git cat-file -e origin/main:Formula/slicefs.rb`: exit 0 (read back).
- No e-mail address on `main`: `git grep` found 0 files (record).
- Ruleset 29175082 after the release: `{"enforcement":"disabled","bypass_actors":[]}` (read back). See Deviation 1.

## Task 3: the tap check on main (V-4) and the planning records

- Command (record): `gh workflow run brew-install.yml --ref main -f source=github`, started by the orchestrator.
- Run 49438807621: event `workflow_dispatch`, branch `main`, head `2aaef965`, conclusion success. All 8 jobs success: `mechanics` and `tap` on `macos-latest`, `macos-15-intel`, `ubuntu-24.04` and `ubuntu-24.04-arm` (read back).
- Lines of the job `tap`, step "Install from the tap" (read back):

```
tap-macos-latest     2026-12-15T01:30:54Z BREW ok mode=tap os=Darwin arch=arm64 version=v2.6.0
tap-macos-15-intel   2026-12-15T01:32:07Z BREW ok mode=tap os=Darwin arch=x86_64 version=v2.6.0
tap-ubuntu-24.04     2026-12-15T01:31:07Z BREW ok mode=tap os=Linux arch=x86_64 version=v2.6.0
tap-ubuntu-24.04-arm 2026-12-15T01:31:08Z BREW ok mode=tap os=Linux arch=aarch64 version=v2.6.0
```

- `42-VERIFICATION.md`: the "on main" part of criterion 2 is met with run 49412911126 on `c257befd`, with its four jobs and counts (commit `deedca1a`, PR #617, read back).
- Planning records in this PR (branch `planning/51-close`):
  - `REQUIREMENTS.md`: REL-01 to REL-07 and DOCF-01 checked and "Complete". `50-VERIFICATION.md` has `status: passed`, 5 of 5 criteria; the publish step of criterion 4 ran in 51-10. No v2.6 requirement is "Pending" now.
  - `ROADMAP.md`: Phase 50 and Phase 51 checked, their plan lists checked, progress rows "6/6 Complete 2026-12-14" and "11/11 Complete 2026-12-14". The milestone lines stay for the milestone close.
  - `STATE.md`: all 8 phases and 93 plans complete, 100%; next step is the milestone audit and close; #156 is the first item of the next milestone; the two closed Phase 51 notes are marked closed; the ruleset note is added.

## Task 4: closed issues (orchestrator)

State and closing comment of each issue (read back):

| Issue | State | Closing comment |
|---|---|---|
| #179 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/179#issuecomment-7719217052 |
| #180 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/180#issuecomment-7719217839 |
| #181 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/181#issuecomment-7719218565 |
| #182 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/182#issuecomment-7719219378 |
| #183 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/183#issuecomment-7719220086 |
| #184 | CLOSED, completed (closed before this plan) | - |
| #185 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/185#issuecomment-7719220797 |
| #186 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/186#issuecomment-7719221589 |
| #187 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/187#issuecomment-7719222432 |
| #188 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/188#issuecomment-7719223678 |
| #189 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/189#issuecomment-7719224506 |
| #190 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/190#issuecomment-7719225085 |
| #192 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/192#issuecomment-7720048598 |
| #193 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/193#issuecomment-7719225864 |
| #194 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/194#issuecomment-7719226605 |
| #195 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/195#issuecomment-7719227346 |
| #178 | CLOSED, completed | https://github.com/o2alexanderfedin/slicefs/issues/178#issuecomment-7720049431 |
| #162 | CLOSED, duplicate of #178 | https://github.com/o2alexanderfedin/slicefs/issues/162#issuecomment-7719228684 |
| #163 | CLOSED, duplicate of #192 | https://github.com/o2alexanderfedin/slicefs/issues/163#issuecomment-7720050670 |
| #462 | CLOSED, completed (closed before this plan) | - |
| #191 | OPEN (deferred until 2027-11-18) | - |

- Sub-issues of #178 now: `[179,180,181,182,183,184,185,186,187,188,189,190,192,193,194,195]`. #191 is not in the list (read back). The output of the DELETE call is with the orchestrator (record).
- #156 is open with the new title "Store format 11 (v2.6.0) is the base: later releases read it or convert it" and an owner-decision comment: https://github.com/o2alexanderfedin/slicefs/issues/156#issuecomment-7720062641 (read back).
- GHCR package `slicefs` is public: the anonymous token request gave HTTP 200 and the manifest request for `v2.6.0` gave HTTP 200 (2026-12-14, record). This closes the open owner step Q-3 of 51-10.

## Planning PR

- Branch `planning/51-close`, PR into `develop`: see the PR number in the final report of this plan. Merge SHA: not merged; the orchestrator merges.

## Deviations from Plan

**1. [Owner decision] The tag ruleset is disabled, not kept with a bypass**
- **Found during:** 51-09 Task 4, recorded here for Task 2.
- **Issue:** The plan expected `Q-2-after: keep` with one bypass actor (the GitHub Actions app). GitHub refused that bypass actor on a personal-account repository (HTTP 422).
- **Result:** The owner disabled ruleset 29175082 on 2026-12-14. It has no bypass actors and stays off until the owner enables it. No rollback body was used.

**2. The planning records are in two PRs**
- `42-VERIFICATION.md` and the Phase 51 row "10/11" went into PR #617 (commit `deedca1a`). The rest of the records are in this PR.

**3. Branch names**
- The plan named `release/51-11-formula` and `planning/51-11-close`. The formula went through `docs/51-11-after-release` (PR #617); the records go through `planning/51-close`.

**4. The issue closing package was not kept as files**
- The orchestrator closed the issues with evidence comments. This SUMMARY has the comment links in place of the files under `target/release-evidence/51-11/issues/`.

**5. Phase 50 records done in this plan (Task 3 rule)**
- REL-01 to REL-05, DOCF-01 and the Phase 50 roadmap row were still open. `50-VERIFICATION.md` marks all five criteria as met, so this PR marks them complete, as Task 3 says.

## Open items for the milestone close

- Tag ruleset 29175082 is disabled. It stays off until the owner enables it.
- #191 (macOS signing and notarization) is open until 2027-11-18.
- #156 is the first item of the next milestone: later releases read store format 11 of v2.6.0, or convert it.
- The milestone lines of v2.6 in `ROADMAP.md` (the list line, the section title and the milestone progress row) change at the milestone close.
- `STATE.md` per-plan metrics have no rows for v2.6 plans.

## Self-Check: PASSED

- `origin/main:Formula/slicefs.rb` exists; `origin/main` is merge commit `2aaef965` with two parents (read back).
- Run 49438807621: success, 8 of 8 jobs, four `BREW ok mode=tap ... version=v2.6.0` lines (read back).
- 20 issues closed, #191 open and not a sub-issue of #178, #162 and #163 closed as DUPLICATE (read back).
- Commits `cb6f70f1` and `deedca1a` are on `origin/develop` (read back).
- `grep -c '\[x\] \*\*REL-07\*\*' .planning/REQUIREMENTS.md` prints 1; `grep -c '\[x\] \*\*Phase 51' .planning/ROADMAP.md` prints 1 (this branch).
