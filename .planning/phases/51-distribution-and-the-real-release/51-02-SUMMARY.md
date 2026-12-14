---
phase: 51-distribution-and-the-real-release
plan: 02
subsystem: release
tags: [homebrew, formula, ci, rel-06]
status: complete
requires: [51-01]
provides:
  - scripts/release/formula.sh (make | verify | --self-test)
  - scripts/release/brew-test.sh (fixture | local | tap)
  - .github/workflows/brew-install.yml (jobs mechanics, tap)
affects: [51-06, 51-11]
tech-stack:
  added: []
  patterns: [formula generated from SHA256SUMS, local tap via brew tap-new --no-git, fatal Requirement for FUSE-T]
key-files:
  created:
    - scripts/release/formula.sh
    - scripts/release/brew-test.sh
    - scripts/release/testdata/formula/SHA256SUMS
    - scripts/release/testdata/formula/slicefs-v1.2.3.rb
    - .github/workflows/brew-install.yml
  modified: []
decisions:
  - "Formula has no version line: Homebrew scans it from the archive name (proven for X.Y.Z, -rc.1, -beta.2, -rc1); strict audit called the explicit line redundant; brew test asserts it"
  - "macOS url/sha256 sit in on_arm and on_intel inside on_macos (same universal archive): strict audit forbids url directly in on_macos"
  - "brew audit --strict stays report only although clean, so a new Homebrew rule cannot block the release run of 51-06"
  - "brew-test.sh installs the FUSE-T cask only when CI=true; on a dev machine it stops and prints the cask command"
metrics:
  duration: ~75 min
  completed: 2026-12-14
estimate:
  tokens: 110000
  tasks: 3
actuals:
  tokens: 6700
  tasks: 2
  commits: 10
plan_head_before: 0d711ff7d8c4030986f205ddfc47591baa0c7592
plan_head_after: efc9fd63f91f5a4b76b9af03f08210716cdbf491
---

# Phase 51 Plan 02: Homebrew formula generator and install check Summary

`formula.sh` writes a Homebrew formula from a release `SHA256SUMS` (macOS universal archive behind a fatal FUSE-T Requirement, Linux glibc archives in on_intel/on_arm) and checks it by download; `brew-test.sh` and `brew-install.yml` prove the install from a local tap on macOS arm64, macOS x86_64, Linux x86_64 and Linux aarch64 with Homebrew 7.

## PR and commits

- PR #597 into develop (ready, not merged; Task 3 is the orchestrator merge). Head `efc9fd63f91f5a4b76b9af03f08210716cdbf491`. `gh pr checks 597` exit 0 (27 pass, 8 skipping). The head does NOT contain the current origin/develop: PR #598 (51-03) merged as `c8929e72` after the last push. A merge of develop into the branch and one more check round are needed before the merge (not done: executors merge develop in only on request).
- `1a6ee588` feat(51-02): formula generator and local-tap install check (#192)
- `aa70b269` test(51-02): self-test of the formula text and the sha256 check (red)
- `9e44470a` feat(51-02): sha256 check of a formula and the tap check by full URL (#192)
- `efc9fd63` docs(51-02): script headers name formula.sh verify and formula.sh make (the must_haves key_links grep `formula.sh make` found 0 before)
- `e93ac0a9` merge of develop into the branch, pushed by another actor (not by this executor) while the checks ran. `commits: 10` = `git rev-list --count 0d711ff7..HEAD`; it counts that merge and the 5 develop commits it brought. This plan's own commits: 4.
- actuals.tokens: chars/4 over the 5 files of the plan (26966 chars).

## PR runs of brew-install.yml

- 49232660241 (head 1a6ee588): 8/8 jobs success.
- 49233247765 (head 9e44470a): cancelled by the concurrency group when e93ac0a9 was pushed.
- 49234000610 (head e93ac0a9): 8/8 jobs success. Also CI 49234000631 success, Release (PR run) 49234000765 success.
- 49238218280 (head efc9fd63, final): success. Also CI 49238218275 success, Release (PR run) 49238218265 success.

BREW ok lines (run 49234000610; 49232660241 is the same):

| Leg | fixture | local |
|---|---|---|
| macos-latest | `BREW ok mode=fixture os=Darwin arch=arm64 version=v1.2.3` | `BREW ok mode=local os=Darwin arch=arm64 version=v1.2.3` |
| macos-15-intel | `BREW ok mode=fixture os=Darwin arch=x86_64 version=v1.2.3` | `BREW ok mode=local os=Darwin arch=x86_64 version=v1.2.3` |
| ubuntu-24.04 | `BREW ok mode=fixture os=Linux arch=x86_64 version=v1.2.3` | `BREW ok mode=local os=Linux arch=x86_64 version=v1.2.3` |
| ubuntu-24.04-arm (report only) | `BREW ok mode=fixture os=Linux arch=aarch64 version=v1.2.3` | `BREW ok mode=local os=Linux arch=aarch64 version=v1.2.3` |

Homebrew versions: 7.0.17 (ubuntu-24.04), 7.0.19 (both macOS), 7.0.20 (ubuntu-24.04-arm).

Job `tap`: green on all four legs with the install step skipped; the first step printed "No Formula/slicefs.rb in this commit: nothing to install (the first release adds it)." The `tap` mode itself (source checkout, a file:// one-commit git repo) was run once locally in the `homebrew/brew` container: `BREW ok mode=tap os=Linux arch=x86_64 version=v1.2.3-rc.1`.

## Negative FUSE-T case (macos-latest, run 49232660241)

```
== negative case: brew install local/slicefs-test/slicefs with no FUSE-T
negative | ==> Trusted formula local/slicefs-test/slicefs
negative | slicefs: SliceFS needs FUSE-T on macOS. Install it first:
negative |   brew install --cask macos-fuse-t/cask/fuse-t
negative | ::error::An unsatisfied requirement failed this build.
negative exit: 1
negative case ok: the install failed and printed the cask command
== install FUSE-T (CI only)
...
no quarantine attribute on the installed binary
```

In 9e44470a the negative install runs with `env -u GITHUB_ACTIONS`, so Homebrew no longer adds the `::error::` annotation for this expected failure (run 49234000610 has none). macos-15-intel prints the same lines plus a Homebrew notice: Intel macOS is Tier 3 for Homebrew since September 2026 and gets no bottles (does not affect this formula, which has none).

## brew audit --strict

First run (local `homebrew/brew` container, Homebrew 4.6.20, before the change):

```
* line 29, col 5: `on_macos` cannot include `url`. Only `livecheck`, ..., `on_intel`, `on_arm`, ... are allowed.
* line 30, col 5: `on_macos` cannot include `sha256`. ...
* Stable: `version 1.2.3` is redundant with version scanned from URL
Error: 3 problems in 1 formula detected.
```

Decision: all three were real, so fixed in the generator (url/sha256 in on_arm + on_intel inside on_macos; no `version` line). `brew ruby -e 'puts Version.parse(url)'` gave 1.2.3, 1.2.3-rc.1, 2.6.0, 2.6.0-beta.2, 10.0.1-rc1 for the release and file:// url forms. After the fix: `audit exit: 0` on all four CI legs (Homebrew 7.0.17-7.0.20) and in the container. The step stays report only (comment in brew-test.sh).

## Red output (Task 2, commit aa70b269)

```
  ok: fixture archives
  FAIL: verify a formula of the fixture archives (exit 1, want 0)
      | formula.sh: verify: not done
  FAIL: checks the four url lines (macOS arm, macOS intel, two Linux) (no line: FORMULA ok urls=4)
  ok: verify after one byte of one archive changed
  FAIL: names the url (no text: file:///.../dist/slicefs-v1.2.3-linux-x86_64-gnu.tar.gz)
  ok: verify a formula with no url
  ok: verify refuses an http:// url
SELFTEST FAILED: formula.sh 3 of 29 cases
```

The green commit 9e44470a changed this expectation from `urls=4` to `urls=3` ("checks the three archive urls"): `verify` checks identical url/sha256 pairs once, and the macOS arm and intel blocks name the same universal archive.

## Self-test cases (green: `SELFTEST formula.sh ok cases=29`, on the Mac and in slicefs-fusetest)

make from fixture sums; golden text; pre-release v1.2.3-rc.1 (archive url, release notes url, no version line); `--base-url file:///x/` (file:// urls, no default url); base url with a quote (exit 1); http:// base url (exit 1); no aarch64 gnu line (exit 1, names it); doubled line (exit 1, names it); 63-hex line (exit 1, names it); musl lines ignored; version `1.2.3` (exit 1); version `v1.2.3;id` (exit 1); no sums file (exit 1); fixture archives; verify passes (`FORMULA ok urls=3`); verify after one changed byte (exit 1, names the url); verify with no url (exit 1); verify refuses http:// (exit 1).

## Local gates

- `bash scripts/release/selftest.sh` on the Mac: `SELFTEST ok files=25`; in slicefs-fusetest: `SELFTEST ok files=25`.
- `python3 -I scripts/release/check-workflow.py .github/workflows/brew-install.yml`: exit 1 with only R6 and R10 (rules specific to release.yml); no R1, R2, R7, R9 line; not exit 2 (the file is inside the parser's YAML subset).
- actionlint (rhysd/actionlint image): exit 0.
- Plan acceptance greps: all as expected (self-test header 1, cask command in golden 1, write permissions 0, HOMEBREW_NO_REQUIRE_TAP_TRUST 0 in both files, full repo URL in brew-test.sh 1, `verify` in formula.sh 9).
- Nothing under crates/ changed: no cargo test, no storage-inventory gate. No cargo build ran in the worktree (no target dir).

## Assumptions

- A5: proven. `brew tap-new --no-git` local tap works; file:// urls in a formula work; on_intel/on_arm with url/sha256 inside on_linux (and inside on_macos) work. `brew install ./file.rb` was not used.
- A6: proven. `Requirement` with `fatal true` and `satisfy(build_env: false)` works in a tap formula on Homebrew 7.0.19 (macOS); the message reaches the user.
- A7: explicit `version` is NOT accepted by `brew audit --strict` (redundant) - dropped. Homebrew IS present on ubuntu-24.04-arm (7.0.20) and the leg passed.
- A11: proven. The installed binary has no com.apple.quarantine attribute on both macOS runners.

## Deviations from Plan

1. Branch `feature/51-02-homebrew` (orchestrator instruction), not `feature/51-02-formula`; the verify commands were run with this name.
2. [Design change, audit-driven] No `version` line in the formula; the `tap` job reads the version from the macOS archive url, not from a `version` line. macOS url/sha256 in on_arm/on_intel blocks.
3. The `tap` mode of brew-test.sh and the job `tap` came in the Task 1 commit (not Task 2), and the audit step ran from the first CI run, to save one CI round.
4. [Rule 2] brew-test.sh installs the FUSE-T cask only when `CI=true`; elsewhere it stops with the cask command (no cask install on a developer machine).
5. [Rule 2] brew-test.sh restores the Homebrew developer mode after tap-new/test/audit when it was off before, and refuses to run when the tap it would create already exists (user Homebrew state stays as it was).
6. [Rule 1] fixture mode first listed its own SHA256SUMS.tmp in the sums; fixed before the first commit (only `*.tar.gz` are summed).
7. Linux caveats point to the release notes for the glibc floor (the generator does not know the measured value) instead of naming a version.
8. Linux aarch64 is report only through step-level `continue-on-error` on the brew steps (not job-level), so a failure there would not make `gh pr checks` fail.
9. The local brew runs used the `homebrew/brew` Docker image (no Homebrew on the Mac; nothing installed on the host). No `gh workflow run` was used (the file is not on main).

## Known Stubs

None. (The fixture stub binary is test data by design.)

## Threat Flags

None beyond the plan threat model: contents: read only, inputs through env:, verify accepts only https:// and file:// (redirects https only).

## Limits of the evidence

- The CI installs used a stub shell binary in the release layout. The real Mach-O and ELF binaries under `brew install` are first tested by plan 51-06 (`brew-test.sh local` on the dry-run archives).
- `brew-test.sh tap` with source `github` has never run (it needs `Formula/slicefs.rb` on the default branch; plan 51-11). Source `checkout` ran only in the container.
- The `-rc.1` version scan was proven only in the container (Homebrew 4.6.20); on Homebrew 7.x in CI only `v1.2.3` ran.
- Not run: `scripts/safety/clippy.sh` (no Rust changed); the `docker build` part of the plan's Linux verify command (the existing slicefs-fusetest image was used).
- The merge commit e93ac0a9 (not by this executor) changes none of the five files of this plan (`git diff --stat 9e44470a e93ac0a9` on them is empty).
- No flake seen. Nothing built, so no `cargo clean`. The `homebrew/brew` Docker image stays in the local Docker image store.

## Self-Check: PASSED

- Files exist on the branch: formula.sh, brew-test.sh, testdata/formula/SHA256SUMS, testdata/formula/slicefs-v1.2.3.rb, brew-install.yml.
- Commits 1a6ee588, aa70b269, 9e44470a, e93ac0a9 are ancestors of the PR head.
