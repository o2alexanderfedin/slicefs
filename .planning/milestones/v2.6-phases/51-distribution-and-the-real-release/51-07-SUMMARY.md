---
phase: 51-distribution-and-the-real-release
plan: 07
subsystem: release
tags: [release, ci, ghcr, image, checker, rel-06, rel-07]
status: complete
requires: [51-01, 51-04, 51-05, 51-06]
provides:
  - job image-push in release.yml (release runs only, after publish, packages write only)
  - check-workflow.py PUSH_JOB rules (R2, R3, R4), R11 (no write in any other workflow file), R12 (write jobs use only actions/*)
  - dry-run.sh step 7 counts image-push as a write job
  - a full dispatch dry run of the branch with v2.6.0 (run 49269284034), the precondition of the D-12 gate (51-09)
affects: [51-08, 51-09, 51-10]
tech-stack:
  added: []
  patterns: [text-scan tripwire for write permissions outside release.yml, first-party-only actions in write jobs]
key-files:
  created:
    - scripts/release/testdata/workflows/good/.github/workflows/ci.yml
    - .planning/phases/51-distribution-and-the-real-release/51-05-SUMMARY.md
  modified:
    - .github/workflows/release.yml
    - scripts/release/check-workflow.py
    - scripts/release/dry-run.sh
    - scripts/release/testdata/workflows/good/.github/workflows/release.yml
decisions:
  - "R11 matches the value side (a colon, optional quote, write or write-all, then end of line, comma or }), so a flow mapping is caught too; it skips release.yml and the release-*.yml files that it calls (R2 checks those)"
  - "R12 also refuses a write job with a job-level uses: (a called workflow would get the write token)"
  - "The good fixture gets a bench job, so the plan's case 'packages: write in bench' runs on a real job name"
  - "Q-2 option a: publish.sh tag and the job tag do not change; no deploy key, no environment"
metrics:
  duration: ~65 min
  completed: 2026-12-14
estimate:
  tokens: 75000
  tasks: 3
actuals:
  tokens: 2912    # chars/4 over the added lines outside .planning (11648 chars)
  tasks: 2
  commits: 5
plan_head_before: 10c74d645d61bbb191097f62454128e7caaa001d
plan_head_after: 776f5e878114bc8ec0fe8848791b18b911b4bffc
---

# Phase 51 Plan 07: Release-only image push and write tripwire Summary

`release.yml` has a fourth write job `image-push` (packages write only, release runs only, after `publish`, `image.sh push` behind its own guard); `check-workflow.py` enforces it (R2, R3, R4) and adds R11 (no other workflow file may write) and R12 (write jobs use only `actions/*`); a full dispatch dry run of the branch with v2.6.0 ended `DRYRUN ok` with all four write jobs skipped, 13 release files that check, and 9 attestations that verify.

## PR

- PR #603 (`feature/51-07-release-write` into `develop`). Task 3 (merge) is the orchestrator's. Merge SHA: open.
- `actuals.commits: 5` = `git rev-list --count 10c74d64..776f5e87` (before this SUMMARY commit). The dispatch dry run ran on `776f5e87`; the PR head is this SUMMARY commit on top of it (only `.planning` changes).

| Commit | Message |
|---|---|
| c9dc74e8 | docs(51-05): summary of plan 51-05 from PR #596 |
| 714eb9be | test(51-07): rules of the image push job |
| 7278d065 | feat(51-07): release-only image push job (#194) |
| 1d231b2f | test(51-07): the write tripwire |
| 776f5e87 | feat(51-07): write tripwire R11 and R12 (D-02) |

## Red outputs

Task 1 (714eb9be):

```
check-workflow.py self-test
  FAIL: the good fixture passes (exit 1, want 0; want text 'WORKFLOW ok jobs=11 write=draft,image-push,publish,tag')
  FAIL: R3 the push job without the exact if (exit 1, want 1; want text 'R3 image-push')
  FAIL: R4 the push job does not need publish (exit 1, want 1; want text 'R4 image-push')
SELFTEST FAILED: check-workflow.py 3 of 27 cases

dry-run.sh self-test
  FAIL: job image-push ran (exit 0, want 1)
  FAIL: names the job (no text: write job image-push)
SELFTEST FAILED: dry-run.sh 2 of 39 cases
```

Task 2 (1d231b2f):

```
check-workflow.py self-test
  FAIL: R11 ci.yml with contents: write (exit 0, want 1; want text 'R11 ci.yml')
  FAIL: R11 ci.yml with permissions: write-all (exit 0, want 1; want text 'R11 ci.yml')
  FAIL: R11 ci.yaml with contents: write (exit 0, want 1; want text 'R11 ci.yaml')
  FAIL: R11 ci.yml with contents: "write" (exit 0, want 1; want text 'R11 ci.yml')
  FAIL: R11 ci.yml with a flow mapping of contents: write (exit 0, want 1; want text 'R11 ci.yml')
  FAIL: R11 a job of ci.yml with packages: 'write' (exit 0, want 1; want text 'R11 ci.yml')
  FAIL: R12 a write job that uses docker/login-action@v3 (exit 0, want 1; want text 'R12 image-push')
SELFTEST FAILED: check-workflow.py 7 of 35 cases
```

The R2 case "contents: write in a job of release-dist.yml" passed at once (R2 already covers the called files).

Green: `SELFTEST check-workflow.py ok cases=35`, `SELFTEST dry-run.sh ok cases=39`, `WORKFLOW ok jobs=17 write=draft,image-push,publish,tag`.

Mutation check of R11 on a copy of the real `.github/workflows/` (not committed): `contents: write` in `brew-install.yml` and `ci.yml` and `packages: write` in `safety.yml` gave three `R11` lines and exit 1.

## PR runs (release.yml, pull_request)

| Run | Head | Result |
|---|---|---|
| 49262702077 | 7278d065 (Task 1) | success; `image-push`, `draft`, `tag`, `publish` skipped; `bench`, `attest`, `tests`, `safety` skipped (PR mode); every other job success |
| 49267024753 | 776f5e87 (Task 2) | success; same job list |

Plan verify filter on both runs: `skipped`.

## Full dispatch dry run (Task 2 step 4)

- Run 49269284034, head `776f5e878114bc8ec0fe8848791b18b911b4bffc`, branch `feature/51-07-release-write`, version v2.6.0, one dispatch through `scripts/release/dry-run.sh`.
- `dryrun.rc` = 0. Last line:

```
DRYRUN ok run=49269284034 sha=776f5e878114bc8ec0fe8848791b18b911b4bffc conclusion=success releases=unchanged tags=unchanged write-jobs=skipped out=<worktree>/target/release-evidence/51-07/dryrun-out
```

Job conclusions (all 43):

| Job | Conclusion |
|---|---|
| plan, check, assets, audit | success |
| tests / Linux, tests / Release scripts, tests / macOS | success |
| safety / deadlock, miri, kani, tsan, clippy-linux, coverage, clippy-macos, model | success |
| linux / linux-x86_64-gnu, linux-aarch64-gnu | success |
| linux / linux-x86_64-musl, linux / linux-aarch64-musl | success (#462 fix of 51-05) |
| macos / build-arm64, build-x86_64, universal, test-arm64, test-x86_64, mount-smoke | success |
| reports / sbom, reports / safety-report | success |
| bench | success |
| dist / packages, packages-test-x86_64, packages-test-aarch64, image-amd64, image-arm64, brew-macos-latest, brew-macos-15-intel, brew-ubuntu-24.04, brew-ubuntu-24.04-arm | success |
| assemble | success |
| attest | success |
| draft, tag, publish, image-push | skipped |

This is the first full run after the musl fix of 51-05 (#462): both musl legs, `bench`, `assemble` and `attest` ran and passed.

## No-write evidence

`before-releases.json` and `after-releases.json`: both `[]`. `before-tags.txt` and `after-tags.txt`: 12 lines each, identical. `diff` of both pairs: `SAME`. `dry-run.sh` also compared its own three lists (`gh release list`, the releases API with drafts, `git ls-remote --tags`): unchanged.

## The 13 release files

`shasum -a 256 -c SHA256SUMS`: every line OK. `ls | sort` equals `manifest.sh v2.6.0 | sort`: `SAME13`.

```
SAFETY-REPORT.md
SHA256SUMS
safety-reports-v2.6.0.tar.gz
slicefs-v2.6.0-linux-aarch64-gnu.tar.gz
slicefs-v2.6.0-linux-aarch64-musl.tar.gz
slicefs-v2.6.0-linux-aarch64.deb
slicefs-v2.6.0-linux-aarch64.rpm
slicefs-v2.6.0-linux-x86_64-gnu.tar.gz
slicefs-v2.6.0-linux-x86_64-musl.tar.gz
slicefs-v2.6.0-linux-x86_64.deb
slicefs-v2.6.0-linux-x86_64.rpm
slicefs-v2.6.0-macos-universal.tar.gz
slicefs-v2.6.0.cdx.json
```

## Attestations

`gh attestation verify <file> -R o2alexanderfedin/slicefs`: `verified=9` (the five archives, the two .deb and the two .rpm files).

## Install section of the dry-run notes (release-meta)

`grep -c 'xattr -d com.apple.quarantine' RELEASE-NOTES.md` = 1. The section is the same text as in the PR-mode notes of 51-06 (Homebrew with FUSE-T, apt, dnf, Docker with the mount flags, the macOS archive with `xattr -d com.apple.quarantine slicefs`, link to the install guide), now with v2.6.0 file names from a full run.

## Local gates

- `bash scripts/release/selftest.sh`: `SELFTEST ok files=28` on the Mac and in `slicefs-fusetest` (container `51-07-selftest`), after each task.
- `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml`: `WORKFLOW ok jobs=17 write=draft,image-push,publish,tag`.
- actionlint (rhysd/actionlint, container `51-07-actionlint`) on `release.yml` and `release-dist.yml`: exit 0.
- Acceptance greps: `packages: write` outside comments 1; `contents: write` outside comments 3; `image-push` in dry-run.sh 7; `R11` in check-workflow.py 11; `R12` 5; `bash scripts/release/selftest.sh` in ci.yml 1; `environment:` in release.yml 0; no change to `publish.sh`.
- No change under `crates/`: no cargo test, no storage-inventory gate.

## Deviations from Plan

1. Branch `feature/51-07-release-write` (orchestrator instruction), not `feature/51-07-image-push`. The verify commands ran with this name.
2. First commit: `51-05-SUMMARY.md`, written from PR #596 (orchestrator instruction; 51-05 had no SUMMARY).
3. The good fixture got a `bench` job, so the R2 case "packages: write in bench" edits a real job; the R5 case now edits the `if:` of `attest` by its context (the first-match edit would hit `bench`). Expected success line `jobs=11`.
4. Extra self-test cases beyond the Design list: R11 for a flow mapping (`permissions: { contents: write }`) and for `packages: 'write'` in a job. `case()` of the self-test can create a file (for `ci.yaml`).
5. [Rule 2] R12 also fails a write job with a job-level `uses:` (a called workflow).
6. `image-push` has `SHA` in `env:` as the Design list says; `image.sh push` does not read it. Harmless; kept for the same env as the other write jobs.
7. `docs/design/release-pipeline.md` not changed: plan 51-08 owns it (its must-haves name image-push, R11 and R12).
8. The SUMMARY is committed in the PR (orchestrator instruction), not copied into the main checkout. STATE.md, ROADMAP.md and REQUIREMENTS.md not changed (orchestrator instruction).
9. The dispatch ran on `776f5e87`; the PR head adds only this SUMMARY.

## Known Stubs

None.

## Threat Flags

None beyond the plan's threat register. `image-push` is the first job with `packages: write` (T-51-18: R2, R3, R4, the guard of `image.sh push`, and the dry-run step 7 check). It is not run before the real release (51-10); only its skip is proven here.

## Self-Check: PASSED

- Files exist: `.github/workflows/release.yml` (job `image-push`), `scripts/release/check-workflow.py` (R11, R12), `scripts/release/testdata/workflows/good/.github/workflows/ci.yml`, `51-05-SUMMARY.md`.
- Commits c9dc74e8, 714eb9be, 7278d065, 1d231b2f, 776f5e87 are ancestors of HEAD and pushed.
