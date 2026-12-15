# Phase 50: Release pipeline, gates and docs fix - Research

**Researched:** 2026-12-09
**Domain:** GitHub Actions release pipeline for a Rust FUSE binary (musl and glibc Linux, macOS universal), release gates, supply-chain files, draft-then-publish flow
**Confidence:** HIGH for the build, link and mount facts (probed this session); MEDIUM for GitHub runner and API behaviour (docs and community sources); LOW for the aarch64 and Intel-macOS legs (not run here)
**Pin:** every `file:line` below is on `origin/develop` at `ade20ff1f64c0aa93917d58cabfb354d4ea78383` (`origin/main` is `27639b6d21a7d46dcc8811053db47c3fa6bd1ee5`; its `release.yml` is the same as the one on `develop`). Phases 45-49 will move lines in `crates/`; the files under `.github/` and `scripts/` quoted here are not on their path.

**Scope:** the pipeline only (REL-01..REL-05). DOCF-01 and the release-notes TEXT are done later, after Phase 49 (see "Later").

<user_constraints>
## User Constraints

There is no `50-CONTEXT.md` (checked: the folder did not exist). The constraints come from `.planning/ROADMAP.md`, `.planning/REQUIREMENTS.md`, `.planning/PROJECT.md` and the owner's messages. They are binding for the planner.

### Locked Decisions
- **No tag and no release (not even a draft) before the v2.6 close (Phase 51).** The dry run of Phase 50 must create no GitHub release object and no tag. (owner rule; `.planning/PROJECT.md` "Key context": "The milestone ends with a real tagged release from `main` through `release.yml` (owner, 2026-12-09). No tag before that.")
- Pipeline runs in parallel with Phases 45-49 (owner decision 2026-12-10, `.planning/ROADMAP.md:358`). The release-notes text and DOCF-01 come last, after Phase 49.
- The macOS binary ships **unsigned**; #191 (signing and notarization) is deferred to 2027-11-18. The notes give `xattr -d com.apple.quarantine` (that text is REL-06 / Phase 51).
- #162 and #163 are duplicates of #179-#181 and #192; they are closed in Phase 51 (REL-07).
- #192-#195 (Homebrew tap, `.deb`/`.rpm`, Docker image) are Phase 51 distribution. #195 (benchmark table in the notes) is listed in REL-05 of Phase 50.
- Merge rule: merge only when `gh pr checks N` exits 0. Each plan is a PR into `develop`.
- Research flags of the roadmap that this file answers (`.planning/ROADMAP.md:251`): how the vendored `fuser` links in a static musl build; the macOS universal build; the dry-run mode of `release.yml`.

### Claude's Discretion
All design choices below (job graph, file names, runner labels, plan split) are open to the planner; they are recommendations.

### Deferred Ideas (OUT OF SCOPE)
- macOS signing and notarization (#191), Apple developer account: 2027-11-18.
- Homebrew tap, `.deb`/`.rpm`, Docker image (#192-#194): Phase 51.
- crates.io publishing: not possible while the build uses the patched `vendor/fuser` path dependency (#178 "Later").
- Real tagged release (REL-07): Phase 51.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| REL-01 | macOS universal (#179), static musl x86_64 and aarch64 (#180), glibc x86_64 and aarch64 with the minimum glibc stated (#181) | Probes 1-3; sections 2.1-2.3 |
| REL-02 | Archive = binary, README, completions, man page (#190); `SHA256SUMS` covers all files (#182) | 2.4, 2.5 |
| REL-03 | Gates: tag = `Cargo.toml` = `slicefs --version` (#184); `cargo audit` fails on an advisory (#187); shipped binaries tested with a Linux mount smoke (#183) | 2.6-2.8; Finding F1 (audit fails today) |
| REL-04 | `safety-reports-vX.Y.Z.tar.gz` and `SAFETY-REPORT.md` (#186); CycloneDX SBOM (#188); provenance attestations (#189) | 2.9-2.11 |
| REL-05 | Draft, upload all, then publish; notes with changes, store format, runtime needs (#185) and benchmark results (#195) | 2.12, 2.13, section 3 |
| DOCF-01 | Stale docs lines of #398; `python3 -I scripts/docs-check.py pages` passes | LATER: not researched here |
</phase_requirements>

## Summary

Today `release.yml` is only a gate: it checks the branch and the version string, calls `ci.yml` and `safety.yml`, and pushes an annotated tag. It builds nothing, uploads nothing, and creates no GitHub release. Everything in REL-01..REL-05 is new. Nothing exists for completions, man pages, SBOM, attestations, checksums, audit, or release-file smoke tests. `safety.yml` jobs upload no logs.

I built and ran the real thing this session (details in section 2). The static musl build of `slicefs-cli` works with the stock toolchain and `musl-tools`: the vendored `fuser` uses its pure-Rust mount path on Linux, so no libfuse is linked. I mounted both the musl and the glibc release binaries in a clean Debian 12 image with only `fuse3` (and in Alpine 3 with `fuse3`) and ran the repo's own `mt-linux.sh` smoke: every step passed. The only failing line is the glibc-only allocator assertion of that script. A native macOS build links `@rpath/libfuse-t.dylib` with one `LC_RPATH /usr/local/lib`. `cargo audit` on the current `Cargo.lock` finds **7 vulnerabilities**: the audit gate fails on day one and needs a lock-only bump (verified in a scratch copy: 9 packages updated, 0 vulnerabilities left).

**Primary recommendation:** make `release.yml` fail closed. A positive `plan` job computes `release=true` only for `workflow_dispatch` + `mode=release` + `refs/heads/main`; only the three write jobs (`draft`, `tag`, `publish`) get `contents: write` and run only on that value. The dry run (any other case) builds, checks, packages and validates the same payload the real path would send, uploads the files as workflow artifacts only, and never calls a write API. Build native on every runner (no cross builds): musl and glibc on Linux x86_64/aarch64 runners, macOS thin builds on arm64 and Intel runners joined by `lipo`. Keep all logic in `scripts/release/*.sh` with `--self-test` modes (precedent: `scripts/storage-inventory.sh --self-test`), so the real publish path is tested in every PR through a stub `gh`, with no release created.

### Findings that change the plan (read first)

| # | Finding | Evidence | Consequence |
|---|---------|----------|-------------|
| F1 | `cargo audit` fails today: 7 vulnerabilities (serde_json 1.0.149 x3, zstd 0.13.3, zstd-safe 7.2.4 x2, zstd-sys 2.0.16) plus 5 yanked crates and 15 unsound warnings. A lock-only `cargo update` of 9 packages leaves 0 vulnerabilities and 3 unsound warnings (anyhow, rand, rustix). | Probe 5 | Plan 50-01 must bump `Cargo.lock` before the gate can pass. It moves the bundled zstd C library 1.5.7 to 1.6.0, so it needs the full CI. New advisories appear daily, so the real release run (Phase 51) may fail on advisories that do not exist today. |
| F2 | The roadmap says "A dry run stops at the draft" (`.planning/ROADMAP.md:364`). The owner rule forbids even a draft. | ROADMAP:244, :364; task rule | Owner-facing wording conflict. Design follows the rule: the dry run stops **before** the draft. Fix the roadmap and REL-05 wording (see O1). |
| F3 | A draft release has no tag; GitHub creates a lightweight tag when the draft is published. Today's tag is annotated (`.github/workflows/release.yml:70`). | `git tag -a` at line 70 | Create the annotated tag last (after every upload), then publish with `gh release edit --draft=false --verify-tag`. |
| F4 | A failed run after the tag push burns the version: the next run stops at the "tag exists" check (`release.yml:40-42`). A stale draft also blocks. | lines 40-42 | Tag last; the check also refuses an existing draft; write a recovery runbook (delete draft, delete tag, re-run). |
| F5 | `mt-linux.sh` fails on every musl binary at its allocator line even when the mount works. | `scripts/docker-linux-test/mt-linux.sh:52-54` vs `crates/slicefs/src/alloc_tune.rs:30-36` and `crates/slicefs/src/mount.rs:1270-1271`; probe 2 | Add an `EXPECT_ALLOCATOR` switch to the script (scripts only). |
| F6 | `safety.yml` jobs keep no logs and `coverage.sh` writes only a JSON summary. #186 needs raw logs, HTML and lcov. | `.github/workflows/safety.yml` (no `upload-artifact`); `scripts/docker-linux-test/coverage.sh` | Plan 50-04 adds `tee` and `upload-artifact` per job and an lcov/HTML step. Test it with a manual `Safety` dispatch. |
| F7 | All crate versions are `0.1.0`; `slicefs --version` prints `slicefs 0.1.0`. | `crates/slicefs/Cargo.toml:3`, `crates/slicefs-cli/Cargo.toml:3`; probe 1 | The version number comes from the owner in Phase 51. The dry run takes its version from `Cargo.toml` when the input is empty. The workspace-wide bump is Phase 51 work (see section 5). |
| F8 | `ci/**` branch names start `crash.yml` (100 min x2) and `macos-mounts.yml` (240 min). | `.github/workflows/crash.yml:45`, `.github/workflows/macos-mounts.yml:22` | Never use `ci/` for dry-run branches. Use a PR path filter (precedent `.github/workflows/fuse-t-smoke.yml:12-20`). |

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Mode decision (dry run vs real) | `release.yml` `plan` job | `scripts/release/plan.sh` | One positive computation; every write job keys on it. Fail closed. |
| Version and tag gate | `scripts/release/check-version.sh` | `release.yml` `check` job | Runnable locally; has `--self-test`. |
| Compile and link | Native runner per target | `scripts/release/build.sh` | No cross builds: no `PKG_CONFIG_ALLOW_CROSS`, no C cross compiler. |
| Completions and man page | `crates/slicefs-cli/examples/gen_assets.rs` | `assets` job | Built from the clap `Cli`; dev-dependencies only, so the shipped daemon does not change. |
| Test of the shipped binary | `scripts/release/smoke-linux.sh` (Docker, `/dev/fuse`) | macOS jobs | Linux mount runs in Docker as in `ci.yml`; macOS runs `--version` and an FSKit mount on `macos-26`. |
| Safety evidence | `safety.yml` (logs as artifacts) | `scripts/release/safety-report.sh` | The gate stays one workflow; the report job only parses logs. |
| SBOM, checksums, attestations | `release.yml` `assemble` and `attest` jobs | `scripts/release/*.sh` | One file set, one `SHA256SUMS`, attest from that file. |
| Draft, upload, tag, publish | `scripts/release/publish.sh` | `release.yml` `draft`/`tag`/`publish` jobs | The script is the one tested path; the jobs only give it a token. |
| Release notes | `scripts/release/make-notes.sh` | `docs/` text file (LATER) | Generated parts (format number, glibc, checksums) are code; the prose is later. |

## Standard Stack

### Core
| Tool | Version | Purpose | Why Standard |
|------|---------|---------|--------------|
| Rust toolchain | `1.100.0` | all release builds | The pin of the gate: `.github/workflows/safety.yml:38` `RUST_STABLE: "1.100.0"`; `scripts/safety/toolchains.sh` reads it from there, so `scripts/release/build.sh` should source it. [VERIFIED: .github/workflows/safety.yml:38] |
| `musl-tools` (apt) | distro | `musl-gcc` for `*-unknown-linux-musl` | Probe 1 used it on Debian 12 for the x86_64 build. [VERIFIED: probe 1] |
| `cargo-audit` | 0.23.0 | RustSec gate (REL-03) | Maintained by RustSec; config `.cargo/audit.toml`. [VERIFIED: crates.io 2026-11-10; CITED: rustsec audit.toml.example] |
| `cargo-cyclonedx` | 0.5.10 | CycloneDX SBOM (REL-04) | Official CycloneDX tool; names a `*_bin.cdx.json` per binary (probe 6). [VERIFIED: probe 6; crates.io 2026-11-06] |
| `clap_complete` | 4.6.12 | bash/zsh/fish completions | Same repo as `clap` (workspace pins `clap` 4.6.0, `Cargo.lock`). [VERIFIED: crates.io 2026-11-16] |
| `clap_mangen` | 0.3.4 | man pages from the clap `Command` | Same repo as `clap`; `generate_to` writes pages for all subcommands. [VERIFIED: crates.io; CITED: docs.rs/clap_mangen] |
| `actions/attest-build-provenance` | `@v4` | build provenance (REL-04, #189) | Named by the issue. In v4 it is a thin wrapper on `actions/attest@v4`, which the maintainers recommend for new work. [CITED: github.com/actions/attest-build-provenance] |
| `gh` CLI | runner preinstalled | draft, upload, publish | No third-party release action. `gh release upload TAG` finds a draft by its pending tag name (GraphQL lookup). [CITED: cli/cli `pkg/cmd/release/shared/fetch.go`] |
| `lipo`, `otool` | Xcode CLT on macOS runners | universal binary and checks | Used for #179. [ASSUMED: runner image has them; they exist on the dev Mac, probe 4] |

### Supporting
| Tool | Version | Purpose | When to Use |
|------|---------|---------|-------------|
| `actions/checkout@v4`, `actions/cache@v4`, `actions/upload-artifact@v4` | as in repo | same as existing workflows | `.github/workflows/ci.yml:34`, `:37`; `.github/workflows/crash.yml:125-127` |
| `actions/download-artifact@v4` | v4 | collect build outputs | `merge-multiple` of `pattern: bin-*` [ASSUMED: v4 option names] |
| `Swatinem/rust-cache@v2` | v2 | cargo cache | `.github/workflows/ci.yml:97` already uses it on macOS |
| `jq`, `sha256sum`/`shasum`, `file`, `objdump` | runner | checks | `jq` and `file` ran in probe 1-6 |
| `actionlint` (optional) | pinned release | static check of workflow expressions | Only if the owner accepts one more downloaded tool [ASSUMED] |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Native builds on 4 Linux runner types | `cargo-zigbuild` or `cross` on one x86_64 runner | Fewer runner types, but a cross C toolchain for `zstd-sys`, and the arm binary could not be smoke-tested natively. Not needed: Linux arm runners are free on a public repo (see section 4). |
| macOS cross build of the second arch on one arm runner | Native thin builds on `macos-latest` (arm64) and `macos-15-intel`, then `lipo` | Cross needs `PKG_CONFIG_ALLOW_CROSS=1`: `pkg-config` 0.3.32 refuses when host != target (`vendor/fuser/build.rs:20-24` probes `fuse` with `.unwrap()`). #179 needs both arches to run the final binary anyway. Native wins; cross is the fallback if Intel runners are retired. [VERIFIED: pkg-config-0.3.32 source `target_supported`; cross leg itself NOT run] |
| `softprops/action-gh-release` | `gh` in a script | Third-party action with a write token vs a CLI already on the runner and a script that a stub `gh` can test. |
| glibc build on `ubuntu-22.04` | Build in `rust:1.100.0-bullseye` on `ubuntu-latest` | Lower minimum glibc (2.31 vs about 2.34-2.35) and independent of the runner image lifetime, but a container step in the pipeline. Recommend 22.04 first; see O7. |

**Installation (CI only; no new runtime dependency of the daemon):**
```bash
sudo apt-get install -y musl-tools            # Linux musl legs
cargo install --locked cargo-audit --version 0.23.0
cargo install --locked cargo-cyclonedx --version 0.5.10
# dev-dependencies of crates/slicefs-cli (example gen_assets only):
#   clap_complete = "4.6"   clap_mangen = "0.3"
```
`cargo install` of both tools took a few minutes in the probe container (with CPU contention); cache `~/.cargo/bin` with `actions/cache@v4` keyed on the tool versions.

**Version verification:** `cargo-audit 0.23.0` (2026-11-10), `cargo-cyclonedx 0.5.10` (2026-11-06), `clap_complete 4.6.12` and `clap_mangen 0.3.4` (2026-11-16), all read from the crates.io API this session. Whether `clap_complete` 4.6.x builds against the locked `clap` 4.6.0 was not tested: the first task of plan 50-02 must run `cargo tree -i clap` after adding the dev-dependencies. [ASSUMED]

## Package Legitimacy Audit

Command run: `gsd-tools query package-legitimacy check --ecosystem crates cargo-audit cargo-cyclonedx clap_complete clap_mangen`.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| cargo-audit | crates.io | 9 yrs (2017-02) | 381,035/wk | github.com/rustsec/rustsec | OK | Approved (CI tool, `cargo install --locked --version 0.23.0`) |
| cargo-cyclonedx | crates.io | 5 yrs (2021-12) | 73,386/wk | github.com/CycloneDX/cyclonedx-rust-cargo | OK | Approved (CI tool) |
| clap_complete | crates.io | 5 yrs (2021-12) | 3,361,675/wk | github.com/clap-rs/clap | OK | Approved (dev-dependency of one example) |
| clap_mangen | crates.io | 4 yrs (2022-02) | 495,130/wk | github.com/clap-rs/clap | OK | Approved (dev-dependency of one example) |

All four names are also confirmed in their official documentation (`docs.rs/clap_mangen`, `docs.rs/clap_complete`, the CycloneDX `cargo-cyclonedx` README, the RustSec `audit.toml.example`), so the `[VERIFIED]` tag is earned, not registry existence alone. Crates have no `postinstall`; the seam reported `postinstall: null` for each.

**Packages removed due to SLOP:** none.
**Packages flagged SUS:** none.
GitHub Actions used (`actions/*`, `Swatinem/rust-cache`) are not registry packages; `actions/*` are first-party. Pinning third-party actions by commit SHA is a security option in section "Security Domain".

## 1. What `release.yml` does today

All lines are `.github/workflows/release.yml` at the pinned SHA. [VERIFIED: read this session]

- **Trigger (lines 9-14):** only `workflow_dispatch` with one input, `version` (required): `description: "New tag, for example v2.3.0"`. No `push`, no `pull_request`, no `schedule`.
- **Token (lines 16-17):** `permissions: contents: read`.
- **Concurrency (lines 20-22):** `group: release`, `cancel-in-progress: false`.
- **`check` (lines 25-42):** runs on `ubuntu-latest`, 5 min limit. Step 1 (`:31-33`): `[ "$GITHUB_REF" = refs/heads/main ] || { echo "release from main only, not $GITHUB_REF"; exit 1; }`. Step 2 (`:34-42`): the input comes in through `env: VERSION` (not inlined in the script), must match `^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$` (line 38), and `git ls-remote --exit-code --tags origin "refs/tags/$VERSION"` must find nothing (lines 40-42).
- **`tests` (lines 44-46):** `needs: check`, `uses: ./.github/workflows/ci.yml` (`ci.yml:13` has `workflow_call`).
- **`safety` (lines 48-50):** `needs: check`, `uses: ./.github/workflows/safety.yml` (`safety.yml:26` has `workflow_call`).
- **`tag` (lines 52-71):** `needs: [tests, safety]`; the only job with `permissions: contents: write` (lines 57-58). It checks out `ref: ${{ github.sha }}`, sets the bot identity, then line 70 `git tag -a "$VERSION" "$SHA" -m "Release $VERSION"` and line 71 `git push origin "refs/tags/$VERSION"`. An annotated tag, pushed with the job token (a push by `GITHUB_TOKEN` starts no other workflow, so `safety.yml`'s `push: tags: ["v*"]` trigger at `safety.yml:23-24` does not fire again [CITED: GitHub docs on `GITHUB_TOKEN` behaviour; ASSUMED here, first proof in a real run]).
- **What it does not do:** build, package, test a shipped binary, check `Cargo.toml` or `--version`, run `cargo audit`, make a checksum, SBOM, attestation or safety archive, create or publish a GitHub release. `gh release list` and the local tags show `v2.3.0` as the newest, so the earlier releases were made by hand.

Other workflows that matter:
- `.github/workflows/ci.yml:16-85` Linux job runs everything in Docker with `--device /dev/fuse` through `scripts/docker-linux-test/run.sh`; macOS job (`:87-117`) uses `macos-latest`, `Swatinem/rust-cache@v2`, and installs FUSE-T with `brew install --cask macos-fuse-t/cask/fuse-t` (`:99-102`). Time limits are 30 min (`:21`, `:92`); the longest green runs were 9.9 and 5.5 min (comments `:19-20`, `:90-91`).
- `.github/workflows/safety.yml:44-201`: jobs `model`, `miri` (40 min limit, longest green 17.6 min, `:58-59`), `tsan`, `deadlock`, `kani`, `coverage`, `clippy` (matrix linux/macos). `workflow_call` at `:26`. No job uploads an artifact.
- `.github/workflows/crash.yml:45` and `.github/workflows/macos-mounts.yml:22` start on a push to `main` or `ci/**`. The merge of `develop` into `main` (Phase 51) therefore starts both; a tag push does not.

## Architecture Patterns

### System Architecture Diagram

```
 workflow_dispatch (mode=dry-run | release, version?)      pull_request (paths: release files only)
                         \                                  /
                          v                                v
                     +-------------------- plan ---------------------+
                     | release = 'true' ONLY IF event==workflow_dispatch|
                     |   AND mode==release AND ref==refs/heads/main   |
                     | full    = 'true' if event==workflow_dispatch   |
                     | version = input, or v + Cargo.toml (dry run)   |
                     +-----------------------+------------------------+
                                             v
                     check  (check-version.sh: tag/Cargo.toml format; read-only API:
                             no tag, no release, no draft with this name; release mode
                             refuses non-main)
                       |
     +-----------------+--------------------------------------------------+
     v                 v                  v                  v            v
  tests (ci.yml)   safety (safety.yml)   audit            assets       sbom
  [full only]      [full only; logs     (cargo audit)    (gen_assets: (cargo cyclonedx)
                    become artifacts]                     completions,
                                                          man pages)
                                          |
     +------------------------------------+-------------------------+
     v                                                              v
  linux build x4 (native runner each)                   macos build x2 (thin: arm64, x86_64)
   x86_64-musl   ubuntu-latest   + musl-tools                  |
   aarch64-musl  ubuntu-24.04-arm + musl-tools                 v
   x86_64-gnu    ubuntu-22.04                              lipo job (universal)
   aarch64-gnu   ubuntu-22.04-arm                           |-- test --version arm64 (macos-latest)
     |  package archive (binary, README, licences,          |-- test --version x86_64 (macos-15-intel)
     |  completions/, slicefs.1) ; min glibc computed       |-- mount smoke FSKit (macos-26, SIZE small)
     |  `--version`, static/ldd check, Docker mount smoke   package archive
     +------------------------------+------------------------+
                                    v
                       assemble: download all, SAFETY-REPORT.md + safety tarball,
                       RELEASE-NOTES.md, SHA256SUMS, manifest check, payload.json
                       publish.sh --check-only (read-only API calls)   -> upload workflow artifact `dist`
                                    |
                      attest  (dispatch only; see O3)   -- subject-checksums: dist/SHA256SUMS
                                    |
              ======================|=========== only when plan.release == 'true' ===========
                                    v
                      draft (contents: write)   gh api POST releases, draft=true, then
                                                gh release upload each file, then verify
                                                the asset list == manifest
                                    v
                      tag   (contents: write)   annotated tag on github.sha, push
                                    v
                      publish (contents: write) gh release edit --draft=false --verify-tag
```

Everything above the double line cannot write to the repository: the workflow token is `contents: read`, and the job that attests has only `id-token` and `attestations` write.

### Recommended Project Structure
```
.github/workflows/
  release.yml               # orchestrator: plan, check, gates, assemble, attest, draft, tag, publish
  release-linux.yml         # workflow_call: matrix of 4 native Linux builds + smoke (created as a stub in 50-01)
  release-macos.yml         # workflow_call: 2 thin builds, lipo, tests, mount smoke (stub in 50-01)
scripts/release/
  plan.sh                   # computes release/full/version; --self-test
  check-version.sh          # tag = Cargo.toml = `slicefs --version`; --self-test (3 mismatch cases)
  manifest.sh               # prints the expected file names for a version (one place)
  build.sh                  # sources scripts/safety/toolchains.sh; cargo build --release --locked
  package.sh                # archive layout + checks (check-archive.sh)
  min-glibc.sh              # max GLIBC_x.y over `objdump -T`; asserts <= scripts/release/glibc-max.txt
  smoke-linux.sh            # docker run --device /dev/fuse ... mt-linux.sh <binary>
  safety-report.sh          # parses the log summary lines; --self-test with fixtures
  make-notes.sh             # notes: format number, runtime needs, glibc, checksums, bench table
  publish.sh                # payload, create draft, upload, verify, tag, publish; GH=<stub> for tests
  selftest.sh               # runs every --self-test, <30 s, called by ci.yml (job release-scripts)
  testdata/                 # fixtures: safety logs, vulnerable.lock, stub gh
.cargo/audit.toml           # ignore list; each id has a reason line above it (checked by script)
crates/slicefs-cli/examples/gen_assets.rs   # clap_complete + clap_mangen; test = true
```

### Pattern 1: fail-closed mode decision
**What:** one job computes a string output with a positive allow list; every write job tests `== 'true'`.
**When to use:** always for this workflow. Never use `!inputs.dry_run` (on `pull_request` the input is null, and `!null` is true).
**Example:**
```yaml
# Source: design for this phase; the check pattern follows .github/workflows/release.yml:31-33
plan:
  runs-on: ubuntu-latest
  timeout-minutes: 5
  outputs:
    release: ${{ steps.p.outputs.release }}
    full: ${{ steps.p.outputs.full }}
    version: ${{ steps.p.outputs.version }}
  steps:
    - uses: actions/checkout@v4
    - id: p
      env:
        EVENT: ${{ github.event_name }}
        MODE: ${{ inputs.mode }}
        REF: ${{ github.ref }}
        IN_VERSION: ${{ inputs.version }}
      run: scripts/release/plan.sh   # prints release=, full=, version= to $GITHUB_OUTPUT
# plan.sh: release=true only if EVENT=workflow_dispatch && MODE=release && REF=refs/heads/main.
# MODE=release on another ref -> exit 1 (never a silent dry run).
draft:
  needs: [plan, assemble, attest]
  if: needs.plan.outputs.release == 'true'
  permissions: { contents: write }
```
All inputs reach the shell through `env:` (the existing rule; same style as `.github/workflows/release.yml:35-37` and `.github/workflows/crash.yml:25-26`).

### Pattern 2: scripts with `--self-test`
Same idea as `scripts/storage-inventory.sh --self-test` (called at `.github/workflows/ci.yml:55`). `scripts/release/selftest.sh` runs all of them in one `ci.yml` job (`release-scripts`, a few seconds). That job runs on every PR, so the release scripts are tested without a release run.

### Pattern 3: one manifest of file names
`scripts/release/manifest.sh vX.Y.Z` prints, one per line:
```
slicefs-vX.Y.Z-macos-universal.tar.gz
slicefs-vX.Y.Z-linux-x86_64-musl.tar.gz
slicefs-vX.Y.Z-linux-aarch64-musl.tar.gz
slicefs-vX.Y.Z-linux-x86_64-gnu.tar.gz
slicefs-vX.Y.Z-linux-aarch64-gnu.tar.gz
safety-reports-vX.Y.Z.tar.gz
SAFETY-REPORT.md
slicefs-vX.Y.Z.cdx.json
SHA256SUMS
```
(names from #179-#182, #186, #188). `assemble` fails if `dist/` differs from this list; `draft` fails if the uploaded asset list differs. Phase 51 adds `.deb`/`.rpm` here.

### Anti-Patterns to Avoid
- **`if: ${{ !inputs.dry_run }}`** to guard a write: true on non-dispatch events.
- **`ci/**` branches for dry runs:** start `crash.yml` and `macos-mounts.yml` (`crash.yml:45`, `macos-mounts.yml:22`).
- **Tag first, build later (today's order):** a build failure after the tag leaves a tag with no release and burns the version.
- **Hard-coding the minimum glibc:** compute it from the built binary; assert against a repo file.
- **Smoke test only on the debug build:** CI today tests debug builds (#183); smoke the final archive that will be uploaded.
- **A cross build for the second macOS architecture** when a native runner exists.

## 2. Requirement by requirement

Legend: **Exists** = in the repo now; **Missing** = to build; **How** = concrete GitHub Actions design.

### 2.1 REL-01 / #179: macOS universal binary
- **Exists:** `crates/slicefs-cli/build.rs:10-13` emits `-Wl,-rpath,/usr/local/lib` on macOS; `.pkgconfig/fuse.pc` (`Libs: -L${libdir} -Wl,-rpath,${libdir} -lfuse-t`) and `.cargo/config.toml` (`PKG_CONFIG_PATH = { value = ".pkgconfig", relative = true, force = false }`) let `vendor/fuser/build.rs:20-24` find FUSE-T. `ci.yml:99-106` shows the install and build on `macos-latest`.
- **Probe 4 (dev Mac, Intel, FUSE-T 1.2.9):** `cargo +1.100.0 build --release --locked -p slicefs-cli --bin slicefs` took 56 s; `otool -L` shows `@rpath/libfuse-t.dylib` (the dylib's install name is `@rpath/libfuse-t.dylib`, `otool -D`); `otool -l` shows exactly one `LC_RPATH` with `path /usr/local/lib` (the rpath from `build.rs` and from `fuse.pc` merge); `slicefs --version` prints `slicefs 0.1.0`. `lipo -info /usr/local/lib/libfuse-t.dylib` prints `x86_64 arm64`. [VERIFIED: probe 4]
- **Missing:** everything in CI.
- **How:**
  1. Job `build-macos` matrix: `macos-latest` (arm64, target `aarch64-apple-darwin`) and `macos-15-intel` (target `x86_64-apple-darwin`). Each: `brew install pkg-config`, `brew install --cask macos-fuse-t/cask/fuse-t` (as `ci.yml:99-102`), `rustup toolchain install 1.100.0 --target <t>`, `cargo build --release --locked -p slicefs-cli --bin slicefs --target <t>`, upload the thin binary.
  2. Job `lipo` on `macos-latest`: `lipo -create -output slicefs a/slicefs b/slicefs`; assert `lipo -info` lists `x86_64 arm64`; assert `otool -L` shows `@rpath/libfuse-t.dylib` and `otool -l | grep -A2 LC_RPATH` shows `/usr/local/lib`; package `slicefs-vX.Y.Z-macos-universal.tar.gz`.
  3. Test the **lipo'd** output, not the inputs, on both architectures (#179 done-when): `--version` on `macos-latest` and on `macos-15-intel` (each installs FUSE-T first: `dyld` must find `@rpath/libfuse-t.dylib` even for `--version`).
  4. Mount smoke (stronger than #183's minimum): on `macos-26`, `scripts/macos-mount-test/enable-fskit.sh` then `scripts/macos-mount-test/large-copy.sh fskit` with `SLICEFS=<shipped binary>` and `SIZE=<small>` (`large-copy.sh` already takes `SIZE`, `SLICEFS`, `WORK`, `STEP_TIMEOUT`, `RSS_LIMIT_MIB`). The workflow `.github/workflows/fuse-t-smoke.yml:30-55` is the template; its 1 GiB run takes about 15 min (`:7-9`).
- **Fallback (not run here):** single arm runner with `rustup target add x86_64-apple-darwin` and `PKG_CONFIG_ALLOW_CROSS=1`. The `zstd-sys` C build then runs `cc` for the other arch. [ASSUMED: unproven; `pkg-config` behaviour is VERIFIED from source]
- **Risks:** `macos-15-intel` and the FUSE-T cask on Intel are unproven [ASSUMED]. If the Intel runner is retired before the release, use the fallback and test the x86_64 slice with `arch -x86_64` under Rosetta.

### 2.2 REL-01 / #180: static musl x86_64 and aarch64
- **Exists:** `fuser` is used with no feature (`Cargo.toml` workspace: `fuser      = { version = "0.19" }`), so `vendor/fuser/build.rs:10-15` takes the `pure-rust` mount path on Linux (`cfg!(not(feature = "libfuse"))`): no `pkg-config`, no libfuse. The mount helper is found at run time: `vendor/fuser/src/mnt/fuse_pure.rs:49-51` names `fusermount` and `fusermount3` and `:142-158` search the path and `/bin`, `/sbin` (override: `FUSERMOUNT_PATH`). `crates/slicefs/src/alloc_tune.rs:30-36` compiles the `mallopt` call only for `target_os = "linux", target_env = "gnu"`, so musl builds without change and `mount.rs:1271` prints `Allocator: system default`.
- **Probe 1 (Debian 12 build image, `rust:1.100.0-bookworm` + `musl-tools`, rustup target `x86_64-unknown-linux-musl`, `--locked`):** built in 43 s on a 32-core host; `file` says `ELF 64-bit LSB pie executable, x86-64, ... static-pie linked`; 7,574,184 bytes; `ldd` says `statically linked`; `--version` prints `slicefs 0.1.0`. [VERIFIED: probe 1; the time is local, not a runner time]
- **Probe 2 (the unproven half of the roadmap flag):** both release binaries were mounted in clean images with no Rust and no libfuse: `debian:bookworm-slim` + `fuse3 attr perl util-linux procps`, and `alpine:3` + `fuse3 attr perl bash coreutils util-linux`, with `docker run --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined ... unshare -m --propagation private`, running the repo's `scripts/docker-linux-test/mt-linux.sh` with `SLICEFS_WORKERS=4`. For the musl binary on Debian and on Alpine: all steps `ok` (read, write, cp, readback, mv, chmod, truncate, xattr incl. 60,000-byte and 300 names, 3,000-name readdir, rmdir, readdir-unlink, unmount, daemon exit), `Workers: 4 (set)`, pool jobs counted. The only failing line: `allocator-line: FAIL (glibc daemon start)`, because the script asserts the exact string `Allocator: mmap threshold 131072 bytes (fixed)` (`mt-linux.sh:54`) and the musl daemon prints `Allocator: system default`. [VERIFIED: probe 2 output] The glibc binary on Debian: all ok, `exit=0`.
- **Missing:** CI build, the `EXPECT_ALLOCATOR` switch in `mt-linux.sh`, the allocator decision.
- **How:** job leg `x86_64-musl` on `ubuntu-latest` and `aarch64-musl` on `ubuntu-24.04-arm` [labels CITED: GitHub docs runner table]; `sudo apt-get install -y musl-tools`; `rustup target add <t>`; `cargo build --release --locked -p slicefs-cli --bin slicefs --target <t>`. Assert static: `file` output matches `static-pie linked|statically linked`. The smoke runs in Docker with a minimal image that has only `fuse3` (the binary needs `fusermount3`, `/dev/fuse` and the setuid helper on the target machine; a static binary cannot carry them). Test on both a glibc image and Alpine (Alpine is the real musl user).
- **Allocator decision (#180 asks for a short benchmark):** keep the musl build on the system allocator as the default; run a spike task with `scripts/docker-linux-test/pool-bench.sh` (`POOL_BENCH_QUICK=1`) and `bigwrite.sh` on both binaries, compare peak RSS (`VmHWM`, printed by those scripts) and throughput. Only if musl is clearly worse, add one allocator crate behind `cfg(target_env = "musl")` in `crates/slicefs/src/alloc_tune.rs` (the only place with allocator calls, per its module doc). My attempt to run `pool-bench.sh` in the probe images failed for a reason unrelated to the allocator: the script needs `python3` (`pool-bench.sh` embeds `pb.py`) and the images had none; run the spike in an image that has python3 (the `rust` base image does). [VERIFIED: failure observed; spike NOT done]
- **Not proven:** the aarch64 musl build and a Docker `/dev/fuse` mount on `ubuntu-24.04-arm` [ASSUMED]. Fallback for the aarch64 smoke: `docker run --platform linux/arm64` under QEMU on an x86_64 runner (slow, untested).

### 2.3 REL-01 / #181: glibc x86_64 and aarch64, minimum glibc stated
- **Probe 3:** the default `cargo build --release` on Debian 12 (glibc 2.36) gives a dynamic PIE; `ldd` shows only `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux`; the highest versioned symbol (`objdump -T | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail`) is `GLIBC_2.34`. [VERIFIED: probe 3] This is a Debian-12/x86_64 value, **not** the stated minimum: a different builder gives a different number. The workflow must compute it.
- **How:** legs `x86_64-gnu` on `ubuntu-22.04` and `aarch64-gnu` on `ubuntu-22.04-arm` (labels CITED). `scripts/release/min-glibc.sh <binary>` prints the highest `GLIBC_x.y` and fails when it is above the value in `scripts/release/glibc-max.txt`, so a runner image change is a visible diff. The value goes into the release notes ("needs glibc 2.xx or newer; for older systems use the musl archive"). Do not build on `ubuntu-latest` (its glibc moves).
- **Smoke:** `debian:bookworm-slim` + `fuse3`, `EXPECT_ALLOCATOR=glibc` (the default).

### 2.4 REL-02 / #190: completions, man page, archive layout
- **Exists:** `Cli` is `#[derive(Parser)]` with `#[command(name = "slicefs", version, about = "SliceFS deduplicating filesystem")]` (`crates/slicefs-cli/src/cli.rs:80-82`); `pub mod cli;` in `crates/slicefs-cli/src/lib.rs:13`. Precedent for an example that runs in `cargo test`: `[[example]] name = "crash_load" ... test = true` (`crates/slicefs-cli/Cargo.toml:17-20`). The daemon has `clap` with derive only. Nothing generates completions or a man page.
- **How:** add `crates/slicefs-cli/examples/gen_assets.rs` (`[[example]] name = "gen_assets" test = true`) and two `[dev-dependencies]`: `clap_complete`, `clap_mangen`. It uses `slicefs_cli::cli::Cli` with `clap::CommandFactory`, writes `completions/slicefs.bash`, `completions/_slicefs`, `completions/slicefs.fish` (`clap_complete::generate_to`) and `slicefs.1` plus one page per subcommand (`clap_mangen::generate_to` "Generate manual page files for the command with all subcommands" [CITED: docs.rs/clap_mangen]). The `#[test]` asserts that every subcommand name from `Cli::command().get_subcommands()` appears in `slicefs.1` and that the three completion files are non-empty (#190 done-when: "`man ./slicefs.1` shows all subcommands"). A dev-dependency does not enter the shipped binary; build the daemon with `cargo build -p slicefs-cli --bin slicefs` only (the warning in `.github/workflows/crash.yml:97-99` about dev-dependency features applies the same way).
- **Cost:** `Cargo.lock` changes. `.github/workflows/fuse-t-smoke.yml:16` runs a 15 min macOS mount on any PR that changes `Cargo.lock`; the CI cache key for Linux hashes `Cargo.lock` (`.github/workflows/ci.yml:40`). Accept both; keep this plan small.
- **Archive layout** (issue text): top folder `slicefs-vX.Y.Z-<platform>/` with `slicefs`, `README.md`, `LICENSE-MIT`, `LICENSE-APACHE` (both exist in the repo root), `completions/`, `slicefs.1`. `scripts/release/check-archive.sh` lists the archive (`tar -tzf`) and fails on a missing member. The `assets` job runs the example once; every build job downloads the artifact and packs. Archives are made in the build job (so file modes survive; `upload-artifact` does not keep them reliably [ASSUMED]).

### 2.5 REL-02 / #182: SHA256SUMS
- **Missing.** **How:** in `assemble` (Linux): `cd dist && sha256sum -- $(manifest minus SHA256SUMS) > SHA256SUMS && sha256sum -c SHA256SUMS`. It covers every other file. The same file is the `subject-checksums` of the attestation (format "hex digest, space, flag, file name" as `sha256sum` prints [CITED: actions/attest README]). Done-when: `sha256sum -c SHA256SUMS` passes on the downloaded files; run it on a fresh download of the `dist` artifact in the dry run.

### 2.6 REL-03 / #184: version check
- **Exists:** the format check and the "tag not taken" check (`release.yml:34-42`); the crate versions are `0.1.0`; `slicefs --version` comes from clap's `version` attribute (`cli.rs:81`), so it prints the version of `slicefs-cli` (`slicefs 0.1.0`, probes 1, 3, 4).
- **How:** `scripts/release/check-version.sh <version>` (tag form `vX.Y.Z[-pre]`):
  1. tag without `v` == `cargo metadata --no-deps --format-version 1` version of every workspace member (today all `0.1.0`; #184 says "Align the crate versions");
  2. after each build, `slicefs --version` of the built binary prints `slicefs <that version>` (this runs in every smoke job, on the final archive);
  3. the existing tag check, extended: no tag, **no release and no draft** named like the tag (read-only `gh api`), because of F4.
  `--self-test` runs three planted mismatches (tag vs `Cargo.toml`, `Cargo.toml` vs a fake `--version` output, tag taken) and expects exit 1 each. #184 done-when "a release run with a mismatched version fails before the tag" is also shown by one dry-run dispatch with a wrong version.
- **Dry run version:** input empty means `v` + the `slicefs-cli` version (`v0.1.0` today), so the check has teeth and passes. The owner's version number and the bump of all crates (a `[workspace.package]` version or 13 edits, plus `Cargo.lock`, because the builds use `--locked`) is Phase 51 prep, not Phase 50.

### 2.7 REL-03 / #187: cargo audit
- **Missing.** **Probe 5 (today's lock, advisory database fetched this session):** `cargo audit` 0.23.0 reports `error: 7 vulnerabilities found!` and `18 allowed warnings`:
  - `RUSTSEC-2026-0649`, `-0650`, `-0659`: `serde_json 1.0.149` (patched `>=1.0.157` / `>=1.0.156`);
  - `RUSTSEC-2026-0391`: `zstd 0.13.3` (patched `^0.13.4`);
  - `RUSTSEC-2026-0398`, `-0403`: `zstd-safe 7.2.4` (patched `^7.4.0`);
  - `RUSTSEC-2026-0410`: `zstd-sys 2.0.16+zstd.1.5.7` (patched `>=2.1.2`; the text is about a WebAssembly allocator shim, not relevant to our targets, but the tool still counts it);
  - warnings: 12 `unsound` on `zstd-safe 7.2.4`, 3 more `unsound` (`anyhow 1.0.102` `-0190`, `rand 0.9.2` `-0097`, `rustix 1.1.4` `-0486`), 5 `yanked` (`pin-project-lite 0.2.17`, `serde`, `serde_core`, `serde_derive` 1.0.229, `sha2 0.11.2`).
  In a scratch copy `cargo update -p serde_json -p zstd -p zstd-safe -p zstd-sys -p serde -p serde_core -p serde_derive -p sha2 -p pin-project-lite` gave serde_json 1.0.157, zstd 0.13.6, zstd-safe 7.4.2, zstd-sys 2.2.0+zstd.1.6.0, serde* 1.0.230, sha2 0.11.3, pin-project-lite 0.2.19; `cargo audit` then reported **0 vulnerabilities**, no yanked, and only the 3 unsound warnings above. [VERIFIED: probe 5]
  Risk: zstd-sys 2.0.16 to 2.2.0 changes the bundled zstd C library from 1.5.7 to 1.6.0. Compressed bytes can differ. Dedup IDs hash the raw bytes (README line 11: "dedup works on the original bytes, before compression"), but any test that pins a compressed size or a golden pack must be checked: run the full `ci.yml` and the crash gate rule for the PR. A smaller step may exist (`cargo update -p zstd-sys --precise <2.1.x>`); try it first [ASSUMED].
- **How:** job `audit`: `cargo install --locked cargo-audit --version 0.23.0` (cached), `cargo audit --deny warnings` or the weaker `cargo audit` plus `--deny unsound` — a policy choice, see O4. `.cargo/audit.toml` (cargo-audit reads `.cargo/audit.toml` [CITED: audit.toml.example]; `.cargo/` already holds `config.toml`) with `[advisories] ignore = [...]`. The issue wants a reason for every ignore: `scripts/release/audit-check.sh` fails if an id in `ignore` has no `#` comment line directly above it (the same rule and awk as `scripts/safety/tsan.sh` for `tsan.supp`). Done-when "fails on a planted vulnerable dependency version": the self-test runs `cargo audit -f scripts/release/testdata/vulnerable.lock` (a small lock with `serde_json 1.0.149`) and expects exit 1.
- **Time risk:** advisories change daily. A green dry run today says nothing about release day. Run the audit job in every dry run and again in the real run (it is a gate job). Do not add a nightly schedule: `schedule` runs only from the default branch (`.github/workflows/safety.yml:17-19` explains this), and the work is not needed before the release.

### 2.8 REL-03 / #183: test the shipped binaries
- **Missing.** **How:** the smoke jobs take the **final archive** from the build job, extract it, and run:
  - every leg: `slicefs --version` equals `slicefs <version>` (via `check-version.sh`); `slicefs --help` exits 0;
  - Linux legs: `scripts/release/smoke-linux.sh <archive> <image>` runs `docker run --rm --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined ... unshare -m --propagation private bash -c 'wait until the container is 45 s old; SLICEFS_WORKERS=4 EXPECT_ALLOCATOR=<glibc|none> mt-linux.sh /bin-under-test'`. The 45 s wait and `unshare` are copied from `scripts/docker-linux-test/run.sh:5-8,33-37`. Images: a small Dockerfile (Debian slim + `fuse3 attr perl util-linux procps`; Alpine + `fuse3 attr perl bash coreutils util-linux`), built in the job (the build of both took about a minute in the probe);
  - macOS legs: section 2.1.
  Done-when "a broken release binary stops the release before the draft is published": the smoke jobs are `needs` of `assemble`, which is `needs` of `draft`.
- **`mt-linux.sh` change (scripts only):** replace lines 52-54 with a check driven by `EXPECT_ALLOCATOR` (`glibc` default: the current assertion; `none`: assert `Allocator: system default`). Coverage and CI keep the default.

### 2.9 REL-04 / #186: safety reports
- **Exists:** the gate scripts print stable summary lines (read in full this session): `TOOLCHAINS stable=.. nightly=.. kani=..` (`scripts/safety/toolchains.sh`), `CLIPPY os=.. toolchain=.. result=ok`, `UNSAFE files=.. tokens=.. result=ok`, `MODEL crate=.. passed=..` / `MODEL ok`, `MIRI crate=.. passed=.. ignored=.. secs=..` / `MIRI ok`, `TSAN target=.. result=.. reports=.. secs=.. passed=.. exit=..`, `DEADLOCK long_run=ok max_inflight=.. secs=..` / `DEADLOCK ok`, `KANI harness=.. result=.. secs=..` / `KANI ok harnesses=N`, `COVERAGE tests workspace=<x> <crate>=<y> .. fuse_callbacks=<z>`, `COVERAGE floor=<f> result=ok`, `COVERAGE merged ..`. `docs/design/unsafe-review.md` exists. Skip sources: 138 `cfg_attr(miri, ignore` and 39 `#[ignore` occurrences in `crates/` (counts from `git grep -c` on the pinned SHA; reasons are in the attribute strings), the TSan skip list (`scripts/safety/tsan.sh`, currently empty: "(None now ...)"), and `IGNORE='/(tests|benches|benchmarks|vendor|examples)/'` in `scripts/docker-linux-test/coverage.sh`.
- **Missing (F6):** no log is kept; coverage writes `cov-tests.json` into `$CARGO_TARGET_DIR/coverage/` (inside the container volume) and no HTML or lcov.
- **How:** in `safety.yml` change each `run: scripts/safety/X.sh` to `set -o pipefail; scripts/safety/X.sh 2>&1 | tee "$RUNNER_TEMP/safety-X.log"` and add `actions/upload-artifact@v4` with `if: always()`, name `safety-X` (`safety-clippy-linux`, `safety-clippy-macos` for the matrix). In `scripts/docker-linux-test/coverage.sh` add `cargo llvm-cov report --lcov --output-path ...` and `--html --output-dir ...` into the same `coverage/` folder and upload it. `safety.yml` stays callable and manually runnable. Because `safety.yml` runs only on release, nightly and manual runs (header comment `:3-8`), a manual `Safety` dispatch on the PR branch proves the change; no engine PR is blocked by it.
  `scripts/release/safety-report.sh` downloads the `safety-*` artifacts of the same run and writes `SAFETY-REPORT.md` (per-tool pass/fail counts from the lines above, the toolchain versions from the `TOOLCHAINS` line, the skip list from the source attributes at the release commit with their reasons) and `safety-reports-vX.Y.Z.tar.gz` (logs, coverage HTML and lcov, `docs/design/unsafe-review.md`). `--self-test` feeds fixture logs from `scripts/release/testdata/` so a changed summary format fails CI, not the release.
- **No user or home paths:** rewrite `$GITHUB_WORKSPACE` to `<repo>` and `/home/runner` and `$HOME` to `<home>`; the script then fails if `grep -rnE '/home/|/Users/|/root/'` still finds a line. Run the same scrub on the tarball.

### 2.10 REL-04 / #188: SBOM
- **Probe 6:** `cargo cyclonedx --format json --describe binaries --manifest-path crates/slicefs-cli/Cargo.toml` (0.5.10) wrote `crates/slicefs-cli/slicefs_bin.cdx.json` (spec 1.5, 106 components for the default feature set, `components` include `fuser 0.19.0` with `pkg:cargo/fuser@0.19.0?download_url=file://../../vendor/fuser` and `zstd-sys 2.0.16+zstd.1.5.7`). [VERIFIED: probe 6] `Cargo.lock` has 334 packages (all workspace crates, benchmarks, labs and the `s3` feature). The tool lists only the dependencies of the chosen binary and feature set.
- **How:** job `sbom` on Linux: `cargo cyclonedx --manifest-path crates/slicefs-cli/Cargo.toml --format json --describe binaries --target all` plus the same `--features` as the shipped binaries (O2); rename to `slicefs-vX.Y.Z.cdx.json`; `scripts/release/check-sbom.sh` asserts valid JSON, `bomFormat == "CycloneDX"`, a `fuser` component, and that the SBOM's `(name, version)` set equals the set from `cargo tree -p slicefs-cli --target all -e normal,build`. #188 says "all crates from `Cargo.lock`": say in the plan that the SBOM lists the crates of the shipped binary; list all of the lock only if the owner asks (then `--all-features`, still without the labs).

### 2.11 REL-04 / #189: provenance attestations
- **Missing.** **How:** job `attest`, `permissions: { id-token: write, attestations: write, contents: read }` (the README of `actions/attest` also lists `artifact-metadata: write` [CITED]; include it only if the first run asks for it), `uses: actions/attest-build-provenance@v4` with `subject-checksums: dist/SHA256SUMS` (covers every file at once; at most 1024 subjects [CITED]). Public repositories use the public Sigstore instance [CITED]. Verify (done-when of #189): `gh attestation verify <archive> -R o2alexanderfedin/slicefs`. Note for the notes text: the run is dispatched from `main`, so the signing ref is `refs/heads/main`, **not** the tag; tell users to verify with `--source-digest <tag commit>` and `--signer-workflow o2alexanderfedin/slicefs/.github/workflows/release.yml` [ASSUMED: flag names from `gh attestation verify --help`; check in the first run].
- **Dry run:** attestations are permanent public Sigstore entries (not a release, not a tag). Success criterion 3 needs at least one real one. Recommendation: the attest job runs on `workflow_dispatch` dry runs (not on `pull_request`), and a dry-run attestation names a `refs/heads/<branch>` ref, so it can never pass a verification that asks for the tag commit. Owner to confirm (O3).

### 2.12 REL-05 / #185: draft, upload, publish (pipeline) - see section 3
### 2.13 REL-05 / #185, #195: release notes and benchmarks
- **Exists:** the store format number is one constant: `pub const FORMAT_NUMBER: u32 = 10;` (`crates/slicefs/src/header.rs:52`). `docs/user/upgrade.md:3` says "This release reads and writes store format 10 only." The runtime needs are in `README.md` (platform table, `README.md:44-48` region): FUSE-T 1.2.x with FSKit on macOS 26+, libfuse on Linux.
- **How:** `scripts/release/make-notes.sh` builds `RELEASE-NOTES.md` from: a text file for the release (`docs/releases/<tag>.md`, written later; the dry run uses a fixed placeholder body; release mode fails if the file is missing), plus generated sections: store format (grep exactly one match of `pub const FORMAT_NUMBER: u32 = ([0-9]+);` in `crates/slicefs/src/header.rs`; fail if 0 or 2 matches; Phases 48-49 may change the number, so never type it), runtime needs (Linux: `fuse3` / `fusermount3` and `/dev/fuse`, verified by probe 2; macOS: FUSE-T 1.2.x with FSKit, macOS 26+, from the README), the computed minimum glibc, the `sha256sum -c` and `gh attestation verify` lines, the SAFETY-REPORT summary, and the benchmark table. The body must stay below 125,000 characters (a limit reported by users of the API; not in the official docs [community sources only, ASSUMED]); the script fails above 120,000.
- **#195 benchmarks:** a `bench` job on the Linux x86_64 runner runs the shipped glibc binary through existing scripts (`scripts/docker-linux-test/dedup-probe.sh` gives the dedup ratio; `pool-bench.sh` gives throughput and `VmHWM` and needs python3) and prints a table with the runner type (`runner.os`, `runner.arch`, `nproc`, CPU model from `/proc/cpuinfo`). Shared runners are noisy; label it "indicative". Which numbers go in is a content choice for the later notes work; the job and table plumbing belong in 50-05.

## 3. The dry run: no release object, no tag, real path still testable (hard owner rule)

### 3.1 What a dry run does and does not do
| Step | Dry run | Real run |
|------|---------|----------|
| plan, check (read-only API for collisions), tests, safety, audit | yes | yes |
| builds, smoke tests, lipo, SBOM, SAFETY-REPORT, notes, SHA256SUMS | yes | yes |
| `publish.sh --check-only`: builds `payload.json`, validates it and the file set, runs read-only `gh api` GETs | yes | yes (as a preflight) |
| upload to the workflow run as artifact `dist` (and `payload.json`) | yes | yes |
| attest | yes on dispatch (O3), no on PR | yes |
| `gh api POST releases` (draft), `gh release upload`, annotated tag push, `gh release edit --draft=false` | **never: the jobs are skipped; the token has no write permission** | yes |

**This is a conflict with the roadmap wording (F2).** `.planning/ROADMAP.md:244` ("a dry run or a draft shows each result") and `:364` ("A dry run stops at the draft") and the Phase 50 goal ("uploads a full set of release files as a draft, with no tag needed") say a draft is made. The owner rule says no draft. This design follows the rule. The roadmap, REQUIREMENTS REL-05 and the Phase 50 success criterion 4 need the words "stops **before** the draft; makes no release object" (O1). Phase 51 success criterion 4 ("goes through the draft step") stays true for the real release.

### 3.2 Fail-closed guards (three layers)
1. **Positive allow in one place.** `plan.sh` sets `release=true` only for `github.event_name == workflow_dispatch` and `inputs.mode == release` and `github.ref == refs/heads/main`. Any other value, including empty, means no write job runs. `mode=release` on another ref stops the run with an error (`check`), it does not fall back to a dry run silently.
2. **Least-privilege tokens.** Top level `permissions: contents: read` stays (`release.yml:16-17`). Exactly three jobs (`draft`, `tag`, `publish`) declare `contents: write`, each with `if: needs.plan.outputs.release == 'true'`. `attest` has `id-token` and `attestations` only. A skipped job never starts, so its token is never issued.
3. **GitHub Environment (owner step, recommended):** `environment: release` on the three write jobs, with the owner as required reviewer. A real run then waits for a click before the first write, even if the logic above had a bug. Never reached in a dry run. Also check the repository setting "Immutable releases" (assets cannot be added after publish; our order is correct for it).

### 3.3 Triggers (how to run it without a release and without `ci/**`)
- `workflow_dispatch` with `mode` (`choice: [dry-run, release]`, **default `dry-run`**) and `version` (optional; empty is allowed only for dry runs). A dispatch from a feature branch needs the workflow file to exist on the default branch: `release.yml` exists on `main` (`origin/main` has the same file), so the dispatch list works [CITED: GitHub docs "your workflow must be in the default branch"]. That the run then uses the **branch's** copy of the file is the usual behaviour but I did not find it stated in the docs: make it the first proof task of 50-01 [ASSUMED].
- `pull_request` into `develop`/`main` with `paths:` filter (`.github/workflows/release*.yml`, `scripts/release/**`, `.cargo/audit.toml`, `crates/slicefs-cli/examples/gen_assets.rs`), the pattern of `.github/workflows/fuse-t-smoke.yml:12-20`. This gives a PR check for the build parts without needing the file on `main`. On this trigger `full=false`: `tests`, `safety` and `attest` are skipped (the same code runs on every PR in `ci.yml` anyway, and Miri alone is long); `audit`, builds, smoke, `assemble` and `publish.sh --check-only` run.
- Concurrency: `group: release-${{ github.event_name }}-${{ github.ref }}`; `cancel-in-progress: ${{ github.event_name == 'pull_request' }}`. Keep one `release` queue for real runs (`release.yml:20-22` semantics): a PR dry run must not wait behind a real release.

### 3.4 The real path stays testable (tested in every PR, no release created)
`scripts/release/publish.sh` is the only code that calls a write API. It takes `GH` (default `gh`) and `GIT` from the environment. Steps in order: (1) `payload.json` (`jq -n --arg tag --arg sha --arg name --rawfile body RELEASE-NOTES.md '{tag_name, target_commitish, name, body, draft: true, prerelease: ($tag|test("-")), generate_release_notes: false}'`); (2) validate: required keys and types (`jq -e`), tag regex, 40-hex SHA equals `github.sha`, file set equals `manifest.sh`, no duplicates, each file below 2 GiB, `sha256sum -c SHA256SUMS`, notes below 120,000 characters and with the required headings (store format, runtime needs, checksums); (3) preconditions by read-only GET: no release, no draft, no tag with the name; (4) `--check-only` stops here and prints the commands it would run; (5) create the draft with `gh api -X POST repos/$REPO/releases --input payload.json`; (6) `gh release upload "$TAG" <file>` one file at a time; (7) read back the asset list (`gh api repos/$REPO/releases/$ID/assets`) and require names (and sizes) equal the manifest; (8) `tag` step: `git tag -a "$TAG" "$SHA" -m "Release $TAG"` then push (the logic of `release.yml:68-71`, moved here); (9) `gh release edit "$TAG" --draft=false --verify-tag`.

`scripts/release/publish.sh --self-test` (run by `selftest.sh` in `ci.yml` on every PR) puts a **stub `gh`** and a **local bare git repo** on the path and asserts:
- order: payload, create draft, N uploads, read-back, tag, publish; the publish call is the last call;
- failure injection: the Nth upload fails (N = 1, middle, last), the read-back differs, the tag push fails: in each case there is **no** publish call, the exit status is not 0, and the stub log shows the draft was the last write (#185 done-when: "a failed upload leaves only a draft");
- the tag is annotated (`git cat-file -t` prints `tag`), and the publish call has `--verify-tag`;
- a pre-existing tag, release or draft stops the run before the first write;
- the dry run mode never calls the stub for a write (the stub fails the test if `POST`, `upload` or `edit` appears).
A structure check (`scripts/release/check-workflow.py` with `python3 -I`, PyYAML [ASSUMED available; first task checks `import yaml`, fallback `yq`]) asserts on `release.yml`: only the jobs `draft`, `tag`, `publish` have `contents: write`; each has `if: needs.plan.outputs.release == 'true'` and `needs` that contain every build, smoke, assemble and attest job; `mode` defaults to `dry-run`.

### 3.5 What cannot be tested without a release (state it)
The real GitHub API behaviour (the draft lookup by pending tag, `--verify-tag`, the asset read-back fields, "Immutable releases") is proved only by the first real run in Phase 51. Reduce that risk: the stub tests the order and the failure handling; the preconditions run against the real API read-only in every dry run; the gh behaviour for drafts is [CITED] from the `gh` source. Optional, **owner approval needed** (O6): a private throwaway repository where the same workflow runs in `release` mode. The rule is about this repository, but a rehearsal repo is a decision for the owner, not for this research.

### 3.6 Recovery runbook (F4; write it in the plan, not in the notes)
After a failed real run: if a draft exists, delete it (`gh release delete TAG --cleanup-tag` removes the draft; if the tag was pushed and no release was published, delete the tag too), then re-run. `check` refuses to start while a tag, a release or a draft with that name exists, and says which one. The text of this runbook is a docs page: run it through the `af:plain` skill (project rule for every docs page).

## 4. Runner cost and time

Standard GitHub-hosted runners are free and unlimited on public repositories; this repository is public (`gh repo view`: `PUBLIC`) [CITED: GitHub docs]. The cost is wall time, not money.

| Job | Runner label | Specs [CITED] | Time (what is known) |
|-----|--------------|---------------|----------------------|
| tests (`ci.yml`) | `ubuntu-latest`, `macos-latest` | | longest green 9.9 min Linux, 5.5 min macOS (comments `ci.yml:19-20`, `:90-91`) |
| safety (`safety.yml`) | `ubuntu-latest`, `macos-latest` | | Miri limit 40 min, longest green 17.6 min (`safety.yml:58-59`); the other jobs 10-30 min limits. Runs in parallel with the builds; it is the critical path of a real run |
| audit, sbom, assets, assemble, attest | `ubuntu-latest` | | minutes; `cargo install` of the two tools is the cost; cache `~/.cargo/bin` |
| musl x86_64, glibc x86_64 | `ubuntu-latest`, `ubuntu-22.04` | | local release build 33-43 s on 32 cores (probe 1, 3); expect 3-6 min on a 4-core runner [ASSUMED] |
| musl aarch64, glibc aarch64 | `ubuntu-24.04-arm`, `ubuntu-22.04-arm` | 4 CPU, 16 GB | same order [ASSUMED]; free on public repos |
| macOS arm64 build and lipo and arm test | `macos-latest` | 3 CPU (M1), 7 GB | local x86_64 Mac build 56 s (probe 4); runner 5-10 min [ASSUMED] |
| macOS x86_64 build and test | `macos-15-intel` (also `macos-26-intel`) | 4 CPU, 14 GB | similar [ASSUMED]; Intel runners are the ones to expect GitHub to retire first [ASSUMED] |
| macOS mount smoke | `macos-26` | | `fuse-t-smoke.yml` takes about 15 min with 1 GiB (`:7-9`); a small `SIZE` should take a few minutes [ASSUMED] |
| Docker mount smoke x4 | the Linux runners above | | probe 2: about 45 s wait + 60 s run per binary; the image builds took about a minute |

Wall time of a full real run is dominated by `safety` (about 20 min) plus `tests`, with the builds in parallel: expect roughly 30-45 min [ASSUMED]. A PR run (no tests/safety) should be 15-25 min.

**Caching.** `Swatinem/rust-cache@v2` (as `ci.yml:97`), one `shared-key` per target. Caches are scoped to the branch and the default branch: a release run on `main` can restore only `main` caches, so the first release run is cold, and dry runs on feature branches do not warm it (the same rule is written in `safety.yml:19-21`). A cold build of five targets in parallel is acceptable; do not add cache machinery for it. Cache `~/.cargo/bin` for `cargo-audit` and `cargo-cyclonedx` keyed on their versions. Do not reuse the Docker `ci-cache` keys of `ci.yml`: those hold debug Docker builds.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Shell completions | a hand-written completion file | `clap_complete::generate_to` from `Cli::command()` | Drifts from the CLI; Phase 49 adds options |
| Man page | a hand-written `slicefs.1` | `clap_mangen::generate_to` | Same; one page per subcommand |
| Advisory scan | a grep of `Cargo.lock` | `cargo audit` | RustSec database, yanked and unsound checks |
| SBOM | a script listing `Cargo.lock` | `cargo cyclonedx` | Valid CycloneDX with purls |
| Provenance | self-signed files | `actions/attest-build-provenance` | Sigstore, verifiable with `gh attestation verify` |
| Release API calls | a third-party release action | `gh` + one tested script | One tested path; no extra token holder |
| Toolchain pin | a second pin in `release.yml` | `scripts/safety/toolchains.sh` reads `safety.yml:38` | One place for the Rust version (the file says so) |
| macOS universal join | a custom Mach-O merge | `lipo -create` | Standard |
| Linux mount smoke | a new test | `scripts/docker-linux-test/mt-linux.sh` with `EXPECT_ALLOCATOR` | Already covers read, write, xattr, readdir, unmount; proven on both libcs in probe 2 |
| macOS mount smoke | a new test | `scripts/macos-mount-test/enable-fskit.sh` + `large-copy.sh` with a small `SIZE` | Exists; used by `fuse-t-smoke.yml` |

**Key insight:** the risky parts are not the builds (they worked first time) but the order of writes (draft, upload, tag, publish), the fail-closed mode decision, and the time-dependent audit gate. Put effort there.

## Runtime State Inventory

Not a rename, refactor or migration phase: omitted. The one persistent external state is the GitHub tag and release namespace; section 3.6 covers the burned-version case.

## Common Pitfalls

### Pitfall 1: the audit gate is red on day one (F1)
**What goes wrong:** the first dry run fails at `audit`. **Why:** 7 advisories on the current lock. **Avoid:** plan 50-01 bumps the lock (verified set above) and runs the full `ci.yml`. **Warning sign:** `error: N vulnerabilities found!`. Also: a clean result today does not hold on release day.

### Pitfall 2: `!inputs.dry_run` guards
**What goes wrong:** on `pull_request` the input is null and `!null` is true: the write job would run. **Avoid:** compare to the string `'true'` of a computed output, with a positive allow.

### Pitfall 3: tag kind and tag time (F3, F4)
A draft publish makes a lightweight tag. Create the annotated tag after the uploads, then `--verify-tag`. A stale draft or tag from a failed run blocks the next run by design; document the cleanup.

### Pitfall 4: allocator assertion fails on musl (F5)
`mt-linux.sh:54` asserts the glibc allocator line. Use `EXPECT_ALLOCATOR=none` for musl; do not delete the check for glibc.

### Pitfall 5: `--version` on macOS needs FUSE-T
The binary loads `@rpath/libfuse-t.dylib` at start (probe 4). A runner without FUSE-T cannot even print the version. Install the cask in every macOS test job (as `ci.yml:99-102`). The release notes must say FUSE-T is needed.

### Pitfall 6: the minimum glibc is not a constant
Probe 3 printed `GLIBC_2.34` on Debian 12/x86_64. Compute per binary, take the max of both, assert against `scripts/release/glibc-max.txt`. Pin `ubuntu-22.04`, not `ubuntu-latest`.

### Pitfall 7: `ci/**` branch names
They start `crash.yml` and `macos-mounts.yml` (F8). Use PR path filters and `workflow_dispatch`.

### Pitfall 8: the merge to `main` starts hours of tests
A push to `main` starts `crash.yml` and `macos-mounts.yml` (`crash.yml:45`, `macos-mounts.yml:22`). Not a Phase 50 issue, but Phase 51's release steps should expect it.

### Pitfall 9: logs carry runner paths
Scrub `/home/runner` and the workspace path from the safety logs and fail if any `/home/` or `/Users/` remains (#186 "No user or home paths").

### Pitfall 10: artifacts and names
`upload-artifact@v4` needs unique names per matrix leg (`bin-<target>`); `download-artifact@v4` with `pattern` and `merge-multiple` collects them [ASSUMED option names; check in 50-01]. Make the archive inside the build job.

### Pitfall 11: `--locked` and the version bump
All release builds use `--locked`. A version bump without `cargo update -w` makes every build fail. The Phase 51 bump PR must include the lock.

### Pitfall 12: dry-run attestations are public
They go to the public Sigstore log (O3).

### Pitfall 13: a release body above the API limit
About 125,000 characters [community-reported]. The script fails at 120,000.

## Code Examples

### A. Linux musl leg
```yaml
# Source: design; commands verified by probe 1 (build) and probe 2 (mount) this session
- uses: actions/checkout@v4
- run: sudo apt-get install -y musl-tools
- name: Build (static musl)
  run: scripts/release/build.sh "${{ matrix.target }}"
  # build.sh: source scripts/safety/toolchains.sh; rustup target add --toolchain "$RUST_STABLE" "$1";
  #           cargo +"$RUST_STABLE" build --release --locked -p slicefs-cli --bin slicefs --target "$1"
- run: file "target/${{ matrix.target }}/release/slicefs" | grep -Eq 'static-pie linked|statically linked'
```
`matrix`: `{target: x86_64-unknown-linux-musl, runner: ubuntu-latest}`, `{aarch64-unknown-linux-musl, ubuntu-24.04-arm}`, `{x86_64-unknown-linux-gnu, ubuntu-22.04}`, `{aarch64-unknown-linux-gnu, ubuntu-22.04-arm}`.

### B. Smoke in Docker (copied pattern)
```bash
# Source: scripts/docker-linux-test/run.sh:33-37 (container options) and :5-8 (45 s wait, unshare)
docker run --rm --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  -v "$PWD/scripts/docker-linux-test":/dk:ro -v "$BINDIR":/bin-under-test:ro "$IMAGE" \
  unshare -m --propagation private bash -c '
    w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w
    SLICEFS_WORKERS=4 EXPECT_ALLOCATOR="$1" bash /dk/mt-linux.sh /bin-under-test/slicefs' _ "$EXPECT_ALLOCATOR"
```

### C. macOS join and checks
```bash
# Source: design; the checks mirror probe 4
lipo -create -output slicefs "$ARM/slicefs" "$X86/slicefs"
lipo -info slicefs | grep -q 'x86_64 arm64\|arm64 x86_64'
otool -L slicefs | grep -q '@rpath/libfuse-t.dylib'
otool -l slicefs | grep -A2 LC_RPATH | grep -q 'path /usr/local/lib'
```

### D. Minimum glibc
```bash
# Source: probe 3 command
objdump -T "$BIN" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1
```

### E. Attestation
```yaml
# Source: github.com/actions/attest README (subject-checksums), github.com/actions/attest-build-provenance (v4 wrapper)
attest:
  needs: [assemble]
  if: needs.plan.outputs.full == 'true'
  runs-on: ubuntu-latest
  permissions: { id-token: write, attestations: write, contents: read }
  steps:
    - uses: actions/download-artifact@v4
      with: { name: dist, path: dist }
    - uses: actions/attest-build-provenance@v4
      with: { subject-checksums: dist/SHA256SUMS }
```

### F. Gen assets example (shape)
```rust
// Source: docs.rs/clap_mangen and docs.rs/clap_complete (generate_to); the Cli type is crates/slicefs-cli/src/cli.rs:82
use clap::CommandFactory;
fn main() -> std::io::Result<()> {
    let out = std::path::PathBuf::from(std::env::args().nth(1).expect("output dir"));
    let mut cmd = slicefs_cli::cli::Cli::command();
    for shell in [clap_complete::Shell::Bash, clap_complete::Shell::Zsh, clap_complete::Shell::Fish] {
        clap_complete::generate_to(shell, &mut cmd, "slicefs", out.join("completions"))?;
    }
    clap_mangen::generate_to(cmd, &out)?;   // slicefs.1 and one page per subcommand
    Ok(())
}
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| `actions/attest-build-provenance` as a full action | v4 is a thin wrapper on `actions/attest`; maintainers recommend `actions/attest` for new work | v4 | Either works; the issue names the old name. Use `attest-build-provenance@v4` to match the issue; switching later is a one-line change. [CITED] |
| Third-party release actions | `gh release create --draft`, `gh release upload`, `gh release edit` | years | `gh` finds drafts by pending tag name. [CITED] |
| Cross-compiling arm Linux from x86_64 | Native `ubuntu-*-arm` runners, free for public repos | 2025 | No cross C toolchain. [CITED] |
| Intel macOS runners everywhere | `macos-15-intel` and `macos-26-intel` as the Intel labels; arm is `macos-latest` | 2025-26 | Intel is the leg to expect to disappear. [CITED for labels; retirement date ASSUMED] |

**Deprecated/outdated:** the lib-style `FORMAT` file and registry (old store); not relevant to this phase except in #398 (LATER).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | `workflow_dispatch` from a feature branch runs the branch's copy of `release.yml` when the file exists on `main` | 3.3 | Dry runs would test `main`'s old file; fall back to the `pull_request` path-filter trigger |
| A2 | aarch64 musl and glibc builds work like the x86_64 probe; Docker `/dev/fuse` mount works on `ubuntu-24.04-arm` and `ubuntu-22.04-arm` | 2.2, 2.3 | Smoke for aarch64 needs QEMU or a different image |
| A3 | `macos-15-intel` installs the FUSE-T cask and builds `x86_64-apple-darwin` | 2.1 | Use the cross build (`PKG_CONFIG_ALLOW_CROSS=1`) and Rosetta test |
| A4 | `clap_complete` 4.6.x and `clap_mangen` 0.3.4 work with the locked `clap` 4.6.0 | Standard Stack | One more `Cargo.lock` change; pick the matching versions |
| A5 | `actions/download-artifact@v4` `pattern` + `merge-multiple` options exist as named | Pitfall 10 | Small workflow edit |
| A6 | `gh attestation verify` flags `--source-digest` and `--signer-workflow` exist | 2.11 | Notes text changes only |
| A7 | PyYAML is on the `ubuntu-latest` image | 3.4 | Use `yq` or a grep check |
| A8 | The release body limit is about 125,000 characters | 2.13 | The script limit is conservative; harmless |
| A9 | Runner build and job times (section 4) | 4 | Time limits set too short; start with 30-60 min and tune from the first run (the repo's rule: twice the longest green, `safety.yml:10-13`) |
| A10 | `cargo update -p zstd-sys --precise` to a version that keeps zstd 1.5.7 may exist | 2.7 | Take the 1.6.0 bump and run the full CI |
| A11 | Intel macOS runners stay available until the release | 2.1 | See A3 |
| A12 | A push of a tag with `GITHUB_TOKEN` starts no other workflow | 1 | `safety.yml:23-24` would run again on the tag; harmless but long |
| A13 | `lipo`, `otool`, `gh` are on the macOS and Linux runner images | Standard Stack | Install step |

## Open Questions (owner or planner decisions)

1. **O1 - Roadmap wording (owner-facing conflict).** `.planning/ROADMAP.md:244`, `:364`, the Phase 50 goal and REL-05 say a dry run reaches the draft. The hard rule says no draft. Recommendation: change the wording to "stops before the draft; the payload is built and validated; no release object exists". Needs the owner (or the planner with the owner's OK).
2. **O2 - Feature set of the shipped binaries.** Default features have no S3, no async runtime, no TLS (`crates/slicefs-cli/Cargo.toml:27-29`, `scripts/storage-s3/check-daemon.sh` at `.github/workflows/ci.yml:109`). v2.6 adds the remote object-store layout (#281, Phases 48-49), which needs the `s3` feature. If the owner wants remote stores usable from the release, the builds need `--features s3` (it pulls `ring` and `rustls`; the `ring` C/asm build on musl and aarch64 is untested here). One `FEATURES` variable in `build.sh` keeps the choice a one-line change. Recommendation: ask the owner before Phase 51; build the default set until then.
3. **O3 - Attestation in dry runs.** Public, permanent Sigstore entries from non-release builds. Recommendation: allow on `workflow_dispatch` dry runs, skip on PRs. Confirm.
4. **O4 - Audit strictness.** `--deny warnings` (fails on unsound and yanked too) or vulnerabilities only. After the lock bump 3 unsound warnings remain (anyhow, rand, rustix) that a lock bump did not clear in my test. Recommendation: `--deny warnings` with reasoned ignores for what cannot be fixed, because "known advisory" in #187 includes those; owner may prefer vulnerabilities only.
5. **O5 - Environment gate and "Immutable releases".** Owner repository settings; recommended, not required.
6. **O6 - Rehearsal repository.** Optional private repo to run the real path once. Owner decision; not assumed.
7. **O7 - Minimum glibc.** `ubuntu-22.04` runners (about 2.34-2.35 by the probe's symbol) or a bullseye container (2.31). Recommendation: 22.04; the musl archive covers older systems.
8. **O8 - macOS mount smoke as a required gate.** It is more than #183 asks. Recommendation: required (macOS is the main platform), with a rerun note for flakes. First run decides.
9. **O9 - Version number and bump.** Owner supplies it before Phase 51; the workspace-wide bump and lock update is Phase 51 prep.

## Environment Availability

Local machine used for probes (this session), and CI runners.

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Docker (OrbStack) | Linux probes, smoke design | yes (local) | 29.8.2; containers are x86_64 (the host is an Intel Mac) | none needed |
| Rust 1.100.0, `rustup` | builds | yes (local `rustup` 1.29.3; toolchain `1.100.0-x86_64-apple-darwin`) | 1.100.0 | - |
| FUSE-T | macOS link and run | yes (local) | 1.2.9; dylib universal (`x86_64 arm64`) | - |
| `gh` | issues, API | yes (local, authenticated) | - | - |
| aarch64 hardware | aarch64 probes | no | - | CI `ubuntu-24.04-arm`; probes for aarch64 are not done |
| `cargo-audit`, `cargo-cyclonedx` | gates | installed in a throw-away container only | 0.23.0, 0.5.10 | `cargo install --locked` in CI |
| GitHub-hosted runners: `ubuntu-latest`, `ubuntu-22.04`, `ubuntu-22.04-arm`, `ubuntu-24.04-arm`, `macos-latest`, `macos-15-intel`, `macos-26` | CI | listed in GitHub docs [CITED]; `macos-26` and `macos-latest` are already used in this repo | - | - |

**Missing dependencies with no fallback:** none. **With fallback:** aarch64 probes (CI first-run proof); Intel macOS runner (cross build).

Cleanup note: the probe containers and images were removed; the scratch copies of the repo and build output sit in the session scratchpad only. Nothing in the repository was changed.

## Validation Architecture

`.planning/config.json` has `workflow.nyquist_validation: true`.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | bash self-tests in `scripts/release/` (precedent `scripts/storage-inventory.sh --self-test`, `scripts/fault-ledger.sh --strict`), `python3 -I` for the structure check (precedent `scripts/docs-check.py`), `cargo test` for the example |
| Config file | none; `scripts/release/selftest.sh` is the entry |
| Quick run command | `bash scripts/release/selftest.sh` (target under 30 s, no network except the audit self-test) |
| Full suite command | the PR checks of the plan (`gh pr checks N` exit 0) plus one `workflow_dispatch` dry run of `release.yml` on the branch |

### Phase Requirements to Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| REL-01 | universal binary has both arches, rpath `/usr/local/lib`, runs on both runners | CI job | `lipo -info`, `otool -l` checks in `release-macos.yml`; `--version` on arm64 and Intel runners | Wave 0 (new) |
| REL-01 | musl is static; glibc minimum computed and under cap | CI job | `file` check; `scripts/release/min-glibc.sh` | Wave 0 |
| REL-02 | archive has binary, README, licences, `completions/`, `slicefs.1` | script | `scripts/release/check-archive.sh` | Wave 0 |
| REL-02 | man page lists every subcommand; completions non-empty | cargo test | `cargo test -p slicefs-cli --example gen_assets` | Wave 0 |
| REL-02 | `sha256sum -c SHA256SUMS` passes on the downloaded files | CI step | in `assemble` | Wave 0 |
| REL-03 | tag, `Cargo.toml`, `--version` mismatch stops the run | self-test | `scripts/release/check-version.sh --self-test` | Wave 0 |
| REL-03 | audit fails on a planted vulnerable lock; ignore without reason fails | self-test | `scripts/release/audit-check.sh --self-test` (uses `cargo audit -f scripts/release/testdata/vulnerable.lock`) | Wave 0 |
| REL-03 | a broken binary stops the release | CI jobs | Docker smoke and macOS smoke are `needs` of `assemble` | Wave 0 |
| REL-04 | SAFETY-REPORT parse; no home paths | self-test | `scripts/release/safety-report.sh --self-test` | Wave 0 |
| REL-04 | SBOM valid, has `fuser`, set equals `cargo tree` | script | `scripts/release/check-sbom.sh` | Wave 0 |
| REL-04 | attestation verifies | manual in dry run | `gh attestation verify dist/<archive> -R o2alexanderfedin/slicefs` (dispatch dry run only) | Wave 0 |
| REL-05 | draft, upload, tag, publish order; failed Nth upload leaves only a draft; annotated tag; dry run writes nothing | self-test | `scripts/release/publish.sh --self-test` | Wave 0 |
| REL-05 | only 3 jobs can write, guarded by `plan.release` | structure check | `python3 -I scripts/release/check-workflow.py` | Wave 0 |
| REL-05 | notes: store format from `FORMAT_NUMBER`, below size limit | self-test | `scripts/release/make-notes.sh --self-test` | Wave 0 |

### Sampling Rate
- **Per task commit:** `bash scripts/release/selftest.sh`.
- **Per wave merge:** the PR checks, including the `pull_request` path-filtered dry-run build jobs.
- **Phase gate:** one full `workflow_dispatch` dry run on `develop` (after the last plan) with every job green and the `dist` artifact downloaded, `sha256sum -c` run on it, and `gh attestation verify` run on one archive; then the same dry run again after Phase 49 merges (the notes text and the final format number come then).

### Wave 0 Gaps
- [ ] `scripts/release/` (all scripts above, with `--self-test` and `testdata/`) - none exist
- [ ] `crates/slicefs-cli/examples/gen_assets.rs` and the two dev-dependencies
- [ ] `.cargo/audit.toml`
- [ ] job `release-scripts` in `.github/workflows/ci.yml`
- [ ] `EXPECT_ALLOCATOR` in `scripts/docker-linux-test/mt-linux.sh`
- [ ] `tee` and `upload-artifact` in `.github/workflows/safety.yml`; lcov and HTML in `scripts/docker-linux-test/coverage.sh`

## Security Domain

`security_enforcement` is absent in `.planning/config.json`, so it is enabled.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V1 Architecture (build and deploy) | yes | fail-closed mode decision; three write jobs; optional protected Environment |
| V2 Authentication | no | no user auth; the token is `GITHUB_TOKEN`; no secrets are needed in this phase (signing is deferred) |
| V4 Access Control | yes | `permissions:` per job; `contents: write` only on `draft`, `tag`, `publish`; `id-token` only on `attest` |
| V5 Input Validation | yes | workflow inputs reach shell only through `env:`; version checked against a regex (`release.yml:38`); `mode` is a `choice` |
| V6 Cryptography | yes | Sigstore attestation, SHA-256 sums; never hand-roll |
| V10 Malicious Code / V14 Build | yes | `cargo audit`, `--locked`, `cargo install --locked --version` for tools, SBOM, provenance, pinned toolchain |

### Known Threat Patterns for this stack
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Script injection through `inputs.version` | Tampering | pass through `env:` (as `release.yml:35-37`); regex before use; never `${{ }}` inside `run:` |
| Write token in a PR or dry run | Elevation of privilege | write jobs skipped by `plan`; top-level `contents: read`; PRs from forks have a read-only token |
| Tampered release files | Tampering | `SHA256SUMS`, attestation by checksum file, upload only after assemble validation |
| Half release visible to users | Integrity | draft first, asset read-back equals the manifest, tag, then publish |
| Compromised third-party action | Tampering | few third-party actions (`Swatinem/rust-cache`, attest); pin third-party actions by commit SHA in `release.yml` (the repo uses major tags elsewhere; owner preference) |
| Vulnerable dependency shipped | Tampering | `cargo audit` gate; the lock bump of F1 |
| Secret or path leak in logs | Information disclosure | scrub script and a failing grep in `safety-report.sh` |
| Dry-run artifacts mistaken for a release | Spoofing | attestation of a dry run names a branch ref; artifact names carry `dry-run` |

## Sources

### Primary (HIGH confidence; read or run this session)
- `.github/workflows/release.yml`, `safety.yml`, `ci.yml`, `crash.yml`, `macos-mounts.yml`, `fuse-t-smoke.yml` at `ade20ff1`.
- `Cargo.toml`, `crates/slicefs/Cargo.toml`, `crates/slicefs-cli/Cargo.toml`, `crates/slicefs-cli/build.rs`, `crates/slicefs-cli/src/cli.rs:80-82`, `crates/slicefs-cli/src/lib.rs:13`, `crates/slicefs/src/alloc_tune.rs:28-39`, `crates/slicefs/src/mount.rs:1264-1273`, `crates/slicefs/src/header.rs:50-52`, `vendor/fuser/build.rs`, `vendor/fuser/src/mnt/fuse_pure.rs:49-158`, `vendor/fuser/PATCHES.md`, `.cargo/config.toml`, `.pkgconfig/fuse.pc`.
- `scripts/safety/*.sh`, `scripts/docker-linux-test/{run,mt-linux,coverage,pool-bench,bigwrite,dedup-probe}.sh`, `scripts/macos-mount-test/{large-copy,enable-fskit}.sh`.
- GitHub issues #178-#190, #195, #162, #163, #398 (`gh issue view`).
- `.planning/ROADMAP.md` (Phase 50 and 51 sections, `:244`, `:251`, `:355-379`), `.planning/REQUIREMENTS.md` (REL-01..07), `.planning/PROJECT.md`, `.planning/config.json`.
- Probes 1-6 (below).
- crates.io API (versions, dates); `gsd-tools query package-legitimacy check` (OK for all four crates).

### Secondary (MEDIUM confidence; official docs fetched)
- GitHub docs, hosted runners table (labels, CPU, RAM, free for public repos): https://docs.github.com/en/actions/reference/runners/github-hosted-runners
- GitHub docs, manually running a workflow (dispatch needs the file on the default branch; `--ref`): https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow
- `actions/attest-build-provenance` (v4 wrapper): https://github.com/actions/attest-build-provenance ; `actions/attest` README: https://github.com/actions/attest
- `cargo-cyclonedx` README: https://github.com/CycloneDX/cyclonedx-rust-cargo (options `--describe`, `--target`, `--format`)
- RustSec `audit.toml.example`: https://github.com/rustsec/rustsec/blob/main/cargo-audit/audit.toml.example
- docs.rs `clap_mangen` and `clap_complete`: https://docs.rs/clap_mangen/latest/clap_mangen/ , https://docs.rs/clap_complete/latest/clap_complete/
- `cli/cli` draft lookup: https://github.com/cli/cli/blob/trunk/pkg/cmd/release/shared/fetch.go
- `pkg-config` 0.3.32 source (`target_supported`), read from the local cargo registry.

### Tertiary (LOW confidence; community only)
- Release body limit of 125,000 characters: community reports (GitHub issues of third-party tools), not the official docs.

### Probe log (this session; local x86_64 Mac with OrbStack; times are local, not runner times)
1. `rust:1.100.0-bookworm` + `musl-tools`; `cargo build --release --locked -p slicefs-cli --bin slicefs --target x86_64-unknown-linux-musl`: 43 s; static-pie, 7,574,184 bytes, `--version` = `slicefs 0.1.0`.
2. Mount smoke (`mt-linux.sh`, workers 4) of the musl binary in `debian:bookworm-slim` + `fuse3` and in `alpine:3` + `fuse3`, and of the glibc binary in Debian: all steps ok; musl fails only `allocator-line` (glibc check).
3. Same container, `cargo build --release --locked -p slicefs-cli --bin slicefs`: 33 s; dynamic, `ldd` = libgcc_s, libm, libc; max versioned symbol `GLIBC_2.34`.
4. Native macOS x86_64 build on the dev Mac with FUSE-T 1.2.9: 56 s; `@rpath/libfuse-t.dylib`, one `LC_RPATH /usr/local/lib`, runs; `lipo -info` of the FUSE-T dylib: `x86_64 arm64`.
5. `cargo audit` 0.23.0 on `Cargo.lock`: 7 vulnerabilities; after `cargo update -p` of 9 packages in a scratch copy: 0 vulnerabilities, 3 unsound warnings.
6. `cargo cyclonedx` 0.5.10 on `crates/slicefs-cli`: `slicefs_bin.cdx.json`, spec 1.5, 106 components, includes `fuser 0.19.0` (path dependency).
Not run: any aarch64 build or run, any Intel-macOS runner build, the cross build, any GitHub Actions run, the allocator benchmark (needs python3 in the image), any release API write.

## Plan split (3-5 plans, each a PR into `develop`)

Files touched are listed so the planner can see conflicts with engine work in Phases 45-49. "Only `.github/` and `scripts/`" means no file under `crates/`, `vendor/`, `Cargo.toml` or `Cargo.lock`.

| Plan | Wave | Content | REL | Touches `crates/` or `Cargo.lock`? |
|------|------|---------|-----|-----------------------------------|
| **50-01 Gates and dry-run skeleton** | 1 | `Cargo.lock` lock-only bump (F1: the 9 packages) with the full CI; `.cargo/audit.toml`, `audit-check.sh`, `check-version.sh`, `plan.sh`, `manifest.sh`, `selftest.sh`, `check-workflow.py`, job `release-scripts` in `ci.yml`; new `release.yml` skeleton: `plan`, `check` (read-only collision checks), `tests`, `safety`, `audit`, concurrency, the old `tag` job moved to the end behind `release == 'true'`; stub files `release-linux.yml` and `release-macos.yml`; first proof task: dispatch from a branch uses the branch's file (A1), and `import yaml` | REL-03 (version, audit), REL-05 (mode) | **`Cargo.lock` only** (lock bump). No source change. The zstd C library moves 1.5.7 to 1.6.0, so run the full CI and review tests that pin compressed bytes |
| **50-02 Assets and Linux builds** | 2 | `gen_assets.rs` example (+ test) and two dev-dependencies; `assets` job; `release-linux.yml` (4 native legs, package, `min-glibc.sh`, `glibc-max.txt`, static check, `smoke-linux.sh`, image Dockerfiles); `EXPECT_ALLOCATOR` in `mt-linux.sh`; the musl allocator spike with a recorded decision (code change only if the data demands it) | REL-01 (Linux), REL-02 (layout), REL-03 (Linux smoke) | **Yes, small:** `crates/slicefs-cli/Cargo.toml` (dev-dependencies and one `[[example]]`), a new file under `crates/slicefs-cli/examples/`, `Cargo.lock`. `cli.rs` is not touched. Conflicts with Phase 49 are limited to `Cargo.lock` (mechanical). If the spike picks an allocator: `crates/slicefs/src/alloc_tune.rs` and `Cargo.toml` |
| **50-04 Reports and supply chain** | 2 (parallel to 50-02) | `tee` and `upload-artifact` in `safety.yml`; lcov/HTML in `scripts/docker-linux-test/coverage.sh`; `safety-report.sh` + fixtures; `sbom` job and `check-sbom.sh`; `attest` job; proof by a manual `Safety` dispatch on the branch | REL-04 | **No.** Only `.github/` and `scripts/` |
| **50-03 macOS universal** | 3 (needs the `assets` job of 50-02) | `release-macos.yml`: two native thin builds, `lipo`, `otool`/`lipo -info` checks, `--version` on arm64 and Intel, package, FSKit mount smoke on `macos-26` with a small `SIZE`; fallback note for the cross build | REL-01 (macOS), REL-02, REL-03 (macOS) | **No.** Only `.github/` and `scripts/` |
| **50-05 Assemble, draft, publish, notes** | 4 | `assemble` (download, `SHA256SUMS`, manifest check), `publish.sh` with `--check-only` and `--self-test` (stub `gh`, local bare repo), `draft`/`tag`/`publish` jobs, `make-notes.sh` with the generated sections and the placeholder body, `bench` job and table plumbing, recovery runbook (through `af:plain`), the end-to-end dispatch dry run on `develop` with the phase-gate checks | REL-05, REL-02 (checksums), REL-04 (assembly of reports) | **No.** Only `.github/`, `scripts/` and one docs page |

Wave order: 50-01, then 50-02 and 50-04 in parallel (separate files; both add `needs`/`uses` lines to `release.yml`, so rebase one on the other), then 50-03, then 50-05. Only 50-01 (lock only) and 50-02 (dev-dependencies and an example) touch `Cargo.lock` or `crates/`. 50-03, 50-04 and 50-05 cannot conflict with engine work.

Merge gate for all five: `gh pr checks N` exits 0. The crash-gate rule of the roadmap (lease, GC, journal, commit, shutdown, store-wiring, mount changes) does not apply: no engine code changes. The lock bump is the one engine-adjacent change: use the full CI for it.

**Phase 51 or later (not in these plans):** the owner's version number and the bump of all crate versions with the lock; the `docs/releases/<tag>.md` text; the `xattr` text; Homebrew, packages and Docker (REL-06); the merge of `develop` into `main` and the real run (REL-07).

## Later (named, not researched here)
- **DOCF-01 / #398:** the stale lines of `docs/design/limits.md`, `docs/design/metadata-maps.md`, `docs/design/unsafe-review.md`, `README.md:172`, `scripts/power-loss/README.md`, code comments and test texts, and the `coverage.sh` profile-folder fix for the `a_directory` test; gate `python3 -I scripts/docs-check.py pages`. After Phase 49, because pages change with the final store format. Every docs page goes through `af:plain`.
- **Release-notes text** (`docs/releases/<tag>.md`): after Phase 49; the generated parts are built in 50-05.
- **Version number and crate bump:** owner input, Phase 51.

## Project Constraints (from CLAUDE.md and memory)

No `CLAUDE.md` exists in the repository (checked). Rules from the owner's memory notes that bind this phase:
- No tag and no release before the v2.6 close; `release.yml` is the only way to tag, from `main`.
- Merge only when `gh pr checks N` exits 0.
- Every background wait loop has a timeout.
- Docs pages are written through the `af:plain` skill.
- A once-seen flake gets a fix or an issue the same day (the macOS mount smoke will be the likely candidate).
- Parallel or background agents use their own git worktree.
- Commit trailer rule of the owner applies to every commit, also by subagents.
- No licence talk in public issue text (shipping `LICENSE-MIT` and `LICENSE-APACHE` in the archives is a file, not issue text).

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH for tools and versions (registry, docs, probes); MEDIUM for action option names.
- Architecture (job graph, fail-closed design): HIGH for logic; MEDIUM for GitHub behaviour not run (draft lookup, `--verify-tag`, dispatch from a branch).
- Pitfalls: HIGH for F1, F3-F8 (read or probed); MEDIUM for runner behaviour.
- aarch64 and Intel macOS legs: LOW until the first CI run.

**Research date:** 2026-12-09
**Valid until:** 2026-12-23 for the audit result and the advisory data (they change daily); 30 days for the rest, unless Phases 45-49 change `crates/slicefs-cli/src/cli.rs`, `header.rs` or `Cargo.lock` in a way that touches the probes.
