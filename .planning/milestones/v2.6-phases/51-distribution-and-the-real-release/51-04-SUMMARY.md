---
phase: 51-distribution-and-the-real-release
plan: 04
subsystem: release
tags: [docker, ghcr, release, fuse, image]
status: complete
requires: [51-01]
provides: [scripts/release/image.sh, scripts/release/image/Dockerfile, scripts/release/testdata/image/docker]
affects: [51-06, 51-07, 51-08, 51-10]
tech-stack:
  added: [debian:trixie-slim base image, docker buildx imagetools]
  patterns: [publish.sh guard copy, docker CLI stub self-test, test-then-save-then-push of the same bytes]
key-files:
  created:
    - scripts/release/image.sh
    - scripts/release/image/Dockerfile
    - scripts/release/testdata/image/docker
  modified: []
decisions:
  - "Base debian:trixie-slim (exists), pinned by index digest sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0"
  - "image.sh build passes --provenance=false --sbom=false so each per-arch image is one plain manifest on the containerd store (no unknown/unknown attestation entry)"
  - "Local test tags carry the 51-04 prefix (51-04-image-test:<arch>) per the launch rule, not slicefs-image-test:<arch>"
metrics:
  duration: ~45 min
  completed: 2026-12-13
actuals:
  tokens: 7400
  tasks: 2
  commits: 3
plan_head_before: 0d711ff7d8c4030986f205ddfc47591baa0c7592
plan_head_after: 7bfcafbcf6289e06d856f2a9fe70c058e103fd07
---

# Phase 51 Plan 04: Docker image build, test and guarded push Summary

Debian trixie-slim image with fuse3 and the glibc release binary, a real FUSE mount test in the image, and a guarded GHCR push of the saved (tested) images that checks labels against SHA256SUMS before the login; push path proven only with a docker stub.

## PR

- PR #599 (`feature/51-04-image` into `develop`), head `7bfcafbcf6289e06d856f2a9fe70c058e103fd07`. Merge: by the orchestrator (Task 3, checkpoint). Merge SHA: not yet (orchestrator).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 61df488a | feat(51-04): the image from the glibc archive, with version and mount test (#194) |
| 2 (red) | 913392b0 | test(51-04): self-test of the push guard and the push order |
| 2 | 7bfcafbc | feat(51-04): guarded push of the tested images to GHCR (#194) |

## PR checks

`gh pr checks 599` exited 0 on head `7bfcafbc` (all checks pass or skipping; `Release scripts (self-tests)` passed). At report time `origin/develop` (`e9dafdc1`) is no longer an ancestor of the head: a parallel PR merged. The orchestrator asks for a develop merge into the branch before the merge gate.

## Base image

`debian:trixie-slim` exists (Debian 13). Index digest `sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0`; the index lists `linux/amd64` (`sha256:ab3b3c8c5159...`) and `linux/arm64v8` (`sha256:65d15c0ac2dd...`). The base has bash, `unshare`, `mountpoint`, `cmp`, `timeout` (checked on arm64); no package added for the test.

## Archives (local tests)

Artifacts `pkg-linux-x86_64-gnu` and `pkg-linux-aarch64-gnu` of run 48741227686: `slicefs-v0.1.0-linux-x86_64-gnu.tar.gz` (sha256 `5f283cb0...b6d2`) and `slicefs-v0.1.0-linux-aarch64-gnu.tar.gz` (sha256 `c6e805d1...045d`). `target/release-evidence/51-04/version.txt` = `v0.1.0` (worktree, not committed).

## Mount test output (amd64, OrbStack, x86_64 host)

Container options: `--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined` (those of smoke-linux.sh). A mount with only the two D-09 flags was not tried: hand-off to the docs plan 51-08.

```
image.sh: test 51-04-image-test:amd64 (linux/amd64)
  --version: slicefs 0.1.0
  fusermount3 -V: fusermount3 version: 3.17.2
  seed: ok
  mount: ok
  write: ok
  read-seed: ok
  read-new: ok
  unmount: ok
  daemon-exit: ok
MOUNT ok
IMAGE ok tag=51-04-image-test:amd64 version=v0.1.0 mount=ok
```

Source label check: `https://github.com/o2alexanderfedin/slicefs`. The archive-sha256 label of each image equals the sha256 of its archive (checked with the same `docker image inspect` format string that `push` uses).

## arm64

Built under OrbStack emulation (no binfmt change). `docker run --rm --platform linux/arm64 51-04-image-test:arm64 --version` printed `slicefs 0.1.0`; architecture label check `arm64`. The arm64 mount test runs natively in CI (plan 51-06).

## Sizes

| Image | Disk usage | Content size | `docker save` file |
|-------|-----------|--------------|--------------------|
| 51-04-image-test:amd64 | 155 MB | 39.1 MB | 39,097,344 bytes |
| 51-04-image-test:arm64 | 177 MB | 39.8 MB | 39,835,648 bytes |

The saved tar of amd64 has one manifest in `index.json` (no attestation), thanks to `--provenance=false --sbom=false`. `docker load` prints `Loaded image: <name>`; `push` parses that line.

## Red output (Task 2, commit 913392b0)

```
  FAIL: names MODE (no text: MODE is 'dry-run', not release)
  FAIL: names GITHUB_ACTIONS (no text: GITHUB_ACTIONS is not true)
  FAIL: names GITHUB_EVENT_NAME (no text: GITHUB_EVENT_NAME is 'pull_request', not workflow_dispatch)
  FAIL: names GITHUB_REF (no text: GITHUB_REF is 'refs/heads/develop', not refs/heads/main)
  FAIL: names DOCKER (no text: self-test: DOCKER is not set)
  FAIL: names the stub folder (no text: self-test: DOCKER must be the stub in scripts/release/testdata/image)
  FAIL: names REPO (no text: self-test: REPO must be selftest/selftest)
  FAIL: push v1.2.3 (self-test guard) (exit 1, want 0)
  FAIL: last line (no line: IMAGE PUSH ok tag=v1.2.3 digest=sha256:1111111111111111111111111111111111111111111111111111111111111111)
  FAIL: call order: 
  FAIL: pushes the amd64 tag (no text: push ghcr.io/selftest/selftest:v1.2.3-amd64)
  FAIL: pushes the arm64 tag (no text: push ghcr.io/selftest/selftest:v1.2.3-arm64)
  FAIL: the version tag (no text: -t ghcr.io/selftest/selftest:v1.2.3 )
  FAIL: latest for a release (no text: -t ghcr.io/selftest/selftest:latest)
  FAIL: the token on stdin of login (no text: login ghcr.io -u selftest stdin-bytes=14)
  FAIL: summary: list digest (no text: sha256:1111111111111111111111111111111111111111111111111111111111111111)
  FAIL: summary: amd64 digest (no text: linux/amd64 sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa)
  FAIL: summary: arm64 digest (no text: linux/arm64 sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb)
  FAIL: the real guard with its four conditions (stub docker) (exit 1, want 0)
  FAIL: push v1.2.3-rc.1 (exit 1, want 0)
  FAIL: the rc version tag (no text: -t ghcr.io/selftest/selftest:v1.2.3-rc.1)
  FAIL: names the label (no text: version label of local/slicefs:arm64 is 'v1.2.4')
  FAIL: names the archive (no text: slicefs-v1.2.3-linux-x86_64-gnu.tar.gz)
  FAIL: names the architecture (no text: architecture of local/slicefs:arm64 is 'amd64', not arm64)
  FAIL: names the archive (no text: slicefs-v1.2.3-linux-aarch64-gnu.tar.gz does not match SHA256SUMS)
  FAIL: names the platform (no text: no linux/arm64)
  FAIL: names the output (no text: slicefs 0.0.1)
SELFTEST FAILED: image.sh 27 of 67 cases
```

Green: `SELFTEST image.sh ok cases=67` (bash 5.2 and /bin/bash 3.2 on the Mac, bash 5 in the Linux image).

## Self-test case list (67)

build refusals before any docker call: ARCH not amd64/arm64; amd64 with the aarch64 archive; arm64 with the x86_64 archive; a musl archive; VERSION with no v (each names the cause; no docker call). Guard: MODE=dry-run; GITHUB_ACTIONS unset; GITHUB_EVENT_NAME=pull_request; GITHUB_REF=refs/heads/develop; self-test with DOCKER unset; with a copy of the stub outside testdata/image; with REPO=o2alexanderfedin/slicefs (each exit 1, names the condition, empty stub log). Flow v1.2.3: last line `IMAGE PUSH ok tag=v1.2.3 digest=sha256:1111...`; call order `load load inspect inspect login tag push tag push imagetools-create imagetools-inspect pull run`; both per-arch pushes; `-t ...:v1.2.3` and `-t ...:latest`; login gets 14 bytes on stdin; token in no argument; no TOKEN-SEEN; step summary has the list digest and both platform digests. The real guard with its four conditions passes (stub docker). v1.2.3-rc.1: rc tag, no latest. Refusals before login (no login, tag or push in the log): version label differs; archive-sha256 label differs; architecture not its name; two saved images with one name; archive not matching SHA256SUMS (no load either). After the push: manifest list without linux/arm64; pushed amd64 image prints another version.

## Tests run

- `bash scripts/release/image.sh test 51-04-image-test:amd64 v0.1.0`: last line `IMAGE ok tag=51-04-image-test:amd64 version=v0.1.0 mount=ok`.
- `bash scripts/release/image.sh --self-test`: `SELFTEST image.sh ok cases=67`.
- `bash scripts/release/selftest.sh`: `SELFTEST ok files=24` on the Mac (bash 5.2 and /bin/bash 3.2) and in `slicefs-fusetest` (container `51-04-selftest`).
- Acceptance greps: FROM pinned 1; COPY TARGETARCH 1; IMAGE_SELFTEST 5; password-stdin 1; qemu/binfmt outside comments 0.
- No workflow touched, so `check-workflow.py` ran only as the gate inside `selftest.sh` (ok). Nothing under `crates/`, so no storage-inventory gate, no cargo build, no cargo clean needed.
- No push to any registry; no `docker login`.

## Deviations from Plan

1. **Local tag names**: `51-04-image-test:amd64` / `:arm64` instead of `slicefs-image-test:<arch>` (launch rule: every created image carries the 51-04 prefix). The test containers get names from the tag (`<tag>-version`, `-fuse`, `-mount`), so they carry the prefix too.
2. **[Rule 2] `--provenance=false --sbom=false`** in `docker build`: the local engine uses the containerd store, where BuildKit otherwise adds an attestation manifest per image; one plain manifest per arch keeps the arch check and `imagetools create` the same on every engine.
3. **Extra checks beyond the Design list**: `test` also checks the version label; `push` refuses two saved images with one name; the self-test also runs the real guard (four conditions) against the stub, and covers a missing arm64 platform and a wrong `--version` after the push.
4. **Stub fix inside the feat commit**: `image inspect --format FMT REF` has five arguments (the red-commit stub expected four).
5. **PR checks**: watched in the background with `timeout 3600`; see the section PR checks.
6. **Mount options**: the test (and the PR) uses the third option `--security-opt apparmor=unconfined`, copied from smoke-linux.sh; D-09 names two flags. Not changed here; hand-off to 51-08.
7. STATE.md, ROADMAP.md and REQUIREMENTS.md not updated (launch rule: parallel plans).

## Hand-off to 51-06 and 51-07

- The two saved tars must hold images with different names (push refuses one name twice) and be named `image-amd64.tar` and `image-arm64.tar` in `IMAGES`.
- `VERSION` (build/test) and `TAG` (push) carry the leading `v`; the labels carry it too; only `--version` drops it.
- `build` passes `--provenance=false --sbom=false`: the runner needs BuildKit (buildx), as on the hosted runners.
- `push` needs `jq` and `docker buildx imagetools`; env `REPO TAG DIST IMAGES MODE GH_TOKEN GITHUB_ACTOR`, optional `GITHUB_STEP_SUMMARY`; `DIST` holds `SHA256SUMS` and the two gnu archives.
- `test` waits until the container is 45 s old (OrbStack rule of run.sh), on every engine; it costs about 45 s per arch in CI.
- `test` uses `--security-opt apparmor=unconfined` (see above).

## Cleanup

Removed `51-04-image-test:amd64`, `51-04-image-test:arm64` and the pulled `debian@sha256:8aa5a7bf...` base (not present before). No 51-04 container or volume left. Build cache left (no prune allowed). Saved tars deleted from scratch; logs kept in the scratch folder.

## Known Stubs

None. (`testdata/image/docker` is a test stub by design.)

## Self-Check: PASSED

Files exist on the branch: `scripts/release/image.sh`, `scripts/release/image/Dockerfile`, `scripts/release/testdata/image/docker` (mode 100755). Commits 61df488a, 913392b0, 7bfcafbc are ancestors of the PR head.
