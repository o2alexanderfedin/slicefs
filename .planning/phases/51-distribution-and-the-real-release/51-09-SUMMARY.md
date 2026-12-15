---
phase: 51-distribution-and-the-real-release
plan: 09
subsystem: release
tags: [release, gates, dry-run, crash-gate, main-merge, ruleset, rel-07]
status: complete
requires: [51-01, 51-08]
provides:
  - the gates of the release on the develop head d6c67871 (version, D-12 dry run, crash)
  - 50-VERIFICATION.md (planning PR #611)
  - the release merge of develop into main (PR #612, merge commit c257befd)
  - the first storage-s3.yml run on main (49412911126) for 42-VERIFICATION.md
  - the ruleset state before the release (disabled, no bypass actor)
affects: [51-10, 51-11]
tech-stack:
  added: []
  patterns: [gates run again on the final develop head after each late fix]
key-files:
  created:
    - .planning/phases/50-release-pipeline-gates-and-docs-fix/50-VERIFICATION.md
  modified: []
decisions:
  - "Owner, 2026-12-14: GitHub refused the Q-2 bypass actor (HTTP 422). Ruleset 29175082 is set to enforcement disabled with no bypass actors. It stays off until the owner enables it again."
  - "After #613 and #614 merged into develop, all gates ran again on d6c67871, and that head went to main"
metrics:
  completed: 2026-12-14
estimate:
  tokens: 95000
  tasks: 4
actuals:
  tokens: 0       # this plan changed no code; its only file came in PR #611
  tasks: 4
  commits: 0      # no executor commit in this SUMMARY's branch; PR #611 and PR #612 merged separately
requirements-completed: []
---

# Phase 51 Plan 09: Release readiness and the merge into main Summary

The develop head `d6c67871` passed the version gate, a full dry run of `release.yml` and the crash gate. The owner merged it into `main` with a merge commit (`c257befd`, PR #612). The CI run and the first `storage-s3.yml` run on `main` passed. The planned ruleset bypass was not possible: GitHub refused it. The owner disabled the tag ruleset for the release.

## Fixed lines (read by 51-10 and 51-11)

DEV_SHA: d6c6787131c4c87ebafa3244f72da7447dd4efe4
MAIN_SHA: c257befd29a458ef8442cbdc418964476e080fa0
STORAGE_S3_MAIN_RUN: 49412911126
BYPASS: none (ruleset 29175082 disabled, bypass_actors [])

## Source of each fact

- "read back": an executor read it again on 2026-12-14 with `gh` (read-only).
- "record": from the record of the orchestrator; not read again.

## Gates on the first develop head (e0009446)

| Gate | Run | Result | Source |
|---|---|---|---|
| D-12 dry run of `release.yml` | 49330374603 | success | read back |
| `crash.yml` | 49336556986 | success | read back |

After this, two fixes merged into `develop`:

- #613 (`fix(lab): the isolation check accepts the nextest coverage run`): the storage-lab check knows the nextest coverage run.
- #614 (`chore: no e-mail address in the crate authors`): the crate authors have no e-mail address of the owner.

Thus all gates ran again on the new head `d6c67871`.

## Gates on the final develop head (d6c67871)

| Gate | Run | Result | Source |
|---|---|---|---|
| `check-version.sh tag v2.6.0` | by hand | `VERSION tag ok` | record |
| D-12 dry run of `release.yml` | 49397257059 | `DRYRUN ok`, 13 files; the write jobs `draft`, `tag`, `publish`, `image-push` skipped | record; job conclusions read back |
| Search of the release files for the e-mail address | by hand | none found | record |
| `crash.yml` (`crash-gate.sh`, `ENFORCE=true`) | 49397259597 | `CRASH ok` | record; run conclusion read back |

Job conclusions of 49397257059 (read back): `plan`, `check`, `audit`, `assets`, the three `tests` jobs, the eight `safety` jobs, the four `linux` jobs, the six `macos` jobs, `bench`, both `reports` jobs, the nine `dist` jobs, `assemble` and `attest` are success. `draft`, `tag`, `publish` and `image-push` are skipped.

The 13 files of the dry run are the files of `scripts/release/manifest.sh v2.6.0`. The real release has the same 13 names (see 51-10-SUMMARY.md).

## Planning PR and release PR

- Planning PR #611 (`Planning: Phase 50 verification from the v2.6.0 gate dry run`), merged 2026-12-14T16:53:58Z as `235b8279`. It adds `50-VERIFICATION.md`.
- Release PR #612 (`Release v2.6.0: merge develop into main`), merged 2026-12-14T22:49:12Z as a merge commit (read back):

```
c257befd29a458ef8442cbdc418964476e080fa0 27639b6d21a7d46dcc8811053db47c3fa6bd1ee5 d6c6787131c4c87ebafa3244f72da7447dd4efe4
```

The first parent `27639b6d` is the old `main`. The second parent `d6c67871` is `DEV_SHA`.

## After the merge into main

| Check | Run | Result | Source |
|---|---|---|---|
| Freeze check: no file outside `.planning/` differs between `DEV_SHA` and `MAIN_SHA` | by hand | `FROZEN` | record |
| `ci.yml`, push to `main` | 49412911175 | success | read back |
| `storage-s3.yml`, push to `main` (first run on `main`) | 49412911126 | success | read back |
| `macos-mounts.yml`, push to `main` | 49412911180 | success | read back |
| Crash gate on the main SHA | reads 49397259597 | `CRASH ok run=49397259597` | record |

Jobs and counts of `storage-s3.yml` run 49412911126 (read back from the log):

| Job | Conclusion | Counts |
|---|---|---|
| S3 backend (rustfs) | success | test results 6, 1 and 4 passed; first `PARKED round`: `packs: 7`, `damaged: 0`, `missing: 0`; `FRONTMEM grew_mib=1`; `S3BIG packs=108` |
| S3 backend (versitygw) | success | test results 6, 1 and 4 passed; first `PARKED round`: `packs: 7`, `damaged: 0`, `missing: 0`; `FRONTMEM grew_mib=1`; `S3BIG packs=108` |
| Two machines (rustfs, Boost tree) | success | `files=77655`; same hash on both machines; `packs_before=3 packs_after=39` |
| Two machines (versitygw, Boost tree) | success | `files=77655`; same hash on both machines; `packs_before=3 packs_after=37` |

Plan 51-11 writes this run into `42-VERIFICATION.md` (D-13).

## Ruleset and probe (Task 4)

- The default workflow permission of the repository is `read` (read back).
- Negative probe: run 49426239593 (`Tag bypass probe`, branch `probe/tag-bypass`, 2026-12-15T00:08:32Z UTC) failed. The tag push was refused with `GH013` (a repository rule). Run conclusion read back; the `GH013` text is from the record.
- The Q-2 PUT (bypass actor: the GitHub Actions app, actor id 15368) was refused by GitHub with HTTP 422: "Actor GitHub Actions integration must be part of the ruleset source or owner organization". The repository belongs to a personal account, not to an organization. Source: record.
- Owner decision (2026-12-14, owner's local date): set ruleset 29175082 to `enforcement: disabled` with no bypass actors. It stays off until the owner enables it again.
- Read-back of the ruleset (2026-12-14, `updated_at` 2026-12-14T16:14:58-08:00, which is 2026-12-15T00:14:58Z UTC):

```json
{"bypass_actors":[],"conditions":{"ref_name":{"exclude":[],"include":["refs/tags/v*"]}},"enforcement":"disabled","name":"No v* release tags until the v2.6 close","rules":[{"type":"creation"},{"type":"update"},{"type":"deletion"}],"target":"tag"}
```

- Clean-up (read back): `git ls-remote origin 'refs/heads/probe/*' 'refs/tags/v0.0.0-probe-*'` prints nothing. The probe branch is deleted, and no probe tag is left.
- No positive probe ran: no bypass was set.

## Deviations from Plan

**1. [Rule 4 - owner decision] No ruleset bypass; ruleset disabled for the release**
- **Found during:** Task 4
- **Issue:** The plan expected the PUT of `ruleset-put.json` (bypass actor: the GitHub Actions app) and a read-back with one bypass actor. GitHub refused the PUT with HTTP 422 because the repository belongs to a personal account.
- **Fix:** The owner chose to set the ruleset to disabled, with no bypass actor (2026-12-14). `Q-2-fallback: stop` did not apply, because the owner decided in the session. `Q-2-after: keep` has no object now: there is no bypass to keep. While the ruleset is disabled, rule R11 (only `release.yml` has `contents: write`) and the default workflow permission `read` control who can make a tag.
- **Effect on 51-11:** Task 2 step 4 (the read-back of one bypass actor, and a rollback to `enforcement: active`) does not match this state. A rollback body with `enforcement: active` enables the ruleset again; the owner said that the ruleset stays off. The `BYPASS:` line above has the true value, not one of the two planned values.

**2. [Rule 3 - blocking] Gates ran a second time**
- **Found during:** Task 1 to Task 2
- **Issue:** #613 and #614 changed files outside `.planning/` after the first dry run on `e0009446`. Thus the freeze rule needed a new dry run.
- **Fix:** All gates ran again on `d6c67871`; that head went to `main`.

## Self-Check: PASSED

- `git rev-list --parents -n 1 origin/main` prints `c257befd` with the parents `27639b6d` and `d6c67871` (read back).
- Runs 49397257059, 49397259597, 49412911175, 49412911126, 49412911180 are success; run 49426239593 is failure as expected (read back).
- Ruleset 29175082: `enforcement` is `disabled`, `bypass_actors` is `[]` (read back).
