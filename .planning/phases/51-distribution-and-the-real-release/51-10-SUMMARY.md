---
phase: 51-distribution-and-the-real-release
plan: 10
subsystem: release
tags: [release, publish, tag, ghcr, attestation, rel-07]
status: complete
requires: [51-09]
provides:
  - release v2.6.0, published 2026-12-15T00:33:46Z, 13 assets
  - tag v2.6.0 at c257befd (the main SHA of 51-09)
  - the image ghcr.io/o2alexanderfedin/slicefs:v2.6.0 (index digest sha256:bf5d4c03...)
affects: [51-11]
tech-stack:
  added: []
  patterns: [the owner confirms the release in the session; release.yml on main makes the tag]
key-files:
  created: []
  modified: []
decisions:
  - "The owner confirmed the release in the session; the dispatch was gh workflow run release.yml --ref main -f mode=release -f version=v2.6.0"
metrics:
  completed: 2026-12-14
estimate:
  tokens: 60000
  tasks: 3
actuals:
  tokens: 0       # no file of the repository changed in this plan
  tasks: 3
  commits: 0      # the release run made the tag; no executor commit
requirements-completed: []
---

# Phase 51 Plan 10: The real release v2.6.0 Summary

The owner confirmed the release in the session. `release.yml` ran on `main` in mode `release` (run 49427295233) and passed. Release v2.6.0 is published with 13 assets. The tag `v2.6.0` points to `c257befd`, the main SHA of 51-09. The image push job passed.

## Source of each fact

- "read back": an executor read it again on 2026-12-14 with `gh` or with a read-only HTTP request.
- "record": from the record of the orchestrator; not read again.

## Dispatch

- Owner reply: the owner confirmed the release in the session (record).
- Command (record): `gh workflow run release.yml --ref main -f mode=release -f version=v2.6.0`
- Run 49427295233: event `workflow_dispatch`, branch `main`, head `c257befd29a458ef8442cbdc418964476e080fa0`, created 2026-12-15T00:15:09Z, conclusion success (read back).

## Job conclusions (read back)

All 43 jobs are success: `plan`, `check`, `assets`, `audit`, the three `tests` jobs, the eight `safety` jobs, the four `linux` jobs, the six `macos` jobs, `bench`, both `reports` jobs, the nine `dist` jobs, `assemble`, `attest`, `draft`, `tag`, `publish` and `image-push`.

Key lines of the job logs (read back):

```
PUBLISH tag ok tag=v2.6.0 sha=c257befd29a458ef8442cbdc418964476e080fa0
PUBLISH publish ok tag=v2.6.0
IMAGE PUSH ok tag=v2.6.0 digest=sha256:bf5d4c0302d2ae8cb2cf8d2a95a16b6dbf644ec89afa5854adbb548b7e931a9e
```

## Release

- URL: https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.6.0
- `isDraft: false`, `isPrerelease: false`, `publishedAt: 2026-12-15T00:33:46Z`, `targetCommitish: c257befd29a458ef8442cbdc418964476e080fa0` (read back).
- Tag (read back with `git ls-remote --tags origin v2.6.0 'v2.6.0^{}'`): the annotated tag `0b5eab2b` points to `c257befd29a458ef8442cbdc418964476e080fa0`.

Assets (13, read back):

| Asset |
|---|
| SAFETY-REPORT.md |
| safety-reports-v2.6.0.tar.gz |
| SHA256SUMS |
| slicefs-v2.6.0-linux-aarch64-gnu.tar.gz |
| slicefs-v2.6.0-linux-aarch64-musl.tar.gz |
| slicefs-v2.6.0-linux-aarch64.deb |
| slicefs-v2.6.0-linux-aarch64.rpm |
| slicefs-v2.6.0-linux-x86_64-gnu.tar.gz |
| slicefs-v2.6.0-linux-x86_64-musl.tar.gz |
| slicefs-v2.6.0-linux-x86_64.deb |
| slicefs-v2.6.0-linux-x86_64.rpm |
| slicefs-v2.6.0-macos-universal.tar.gz |
| slicefs-v2.6.0.cdx.json |

## Checks of the published files (read back, 2026-12-14)

- `SHA256SUMS` has 12 lines, one for each asset except itself.
- `shasum -a 256 -c SHA256SUMS --ignore-missing` on the downloaded `slicefs-v2.6.0-linux-x86_64-gnu.tar.gz`: `OK`.
- `formula.sh verify` (plan 51-11) downloaded the three Homebrew archives (`macos-universal`, `linux-x86_64-gnu`, `linux-aarch64-gnu`) and compared them with `SHA256SUMS`: `FORMULA ok urls=3`.
- The job `attest` made one build provenance attestation for 12 subjects (all lines of `SHA256SUMS`): https://github.com/o2alexanderfedin/slicefs/attestations/81332362
- `gh attestation verify slicefs-v2.6.0-linux-x86_64-gnu.tar.gz -R o2alexanderfedin/slicefs`: exit 0; predicate `https://slsa.dev/provenance/v1`; signer `.github/workflows/release.yml@refs/heads/main`.
- Not done here: a `shasum -c` of all 12 files, and `gh attestation verify` of the other 11 files.

## Image

- Per-architecture digests (job `image-push` log, read back): `v2.6.0-amd64` `sha256:99da38fb3027399baaf83f67078b63fd5a00af04b8e4e65a45b45376eca40e28`, `v2.6.0-arm64` `sha256:d04fa2f719211181dd4435a1b424acc9829d9fe94a89081cb236ab3f4bb456dc`.
- Index digest of `v2.6.0` and `latest`: `sha256:bf5d4c0302d2ae8cb2cf8d2a95a16b6dbf644ec89afa5854adbb548b7e931a9e`.
- Read-only HTTP check, with no login (2026-12-14): the anonymous token request for `repository:o2alexanderfedin/slicefs:pull` gave HTTP 200, and the manifest request for `v2.6.0` with that token gave HTTP 200 with `docker-content-digest: sha256:bf5d4c03...`. A request with no token gave HTTP 401. This result agrees with a public package. The owner has not confirmed the package setting, and our token cannot read package settings (no `read:packages`). No `docker pull` ran.

## Open owner step

- Q-3: the owner makes the GHCR package `slicefs` public, or confirms that it is public. Not verified from the package settings.

## Recovery steps

None. No job failed, and the owner did no recovery step.

## Deviations from Plan

**1. [Rule 4 - owner decision, from 51-09] The tag push used a disabled ruleset, not a bypass**
- **Found during:** 51-09 Task 4
- **Issue:** The plan expected the tag push through the bypass of the GitHub Actions app. GitHub refused that bypass (HTTP 422).
- **Fix:** The owner disabled ruleset 29175082 before the dispatch. The job `tag` pushed `v2.6.0` with the workflow token.

**2. Evidence not collected in this plan**
- The full `shasum -c` of all files and the attestation check of each file were not run in this plan. One archive was checked (above). The anonymous image check is an HTTP manifest request, not a `docker pull`.

## Self-Check: PASSED

- Release v2.6.0: published, not a draft, 13 assets (read back).
- Tag `v2.6.0` points to `c257befd` (read back).
- Run 49427295233: conclusion success, jobs `tag`, `publish`, `image-push` success (read back).
