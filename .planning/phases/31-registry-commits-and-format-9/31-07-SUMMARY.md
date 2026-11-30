---
phase: 31-registry-commits-and-format-9
plan: 07
subsystem: scripts-ci-docs
tags: [snapshots, ci, scripts, docs, removal]

requires:
  - phase: 31-06
    provides: the CLI without snapshot commands and mount flags
provides:
  - CI, Docker test modes and by-hand scripts that call no snapshot command
  - User and design docs in the registry wording (commits, refs, tags)
affects: [31-08, 31-09, 31-10]

actuals:
  tokens: 40000
  tasks: 1
  commits: 1

plan_head_before: 7db10832a80e59e462a72aafe3c6496c26b7cefe
plan_head_after: 0fb73b846be6bb8b4c25f37020c8b80210a4e026

tech-stack:
  added: []
  patterns:
    - "A removed command is deleted from scripts and docs with no alias or compat note"

key-files:
  created: []
  modified:
    - .github/workflows/ci.yml
    - scripts/docker-linux-test/run.sh
    - scripts/docker-linux-test/verify-phases.sh
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh
    - scripts/docker-linux-test/upgrade-copy.sh
    - scripts/power-loss/powerloss.sh
    - scripts/power-loss/README.md
    - scripts/gc-memory/measure.sh
    - scripts/gc-memory/run.sh
    - README.md
    - docs/user/limits.md
    - docs/user/upgrade.md
    - docs/user/scrub.md
    - docs/design/limits.md
    - docs/design/store-format.md
    - docs/design/write-log.md
    - docs/design/chunk-store.md
  deleted:
    - scripts/docker-linux-test/snapshot-delete.sh

key-decisions:
  - "powerloss.sh tells the old root from the new root by the count of live objects of the old hash only: no CLI command prints the current root ID now that `snapshot list` is gone"
  - "verify-phases.sh Phase 03 stays as a plain mount of the seeded tree (ls, cat, stat, diff); the EROFS touch check is dropped because the mount is no longer read-only, and read-only mounts are still covered by the FMT-02 section"

requirements-completed: [REG-05]

coverage:
  - id: D1
    description: "CI and the test modes call no snapshot command; the snapshot-delete mode, script and CI step are deleted together"
    requirement: REG-05
    verification:
      - kind: other
        ref: "! grep -rlE 'snapshot (create|list|delete|switch)|--snapshot|--auto-snapshot' scripts .github README.md docs/user docs/design; bash -n on every edited script; grep -c snapshot-delete .github/workflows/ci.yml gives 0"
        status: pass
      - kind: integration
        ref: "scripts/docker-linux-test/run.sh verify (exit 0, RESULT verify-phases: PASS)"
        status: pass
    human_judgment: false
  - id: D2
    description: "User and design docs describe commits, refs and tags, not snapshot commands"
    requirement: REG-05
    verification:
      - kind: other
        ref: "same grep gate over README.md, docs/user, docs/design gives 0 files"
        status: pass
    human_judgment: true

duration: ~40m
completed: 2026-11-30
status: complete
---

# Phase 31 Plan 07: Scripts, CI and docs without snapshots Summary

**CI, the Docker test modes, the by-hand scripts and the user and design docs no longer use or describe any snapshot command; the one remaining CI live-check step (`run.sh verify`) passes.**

## Accomplishments

- CI: deleted the step "Snapshot delete, then GC and scrub (#90)" and renamed the verify step to "Live checks (read-only mount, crash + remount)". `run.sh` lost the `snapshot-delete` usage line and case arm, and `snapshot-delete.sh` is deleted (T-31-21: step and mode go together).
- `verify-phases.sh`: Phase 03 now mounts the seeded tree normally; the Phase 06 "two snapshots do not double-count" section and the unused `cas` helper are deleted.
- `crash.sh` and `crash-host.sh`: removed `CRASH_SNAP_EVERY`, the `snap<R>` plant, the manifest record, `snap_compare`, the offline snapshot step, the `snap/` folder and the `snapshots=` field of the round line. All other rounds are kept.
- `upgrade-copy.sh` and `docs/user/upgrade.md`: the copy is the live tree into a format 9 store, with no snapshot steps; the page says that snapshots of the old store are not copied.
- `powerloss.sh` and its README: one current root, the old-root/new-root decision uses the count of live objects of the old hash; the second root and its checks are gone.
- `gc-memory/measure.sh` and `run.sh`: `GCMEM_SNAPS`, the snapshot loop and the snapshot columns are removed; the damaged-scrub check names the file under the live root only.
- Docs: README, `docs/user/{limits,upgrade,scrub}.md` and `docs/design/{limits,store-format,write-log,chunk-store}.md` use the registry wording; the M12 row and the `--auto-snapshot` item are removed from `store-format.md`, and M13 to M15 match the texts in `header.rs`. No doc text mentions licensing.

## Task Commits

1. **Task 1: Scripts, CI and docs without snapshots** - `0fb73b8`

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] No way to read the current root ID in powerloss.sh**
- **Found during:** Task 1
- **Issue:** the old check compared the root ID that `snapshot list` printed; no command prints it now.
- **Fix:** the old/new decision uses the count of live objects of the old hash from `rehash --dry-run` (old count means old root, 0 means new root, other means a mix). `scrub` still must be clean at each point.
- **Files modified:** scripts/power-loss/powerloss.sh, scripts/power-loss/README.md
- **Commit:** 0fb73b8

### Notes

- `docs/design/metadata-maps.md`, the rehash and GC sections of `chunk-store.md` and the scrub output examples in `docs/user/scrub.md` still describe snapshot roots, because the collectors, scrub and rehash code still read them until plans 31-08 and 31-09; they are not in this plan's file list.
- `scripts/gc-memory/measure.sh` was only parsed (`bash -n`), not run: it is a by-hand measurement. The power-loss script is also by hand and was only parsed.
- `crash.sh` and `upgrade-copy.sh` were only parsed too (by hand / crash.yml); `run.sh verify` ran the edited `verify-phases.sh`.
- Not in the plan list: nothing; every edited file is in `files_modified`.

**Total deviations:** 1 blocking, auto-fixed. No scope change.

## Issues Encountered

- None. Gate: `scripts/docker-linux-test/run.sh verify` exit 0 (`RESULT verify-phases: PASS`, Phase 03 steps ok).

## Known Stubs

None.

## Threat Flags

None. T-31-21 is mitigated: the CI step and the mode are deleted together, and no CI step names a mode that is missing from `run.sh`. T-31-SC is accepted: no package added.

## Next Phase Readiness

- Plan 31-08 and 31-09 change GC, scrub and rehash to the registry roots; their user and design docs (`scrub.md` examples, `chunk-store.md` rehash text, `metadata-maps.md`) change with them.

## Self-Check: PASSED

- Files: `snapshot-delete.sh` is gone; all other edited files exist
- Commits: `0fb73b8` is an ancestor of HEAD
