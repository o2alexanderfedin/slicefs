---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 04
subsystem: release-pipeline
tags: [release, github-actions, safety, sbom, cyclonedx, coverage]
requires: [50-01]
provides:
  - safety.yml keeps the log of each job as artifact safety-<job> (also on failure); coverage also lcov and HTML
  - scripts/release/safety-report.sh (SAFETY-REPORT.md and safety-reports-vX.Y.Z.tar.gz, path scrub)
  - scripts/release/sbom.sh (make and check the CycloneDX SBOM of slicefs with s3)
  - release-reports.yml jobs sbom (every run) and safety-report (full runs); artifacts report-sbom, report-safety
affects: [50-05]
tech-stack:
  added: [cargo-cyclonedx 0.5.10 (CI only, cargo install --locked --version)]
  patterns: [named SBOM difference classes, home-path check at a path start]
key-files:
  created:
    - scripts/release/safety-report.sh
    - scripts/release/sbom.sh
    - scripts/release/testdata/safety/logs/ (8 artifact folders)
    - scripts/release/testdata/sbom/{tree.txt,good.cdx.json,metadata.json}
  modified:
    - .github/workflows/safety.yml
    - .github/workflows/release-reports.yml
    - scripts/docker-linux-test/coverage.sh
decisions:
  - "SBOM check: every crate of cargo tree must be in the SBOM; extra crates pass only as class 'unified' (the cargo metadata graph, which cargo-cyclonedx reads); root class: slicefs-cli is metadata.component named slicefs"
  - "Home-path check: plain /home/|/Users/|/root/ for logs, report, SBOM and all file names; only the text of the coverage HTML uses a path-start match (source text format!(\"{}/root/{}\"))"
  - "SBOM bom-ref ids: the absolute tree path is replaced with <repo> (public file)"
status: complete
commits: 7
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: ea8ea99bf573d20f086cba1a76b6d5fbdd743085
metrics:
  completed: 2026-12-10
actuals:
  tokens: 15900   # chars/4 of git diff 54f2c6f6..HEAD (63718 chars)
  tasks: 3
  commits: 7
---

# Phase 50 Plan 04: safety reports and SBOM Summary

Each Safety job now keeps its log (and coverage its lcov and HTML) as an artifact; `safety-report.sh` turns the 8 `safety-*` artifacts into `SAFETY-REPORT.md` and `safety-reports-vX.Y.Z.tar.gz` with no home path, and `sbom.sh` makes a CycloneDX SBOM of `slicefs` with `s3` that lists the vendored `fuser` and is checked against `cargo tree` and the `cargo metadata` graph.

PR: https://github.com/o2alexanderfedin/slicefs/pull/425 (into `develop`), head `ea8ea99bf573d20f086cba1a76b6d5fbdd743085` (the dry run ran at `49f3fdc7`; the later commit changes only `safety-report.sh` and `sbom.sh`), branch `feature/50-04-reports`, worktree `slicefs-50-04`. Not merged, CI not re-run. No tag, no release, no draft.

## Status of the plan's criteria

| Criterion | Result |
|---|---|
| Every safety.yml job keeps its full log as `safety-<job>`, also on failure | PROVEN: 8 artifacts in runs 48531365166 and 48536309902 (`if: always()`; failure path not exercised) |
| Coverage job keeps HTML and lcov of the tests-only coverage | PROVEN: both in `safety-coverage` and in the tarball |
| Full run makes SAFETY-REPORT.md and safety-reports-vX.Y.Z.tar.gz | PROVEN: `reports / safety-report` success in dry run 48536309902 |
| No home path in the report or tarball; script fails if one is left | PROVEN (self-test cases; real CI tarball: one source-text hit in the HTML only) |
| Missing log or final ok line fails the report | PROVEN by self-test |
| Every run makes the CycloneDX SBOM with s3, lists the vendored fuser | PROVEN: PR run 48535762239 and dry run 48536309902 |
| SBOM has "the same crate set as cargo tree" | **NOT MET AS WRITTEN**: SBOM = cargo tree (277) + 25 optional crates of the cargo metadata graph (class "unified"), root as class "root"; checked strictly |
| Full dry run ends with `DRYRUN ok ... conclusion=success` | **NOT MET**: run 48536309902 ended `failure` on a macOS flake of 45-01 (#429); every job of this plan passed; judged with `--resume --expect failure`: `DRYRUN ok ... releases=unchanged tags=unchanged write-jobs=skipped`. `dryrun.rc` = 1 and `dryrun.log` are kept as they are |

## Commits (measured from the ledger: 7)

| # | Hash | Message |
|---|------|---------|
| 1 | 2f704123 | ci(50-04): keep the log of each safety job as an artifact (#186) |
| 2 | f62b86f9 | ci(50-04): coverage HTML and lcov of the tests-only numbers (#186) |
| 3 | c96cf2e0 | test(50-04): self-test of SAFETY-REPORT.md and the safety tarball |
| 4 | 72692d24 | test(50-04): self-test of the SBOM check |
| 5 | 7eaf4cd9 | feat(50-04): SAFETY-REPORT.md and safety-reports tarball from the gate logs (#186) |
| 6 | 49f3fdc7 | feat(50-04): CycloneDX SBOM of the shipped binary (#188) |
| 7 | ea8ea99b | fix(50-04): strict home-path check outside the coverage HTML; SBOM class reason |

## Red outputs

- `safety-report.sh --self-test` against the stub: `SELFTEST FAILED: safety-report.sh 41 of 56 cases` (first lines: `FAIL: all tools ok (exit 1, want 0)`, `FAIL: the report`, `FAIL: title (no text: # Safety report v1.2.3)`, `FAIL: clippy linux row ...`).
- `sbom.sh --self-test` against the stub: `SELFTEST FAILED: sbom.sh 6 of 15 cases` (`FAIL: the SBOM equals cargo tree (exit 1, want 0)`, `says so (no text: no fuser)`, `names it (no text: libc 0.2.180)`, ...).
- Green: `safety-report.sh` 62 cases, `sbom.sh` 25 cases; `selftest.sh` -> `SELFTEST ok files=10` on the Mac (bash 3.2) and in the `slicefs-fusetest` image.

## Safety run (Task 1)

Run **48531365166** (dispatch, `feature/50-04-reports` at `f62b86f9`): all 8 jobs success. Artifacts (all 8): `safety-clippy-linux`, `safety-clippy-macos`, `safety-coverage` (log + `coverage/lcov.info` + `coverage/html/`), `safety-deadlock`, `safety-kani`, `safety-miri`, `safety-model`, `safety-tsan`.

`safety-report.sh v0.1.0` on these logs: exit 0; `grep -rnE '/home/|/Users/|/root/' SAFETY-REPORT.md | wc -l` = 0. Tarball: 174 entries. Skip list: 138 `cfg_attr(miri, ignore)` rows and 36 `#[ignore]` rows (39 `#[ignore` hits minus 3 doc-comment lines; the script compares the row counts with the non-comment hits and fails on a difference). Also rehearsed in the Linux image with `HOME=/home/runner GITHUB_WORKSPACE=/home/runner/work/slicefs/slicefs`: ok, 0 home paths.

First 40 lines of the report made from the real logs:

````
# Safety report v0.1.0

Commit: `72692d24a0393dec587847ea744c60ebbe284d07`.

This report comes from the logs of the jobs of the Safety workflow
(`.github/workflows/safety.yml`) of the release run. A tool has the result
"pass" only when its log has the last "ok" line of its script. The full logs,
the coverage report (HTML and lcov) and the review of each `unsafe` block are
in `safety-reports-v0.1.0.tar.gz`.

## Results

| Tool | Result | Counts |
|---|---|---|
| clippy (linux) | pass | os=Linux toolchain=1.100.0 |
| clippy (macos) | pass | os=Darwin toolchain=1.100.0 |
| unsafe count | pass | linux files=34 tokens=135; macos files=34 tokens=135 |
| model (loom) | pass | chunk-store passed=1; slicefs passed=10 |
| miri | pass | chunk-store passed=29 ignored=0; metadata passed=18 ignored=1 |
| tsan | pass | targets=10 passed=114 reports=0 |
| deadlock | pass | long_run max_inflight=8; serialize_off_target ok |
| kani | pass | harnesses=9 |
| coverage | pass | floor=95.00 workspace=95.20 |

## Toolchains

| Toolchain | Version |
|---|---|
| stable | 1.100.0 |
| nightly | nightly-2026-02-11 |
| kani | 0.68.0 |
| coverage tools | cargo-llvm-cov 0.9.2 cargo-nextest 0.9.152 (26ebeda79 2026-11-13) rustc 1.100.0 (0ef1bc386 2026-11-09) |

## Summary lines of each job

### clippy-linux

```text
TOOLCHAINS stable=1.100.0 nightly=nightly-2026-02-11 kani=0.68.0
````

(The commit line shows the local HEAD because the run was local; in CI it is `GITHUB_SHA`.) The fixtures in `testdata/safety/logs/` are the summary lines of this run (no path in them).

Home paths in the real logs: `/home/runner/work/slicefs/slicefs/...` (all Linux logs), `/Users/runner/work/slicefs/slicefs/...` (clippy-macos), `/home/runner/.rustup`, `.cargo`, `.kani`, `.cache` (tsan, miri, kani). No `/root/` path in any log (the coverage container mounts the tree at `/src`), so `/root` was not added to the scrub list.

## cargo cyclonedx flags (Task 2, `cargo cyclonedx --help` of 0.5.10)

Features: `-F, --features <FEATURES>`; target: `--target <TARGET>` (`all` for every target); also used `--describe binaries`, `--format json`, `--spec-version 1.5` (default is 1.3). There is no package selector: the tool writes `<bin>_bin.cdx.json` next to the manifest of **every** binary of the workspace (`slicefs-store`, `prolly-bench`, `chunk-bench` too); `sbom.sh make` keeps only `slicefs` and deletes the new files (tree clean, checked in the container).

## SBOM (real)

`sbom.sh make v0.1.0` in the `slicefs-fusetest` image with the tree at `/home/runner/work/slicefs/slicefs`: `SBOM ok file=slicefs-v0.1.0.cdx.json components=302 built=277 unified-extra=25 fuser=0.19.0`; no file left in the tree; 0 home paths. `fuser` entry: `{"name":"fuser","version":"0.19.0","purl":"pkg:cargo/fuser@0.19.0?download_url=file://../../vendor/fuser","bom-ref":"path+file:///<repo>/vendor/fuser#0.19.0"}`. Spec 1.5.

### SBOM difference classes (step 5)

1. **root**: `cargo tree` starts at `slicefs-cli 0.1.0`; the SBOM has it as `metadata.component` named after the binary, `slicefs 0.1.0`, and not in `components`. Check: that name and the version of `slicefs-cli`.
2. **unified**: the SBOM has 25 crates that `cargo tree` (feature resolver 2, the build) does not have: `aho-corasick, anyhow 1.0.102, bumpalo, foldhash, hashbrown 0.15.5, id-arena, js-sys, leb128fmt, prettyplease, time-macros, toml_writer, unicode-xid, valuable, wasm-bindgen(+macro, macro-support, shared), wasm-encoder, wasm-metadata, wasmparser, wit-bindgen-core, wit-bindgen-rust, wit-bindgen-rust-macro, wit-component, wit-parser`. Proven fact: the SBOM component set equals exactly the set reachable from `slicefs-cli` on normal and build edges in the resolve graph of `cargo metadata --features s3` (303 incl. the root vs 302). That graph, like `Cargo.lock`, holds optional crates that the feature resolver does not turn on. Workspace feature unification is NOT the cause: `cargo tree --workspace --all-features --target all -e all -i <crate>` prints nothing for `js-sys`, `valuable`, `anyhow@1.0.102`, `time-macros`. Check: SBOM == metadata graph, and cargo tree is a subset of the SBOM. No class for a missing crate; `fuser` and the home-path checks stay.
3. Not a set class but a fix: the `bom-ref` ids of path crates held the absolute tree path (`/home/runner/work/...` on a runner). `make` replaces it with `<repo>`; `check` fails on any home path.

## PR and PR run

PR #425. PR run of `release.yml` 48535762239: `plan, check, audit, linux / not-built, macos / not-built, reports / sbom` success (sbom 1m43s), safety/tests/safety-report/tag skipped (PR mode). All PR checks are green at the end (the `ci.yml` Linux and macOS jobs passed too; the macOS flake of #429 did not show there); skipped: tests, safety, safety-report, tag (PR mode).

## Full dry run (Task 3): run 48536309902

`dry-run.sh feature/50-04-reports --expect success` (one dispatch, sha `49f3fdc7`). rc file = `1`, last line `DRYRUN FAILED: run 48536309902 ended with 'failure', expected 'success'`.

Cause: `tests / macOS (cargo test, FUSE-T build)` failed in `crates/storage-engine/tests/manual_clock.rs:303` (`a_thread_that_waits_in_slices_sees_its_deadline_before_the_clock_goes_on`, `left: 2s right: 1s`), a test of 45-01 (#416), not code of this plan. Filed **#429** (label bug). Every other job passed, including all 8 safety jobs, `reports / sbom` and `reports / safety-report`.

Judged again with no second dispatch: `dry-run.sh ... --resume 48536309902 --expect failure --failed-job "tests / macOS (cargo test, FUSE-T build)"` -> `DRYRUN ok run=48536309902 sha=49f3fdc7afa66b86051b2a58d9cb16185589437f conclusion=failure releases=unchanged tags=unchanged write-jobs=skipped`.

Snapshots (in `target/release-evidence/50-04/dryrun-out/`, before and after identical by `cmp`): `releases` (`[]`), `api-releases` (empty), `tags` (the same 12 lines of `git ls-remote --tags origin`). My own snapshots taken before the dispatch (`releases.before.txt` = `[]`, `tags.before.txt` 12 lines) equal the state after the run.

| Job | Conclusion | Start - end (UTC) |
|---|---|---|
| plan / check / audit | success | 11:31:54 - 11:35:01 |
| tests / macOS | **failure** (#429) | 11:32:11 - 11:42:49 |
| tests / Linux | success | 11:32:10 - 11:48:31 |
| safety / 8 jobs | success | 11:32:10 - 11:41:11 |
| safety / coverage | success | 11:33:49 - 11:41:11 (7 min 22 s) |
| reports / sbom | success | 11:41:14 - 11:43:10 |
| reports / safety-report | success | 11:41:14 - 11:41:26 |
| tag | skipped | |

Artifacts of the dry run: `report-safety` = `SAFETY-REPORT.md`, `safety-reports-v0.1.0.tar.gz`; `report-sbom` = `slicefs-v0.1.0.cdx.json`. Tarball `coverage/` lines: `safety-reports-v0.1.0/coverage/lcov.info`, `safety-reports-v0.1.0/coverage/html/index.html`. `sbom.sh check` on the CI SBOM: `SBOM ok ... components=302 built=277 unified-extra=25 fuser=0.19.0`. CI report: 0 home paths, same rows as above.

## Coverage job time (rule 11)

- Safety run 48531365166: 6 min 29 s (coverage step 5 min 42 s), cache miss.
- Dry run 48536309902: 7 min 22 s, cache miss again.
- lcov + HTML add about 9-10 s. Both under 8 of 10 min; no limit change made. Both runs restored no cache (`Cache not found for input keys: linux-coverage-<hash>-<sha>`); the first run did save one. Why the second run found none is not examined here.

## Deviations from Plan

1. **[Order] Task 3 steps 1-2 (coverage lcov/HTML and the coverage upload) were done before the one Safety dispatch**, as commits 1-2, so the real-log run of Task 1 already had `coverage/html` and `lcov.info` to pack. There is no separate commit named "coverage HTML and lcov kept as an artifact"; its content is in commits 1 and 2.
2. **[Rule 1] Home-path check in the coverage HTML.** The plan's `grep -rnE '/home/|/Users/|/root/'` failed on the real tarball only because of source text `format!("{}/root/{}", ...)` (storage-s3) in the coverage HTML. The logs, the report, the SBOM and every file name keep the plain check; only the text under `coverage/html/` uses `(^|[^[:alnum:]_.}-])/(home|Users|root)/`. Self-test cases: `/root/x` and `-L/root/x/lib` in a log, `<pre>/root/src/...` in the HTML, and an HTML folder `coverage/home/u` all fail. On the CI tarball the plain grep finds exactly one file, `coverage/html/coverage/src/crates/storage-s3/src/lib.rs.html`, and no file name. (A first version used the path-start form everywhere; commit 7 made it strict again.)
3. **[Rule 1/2] SBOM check classes.** The plain set compare failed (25 extra crates + root). Per step 5: two named classes, strict compare against the `cargo metadata` graph, `cargo metadata` fixture `testdata/sbom/metadata.json` (env `CARGO_METADATA_OUT`).
4. **[Rule 2] SBOM path scrub.** `bom-ref` ids held the absolute tree path; replaced with `<repo>`, and `check` fails on a home path.
5. **[Rule 1] Extra SBOM files.** `cargo cyclonedx` writes one file per workspace binary; `make` deletes the new ones.
6. **[Minor] `--spec-version 1.5`** added (tool default 1.3; RESEARCH probe 6 saw 1.5).
7. **[Minor] Fixture source tree for the skip list** is made at run time by the self-test (no `.rs` fixture in the repo, so no repo scanner sees it).
8. **Dry run not at `success`**: one flaky macOS test of 45-01 (#429); judged with `--resume` as an expected failure, no second dispatch.

## Known Stubs

`.github/workflows/release-linux.yml` and `release-macos.yml` still have `not-built` (plans 50-02, 50-03). None in this plan's files.

## Threat Flags

None beyond the plan's threat model. T-50-11 (scrub + fail on a left path, also for the SBOM), T-50-12 (pass only with the final ok line; missing log or count fails), T-50-13 (release features, cargo tree subset + metadata-graph equality, fuser required, named classes), T-50-14 (times recorded), T-50-SC (`cargo-cyclonedx` 0.5.10 only, `--locked --version`).

## Open items for the owner and orchestrator

1. **#188 scope**: #188 asks for "all crates from `Cargo.lock`". The SBOM lists the normal and build dependencies of `slicefs` with `s3` for all targets, plus the 25 optional crates of class "unified" (in `Cargo.lock`, not in the binary). Not listed: dev-dependencies, benchmarks, other workspace tools. Owner decides.
2. **#429**: flaky `manual_clock` test on macOS (45-01). It turned the full dry run red.
3. The coverage job ran with no cache twice (7 min 22 s at most); if a cold run gets slower, the 10 min limit is close.
4. PR #425: all checks green at the end; merging is left to the orchestrator.

## Self-Check: PASSED

- Files exist on the branch: `scripts/release/safety-report.sh`, `scripts/release/sbom.sh`, `testdata/safety/`, `testdata/sbom/`, edited workflows and `coverage.sh`.
- All 7 commits are ancestors of `HEAD` (`git rev-list --count 54f2c6f6..HEAD` = 7) and pushed (`origin/feature/50-04-reports` = `ea8ea99b`). After commit 7: `selftest.sh` ok on the Mac and in the Linux image, `check-workflow.py` ok, `sbom.sh check` ok on the CI SBOM, `safety-report.sh` ok on the real logs (Mac and Linux image with runner HOME and GITHUB_WORKSPACE).
- Acceptance greps: `upload-artifact@v4` 7, `tee ` 7 (non-comment lines of safety.yml); `report-safety` 5; `cargo-cyclonedx --version 0.5.10` 1; `release_features` 2; `report --lcov` 1; `report --html` 1.
- This SUMMARY is in the main checkout and not committed.
