---
phase: 51-distribution-and-the-real-release
verified: 2026-12-15T03:26:03Z
status: passed
score: 5/5 must-haves verified (3 ruleset plan truths by owner override)
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .github/workflows/brew-install.yml
  - .github/workflows/release-dist.yml
  - .github/workflows/release-linux.yml
  - .github/workflows/release.yml
  - .planning/phases/51-distribution-and-the-real-release/51-01-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-01-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-02-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-02-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-03-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-03-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-04-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-04-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-05-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-05-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-06-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-06-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-07-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-07-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-08-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-08-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-09-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-09-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-10-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-10-SUMMARY.md
  - .planning/phases/51-distribution-and-the-real-release/51-11-PLAN.md
  - .planning/phases/51-distribution-and-the-real-release/51-11-SUMMARY.md
  - Formula/slicefs.rb
  - README.md
  - docs/design/release-pipeline.md
  - docs/user/README.md
  - docs/user/install.md
  - scripts/release/brew-test.sh
  - scripts/release/check-workflow.py
  - scripts/release/dry-run.sh
  - scripts/release/formula.sh
  - scripts/release/image.sh
  - scripts/release/image/Dockerfile
  - scripts/release/make-notes.sh
  - scripts/release/manifest.sh
  - scripts/release/packages.sh
  - scripts/release/packaging/nfpm.yaml
  - scripts/release/test-package.sh
  - scripts/release/testdata/formula/SHA256SUMS
  - scripts/release/testdata/formula/slicefs-v1.2.3.rb
  - scripts/release/testdata/image/docker
covered_digest: "v4:sha256:b4402abf5e2053ef3643ea4883c05c7136916625e1d015ad5458577822778e43"
behavior_unverified: 0
overrides_applied: 3
overrides:
  - must_have: "Right before the release, the owner ran the ruleset PUT of the Q-2 answer, after a probe that was refused; the read-back shows exactly one bypass actor; the probe after the PUT pushed and deleted a v* tag; no probe tag and no probe branch is left"
    reason: "Owner answer of 2026-12-15: accept. Ruleset 29175082 was disabled by owner decision on 2026-12-14 in place of a bypass actor: GitHub refuses the GitHub Actions app as a bypass actor (HTTP 422) on a repository of a personal account. The tag v2.6.0 was pushed by the job tag of release.yml on main. No probe tag or probe branch is left."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:10:00Z"
  - must_have: "Right before the dispatch, on the main SHA of plan 51-09: the version gate passes, the name v2.6.0 is free, the crash gate prints CRASH ok, the ruleset has the bypass actor of the Q-2 answer, and main has no commit after the gated merge"
    reason: "Owner answer of 2026-12-15: accept. Ruleset 29175082 was disabled by owner decision on 2026-12-14 in place of a bypass actor: GitHub refuses the GitHub Actions app as a bypass actor (HTTP 422) on a repository of a personal account. The ruleset clause is replaced by this decision. The other gates passed."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:10:00Z"
  - must_have: "The bypass stays after the release (Q-2-after: keep, from the owner's Q-2 answer); in Task 2 the owner sees the read-back and a ready rollback body, and a rollback, if the owner chooses one in that session, has a read-back"
    reason: "Owner answer of 2026-12-15: accept. Ruleset 29175082 was disabled by owner decision on 2026-12-14 in place of a bypass actor: GitHub refuses the GitHub Actions app as a bypass actor (HTTP 422) on a repository of a personal account. There is no bypass to keep. The ruleset stays disabled with no bypass actor until the owner enables it again."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:10:00Z"
re_verification:
  previous_status: human_needed
  previous_score: 5/5
  updated: "2026-12-15T04:10:00Z"
  change: "Record update. The owner accepted the three ruleset plan truths on 2026-12-15: ruleset 29175082 disabled by owner decision of 2026-12-14 in place of a bypass actor (GitHub refuses the Actions app bypass on a personal repository). No code was read again and no code changed."
human_verification: []
resolved_human_verification:
  - test: "Owner decision on the tag ruleset. Three plan truths say that ruleset 29175082 has one bypass actor (the GitHub Actions app) before and after the release: 51-09 truth 5, 51-10 truth 1 (the ruleset clause) and 51-11 truth 5. The read-back now gives enforcement 'disabled' and bypass_actors []. GitHub refused the bypass actor with HTTP 422 on a personal-account repository (51-09-SUMMARY.md). The owner disabled the ruleset on 2026-12-14. Accept the deviation with the overrides in the section Human Verification Required, or ask for a new tag guard."
    expected: "Three override entries in this frontmatter (text in the section Human Verification Required), or a new issue for a tag guard that works on a personal-account repository"
    why_human: "The plan truths are false as written. The release itself came from release.yml on main (verified), and the REL-06 and REL-07 texts and the roadmap criteria do not name the ruleset. But while the ruleset is disabled, any account with push access can push a v* tag. The owner decision is on record (51-09-SUMMARY.md, 51-11-SUMMARY.md, STATE.md line 170). Only the override entries are missing."
---

# Phase 51: Distribution and the real release Verification Report

**Phase Goal:** A user can install SliceFS from a Homebrew tap, `.deb` and `.rpm` packages or a Docker image. The milestone ends with a real release from `main`.
**Verified:** 2026-12-15T03:26:03Z
**Status:** passed (3 ruleset plan truths by owner override)
**Re-verification:** Record update on 2026-12-15T04:10:00Z. The owner accepted the disabled tag ruleset in place of a bypass actor on 2026-12-15. The code was not read again.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. `git diff --name-only 9338c6b6 HEAD -- . ':!.planning'` in the worktree gives no file. The release evidence is from GitHub: release `v2.6.0`, release run 49427295233 (`release.yml` on `main` at `c257befd`), dry run 49397257059, tap run 49438807621 (`brew-install.yml` on `main` at `2aaef965`) and PR run 49432161684. `git diff --stat c257befd d6c67871` is empty, so the release SHA has the same tree as the dry-run SHA.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | The release notes give the `xattr -d com.apple.quarantine` command for the unsigned macOS binary. | VERIFIED | `gh release view v2.6.0 --json body`: section `## Install`, sub-section `### macOS archive` says that the macOS binary is not signed and gives `xattr -d com.apple.quarantine slicefs` (body line 159). It also says that the Homebrew install does not need this step. Source: `scripts/release/make-notes.sh` (contains the command). |
| 2 | `brew install` from the tap (the slicefs repository, tapped with its full URL) installs the release binary, and it runs. | VERIFIED | Run 49438807621: workflow `.github/workflows/brew-install.yml`, event `workflow_dispatch`, branch `main`, head `2aaef965`, conclusion success, 8 of 8 jobs success. The log has the line `brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs` 4 times, the line `slicefs 2.6.0` 4 times, and `BREW ok mode=tap ... version=v2.6.0` on Darwin arm64, Darwin x86_64, Linux x86_64 and Linux aarch64. `brew-test.sh` mode `tap` with source `github` taps the repository by `GH_REPO_URL` (line 29) and runs `slicefs --version`. `Formula/slicefs.rb` on `origin/main` equals the worktree file. |
| 3 | The `.deb` and `.rpm` packages install in clean containers, and the Docker image prints the version with `slicefs --version`. | VERIFIED | Release run 49427295233, jobs `dist / packages-test-x86_64` and `dist / packages-test-aarch64` (success): 10 lines `PKG ok`, for each architecture the `.deb` on `debian:12`, `ubuntu:22.04`, `ubuntu:24.04` and the `.rpm` on `fedora:45`, `rockylinux:9`; each with `slicefs --version: slicefs 2.6.0`. `test-package.sh` prints `PKG ok` only after the remove and the check that `/usr/bin/slicefs` is gone (lines 61-69). Jobs `dist / image-amd64` and `dist / image-arm64`: `--version: slicefs 2.6.0`, `fusermount3 -V` and `mount: ok`. Job `image-push` pushed these saved images (see truth 4). Limit: no `docker run` of the pulled image was done here (brief rule). The anonymous manifest request for `ghcr.io/o2alexanderfedin/slicefs:v2.6.0` gave HTTP 200 with index digest `sha256:bf5d4c03...` and children amd64 `sha256:99da38fb...` and arm64 `sha256:d04fa2f7...`, the same digests as the push log. |
| 4 | A real release is tagged and published from `main` through `release.yml`, with the version v2.6.0. It goes through the draft step, and all files of Phase 50 and Phase 51 are on it. | VERIFIED | `gh release view v2.6.0`: `isDraft false`, `isPrerelease false`, `publishedAt 2026-12-15T00:33:46Z`, `targetCommitish c257befd`, 13 assets (2 `.deb`, 2 `.rpm`). `git ls-remote --tags origin v2.6.0`: annotated tag `0b5eab2b` peels to `c257befd`; `c257befd` is on `origin/main` (merge of PR #612). Run 49427295233: path `.github/workflows/release.yml`, event `workflow_dispatch`, branch `main`, conclusion success; all 43 jobs success, among them `draft` ("Create the draft, upload every file, read the list back"), `tag`, `publish` and `image-push`. `bash scripts/release/manifest.sh v2.6.0` gives the same 13 names as the release assets (`diff` empty). `SHA256SUMS` of the release equals the 12 GitHub asset digests (`diff` empty). The attestations API has an attestation for each of the 12 digests; `gh attestation verify SAFETY-REPORT.md` exits 0 with predicate `https://slsa.dev/provenance/v1` and signer `release.yml@refs/heads/main`. |
| 5 | #178 is closed (with #179 to #195, except #191, which stays open until 2027-11-18), and Product-readiness #162 and #163 are closed as duplicates. | VERIFIED | `gh issue view`: #178 CLOSED (completed); #179 to #190 and #192 to #195 CLOSED (completed); #191 OPEN; #162 and #163 CLOSED with reason DUPLICATE. Sub-issues of #178: `[179..190, 192..195]`, #191 is not in the list. |

**Score:** 5/5 truths verified (0 present, behavior-unverified). The three plan truths about the tag ruleset are passed by owner override of 2026-12-15.

### Plan must-haves (merged in; none reduce the roadmap scope)

| Plan truth | Status | Evidence |
|------------|--------|----------|
| 51-01 truths 1, 2, 4: owner answers as fixed lines; Q-1 closed by #593 | VERIFIED | 51-01-SUMMARY.md lines 41-57 equal the fixed lines of 51-CONTEXT.md lines 86-102. `check-version.sh tag v2.6.0` prints `VERSION tag ok version=v2.6.0`. The `verify.key-links` tool reports 0/4 for 51-01, but the cause is its pattern match: the lines `Q-2: a`, `Q-4: ...` and `Q-2-fallback: ...` are in both files (grep) |
| 51-01 truth 3: read-only baseline of the ruleset and write permissions before code work | record evidence only | A past state; it cannot be read back now |
| 51-02: formula generator, verify, local-tap install on three runners, FUSE-T requirement, no quarantine, `brew-install.yml` | VERIFIED | `formula.sh --self-test`: `SELFTEST formula.sh ok cases=29`. Release run jobs `dist / brew-macos-latest` and `dist / brew-macos-15-intel`: in each, the negative case without FUSE-T prints `brew install --cask macos-fuse-t/cask/fuse-t`, then FUSE-T is installed; each prints `no quarantine attribute on the installed binary` and `BREW ok mode=local` (arm64 and x86_64). The arm64 log lists the installed man pages and the bash completion file. Linux x86_64 and aarch64: `BREW ok` in jobs `dist / brew-ubuntu-24.04` and `dist / brew-ubuntu-24.04-arm`. `brew-install.yml`: `pull_request` with paths `Formula/**` and the formula scripts, `workflow_dispatch` with source `github` or `checkout`, `contents: read` |
| 51-03: four packages from the glibc archives, pinned nfpm, depends on `fuse3` and glibc, no install scripts, no e-mail, clean-container tests | VERIFIED | `packages.sh --self-test`: `SELFTEST packages.sh ok cases=34`. `nfpm.yaml` depends `fuse3` and `libc6 (>= ${MIN_GLIBC})` / `glibc >= ${MIN_GLIBC}`, no `scripts` section (line 9). No e-mail pattern in `Formula/` or `scripts/release/packaging/`. Container tests: truth 3 |
| 51-04: image build, test, guarded push, labels checked before login, only the docker CLI | VERIFIED | `image.sh --self-test`: `SELFTEST image.sh ok cases=67`, with the guard cases for `MODE`, `GITHUB_ACTIONS`, `GITHUB_EVENT_NAME` and `GITHUB_REF` (each "no docker call"). Push log of run 49427295233: `IMAGE PUSH ok tag=v2.6.0 digest=sha256:bf5d4c03...`, tags `v2.6.0` and `latest`, pull of the amd64 image by digest after the push |
| 51-05: musl step reads only the Ubuntu lists | VERIFIED | `release-linux.yml` lines 70-84 (no retry). Release run jobs `linux / linux-x86_64-musl` and `linux / linux-aarch64-musl`: success, 0 lines with `packages.microsoft.com`. The PR run of truth 2 was not read again; the release run gives the same proof. #462 CLOSED |
| 51-06: `release-dist.yml` with no write permission; `dist` in the needs of every write job; 13 release files; `## Install` section | VERIFIED | `release-dist.yml` has `contents: read` and jobs `packages`, `packages-test`, `image`, `brew`. `release.yml` lines 182-184 and 233-396: `dist` is in the needs of `assemble`, `draft`, `tag`, `publish` and `image-push`. Release notes: truth 1 and the apt, dnf, docker and brew commands (body lines 110-162). The PR run of truth 5 is record evidence only; the release run gives the full-mode proof (truth 4) |
| 51-07: release-only `image-push` with `packages: write`; checker rules R2-R4, R11, R12; `dry-run.sh` counts `image-push` | VERIFIED | `check-workflow.py release.yml`: `WORKFLOW ok jobs=17 write=draft,image-push,publish,tag`. `check-workflow.py --self-test`: `ok cases=52`, with R2, R3, R4, R11 and R12 failure cases. `dry-run.sh --self-test`: `ok cases=39`, with the case "job image-push ran". `ci.yml` job `release-scripts` runs `selftest.sh`, which runs the checker on `release.yml` (line 83). Truth 4: job `tag` runs `publish.sh tag` with `github.token`; `release.yml` has no deploy key and no `environment:`. Truth 5 (the dispatch dry run of the branch) is record evidence only; dry run 49397257059 on `develop` gives the same proof (51-09 row) |
| 51-08: `docs/user/install.md`, README links, pipeline design page; `docs-check.py pages` | VERIFIED (the af:plain pass is record evidence only) | `install.md` has the tap by full URL, apt, dnf, docker with `--device /dev/fuse --cap-add SYS_ADMIN`, `xattr -d com.apple.quarantine`, `sha256sum -c SHA256SUMS` and `gh attestation verify`. `README.md` and `docs/user/README.md` link the page; `README.md` line 231 lists `brew-install.yml` in the CI table. `python3 -I scripts/docs-check.py pages`: `pages: ok` |
| 51-09 truths 1-4: version and crash gates, D-12 dry run on `develop`, Phase 50 verification, owner merge into `main`, CI and first storage-s3 run on `main` | VERIFIED | Dry run 49397257059 (`release.yml`, `develop`, `d6c67871`): success; `draft`, `tag`, `publish`, `image-push` skipped; `assemble` log `ASSEMBLE ok version=v2.6.0 files=13 min-glibc=2.34`. Crash run 49397259597 (`develop`, `d6c67871`): success. `c257befd` is a merge commit with parent `d6c67871`. Run 49412911175 (`ci.yml`, `main`): success. Run 49412911126 (`storage-s3.yml`, `main`): success, recorded in `42-VERIFICATION.md` line 86. `50-VERIFICATION.md` exists. The line `DRYRUN ok` is record evidence only |
| 51-09 truth 5: ruleset PUT with one bypass actor; the probe after the PUT pushed and deleted a `v*` tag | PASSED (override) | GitHub refused the PUT with HTTP 422 (record). The owner disabled the ruleset. Read-back now: `{"enforcement":"disabled","bypass_actors":[]}`. No probe tag and no probe branch is left (`git ls-remote`). See Human Verification |
| 51-10 truth 1: gates before the dispatch, including "the ruleset has the bypass actor" | PASSED (override, the ruleset clause) | Version gate and crash gate: see 51-09. The ruleset clause is false as written: the ruleset was disabled, not bypassed |
| 51-10 truth 2: the owner confirmed the release in the session | record evidence only | A past session event; it cannot be read back |
| 51-10 truths 3-5: published release, tag, attestations, notes, image | VERIFIED | Truths 1, 3 and 4. GHCR package is public: an anonymous token request and the manifest request for `v2.6.0` gave HTTP 200 |
| 51-11 truths 1-4, 6: formula on `main`, tap check by full URL, README, issues, planning records | VERIFIED | Formula sha256 values equal the `SHA256SUMS` lines of `macos-universal` (2 times), `linux-x86_64-gnu` and `linux-aarch64-gnu`, and so the GitHub asset digests. PR run 49432161684 (`brew-install.yml`, pull request, head `99ad1960`): success, 4 lines `BREW ok mode=tap ... version=v2.6.0`. Tap run on `main`: truth 2. `README.md` on `origin/main` names v2.6.0 (3 lines) and has no line "No release is published". Issues: truth 5. Truth 6: `STATE.md` lines 35-37 (Phase 51 complete, 100%), ROADMAP progress row "11/11 Complete", REQUIREMENTS.md REL-06 and REL-07 checked, `42-VERIFICATION.md` line 86 has run 49412911126 |
| 51-11 truth 5: the bypass stays after the release (Q-2-after: keep) | PASSED (override) | There is no bypass to keep. The ruleset is disabled with no bypass actor. See Human Verification |

### Required Artifacts

`gsd-tools query verify.artifacts`, run from the worktree on each plan: 51-01 1/1, 51-02 3/4, 51-03 3/3, 51-04 2/3, 51-05 1/1, 51-06 4/4, 51-07 3/3, 51-08 2/2, 51-09 1/1, 51-10 1/1, 51-11 2/2. The two misses are directories (`scripts/release/testdata/formula/`, `scripts/release/testdata/image/`) that the tool does not read ("Not a file"). Both exist: `formula/` has `SHA256SUMS` and `slicefs-v1.2.3.rb`, and `image/` has `docker`. The self-tests use them.

| Artifact | Status | Details |
|----------|--------|---------|
| `Formula/slicefs.rb` | VERIFIED | v2.6.0, `FuseTRequirement`, sha256 values equal the release digests; on `origin/main` |
| `scripts/release/formula.sh`, `brew-test.sh` | VERIFIED | self-test 29 cases; tap mode used by runs 49438807621 and 49432161684 |
| `scripts/release/packages.sh`, `test-package.sh`, `packaging/nfpm.yaml` | VERIFIED | self-test 34 cases; 10 `PKG ok` lines in the release run |
| `scripts/release/image.sh`, `image/Dockerfile` | VERIFIED | self-test 67 cases; `IMAGE PUSH ok` in the release run |
| `.github/workflows/release-dist.yml`, `release.yml`, `brew-install.yml`, `release-linux.yml` | VERIFIED | checker `WORKFLOW ok`; release run 43 of 43 jobs success |
| `scripts/release/check-workflow.py`, `dry-run.sh`, `manifest.sh`, `make-notes.sh` | VERIFIED | self-tests 52 and 39 cases; manifest equals the 13 assets |
| `docs/user/install.md`, `docs/design/release-pipeline.md` | VERIFIED | `docs-check.py pages` ok |

### Key Link Verification

`gsd-tools query verify.key-links` on each plan: 51-02 3/3, 51-03 2/2, 51-04 2/2, 51-05 1/1, 51-06 4/4, 51-07 4/4, 51-08 3/3, 51-09 2/2, 51-10 2/2, 51-11 2/2. 51-01 0/4 is a tool false negative (see the 51-01 row above).

| From | To | Via | Status |
|------|----|-----|--------|
| `release.yml` job `dist` | `release-dist.yml` | `uses:` (line 184); `dist` in the needs of every write job | WIRED |
| `release.yml` job `image-push` | `scripts/release/image.sh` | `image.sh push` (line 426), after `publish` | WIRED |
| `brew-install.yml` | `brew-test.sh` -> `formula.sh` | jobs `mechanics` and `tap` | WIRED |
| `packages.sh` | `packaging/nfpm.yaml` | `nfpm package -f` | WIRED |
| `ci.yml` job `release-scripts` | `check-workflow.py` | `selftest.sh` line 83 | WIRED |

### Data-Flow Trace (Level 4)

| Artifact | Data | Source | Real data | Status |
|----------|------|--------|-----------|--------|
| `Formula/slicefs.rb` | sha256 values | published `SHA256SUMS` of v2.6.0 | yes: equal to the GitHub asset digests | FLOWING |
| release notes `## Install` | commands and file names | `make-notes.sh` with version v2.6.0 | yes: names match the assets | FLOWING |
| GHCR `v2.6.0` | image digests | `image-push` of the images that `dist / image-*` tested | yes: digests in the push log equal the registry manifest | FLOWING |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Release is published with 13 assets | `gh release view v2.6.0 --json isDraft,assets` | `isDraft false`, 13 assets | PASS |
| Assets equal the manifest | `bash scripts/release/manifest.sh v2.6.0` vs the asset names | `diff` empty | PASS |
| Version gate | `bash scripts/release/check-version.sh tag v2.6.0` | `VERSION tag ok version=v2.6.0` | PASS |
| Workflow rules | `python3 scripts/release/check-workflow.py` | `WORKFLOW ok jobs=17 write=draft,image-push,publish,tag` | PASS |
| Script self-tests | `--self-test` of `formula.sh`, `packages.sh`, `image.sh`, `check-workflow.py`, `dry-run.sh` | 29, 34, 67, 52, 39 cases ok | PASS |
| Attestation | `gh attestation verify SAFETY-REPORT.md -R o2alexanderfedin/slicefs` | exit 0, SLSA provenance v1, `release.yml@refs/heads/main` | PASS |
| Image in the registry | anonymous token, then manifest of `v2.6.0` | HTTP 200, amd64 and arm64 children | PASS |

### Probe Execution

No probes. The plans declare no `probe-*.sh` script.

### Requirements Coverage

The SUMMARY `requirements-completed` keys are mixed: 51-01, 51-08, 51-09 and 51-10 have `[]`, and 51-11 lists REL-06 and REL-07 together with the Phase 50 IDs REL-01 to REL-05 and DOCF-01. This is a record gap only. The plans declare REL-06 and REL-07, and the evidence is in the rows below.

| Requirement | Source Plan | Description (short) | Status | Evidence |
|-------------|-------------|---------------------|--------|----------|
| REL-06 | 51-01, 51-02, 51-03, 51-04, 51-06, 51-07, 51-08, 51-10, 51-11 | Homebrew tap (#192), `.deb` and `.rpm` (#193), Docker image (#194); formula in the slicefs repository, tapped by full URL; macOS ships unsigned; notes give the `xattr` command | SATISFIED | Truths 1, 2 and 3; #192, #193, #194 CLOSED; #191 OPEN by owner decision, as the text allows |
| REL-07 | 51-01, 51-05, 51-06, 51-07, 51-09, 51-10, 51-11 | A real release tagged and published from `main` through `release.yml`; #178 closed (#191 out, open until 2027-11-18); #162 and #163 closed as duplicates | SATISFIED | Truths 4 and 5 |

No orphaned requirements: REQUIREMENTS.md maps REL-06 and REL-07 to Phase 51, and the plans claim both.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (33 files: every non-planning file in the `key-files` of the 51 SUMMARY files, plus `ci.yml` and `selftest.sh`) | - | `TBD` / `FIXME` / `XXX` / `TODO` / `HACK` / `PLACEHOLDER` | none | No hit |

Info items:

- The ROADMAP "Depends on" text of Phase 51 still says that the ruleset stays on with a bypass for the GitHub Actions app. The state is now "disabled, no bypass actor". It is the same point as the human item.
- Tech debt (checked with `gh issue view`): #191 OPEN (macOS signing and notarization, deferred by the owner until 2027-11-18; REL-06 and REL-07 allow it). #607 OPEN (`slicefs unmount` from another mount namespace). #608 OPEN (`docker stop` of a busy mount ends with no final commit). #156 OPEN (store format 11 of v2.6.0 is the base for later releases). None of these makes a requirement text fail.

### Human Verification Required

#### 1. Tag ruleset 29175082 is disabled, not bypassed: accepted

The owner accepted the three overrides on 2026-12-15. They are in the frontmatter. The text below is the record of the item.

**Test:** Run `gh api repos/o2alexanderfedin/slicefs/rulesets/29175082 --jq '{enforcement,bypass_actors}'`. The result is `{"bypass_actors":[],"enforcement":"disabled"}`. Read 51-09-SUMMARY.md lines 115-133 (HTTP 422 on the bypass actor, owner decision of 2026-12-14).
**Expected:** The owner accepts the deviation with the three overrides below, or files an issue for a new tag guard.
**Why human:** Three plan truths (51-09 truth 5, 51-10 truth 1 for its ruleset clause, 51-11 truth 5) expect one bypass actor that stays after the release. That state does not exist. The release was still made by `release.yml` on `main`, and rule R11 keeps `contents: write` in `release.yml` only. But with the ruleset disabled, an account with push access can push a `v*` tag by hand. The owner decision is on record in 51-09-SUMMARY.md, 51-11-SUMMARY.md and `STATE.md` line 170. Only the override entries in this file are missing.

To accept the deviation, add this to the frontmatter of this file:

```yaml
overrides:
  - must_have: "Right before the release, the owner ran the ruleset PUT of the Q-2 answer, after a probe that was refused; the read-back shows exactly one bypass actor; the probe after the PUT pushed and deleted a v* tag; no probe tag and no probe branch is left"
    reason: "GitHub refused the GitHub Actions app as a bypass actor with HTTP 422, because the repository belongs to a personal account. The owner set ruleset 29175082 to disabled with no bypass actor on 2026-12-14. The tag v2.6.0 was pushed by the job tag of release.yml on main. No probe tag or probe branch is left."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
  - must_have: "Right before the dispatch, on the main SHA of plan 51-09: the version gate passes, the name v2.6.0 is free, the crash gate prints CRASH ok, the ruleset has the bypass actor of the Q-2 answer, and main has no commit after the gated merge"
    reason: "The ruleset clause is replaced by the owner decision of 2026-12-14: ruleset 29175082 disabled, no bypass actor. The other gates passed."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
  - must_have: "The bypass stays after the release (Q-2-after: keep, from the owner's Q-2 answer); in Task 2 the owner sees the read-back and a ready rollback body, and a rollback, if the owner chooses one in that session, has a read-back"
    reason: "There is no bypass to keep. Ruleset 29175082 stays disabled with no bypass actor until the owner enables it again (owner decision 2026-12-14)."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

### Gaps Summary

No gap blocks the phase goal. Release v2.6.0 is published from `main` through `release.yml`. It went through the draft step, and it has the 13 files of Phase 50 and Phase 51, with 2 `.deb` and 2 `.rpm` files. The tag points at the main SHA, and each file in `SHA256SUMS` has a provenance attestation. The notes give the `xattr` command for the unsigned macOS binary. The formula on `main` has the release digests, and a tap by the full repository URL installs v2.6.0 on four runners. The packages install and remove in clean containers on both architectures. The image prints `slicefs 2.6.0`, and the pushed image is public on GHCR. #178, #162 and #163 are closed, and #191 stays open.

One point needed the owner: the tag ruleset is disabled, not bypassed, so three plan truths are false as written. The owner accepted this by override on 2026-12-15. The open items #191, #607, #608 and #156 are tracked and do not make a requirement text fail.

---

_Verified: 2026-12-15T03:26:03Z_
_Verifier: Claude (gsd-verifier)_
