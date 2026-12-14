# Phase 51: Distribution and the real release - Context

**Gathered:** 2026-12-13
**Status:** Ready for planning
**Source:** owner decisions 2026-12-13 (given to the plan step; not asked again) + earlier owner rules

<domain>
## Phase Boundary

REL-06 and REL-07. Add three distribution channels to the release pipeline of Phase 50: a Homebrew formula (#192), `.deb` and `.rpm` packages (#193) and a Docker image (#194). Then make the real v2.6.0 release from `main` through `release.yml`, and close the release issues. macOS signing (#191) is NOT in this phase (deferred to 2027-11-18).

The real release is the last step of the phase and of the v2.6 milestone.
</domain>

<decisions>
## Implementation Decisions

### Owner decisions (locked, 2026-12-13 and earlier)

- **D-01 (OWNER, 2026-12-13):** The release version is **v2.6.0**. The bump of every workspace crate to 2.6.0 is PR #593 (merged into `develop` as 2b04c5d6 on 2026-12-13, during this plan step). The release plans still keep `bash scripts/release/check-version.sh tag v2.6.0` on the release SHA as a precondition gate. The plans do not do the bump.
- **D-02 (OWNER, 2026-12-13, one-way-ish admin action):** Tag ruleset 29175082 ("No v* release tags until the v2.6 close", target tag, `refs/tags/v*`, rules creation/update/deletion, enforcement active, no bypass actors today) **stays on**. Add a bypass for the **GitHub Actions app only**, so that only `release.yml` on `main` can make a `v*` tag. The change is a plan step with a **human checkpoint**: the plan shows the exact `gh api` call (method, path, full body) and the read-back first; the owner (or the orchestrator with the owner's explicit OK in that session) runs it. No executor runs it on its own.
- **D-03 (OWNER, 2026-12-13):** The Homebrew formula is **in the slicefs repository** (no separate `homebrew-slicefs` repository). A user taps it with the full repository URL (`brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs`). REL-06 in REQUIREMENTS.md is changed to say this (done in the plan PR).
- **D-04 (OWNER, earlier):** glibc is the recommended Linux build. musl is only a fallback (about 6x slower reads). No mimalloc or other allocator for musl. This closes the open musl allocator checkpoint of 50-02.
- **D-05 (OWNER, earlier):** macOS signing and notarization (#191) is deferred to 2027-11-18. The macOS binary ships unsigned. The release notes give the `xattr -d com.apple.quarantine` command (and the Homebrew formula notes it too when it applies).
- **D-06 (OWNER, real release rule):** Tag and publish from `main` through `release.yml` (mode `release`) ONLY at the end of the phase, and ONLY after the owner confirms again in that session. The release plan (51-10) has a blocking `checkpoint:decision` before the release-mode run. Only post-release work comes after it (51-11: the formula, which needs the published checksums, and the issue closing). `main` gets `develop` by a PR `develop` -> `main`; the owner merges it. `crash.yml` must pass on `develop` before the release (it passed on 2026-12-13, run 49122767757; `scripts/release/crash-gate.sh` checks that the newest run on `develop` passed and that its head is in the release SHA, so the plan checks this again at release time and does not hardcode the run id).
- **D-07 (OWNER, scope):** From REL-06/REL-07: Homebrew (#192), `.deb` and `.rpm` (#193), Docker image (#194); close #178 (move #191 out of it; #191 stays open until 2027-11-18); close #179 to #195 except #191 when their evidence is on the real release; close Product-readiness #162 and #163 as duplicates.

### Owner rules that every plan states for its executor (copy them into each plan in full)

- **D-08 (OWNER rules):**
  - Work only in your own git worktree from `origin/develop` (fetch first). PRs go into `develop` (`gh pr create --base develop`).
  - A PR merges only when `gh pr checks <N>` exits 0 AND the PR head contains the current `develop`. Executors never merge, never re-run CI, never tag, never create a release or a draft, never touch `main`.
  - Every commit message ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. PR bodies end with `🤖 Generated with [Claude Code](https://claude.com/claude-code)`.
  - Docs, PR bodies and issue text in plain ASD-STE100 English through the `af:plain` skill.
  - Public text: no license talk, no home paths, no email; never name the owner's work projects or the first user of SliceFS (say "a program that embeds SliceFS").
  - FUSE only in Docker (OrbStack locally). Cure causes; never raise a timeout or add a retry to make a test pass. Every wait loop is bounded. No `pkill`, `pgrep`, `killall`, no bare `git stash`. No `cargo fmt`.
  - A flake seen once gets an issue (label bug) the same day.

### Decided autonomously (reversible; report to the owner)

- **D-09 (reversible): Docker image uses the glibc binary.** #194 says "the static musl binary". D-04 makes glibc the recommended build and musl about 6x slower on reads, so the image is a small Debian slim base with `fuse3` (for `fusermount3`) and the glibc release binary, for `linux/amd64` and `linux/arm64`, pushed to GHCR (`ghcr.io/o2alexanderfedin/slicefs`). The docs give `--device /dev/fuse --cap-add SYS_ADMIN`. Reversible: the base and binary can change in a later release.
- **D-10 (reversible): `.deb` and `.rpm` packages hold the glibc binary** (x86_64 and aarch64), depend on `fuse3`, and ship the man pages and shell completions that the Phase 50 archives already have. Tools: research picks (`cargo-deb` / `cargo-generate-rpm` per #193, or `nfpm`, from the release archives).
- **D-11 (reversible): every new file goes through the Phase 50 pipeline**: it is in `manifest.sh`, in `SHA256SUMS`, built and checked in a dry run, uploaded by the draft stage, and tested before the draft (deb in a clean Debian/Ubuntu container, rpm in a clean Fedora container, `slicefs --version` in the Docker image). A dry run pushes no image to GHCR (or pushes only an untagged/test tag; research decides) and writes no release object.
- **D-12 (gate): a green full dry run of `release.yml` on `develop`** with all Phase 51 channels is a precondition of the release plan. Phase 50 is not marked complete in ROADMAP and has no VERIFICATION file; `deferred-items.md` (50-01) names a clippy failure that stopped full dry runs. The code now has `#[allow(clippy::type_complexity, reason = ...)]` at `crates/storage-engine/src/collect.rs`; the plan checks with a real dry run, not by reading.
- **D-13: storage-s3 on main.** The `develop` -> `main` merge starts the first `storage-s3.yml` run on `main` (S3-02 of v2.5). The plan adds that run id to `42-VERIFICATION.md`.

### Claude's Discretion

- Script names under `scripts/release/`, job names in `release.yml`, file layout (`Formula/slicefs.rb`, `packaging/`, `docker/` or similar), caching.
</decisions>

<open_questions>
## Open questions for the research (answer from sources, not memory)

- **R-1 (D-02 mechanics):** The exact bypass actor for the GitHub Actions app (`actor_type` and `actor_id`, `bypass_mode`), and the full `PUT repos/o2alexanderfedin/slicefs/rulesets/29175082` body that keeps every current field. Does a tag push with the job `GITHUB_TOKEN` count as that actor on a public personal-account repository? List every workflow in `.github/workflows/` that has `contents: write`: the bypass lets any of them make a `v*` tag, so "only release.yml on main" holds only if the other workflows cannot (today `publish.sh` has a guard: manual run, `refs/heads/main`, mode release). If the claim cannot hold, say so; it is then an owner question.
- **R-2:** Does a tag or release made with `GITHUB_TOKEN` start other workflows? (Expected: no.) If not, the Docker, deb and rpm steps must be jobs inside `release.yml`, not separate workflows on `release: published`.
- **R-3 (formula order):** The in-repo formula needs SHA-256 values of the release archives, which exist only after the release. `brew tap <url>` reads the default branch (`main`). How does a correct formula reach `main` after the tag when executors never touch `main`? Options to compare: (a) a follow-up PR to `develop` with the generated formula, then a second `develop` -> `main` PR merged by the owner; (b) the formula as a release asset plus (a); (c) a reproducible build so the values are known before the tag; (d) other. Recommend one.
- **R-4 (GHCR):** Permission for the push (`packages: write`), whether a first package is private by default (then making it public is an owner step), multi-arch build on hosted runners, how a dry run avoids a public tag.
- **R-5:** How the packages and image are tested before the draft in the existing job graph, and how `check-workflow.py`, `manifest.sh`, `assemble.sh` and `publish.sh check-only` must change.
</open_questions>

<owner_questions>
## Open questions for the owner (not guessed)

- **Q-1:** Closed: the bump is PR #593 (merged 2026-12-13).
- **Q-2:** Research (R-1) shows that a bypass for the GitHub Actions app lets ANY workflow run with `contents: write`, on any branch, create, move or delete `v*` tags. So "only `release.yml` on `main`" does not hold with that bypass. Choose: (a) accept, with a checker tripwire (R11) and the existing `publish.sh` guard; (b) a deploy-key bypass with a `release` environment limited to `main`; (c) an own GitHub App. Asked in plan 51-01.
- **Q-2b:** The owner's OK for the probe in plan 51-09: a throwaway workflow pushes and deletes a test `v0.0.0-probe-*` tag before and after the ruleset change.
- **Q-3:** The first GHCR push can make a private package. Making it public is an owner step in the GitHub UI (plan 51-10).
- **Q-4:** The formula needs the checksums of the published files, so `brew install` works only some time after the release. Accept the gap (recommended), or let the workflow commit the formula to `main`?
- **Q-5:** The formula reaches `main` through a second `develop` -> `main` merge by the owner (plan 51-11).
- **Q-6:** Package metadata (maintainer line, homepage, and similar fields) for the `.deb` and `.rpm` files.
- **Q-7:** Phase 50 has no VERIFICATION file and is not checked in ROADMAP. Plan 51-09 writes `50-VERIFICATION.md` from the same D-12 dry run.
</owner_questions>

<code_context>
## Existing code (origin/develop c9d90221)

- `.github/workflows/release.yml` (370 lines): jobs plan, check, audit, tests, safety, assets, linux, macos, reports, bench, assemble, attest, draft, tag, publish. Mode `dry-run` writes no release object; mode `release` runs draft -> tag -> publish only for a manual run on `refs/heads/main`.
- `scripts/release/`: `publish.sh` (the only release write code, with a guard), `manifest.sh` (the list of release files), `assemble.sh`, `package.sh`, `check-archive.sh`, `check-binary.sh`, `check-version.sh`, `crash-gate.sh`, `smoke-linux.sh`, `make-notes.sh`, `check-workflow.py`, `selftest.sh`.
- Phase 50 plans and summaries: `.planning/phases/50-release-pipeline-gates-and-docs-fix/`.
- Default branch is `main` (public repo). `main` has no branch protection; last merge from `develop` on 2026-12-04.
- Issues #178-#195 are all open. #162 and #163 are open in the "Product readiness" milestone.
</code_context>

<deferred>
## Deferred

- macOS signing and notarization (#191): 2027-11-18.
- crates.io publishing: not possible while the build uses the patched `vendor/fuser` path dependency.
</deferred>
