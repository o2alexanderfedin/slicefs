# Phase 50: Release pipeline, gates and docs fix - Context

**Gathered:** 2026-12-10
**Status:** Ready for planning (pipeline part, REL-01..05)
**Source:** owner answers 2026-12-10 + smart discuss (reversible choices decided by the orchestrator)

<domain>
## Phase Boundary

REL-01..REL-05 now, in parallel with Phases 45-49 (owner decision 2026-12-10). DOCF-01 (#398), the release-notes TEXT and the workspace version bump are done after Phase 49 and are NOT in these plans.
</domain>

<decisions>
## Implementation Decisions

### Owner decisions
- [Release rule] No tag and no GitHub release object (not even a draft) before the v2.6 close in Phase 51. A dry run builds, checks and uploads workflow artifacts only, and validates the release payload locally. The ROADMAP/REL-05 wording "a dry run stops at the draft" becomes "stops before the draft".
- [S3 in binaries] Release binaries are built with `--features s3`.
- [Attestations] Build provenance attestations run on manual (`workflow_dispatch`) dry runs and on the real release; PR runs skip them.

### Decided autonomously (reversible)
- [Audit] `cargo audit` is a hard gate (vulnerabilities fail; unsound/unmaintained warnings are reported, not failing). 50-01 bumps the 9 packages that clear the 7 current advisories (zstd C lib 1.5.7 -> 1.6.0, full CI).
- [Mode decision] A `plan` job outputs release=true only for `workflow_dispatch` + `mode=release` + `refs/heads/main`; only draft/tag/publish jobs get `contents: write`; the annotated tag is created last, after every upload.
- [Real path test] `publish.sh --self-test` with a stub `gh` and a local bare repo. No throwaway rehearsal repo and no protected `release` Environment for now.
- [glibc] Pinned `ubuntu-22.04` runners; the minimum glibc is computed per binary in CI and checked against a cap file.
- [macOS] Native builds on `macos-latest` (arm64) and `macos-15-intel`, joined with `lipo`; unsigned (#191 deferred to 2027-11-18). The macOS mount smoke is reported but not a required gate (FUSE-T on hosted runners is not reliable); the Linux mount smoke of the release binary in Docker IS a required gate.
- [Allocator] `mt-linux.sh` gets an `EXPECT_ALLOCATOR` switch for musl.
- [Triggers] PR runs via a path filter (as `fuse-t-smoke.yml`); no `ci/**` branches.
- [Safety reports] `safety.yml` logs are kept as artifacts (`tee`, `upload-artifact`, lcov/HTML) for #186.

- [SBOM scope, #188] The SBOM lists the crates of the shipped binary (with its features), not every crate in `Cargo.lock`. Decided autonomously; reversible.

### Claude's Discretion
- Script layout under `scripts/release/`, job names, caching.
</decisions>

<code_context>
See 50-RESEARCH.md (file:line at origin/develop@ade20ff1) and its 5-plan split: 50-01 (wave 1), 50-02 and 50-04 (wave 2), 50-03 (wave 3), 50-05 (wave 4).
</code_context>

<deferred>
## Deferred
- DOCF-01 (#398), release-notes text, version bump: after Phase 49.
- #192-#195 distribution: Phase 51. #191 signing: 2027-11-18.
</deferred>
