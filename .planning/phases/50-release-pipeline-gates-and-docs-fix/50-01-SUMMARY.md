---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 01
subsystem: release-pipeline
tags: [release, github-actions, cargo-audit, dry-run, gates]
requires: []
provides:
  - release.yml with jobs plan, check, audit, tests, safety, linux, macos, reports, tag
  - interface files release-linux.yml, release-macos.yml, release-reports.yml
  - scripts/release set with self-tests, and dry-run.sh evidence tool
affects: [50-02, 50-03, 50-04, 50-05]
key-files:
  created:
    - .github/workflows/release-linux.yml
    - .github/workflows/release-macos.yml
    - .github/workflows/release-reports.yml
    - .cargo/audit.toml
    - scripts/release/{common,plan,check-version,manifest,audit-check,dry-run,selftest}.sh
    - scripts/release/check-workflow.py
    - scripts/release/features.txt
    - scripts/release/testdata/
  modified:
    - .github/workflows/release.yml
    - .github/workflows/ci.yml
    - Cargo.lock
status: complete
commits: 9
plan_head_before: ade20ff1f64c0aa93917d58cabfb354d4ea78383
plan_head_after: 5a27d66f6f09bdf7f0cdad9bff41a8631d8f8e9e
actuals:
  tokens: 0
  tasks: 3
  commits: 9
---

# Phase 50 Plan 01: release gates Summary

`release.yml` now decides dry run or release in one job (`plan`), stops on a version mismatch (`check`) and on a known advisory (`audit`, with a planted-lock proof), and keeps the only write job (`tag`) behind `plan.release == 'true'`; the lock is bumped to 0 vulnerabilities.

PR: https://github.com/o2alexanderfedin/slicefs/pull/417 (into `develop`). Head SHA at the end: `5a27d66f6f09bdf7f0cdad9bff41a8631d8f8e9e`. Branch `feature/50-01-gates`, worktree `slicefs-50-01`. Not merged, CI not re-run.

## Status of the plan's criteria

| Criterion | Result |
|---|---|
| A dispatch on a feature branch runs the branch copy (RESEARCH A1) | PROVEN: run 48494366936 has the job `plan`, which exists only in the branch copy |
| plan gives release=true only for dispatch + release + main | PROVEN by `plan.sh --self-test` (32 cases) |
| Wrong version stops in `check`, before build/test/tag | PROVEN by dispatch 1 (run 48494366936) |
| `cargo audit` 0 vulnerabilities on the bumped lock; audit job proves it can fail | PROVEN in container and in the PR run of `release.yml` (job `audit` success, 3m21s) |
| Only `tag` has `contents: write`, exact `if:` | PROVEN: `check-workflow.py` prints `WORKFLOW ok jobs=9 write=tag` |
| Dispatches leave releases and tags unchanged, write jobs skipped | PROVEN for both dispatches |
| Self-tests run on every PR (`ci.yml` job `release-scripts`) | PROVEN: job passed in the PR run and in dispatch 2 |
| **Full dry run ends with `conclusion=success`** | **NOT MET. Run 48495522898 ended `failure`: `safety / clippy-linux` and `safety / clippy-macos` fail with a clippy error that is already on `develop` (see Open items). Everything else is green.** |

## Commits (in order, measured from the ledger: 9)

| # | Hash | Message |
|---|------|---------|
| 1 | 171f9418 | test(50-01): self-tests of the mode decision, the version gate and the dry-run evidence |
| 2 | 633174b7 | feat(50-01): release.yml decides the mode in one job; version gate; dry-run evidence script |
| 3 | 1e521c65 | test(50-01): self-test of the audit reason rule and the planted lock |
| 4 | 8fe0f396 | chore(50-01): bump 9 locked packages to clear the RustSec advisories (Cargo.lock only) |
| 5 | 13bb8231 | feat(50-01): cargo audit gate with a reason rule and a planted-lock proof |
| 6 | a6013358 | test(50-01): self-tests of the manifest and the workflow structure rules |
| 7 | cc6dd087 | feat(50-01): release interface files, manifest, workflow structure check, ci job |
| 8 | d6d8c19a | test(50-01): dry-run.sh survives a transient gh failure and can attach to a run |
| 9 | 5a27d66f | fix(50-01): dry-run.sh retries a failed read call and can attach to a started run |

Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Red self-test output (kept, per task)

Task 1 stubs (`scripts/release/*.sh --self-test` against stubs that exit 1 "not done"):
```
SELFTEST FAILED: plan.sh 24 of 32 cases
SELFTEST FAILED: check-version.sh 8 of 18 cases
SELFTEST FAILED: dry-run.sh 12 of 29 cases
SELFTEST FAILED: selftest.sh 3 of 5 cases
bash scripts/release/selftest.sh  ->  "selftest.sh: not done"  (exit 1)
```
(51 FAIL lines in total; cases that expect exit 1 pass by accident against a stub that always exits 1.)

Task 2 stub: `SELFTEST FAILED: audit-check.sh 8 of 15 cases`.

Task 3 stubs: `SELFTEST FAILED: manifest.sh 8 of 13 cases`; `SELFTEST FAILED: check-workflow.py 21 of 21 cases` ("WORKFLOW FAILED: not done").

Follow-up (commit 8): `SELFTEST FAILED: dry-run.sh 5 of 37 cases` (transient gh failure and `--resume` cases) before the fix.

Green after implementation: `SELFTEST ok files=8` on the Mac under `/bin/bash` 3.2.57 and bash 5.2, and in the `slicefs-fusetest` image (bash 5, GNU tools). Case counts: plan 32, check-version 18, dry-run 37, audit-check 15, manifest 13, check-workflow 21, selftest 5.

## RESEARCH A1 proof (dispatch uses the branch copy)

`gh workflow run release.yml --ref feature/50-01-gates -f mode=dry-run -f version=v0.1.1` was accepted (the input `mode` exists only in the branch copy). Run 48494366936 has the jobs `plan, check, safety, tests, tag`; the `main` copy of the file has `check, tests, safety, tag` and no `plan`. A1 holds; no fall-back to the PR trigger was needed.

## Dispatch 1: wrong version (`--version v0.1.1 --expect failure --failed-job check`)

Run id 48494366936, head SHA `633174b78dddc832e7d5a2697cf6260d4510113c`. Last line: `DRYRUN ok run=48494366936 sha=633174b7... conclusion=failure releases=unchanged tags=unchanged write-jobs=skipped`.

| Job | Conclusion | Start - end (UTC) |
|---|---|---|
| plan | success | 07:17:27 - 07:17:34 |
| check | failure | 07:17:36 - 07:17:41 |
| safety | skipped | |
| tests | skipped | |
| tag | skipped | |

`check` log: `version mismatch: crate <name> has 0.1.0, the tag has 0.1.1` for each of the 13 crates.

## Dispatch 2: full dry run (`--expect success`), run 48495522898

Head SHA `cc6dd087ebbca4028071a19d1f88ebbd98fefd82` (equals the PR head at dispatch time; two script-only commits followed, see below). Conclusion `failure`. Judged with `dry-run.sh --resume 48495522898 --expect failure --failed-job "safety / clippy-linux"` and with `--expect success` (kept: `DRYRUN FAILED: run 48495522898 ended with 'failure', expected 'success'`).
Last line of the judged run: `DRYRUN ok run=48495522898 sha=cc6dd087ebbca4028071a19d1f88ebbd98fefd82 conclusion=failure releases=unchanged tags=unchanged write-jobs=skipped`.

| Job | Conclusion | Start - end (UTC) |
|---|---|---|
| plan | success | 07:25:33 - 07:25:38 |
| check | success | 07:25:41 - 07:25:54 |
| audit | success | 07:25:56 - 07:29:25 |
| linux / not-built | success | 07:25:57 - 07:25:59 |
| macos / not-built | success | 07:25:56 - 07:26:00 |
| tests / Release scripts (self-tests) | success | 07:25:56 - 07:26:05 |
| tests / Linux (tests, FUSE smoke, live checks, pjdfstest) | success | 07:25:57 - 07:39:45 (13m48s) |
| tests / macOS (cargo test, FUSE-T build) | success | 07:25:57 - 07:37:43 (11m46s) |
| safety / deadlock, model, miri, kani, tsan, coverage | success | 07:25:56 - 07:33:05 |
| safety / clippy-linux | FAILURE | 07:26:01 - 07:27:22 |
| safety / clippy-macos | FAILURE | 07:26:02 - 07:27:21 |
| reports | skipped (safety failed) | |
| tag | skipped | |

So the full `ci.yml` (Linux and macOS, with the bumped lock and the zstd C library 1.6.0) is green. The two clippy jobs fail with `error: very complex type used` (`clippy::type_complexity`, `-D warnings`) at `crates/storage-engine/src/collect.rs:863` (`each: &mut dyn FnMut(Space, &str, Option<&Commit>) -> Result<()>`). That code is not in this PR (no file under `crates/` changed against the base `ade20ff1`). My own local `cargo clippy -p chunk-store -p storage-engine --all-targets` on the base lock printed the same warning (5 warnings before and after the bump, none new).

A GitHub `HTTP 504` on `gh run view` ended `dry-run.sh` about 3 minutes after the dispatch, while run 48495522898 was still going. No second dispatch was made. The run was judged afterwards with the new `--resume` mode (commits 8 and 9) using the `*.before.txt` files that the script had written before the dispatch.

## Releases and tags: before and after (owner evidence)

Taken by my own `gh`/`git` calls (independent of `dry-run.sh`), before dispatch 1, before dispatch 2, and after each run completed:

- `gh release list --json ...` -> `[]` (no release, no draft), in all four snapshots.
- `gh api repos/<repo>/releases --paginate` -> empty, in all four snapshots.
- `git ls-remote --tags origin` -> the same 12 lines in all four snapshots (`diff -r` printed nothing):
```
002805c1 refs/tags/archive/dedup-index      c127085e refs/tags/archive/dedup-index^{}
1416a373 refs/tags/v2.0.0                   f9b1fa75 refs/tags/v2.0.0^{}
e98ab1c7 refs/tags/v2.0.1                   4515d3ed refs/tags/v2.0.1^{}
4eeba95b refs/tags/v2.1.0                   69315eaf refs/tags/v2.1.0^{}
9dc2afb0 refs/tags/v2.2.0                   ee2d0ecd refs/tags/v2.2.0^{}
902953a4 refs/tags/v2.3.0                   582a41d4 refs/tags/v2.3.0^{}
```
Also unchanged: `gh release list | wc -l` = 0 at the end. No tag pushed, no release created, no `mode=release` dispatch, nothing dispatched on `main`, nothing pushed to `main`. The only workflow dispatches were the two above, both `mode=dry-run` on `feature/50-01-gates` through `dry-run.sh`. Snapshot files of `dry-run.sh` (before and after, identical) are in the worktree under `target/release-evidence/50-01/dryrun-check-out/` and `dryrun-full-out/` (ignored by git).

## Audit: before and after the bump

`cargo audit` 0.23.0, advisory database fetched 2026-12-10, container `rust:1.100.0-bookworm`:

- Before (`Cargo.lock` at the base): `error: 7 vulnerabilities found!`, `warning: 18 allowed warnings found`. Ids: RUSTSEC-2026-0649, -0650, -0659 (serde_json 1.0.149); -0391 (zstd 0.13.3); -0398, -0403 (zstd-safe 7.2.4); -0410 (zstd-sys 2.0.16+zstd.1.5.7). Warnings: 12 unsound (zstd-safe), 3 unsound (anyhow -0190, rand -0097, rustix -0486), yanked: pin-project-lite, serde, serde_core, serde_derive, sha2.
- After: exit 0, `Scanning ... (334 crate dependencies)`, `warning: 3 allowed warnings found` (the 3 unsound ones; 0 vulnerabilities, 0 yanked).
- `audit-check.sh --planted` (real cargo audit, container): `error: 3 vulnerabilities found!` on `testdata/audit/vulnerable.lock`, `AUDIT planted ok`. `--gate`: `AUDIT gate ok: 0 vulnerabilities in Cargo.lock`. Same two steps passed on a hosted runner in the PR run (job `audit`).

Version table (`cargo update -p serde_json -p zstd -p zstd-safe -p zstd-sys -p serde -p serde_core -p serde_derive -p sha2 -p pin-project-lite`; exactly the 9 packages changed, 18 lines, `Cargo.lock` only):

| Package | Old | New |
|---|---|---|
| serde_json | 1.0.149 | 1.0.157 |
| zstd | 0.13.3 | 0.13.6 |
| zstd-safe | 7.2.4 | 7.4.2 |
| zstd-sys | 2.0.16+zstd.1.5.7 | 2.2.0+zstd.1.6.0 |
| serde | 1.0.229 | 1.0.230 |
| serde_core | 1.0.229 | 1.0.230 |
| serde_derive | 1.0.229 | 1.0.230 |
| sha2 | 0.11.2 | 0.11.3 |
| pin-project-lite | 0.2.17 | 0.2.19 |

zstd C library 1.5.7 -> 1.6.0. Checks: `cargo test -p chunk-store -p storage-engine -p object-core` on the Mac: 340 passed, 0 failed, 6 ignored. `cargo build --locked -p slicefs-cli --bin slicefs` ok. Full PR CI (Linux, macOS, `fuse-t-smoke`) and dispatch 2 `tests` are green on the new lock. No test pinned compressed bytes.

## Pre-push gates

`bash scripts/storage-inventory.sh --self-test` and `--gate`: exit 0. `cargo clippy -p chunk-store -p storage-engine --all-targets`: exit 0, same 5 warnings before and after, none new. `bash scripts/release/selftest.sh`: exit 0 (Mac bash 3.2 and 5, Linux image).

## Final contracts for plans 50-02 to 50-05

- Job names in `release.yml`: `plan`, `check`, `audit`, `tests`, `safety`, `linux`, `macos`, `reports`, `tag` exist now. Later plans add `assets` (50-02), `bench`, `assemble`, `attest`, `draft`, `publish` (50-05). A write job has no `name:` other than its id. `plan`, `check`, `audit`, `tag` have no `name:` either (the dry-run evidence matches jobs by exact name).
- `plan` outputs: `release`, `full`, `version`, `mode` (`release` | `dry-run` | `pr`). Behavior per mode: pull_request `full=false`; dispatch `full=true`; `release=true` only for dispatch + `mode=release` + `refs/heads/main`.
- Interface files (`workflow_call`, all inputs `type: string`, required): `version`, `full`, `release`. `release-linux.yml` (50-02), `release-macos.yml` (50-03), `release-reports.yml` (50-04). Each has `permissions: contents: read` and one job `not-built` that exits 1 when `inputs.release` is `true`. The plan that fills a file removes `not-built`. No job in these files may have a write permission (rule R2).
- `reports` condition (to copy for other optional needs): `${{ !cancelled() && needs.check.result == 'success' && (needs.safety.result == 'success' || (needs.safety.result == 'skipped' && needs.plan.outputs.full != 'true')) }}`. The `${{ }}` wrapper is needed: a bare leading `!` is a YAML tag.
- A write job: `if:` exactly `needs.plan.outputs.release == 'true'`; `needs` = every non-write job (`draft`, then `tag`, then `publish` add the earlier write jobs); `permissions: contents: write` only. `attest` may have exactly `id-token: write` and `attestations: write` (+ `contents: read`) and needs an `if:` that names `needs.plan.outputs.full == 'true'`. No `${{` inside any `run:` (use `env:`).
- Artifact names: `assets`; `pkg-linux-x86_64-musl`, `pkg-linux-aarch64-musl`, `pkg-linux-x86_64-gnu`, `pkg-linux-aarch64-gnu`, `pkg-macos-universal`; `report-sbom`, `report-safety`, `report-bench`; `dist`, `release-meta`; `safety-<job>`.
- Scripts: every `scripts/release/*.sh` and `*.py` has a header `# self-test: offline|macos|none (<reason>)` on line 2 or 3 (a second header-like line in a comment breaks the `^# self-test:` count). `selftest.sh` finds them by glob. New gates on real repo files go in the `gate` block at the end of `run_all` in `selftest.sh`. `common.sh` provides `die need sha256_of new_tmpdir make_fixture_ws workspace_versions cli_version release_features repo_name` and the `st_run/st_line/st_has/st_hasnt/st_done` self-test helpers. `release_features` reads `features.txt` (`s3`). `manifest.sh vX.Y.Z [--pr]` prints the file names.
- `check-version.sh`: `tag V`, `members`, `binary V BIN`, `free V` (`GIT`/`GH`/`REPO` override tools). `audit-check.sh`: `--reasons [FILE]`, `--planted`, `--gate` (`AUDIT_CMD` overrides `cargo audit`).
- `dry-run.sh BRANCH [--version V] [--expect success|failure] [--failed-job NAME]`, and `dry-run.sh BRANCH --resume RUN_ID ...` (needs the `*.before.txt` files in `DRY_RUN_OUT`). Set `DRY_RUN_OUT` to keep the evidence folder. Job names of called workflows are `<caller job> / <job name>` (for `--failed-job`). Run it in the background with `timeout 9000`; a 45 min wait is normal.

## Deviations from Plan

**1. [Rule 1 - Bug] `dry-run.sh` ended on a transient GitHub error.** Found during Task 3 dispatch 2: a `HTTP 504` from `gh run view` aborted the wait loop under `set -e`. Fix: `gh_read` (5 tries, `RETRY_S`, default 20 s) for all read calls, and `--resume RUN_ID` to judge an already started run without a second dispatch. Tests first (commit d6d8c19a, red), fix second (5a27d66f). Files: `scripts/release/dry-run.sh`, `testdata/dry-run/gh-stub.sh`. These two commits were pushed after dispatch 2, so the PR head (`5a27d66f`) differs from the dispatched SHA (`cc6dd087`); the difference is `dry-run.sh` and its stub only, which no workflow runs.

**2. [Rule 3 - Blocking, reported not fixed] The full dry run cannot reach `success`.** `safety / clippy-linux` and `clippy-macos` fail on `develop` code (`collect.rs:863`, `clippy::type_complexity`). Fixing it needs a change under `crates/` (against plan rule 10 and the scope boundary), so it is logged to `deferred-items.md` and reported. See Open items.

**3. [Minor] Branch name vs the executor's agent-branch guard.** The task names `feature/50-01-gates` explicitly; commits used plain `git commit` and no `gsd_run` commit step. No STATE.md or ROADMAP.md change.

**4. [Minor] `common.sh` is in the red commit** (helpers and the self-test harness; `cli_version`, `release_features`, `repo_name`, `workspace_versions` were added in the feat commit).

**5. [Minor] Fixtures.** The fixture workspaces of the `plan` and `version` self-tests are made in a `mktemp -d` folder by `make_fixture_ws` instead of committed under `testdata/plan/` and `testdata/version/`. The bad workflow cases of `check-workflow.py` are derived from one committed good fixture (`testdata/workflows/good/`) by text edits in a temp dir.

**6. [Minor] `--planted` match.** It needs the report line `<n> vulnerabilit(y|ies) found`, not the bare text `vulnerabilit` (the scan header line `Scanning ... for vulnerabilities` contains it even when none are found).

**7. [Minor] `dry-run.sh` details.** It reads the remote head with `git ls-remote origin refs/heads/<branch>` (not a possibly stale `origin/<branch>`); it takes the run ids that exist before the dispatch and picks the new id with the head SHA (no clock comparison); it has two extra settings `FIND_POLL_S` and `FIND_WAIT_S`; `RETRY_S` was added by deviation 1.

**8. [Minor] The comment text of `release.yml` avoids the exact strings that the plan's acceptance greps count** (`needs.plan.outputs.release == 'true'` = 2, `scripts/release/plan.sh` = 1).

## Known Stubs

| File | Stub | Reason | Resolved by |
|---|---|---|---|
| `.github/workflows/release-linux.yml` | job `not-built` (exits 1 when `release` is true) | intentional fail-closed interface file | plan 50-02 |
| `.github/workflows/release-macos.yml` | job `not-built` | intentional | plan 50-03 |
| `.github/workflows/release-reports.yml` | job `not-built` | intentional | plan 50-04 |

## Threat Flags

None beyond the plan's threat model. T-50-01..T-50-06 are mitigated as planned (positive allow in `plan.sh`, R1-R10 on every PR, `env:`-only inputs, audit gate with planted proof, `github.event_name` in the concurrency group, bounded waits in `dry-run.sh`). T-50-SC: `cargo-audit` 0.23.0 only, `--locked --version`; no new dependency in `Cargo.lock`.

## Open items and questions for the orchestrator

1. **Develop has a red Safety clippy gate** (`clippy::type_complexity`, `crates/storage-engine/src/collect.rs:863`, from #325/44-01). Safety is not run on push or PR, so nobody saw it. It blocks any full dry run and any release run from reaching `success`. It needs a small fix PR (a `type` alias) under another plan or issue; I did not make one and did not open an issue. Plans 50-04 and 50-05 expect `dry-run.sh ... --expect success` and will hit it until it is fixed. Also: the phase gate `dry-run.sh develop --expect success` needs it.
2. **`check-version.sh free`** treats any `git ls-remote` failure as "tag free"; only exit code 2 means no tag. This matches the old `release.yml`, and release mode cannot reach `tag` in this tree. Fix it in 50-05 (where the write job lives).
3. **`check-workflow.py` R8** parses `ci.yml` and `safety.yml` fully (they are called by `release.yml`). A later edit there that uses YAML outside the supported subset turns `release-scripts` red on unrelated PRs; the error message names the line, and the parser can be extended.
4. The PR run of `release.yml` and `fuse-t-smoke` ran on this PR (the lock change starts `fuse-t-smoke`): green. `gh pr checks 417` was not at exit 0 yet when I stopped only because the Linux/macOS CI jobs of the last push (`5a27d66f`) were still running; the jobs that had finished were green. Merging is left to the orchestrator.
5. Orphan: `origin/develop` moved to `669849f6` during the work (storage-s3 changes, no `Cargo.lock` change); no rebase was needed or done.

## Self-Check: PASSED

- Files exist in the worktree (`scripts/release/*`, three interface files, `.cargo/audit.toml`): checked with `git ls-files`.
- All nine commits are ancestors of `HEAD` (`git rev-list --count ade20ff1..HEAD` = 9) and pushed (`origin/feature/50-01-gates` = `5a27d66f`).
- `git status` of the worktree clean; this SUMMARY and `deferred-items.md` are in the main checkout and not committed.
