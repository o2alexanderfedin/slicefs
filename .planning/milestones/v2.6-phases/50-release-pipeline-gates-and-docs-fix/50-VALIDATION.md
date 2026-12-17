---
phase: "50"
slug: "release-pipeline-gates-and-docs-fix"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-09"
---

# Phase 50 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.
> Scope: the pipeline part (REL-01..REL-05, plans 50-01..50-05). DOCF-01 (#398), the release-notes text and the workspace version bump come after Phase 49 (CONTEXT Deferred) and get their own validation rows then.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | bash self-tests of `scripts/release/*.sh` (`--self-test`, header `# self-test: ...`), the stdlib-only `scripts/release/check-workflow.py`, `cargo test` for the example `gen_assets`, GitHub Actions runs of `release.yml` (PR runs by path filter; dispatch dry runs through `scripts/release/dry-run.sh`) |
| **Config file** | none; `scripts/release/selftest.sh` is the entry (it finds every script by its header line) |
| **Quick run command** | `bash scripts/release/selftest.sh` (on the Mac: bash 3.2 and BSD tools; in the Linux image: `docker run --rm -v "$PWD":/src:ro slicefs-fusetest bash scripts/release/selftest.sh`) |
| **Full suite command** | the PR checks of the plan (`gh pr checks N` exits 0, including the PR run of `release.yml`) plus, where the plan says so, `timeout 9000 bash scripts/release/dry-run.sh <branch> --expect success` |
| **Estimated runtime** | quick: under 60 s; a PR run of `release.yml`: about 15-25 min; a dispatch dry run: about 30-45 min (RESEARCH section 4, assumed) |

---

## Sampling Rate

- **After every task commit:** `bash scripts/release/selftest.sh` (the `<automated>` lines of the task), and `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml` after a workflow change
- **After every plan wave:** the PR run of `release.yml` of each plan of the wave is green; for 50-01 and 50-04 also their dispatch dry run (`DRYRUN ok`)
- **Before `/gsd-verify-work`:** `gh pr checks N` exits 0 for every plan PR; the dispatch dry run of 50-05 on its PR branch ended with `DRYRUN ok` and identical before and after files of `gh release list` and `git ls-remote --tags origin`; then one more `dry-run.sh develop --expect success` after 50-05 merged (phase gate)
- **No-write rule (every dispatch of this phase):** `dry-run.sh` takes the snapshots before, waits for `completed`, takes them after, and requires them equal and the jobs `draft`, `tag`, `publish` skipped (CONTEXT [Release rule])
- **Max feedback latency:** 60 seconds for the quick command; a PR run is the wave-level sample

---

## Per-Task Verification Map

| Requirement | Behavior | Test Type | Automated Command | File Exists | Status |
|-------------|----------|-----------|-------------------|-------------|--------|
| REL-05 | `plan` gives release=true only for dispatch + `release` + `main`; `release` elsewhere stops | self-test | `bash scripts/release/plan.sh --self-test` | ❌ W0 (50-01) | ⬜ pending |
| REL-05 | a dispatch on a branch runs the branch copy of `release.yml` (RESEARCH A1) and writes nothing | dispatch | `bash scripts/release/dry-run.sh feature/50-01-gates --version v0.1.1 --expect failure --failed-job check` | ❌ W0 (50-01) | ⬜ pending |
| REL-03 | tag, workspace version and `slicefs --version` must match; tag and published release not taken (checked in release mode only) | self-test + dispatch | `bash scripts/release/check-version.sh --self-test`; the wrong-version dispatch above fails in `check` | ❌ W0 (50-01) | ⬜ pending |
| REL-03 | `cargo audit` gate: 0 vulnerabilities on the lock; fails on a planted lock; an ignore needs a reason | self-test + CI job | `bash scripts/release/audit-check.sh --self-test`; job `audit` runs `--planted` then `--gate` | ❌ W0 (50-01) | ⬜ pending |
| REL-05 | only `draft`, `tag`, `publish` can write, with the exact `if:` and full `needs`; no `${{` in `run:` | structure check | `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml` | ❌ W0 (50-01) | ⬜ pending |
| REL-05 | the release scripts are tested on every PR | CI job | `ci.yml` job `release-scripts` runs `selftest.sh` | ❌ W0 (50-01) | ⬜ pending |
| REL-05 | a full dry run on the 50-01 branch is green and writes nothing | dispatch | `bash scripts/release/dry-run.sh feature/50-01-gates --expect success` | ❌ W0 (50-01) | ⬜ pending |
| REL-02 | `slicefs.1` names every subcommand; 3 completion files not empty | cargo test | `cargo test -p slicefs-cli --example gen_assets` | ❌ W0 (50-02) | ⬜ pending |
| REL-02 | archive layout: binary, README, notice files, `slicefs.1`, `completions/`, `man/`; nothing else | self-test | `bash scripts/release/package.sh --self-test`; `bash scripts/release/check-archive.sh --self-test` | ❌ W0 (50-02) | ⬜ pending |
| REL-01 | musl binaries static; glibc minimum computed and capped | self-test + CI | `bash scripts/release/min-glibc.sh --self-test`; `file` check and `min-glibc.sh` in each leg of `release-linux.yml` | ❌ W0 (50-02) | ⬜ pending |
| REL-03 | the shipped Linux binary: version, `--help`, S3 code, Docker mount smoke (musl: Debian and Alpine, `EXPECT_ALLOCATOR=none`; glibc: Debian) | self-test + CI | `bash scripts/release/check-binary.sh --self-test`; `smoke-linux.sh` in the 4 legs of the PR run | ❌ W0 (50-02) | ⬜ pending |
| REL-01 | musl allocator decision with measured numbers | spike | `POOL_BENCH_QUICK=1 pool-bench.sh` and `bigwrite.sh` on both binaries, table in 50-02 SUMMARY | n/a (50-02) | ⬜ pending |
| REL-01 | universal binary has arm64 and x86_64, `@rpath/libfuse-t.dylib`, one `LC_RPATH /usr/local/lib` | self-test (macOS) + CI | `bash scripts/release/macos-check.sh --self-test` on the Mac; `macos-check.sh universal` in `release-macos.yml` | ❌ W0 (50-03) | ⬜ pending |
| REL-03 | the shipped universal binary runs `--version` and `--help` and has the S3 code on arm64 and x86_64 runners | CI | job `test` (2 rows) of `release-macos.yml` in the PR run | ❌ W0 (50-03) | ⬜ pending |
| REL-04 | each safety job keeps its log; `SAFETY-REPORT.md` and the tarball from real logs; no home path | self-test + dispatch | `bash scripts/release/safety-report.sh --self-test`; Safety dispatch on the 50-04 branch, report made from its 8 artifacts | ❌ W0 (50-04) | ⬜ pending |
| REL-04 | CycloneDX SBOM of the shipped binary (feature s3) lists `fuser` and equals `cargo tree` | self-test + CI | `bash scripts/release/sbom.sh --self-test`; job `sbom` runs `sbom.sh make` and `check` | ❌ W0 (50-04) | ⬜ pending |
| REL-04 | coverage HTML and lcov in the safety tarball; both reports made in a full run | dispatch | `bash scripts/release/dry-run.sh feature/50-04-reports --expect success`, then the `report-safety` and `report-sbom` artifacts | ❌ W0 (50-04) | ⬜ pending |
| REL-02 | one dist set; `SHA256SUMS` over every other file; list equals the manifest | self-test + CI | `bash scripts/release/assemble.sh --self-test`; `shasum -a 256 -c SHA256SUMS` on the downloaded `dist` | ❌ W0 (50-05) | ⬜ pending |
| REL-05 | notes: store format from `FORMAT_NUMBER`, runtime needs, min glibc, safety, bench; below 120,000 characters | self-test | `bash scripts/release/make-notes.sh --self-test` | ❌ W0 (50-05) | ⬜ pending |
| REL-05 | draft, upload all, read back, annotated tag, publish; any failure leaves only a draft; pre-existing objects stop the run; check-only writes nothing; the write stages refuse before any `gh` call outside a `main` release dispatch (self-test only with the stub, `REPO=selftest/selftest`, no token) | self-test (stub gh, bare repo) | `bash scripts/release/publish.sh --self-test` | ❌ W0 (50-05) | ⬜ pending |
| REL-05 | benchmark table with the runner type (#195) | self-test + dispatch | `bash scripts/release/bench.sh --self-test`; the table in `RELEASE-NOTES.md` of the 50-05 dispatch | ❌ W0 (50-05) | ⬜ pending |
| REL-04 | provenance attestations verify for each archive | dispatch | `gh attestation verify <archive> -R o2alexanderfedin/slicefs` for the 5 archives of the 50-05 dispatch | ❌ W0 (50-05) | ⬜ pending |
| REL-05 | the 50-05 dispatch dry run on the PR branch: green, write jobs skipped, releases and tags unchanged | dispatch + diff | `bash scripts/release/dry-run.sh feature/50-05-publish --expect success`; `diff` of the before and after `gh release list` and `git ls-remote --tags origin` files | ❌ W0 (50-05) | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `scripts/release/` with `common.sh`, `plan.sh`, `check-version.sh`, `manifest.sh`, `audit-check.sh`, `check-workflow.py`, `dry-run.sh`, `selftest.sh` and their `testdata/` (50-01), each red first
- [ ] the `ci.yml` job `release-scripts` (50-01)
- [ ] `crates/slicefs-cli/examples/gen_assets.rs` with its test, red first ("does not compile") (50-02)
- [ ] `package.sh`, `check-archive.sh`, `check-binary.sh`, `min-glibc.sh` self-tests (50-02); `EXPECT_ALLOCATOR` in `mt-linux.sh` with the musl red line recorded (50-02)
- [ ] `macos-check.sh` self-test on the Mac (50-03)
- [ ] `safety-report.sh` and `sbom.sh` self-tests (50-04)
- [ ] `assemble.sh`, `make-notes.sh`, `publish.sh`, `bench.sh` self-tests (50-05)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The FSKit mount smoke of the shipped macOS binary | REL-03 | reported, not a gate (CONTEXT [macOS]; job-level `continue-on-error`, proved once with a forced failure in 50-03); FUSE-T on hosted runners is not reliable | read the job summary of `mount-smoke` in the 50-03 PR run and in each dispatch; a failure gets an issue the same day |
| The real GitHub behavior of the write path (draft lookup by tag, `--verify-tag`, asset read-back fields) | REL-05 | the owner rule forbids any release object before Phase 51 | first proved by the real release run in Phase 51 (REL-07); until then the stub self-test and the read-only preconditions stand in |
| Phase gate on `develop` | REL-01..05 | one run after all five PRs merged | `timeout 9000 bash scripts/release/dry-run.sh develop --expect success`; then download `dist`, `shasum -a 256 -c SHA256SUMS`, `gh attestation verify` on one archive |
| #188 scope ("all crates from `Cargo.lock`") | REL-04 | an owner decision: the SBOM lists the crates of the shipped binary | owner answer recorded in the 50-04 SUMMARY or the Phase 51 notes |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60s for the quick command
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
