---
phase: 51-distribution-and-the-real-release
plan: 06
subsystem: release
tags: [release, ci, packages, image, homebrew, rel-06, rel-07]
status: complete
requires: [51-01, 51-02, 51-03, 51-04, 51-05]
provides:
  - .github/workflows/release-dist.yml (jobs packages, packages-test, image, brew; contents: read only)
  - job dist in release.yml; dist in the needs of assemble, draft, tag, publish
  - 13-name release file set (11 in a PR run) with the four .deb/.rpm files
  - "## Install" section of the release notes
  - artifacts image-amd64 and image-arm64 (file image-<arch>.tar) for the push job of 51-07
affects: [51-07, 51-08, 51-09, 51-10]
tech-stack:
  added: []
  patterns: [reusable workflow with read token for every channel test before assemble, saved image artifacts read by name]
key-files:
  created:
    - .github/workflows/release-dist.yml
    - scripts/release/testdata/workflows/good/.github/workflows/release-dist.yml
  modified:
    - .github/workflows/release.yml
    - scripts/release/manifest.sh
    - scripts/release/assemble.sh
    - scripts/release/make-notes.sh
    - scripts/release/publish.sh
    - scripts/release/check-workflow.py
    - scripts/release/testdata/workflows/good/.github/workflows/release.yml
decisions:
  - "Local image tags local/slicefs:amd64 and local/slicefs:arm64: two names, so image.sh push accepts the two saved tars"
  - "The tap and image names in the notes come from GITHUB_REPOSITORY (default o2alexanderfedin/slicefs); the make-notes self-test sets it"
  - "Brew Linux aarch64 leg report only through step-level continue-on-error (same as brew-install.yml)"
  - "No dispatch dry run in this plan (plan text: 51-07 dispatches, 51-09 runs D-12)"
metrics:
  duration: ~75 min
  completed: 2026-12-14
estimate:
  tokens: 90000
  tasks: 3
actuals:
  tokens: 4565    # chars/4 over the added lines outside .planning (18261 chars)
  tasks: 2
  commits: 5
plan_head_before: 31e50d59
plan_head_after: 6dc2bd47292e16b24556e400741638a8cec425a7
---

# Phase 51 Plan 06: Channel tests before the draft Summary

Every run of `release.yml` now calls `release-dist.yml` (read token only), which builds the four Linux packages as release files, tests them in clean containers on x86_64 and aarch64, builds, mount-tests and saves the Docker image on both native runners, and installs the Homebrew formula of the real archives from a local tap; `assemble`, `draft`, `tag` and `publish` need it, and the notes have an `## Install` section.

## PR

- PR #602 (`feature/51-06-release-dist` into `develop`). Task 3 (merge) is the orchestrator's. Merge SHA: open.
- `actuals.commits: 5` = `git rev-list --count 31e50d59..6dc2bd47` (before this SUMMARY commit).

| Commit | Message |
|---|---|
| f719925e | docs(51): summaries of plans 51-02 to 51-04 |
| c2e12396 | test(51-06): the package names in the release file set |
| df5c6d52 | feat(51-06): the four packages are release files (#193) |
| f52b27de | test(51-06): the Install section of the release notes |
| 6dc2bd47 | feat(51-06): channel tests before the draft and the Install section (#192, #193, #194) |

## Red outputs

Task 1 (c2e12396):

```
SELFTEST FAILED: manifest.sh 10 of 22 cases     (the 13 names in order; 11 names; the four package lines, also for v1.2.3-rc.1)
SELFTEST FAILED: assemble.sh 8 of 26 cases      (a full run: "extra: slicefs-v1.2.3-linux-aarch64.deb" ... and the three other packages; files=13; files=11; a missing package)
SELFTEST FAILED: publish.sh 1 of 133 cases      (PUBLISH check-only ok ... files=13)
```

The check-workflow.py cases passed at once: no rule changed. The good fixture got the job `dist` and a fixture `release-dist.yml`; R2 reaches it through R8 and R4 asks `dist` in the needs of the write jobs.

Task 2 (f52b27de):

```
SELFTEST FAILED: make-notes.sh 45 of 108 cases  (## Install heading and order, xattr, tap URL, qualified install, cask, 4 package names, apt, dnf, image tag, mount flags, guide link; dry-run, release and pr modes)
SELFTEST FAILED: publish.sh 2 of 135 cases      (notes with no Install section: exit 0, want 1; names the heading)
```

Green: `SELFTEST manifest.sh ok cases=22`, `assemble.sh ok cases=26`, `make-notes.sh ok cases=108`, `publish.sh ok cases=135`, `check-workflow.py ok cases=23`.

## PR runs (release.yml, pull_request)

| Run | Head | Result |
|---|---|---|
| 49249532166 | df5c6d52 (Task 1) | success; `dist / packages` success; write jobs skipped |
| 49252365989 | 6dc2bd47 (Task 2) | success; every `dist` job success; write jobs and attest skipped |

Real job names of `dist` and conclusions in run 49252365989 (51-07 filters on these names):

| Job | Conclusion | Time |
|---|---|---|
| `dist / packages` | success | 16 s |
| `dist / packages-test-x86_64` | success | 52 s |
| `dist / packages-test-aarch64` | success | 90 s |
| `dist / image-amd64` | success | 71 s |
| `dist / image-arm64` | success | 65 s |
| `dist / brew-macos-latest` | success | 95 s |
| `dist / brew-macos-15-intel` | success | 133 s |
| `dist / brew-ubuntu-24.04` | success | 50 s |
| `dist / brew-ubuntu-24.04-arm` (report only) | success | 61 s |

Plan verify: the gate-leg filter prints `success`; the artifact grep `^image-(amd64|arm64)$` counts 2 (`image-amd64` 40,665,386 bytes, `image-arm64` 41,460,021 bytes; each holds `image-<arch>.tar`).

Key lines of run 49252365989:

```
PACKAGES ok version=v2.6.0 files=4
PKG ok file=slicefs-v2.6.0-linux-x86_64.deb image=debian:12        (also ubuntu:22.04, ubuntu:24.04)
PKG ok file=slicefs-v2.6.0-linux-x86_64.rpm image=fedora:45        (also rockylinux:9)
PKG ok file=slicefs-v2.6.0-linux-aarch64.deb image=debian:12       (also ubuntu:22.04, ubuntu:24.04)
PKG ok file=slicefs-v2.6.0-linux-aarch64.rpm image=fedora:45       (also rockylinux:9)
IMAGE ok tag=local/slicefs:amd64 version=v2.6.0 mount=ok
IMAGE ok tag=local/slicefs:arm64 version=v2.6.0 mount=ok
BREW ok mode=local os=Darwin arch=arm64 version=v2.6.0             (negative FUSE-T case ok; audit exit 0)
BREW ok mode=local os=Darwin arch=x86_64 version=v2.6.0            (negative FUSE-T case ok; audit exit 0)
BREW ok mode=local os=Linux arch=x86_64 version=v2.6.0
BREW ok mode=local os=Linux arch=aarch64 version=v2.6.0            (report-only leg, passed)
ASSEMBLE ok version=v2.6.0 files=11 min-glibc=2.34
NOTES ok file=.../meta/RELEASE-NOTES.md bytes=14418 format=11
PUBLISH check-only ok tag=v2.6.0 mode=pr files=11
```

This is the first run of the real Mach-O and ELF binaries under `brew install`, and the first native arm64 image mount test. Both passed with no change to the scripts of 51-02 and 51-04.

## PR-mode dist (run 49249532166; same list in 49252365989)

`shasum -a 256 -c SHA256SUMS`: all OK; `ls | sort` equals `manifest.sh v2.6.0 --pr | sort` (output `SAME`):

```
SHA256SUMS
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

Evidence (worktree, not committed): `target/release-evidence/51-06/pr-dist`, `pr-dist2`, `pr-meta`.

## Install section of the PR-mode notes (run 49252365989, release-meta)

`grep -c 'xattr -d com.apple.quarantine' RELEASE-NOTES.md` = 1.

````
## Install

### macOS and Homebrew

Install FUSE-T first:

```
brew install --cask macos-fuse-t/cask/fuse-t
```

Then add the SliceFS tap and install SliceFS:

```
brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs
brew install o2alexanderfedin/slicefs/slicefs
```

We add the Homebrew formula of this release to the default branch of the repository right after we publish the release.

### Debian and Ubuntu

```
sudo apt install ./slicefs-v2.6.0-linux-x86_64.deb
```

On an ARM 64-bit host, use `slicefs-v2.6.0-linux-aarch64.deb`. The package also installs `fuse3`.

### Fedora and RHEL

```
sudo dnf install ./slicefs-v2.6.0-linux-x86_64.rpm
```

On an ARM 64-bit host, use `slicefs-v2.6.0-linux-aarch64.rpm`. The package also installs `fuse3`.

### Docker

```
docker run --rm ghcr.io/o2alexanderfedin/slicefs:v2.6.0 --version
```

A mount in a container needs the FUSE device and the SYS_ADMIN capability: add `--device /dev/fuse --cap-add SYS_ADMIN` to `docker run`. On a host with AppArmor (for example Ubuntu), also add `--security-opt apparmor=unconfined`.

### macOS archive

The macOS binary is not signed. When you download the archive with a web browser, macOS marks the binary as quarantined and does not start it. After you extract the archive, remove the quarantine attribute:

```
cd slicefs-v2.6.0-macos-universal
xattr -d com.apple.quarantine slicefs
```

The Homebrew install does not need this step.

### More

The install guide: https://github.com/o2alexanderfedin/slicefs/blob/main/docs/user/install.md
````

## Local gates

- `bash scripts/release/selftest.sh`: `SELFTEST ok files=28` on the Mac and in `slicefs-fusetest` (container `51-06-selftest`), after each task.
- `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml`: `WORKFLOW ok jobs=16 write=draft,publish,tag`.
- actionlint (rhysd/actionlint image, container `51-06-actionlint`) on release.yml and release-dist.yml: exit 0.
- Acceptance greps: `release-dist.yml` in release.yml outside comments 1; `\.deb` and `\.rpm` in manifest.sh outside comments 2 each; write permissions in release-dist.yml 0; `xattr -d com.apple.quarantine` in make-notes.sh 1 (in the heredoc); `## Install` in make-notes.sh >= 2 and in publish.sh >= 2; `packages-test:|^  image:|^  brew:` in release-dist.yml 3.
- No change under `crates/`: no cargo test, no storage-inventory gate, no cargo build (no target build output; `target/` holds only the evidence folder).

## Deviations from Plan

1. Branch `feature/51-06-release-dist` (orchestrator instruction), not `feature/51-06-wiring`. The verify commands ran with this name.
2. [Rule 3] `publish.sh` self-test expectations changed with the 13-name manifest: `files=9` to `files=13` (red commit) and `create uploadx9` to `uploadx13` (draft stage, in the Task 1 feat commit). The draft stage needed no code change: it uploads in manifest order.
3. `assemble.sh`: no code change (it copies every file of `in/pkg-*`); only its header and self-test (fixture `pkg-packages`, files=13/11, a missing package case).
4. Extra self-test cases beyond the behavior list: the FUSE-T cask command, the install guide link, the apt and dnf commands, `R4 draft does not need dist` in check-workflow.py.
5. The notes derive the tap owner and the image name from `GITHUB_REPOSITORY` (default `o2alexanderfedin/slicefs`), as the attestation line does already; the make-notes self-test sets the variable, so a CI env cannot change its result.
6. The Install section has one more Docker sentence: `--security-opt apparmor=unconfined` on a host with AppArmor (the image test of 51-04 uses it; the plan Design list names it).
7. The link `docs/user/install.md` points to a page that plan 51-08 writes; it does not exist yet.
8. The 51-05 SUMMARY was not in the phase folder and not in the hand-off folder; this plan did not need a fact from it.
9. No dispatch dry run (plan: 51-07 dispatches its own branch; 51-09 runs D-12 on develop).
10. STATE.md, ROADMAP.md and REQUIREMENTS.md not changed (launch rule).

## Known Stubs

None.

## Threat Flags

None. `release-dist.yml` has `contents: read` only and no job permission; inputs reach the shell through `env:`; no job pushes an image (image.sh push is not called); the saved image artifacts expire after 7 days.

## Self-Check: PASSED

- Files exist: `.github/workflows/release-dist.yml`, the fixture `release-dist.yml`.
- Commits f719925e, c2e12396, df5c6d52, f52b27de, 6dc2bd47 are ancestors of HEAD and pushed.
