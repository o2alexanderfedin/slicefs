---
phase: "51"
slug: "distribution-and-the-real-release"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-13"
---

# Phase 51 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Source: 51-RESEARCH.md "Validation Architecture" (V-1..V-16).

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | bash self-tests of `scripts/release/*.sh` (`--self-test`, header `# self-test: ...`), `python3 -I scripts/release/check-workflow.py --self-test`, GitHub Actions runs of `release.yml` (PR runs by path filter; dispatch dry runs through `scripts/release/dry-run.sh`), Docker containers for package and image tests (OrbStack locally) |
| **Config file** | none; `scripts/release/selftest.sh` is the entry (it finds every script by its header line) |
| **Quick run command** | `bash scripts/release/<script>.sh --self-test` |
| **Full suite command** | `bash scripts/release/selftest.sh` (last line `SELFTEST ok files=<n>`) and `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml`; where a plan says so, `bash scripts/release/dry-run.sh <branch> --expect success` |
| **Estimated runtime** | quick: under 60 s; PR run of `release.yml`: about 15-25 min; dispatch dry run: about 30-45 min |

---

## Sampling Rate

- **After every task commit:** the `--self-test` of the touched script
- **After every plan wave:** `bash scripts/release/selftest.sh` and `check-workflow.py` on `release.yml`; the PR run of `release.yml` through `gh pr checks <N>` exit 0
- **Before the release plan:** a green full dry run on `develop` (V-9)
- **Max feedback latency:** 60 s for self-tests

---

## Per-Requirement Verification Map

| ID | Requirement | Behavior | Test Type | Automated Command / Evidence | File Exists | Status |
|----|-------------|----------|-----------|------------------------------|-------------|--------|
| V-1 | REL-06 | Notes have the exact `xattr -d com.apple.quarantine` command and an Install section | unit + run | `bash scripts/release/make-notes.sh --self-test`; dry-run artifact `release-meta/RELEASE-NOTES.md`; `gh release view v2.6.0 --json body` | ❌ W0 | ⬜ pending |
| V-2 | REL-06 | Formula text: URLs, sha256 = `SHA256SUMS`, platform blocks | unit | `bash scripts/release/formula.sh --self-test` | ❌ W0 | ⬜ pending |
| V-3 | REL-06 | Formula installs and runs from a local tap (FUSE-T cask first; negative case without it) | CI | `brew` job of `release-dist.yml` on macOS arm64, macOS x86_64, Linux x86_64 | ❌ W0 | ⬜ pending |
| V-4 | REL-06 | Real tap command on `main` after the formula merge | CI | `gh workflow run brew-install.yml --ref main` run id | ❌ W0 | ⬜ pending |
| V-5 | REL-06 | `.deb`/`.rpm` install in clean containers, both architectures | CI | `packages-test` job: `dpkg -L`/`rpm -ql`, `slicefs --version`, `fusermount3 -V` | ❌ W0 | ⬜ pending |
| V-6 | REL-06 | Package names in manifest and `SHA256SUMS` | unit | `packages.sh`, `manifest.sh`, `assemble.sh` `--self-test` | ❌ W0 | ⬜ pending |
| V-7 | REL-06 | Image prints the version and mounts a store with `--device /dev/fuse --cap-add SYS_ADMIN` | CI | `image` job of `release-dist.yml` | ❌ W0 | ⬜ pending |
| V-8 | REL-06 | Image push guard and checker rules | unit | `bash scripts/release/image.sh --self-test`; `python3 -I scripts/release/check-workflow.py --self-test` | ❌ W0 | ⬜ pending |
| V-9 | REL-07 | Full dry run on `develop`, all channels, no write | CI | `bash scripts/release/dry-run.sh develop --expect success` | ✅ | ⬜ pending |
| V-10 | REL-07 | Version gate | script | `bash scripts/release/check-version.sh tag v2.6.0` | ✅ | ⬜ pending |
| V-11 | REL-07 | Crash gate | script | `ENFORCE=true bash scripts/release/crash-gate.sh develop <release SHA>` | ✅ | ⬜ pending |
| V-12 | REL-07 | Ruleset bypass works (probe before/after) | manual | read-back of `bypass_actors`; probe run ids | n/a | ⬜ pending |
| V-13 | REL-07 | Real release: all files, tag on the `main` SHA, attestations | run evidence | `gh release view v2.6.0`; `git ls-remote --tags`; `gh attestation verify`; `sha256sum -c` | n/a | ⬜ pending |
| V-14 | REL-06 | Image on GHCR, anonymous pull | manual + job | `docker pull ghcr.io/o2alexanderfedin/slicefs:v2.6.0` | n/a | ⬜ pending |
| V-15 | REL-07 | Issues closed | manual | `gh issue view N --json state` | n/a | ⬜ pending |
| V-16 | REL-07 | First `storage-s3.yml` run on `main` recorded | CI evidence | run id in `42-VERIFICATION.md` | ✅ | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `scripts/release/formula.sh` + `testdata/formula/` (V-2)
- [ ] `scripts/release/packages.sh`, packaging config, `test-package.sh`, `testdata/packages/` (V-5, V-6)
- [ ] `scripts/release/image.sh`, `image/Dockerfile`, `testdata/image/` (V-7, V-8)
- [ ] `.github/workflows/release-dist.yml`, `.github/workflows/brew-install.yml` (V-3, V-4)
- [ ] self-test fixtures of `make-notes.sh`, `publish.sh`, `manifest.sh`, `assemble.sh`, `check-workflow.py`

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Ruleset bypass PUT and probe | REL-07 | Admin action, owner only (D-02) | Show the call, owner OK, run, read back, probe |
| `develop` -> `main` merges | REL-07 | Owner merges (D-06) | Merge commit, not squash |
| Release dispatch | REL-07 | Owner confirms in the session (D-06) | `gh workflow run release.yml --ref main -f mode=release -f version=v2.6.0` |
| GHCR visibility | REL-06 | Owner UI step if private | Anonymous pull after the first push |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60 s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
