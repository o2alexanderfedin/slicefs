---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 05
subsystem: release-pipeline
tags: [release, github-actions, attestations, sha256sums, release-notes, benchmark, crash-gate]
requires: [50-01, 50-02, 50-03, 50-04]
provides:
  - scripts/release/assemble.sh (one checked dist set + SHA256SUMS, list = manifest.sh)
  - scripts/release/make-notes.sh (RELEASE-NOTES.md, glibc first, musl speed text, safety report, bench table)
  - scripts/release/publish.sh (guard; check-only, draft, tag, publish stages; payload.json)
  - scripts/release/crash-gate.sh (release run stops unless the newest crash.yml run on develop passed and is in the release commit)
  - scripts/release/bench.sh + bench/Dockerfile (indicative table from the shipped x86_64 glibc binary)
  - release.yml jobs bench, assemble, attest, draft, tag, publish; check gets actions: read + crash gate
  - docs/design/release-pipeline.md; README Releases paragraph (glibc first)
affects: [51]
tech-stack:
  added: [actions/attest-build-provenance@v4 (full runs)]
  patterns: [stub gh with state dir + logging git wrapper + local bare origin for write-path self-test, guard with one self-test exception]
key-files:
  created:
    - scripts/release/assemble.sh
    - scripts/release/make-notes.sh
    - scripts/release/publish.sh
    - scripts/release/crash-gate.sh
    - scripts/release/bench.sh
    - scripts/release/bench/Dockerfile
    - scripts/release/testdata/publish/gh
    - scripts/release/testdata/publish/git
    - scripts/release/testdata/bench/{pool.log,dedup.log,runner.txt}
    - docs/design/release-pipeline.md
  modified:
    - .github/workflows/release.yml
    - scripts/release/check-version.sh
    - scripts/docs-check.py
    - README.md
decisions:
  - "Write order: draft (create, upload each file, read names+sizes back) -> annotated tag push -> gh release edit --draft=false --verify-tag + read-back"
  - "publish.sh write stages run only with GITHUB_ACTIONS=true, workflow_dispatch, refs/heads/main, MODE=release; self-test exception needs the stub dir, REPO=selftest/selftest, a local origin, and unsets tokens"
  - "Crash gate in job check (owner rule): enforced only in release mode; other modes print a note"
  - "Linux: glibc archives named first (glibc 2.34 or later); musl for Alpine/older glibc with the 50-06 speed numbers (owner, 2026-12-10)"
status: complete
commits: 13
plan_head_before: 309d22cae7bb08f1564369a91510b23d4865bbf6
plan_head_after: 4f4b95829a0b7814acc991645cdbde68480de616
metrics:
  completed: 2026-12-11
actuals:
  tokens: 22965   # chars/4 of git diff 309d22ca..4f4b9582
  tasks: 3
  commits: 13
---

# Phase 50 Plan 05: assemble, notes, publish, attest, bench and docs Summary

`release.yml` now builds one checked dist set with `SHA256SUMS`, writes `RELEASE-NOTES.md` and `payload.json` in every run, adds a benchmark table and provenance attestations in full runs, and has three guarded write jobs (`draft`, `tag`, `publish`) that run one stage of `publish.sh` each, in release mode on `main` only. The full manual dry run 48741227686 on the PR head passed with every write job skipped and no change to releases or tags.

PR: https://github.com/o2alexanderfedin/slicefs/pull/456 (into `develop`), head `4f4b95829a0b7814acc991645cdbde68480de616`, branch `feature/50-05-publish`, worktree `slicefs-50-05`. Ready for review, not merged, CI not re-run. `gh pr checks 456` exit 0 (19 pass, 8 skipping). No tag, no release, no draft; main not touched; tag ruleset 29175082 unchanged.

## Status of the plan's criteria

| Criterion | Result |
|---|---|
| One dist set, `SHA256SUMS`, list = `manifest.sh` | PROVEN: dispatch 48741227686 `dist`: `shasum -a 256 -c` 8 of 8 lines OK (`SHA256SUMS` does not list itself); `dist` has 9 files with `SHA256SUMS`; `ls` = `manifest.sh v0.1.0` |
| Release notes: store format, runtime needs (glibc first, musl numbers), build, verify, safety, benchmarks; <= 120000 bytes | PROVEN: `RELEASE-NOTES.md` 27553 bytes, format 10, glibc 2.34 or later, musl 0.16 text, safety report, bench table |
| `payload.json` built and checked with read-only calls | PROVEN: keys `body,draft,generate_release_notes,name,prerelease,tag_name,target_commitish`, `draft: true`, `target_commitish` = head |
| Attestations for the archives in full runs | PROVEN: `gh attestation verify -R o2alexanderfedin/slicefs` verified=5; ref `refs/heads/feature/50-05-publish`, run 48741227686 |
| Write order draft -> tag -> publish, failure injection | PROVEN by `publish.sh --self-test` (133 cases); real GitHub behavior: Phase 51 only |
| PR runs skip `attest`, `draft`, `tag`, `publish` | PROVEN: PR run 48738155909: `skipped` (plan verify command) |
| Bench table in full runs | PROVEN: `bench` success in 48741227686; table in the notes |
| Full dry run ends `DRYRUN ok ... conclusion=success releases=unchanged tags=unchanged write-jobs=skipped` | PROVEN (dispatch 3, see deviations for dispatches 1 and 2) |
| Docs page + README | PROVEN: docs-check `pages`, `same-facts`, `inbound` ok |

## Commits

| Hash | Message |
|---|---|
| e41c94e1 | test(50-05): self-tests of the assembly, the notes and the payload check |
| 48e4e6d4 | feat(50-05): one checked dist set, release notes and payload in every run (#182, #185) |
| 7afabe97 | test(50-05): self-test of the crash test gate of a release |
| d545ece2 | feat(50-05): crash test gate of a release in the job check |
| 9f3e52bf | test(50-05): check-version.sh free must not count a failed git ls-remote as free |
| 6898d747 | fix(50-05): check-version.sh free stops when git ls-remote fails |
| 210d0952 | test(50-05): self-test of the draft, upload, tag and publish order with failure injection (#185) |
| 0ea1a043 | feat(50-05): draft, tag and publish jobs through publish.sh; provenance attestations in full runs (#185, #189) |
| d2069c34 | docs(50-05): the release pipeline and the recovery after a failed real run |
| 5716c895 | test(50-05): self-test of the benchmark table |
| 535b9267 | feat(50-05): indicative benchmark table from the shipped binary (#195) |
| ffbcecf3 | fix(50-05): reports must not wait for bench |
| 4f4b9582 | docs(50-05): the tag ruleset line states the fact only |

## RED outputs (tests before the code)

- `SELFTEST FAILED: assemble.sh 13 of 22 cases`, `make-notes.sh 33 of 47 cases`, `publish.sh 33 of 75 cases` (Task 1)
- `SELFTEST FAILED: publish.sh 27 of 133 cases` (Task 2, write stages)
- `SELFTEST FAILED: crash-gate.sh 10 of 16 cases`
- `SELFTEST FAILED: check-version.sh 2 of 20 cases` (`git ls-remote fails: not 'free' (exit 0, want 1)`)
- `SELFTEST FAILED: bench.sh 11 of 17 cases`

## Tests run

- `scripts/release/selftest.sh` on the Mac and in the Linux image (`slicefs-fusetest`): `SELFTEST ok files=23` (at `535b9267` Mac+Linux, at `ffbcecf3` Linux, at `4f4b9582` Mac after the push). One Mac flake in `safety-report.sh` "model row" (1 of 62), two re-runs passed: issue #455.
- `python3 -I scripts/release/check-workflow.py .github/workflows/release.yml`: `WORKFLOW ok jobs=15 write=draft,publish,tag` before each push.
- `scripts/safety/clippy.sh` (Mac): `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=135 result=ok`.
- Local full-mode rehearsal with real artifacts: `ASSEMBLE ok files=9 min-glibc=2.34`, `NOTES ok bytes=27558 format=10`, `check-only` ok in dry-run and release mode.
- `crash-gate.sh` read-only run: `CRASH ok run=48459959377 sha=ade20ff1f64c0aa93917d58cabfb354d4ea78383 branch=develop`; the same line in the `check` job of 48735199029 (proves `actions: read`).
- PR runs: 48730231285 (`48e4e6d4`) success; 48738155909 (`4f4b9582`) success, `assemble` success, `tests`/`safety`/`bench`/`attest`/`draft`/`tag`/`publish` skipped.

## Dry runs (evidence in the worktree, `target/release-evidence/50-05/`)

| Dispatch | Run | SHA | Result | `attest` |
|---|---|---|---|---|
| 1 | 48735199029 | 535b9267 | cancelled by me: `reports` skipped by a wrong condition (bench commit), so all later jobs would skip. `DRYRUN FAILED: write job draft is cancelled ...`. Before/after: SAME | not run |
| 2 | 48737163843 | ffbcecf3 | failure: `linux / linux-x86_64-musl` `apt-get update` 403 from `packages.microsoft.com` (#462). `--resume --expect failure --failed-job`: `DRYRUN ok run=48737163843 ... conclusion=failure releases=unchanged tags=unchanged write-jobs=skipped`. Before/after: SAME | skipped |
| 3 | 48741227686 | 4f4b9582 | success. `DRYRUN ok run=48741227686 sha=4f4b95829a0b7814acc991645cdbde68480de616 conclusion=success releases=unchanged tags=unchanged write-jobs=skipped`; `dryrun.rc` = 0. Before/after: release list `[]`, 12 tag lines, SAME | success |

Dispatch 3 jobs: all 30 success except `draft`, `tag`, `publish` skipped (`dispatch3-jobs.txt`). Benchmark rows (shared runner, indicative): 1 worker 47.4 MiB/s write, 450.7 MiB/s read; 2 workers 73.1 / 744.2.

## Evidence in full

### PR run job lists

PR run 48730231285 (`48e4e6d4`, Task 1), success:

```
plan: success
check: success
assets: success
audit: success
reports / sbom: success
tests: skipped
reports / safety-report: skipped
safety: skipped
macos / build-x86_64: success
linux / linux-aarch64-musl: success
linux / linux-x86_64-gnu: success
linux / linux-aarch64-gnu: success
linux / linux-x86_64-musl: success
macos / build-arm64: success
macos / universal: success
macos / test-x86_64: success
macos / test-arm64: success
macos / mount-smoke: success
assemble: success
tag: skipped
```

PR run 48738155909 (`4f4b9582`, final head):

```
completed success
plan: success
check: success
assets: success
audit: success
reports / sbom: success
safety: skipped
tests: skipped
reports / safety-report: skipped
macos / build-x86_64: success
macos / build-arm64: success
linux / linux-aarch64-musl: success
linux / linux-aarch64-gnu: success
linux / linux-x86_64-gnu: success
linux / linux-x86_64-musl: success
bench: skipped
macos / universal: success
macos / test-arm64: success
macos / mount-smoke: success
macos / test-x86_64: success
assemble: success
draft: skipped
attest: skipped
tag: skipped
publish: skipped
```

### Dispatch 3 job list (run 48741227686, `4f4b95829a0b7814acc991645cdbde68480de616`)

```
success
plan: success
check: success
audit: success
assets: success
tests / Linux (tests, FUSE smoke, live checks, pjdfstest — in Docker): success
tests / macOS (cargo test, FUSE-T build): success
tests / Release scripts (self-tests): success
safety / miri: success
safety / kani: success
safety / deadlock: success
safety / coverage: success
safety / tsan: success
safety / clippy-macos: success
safety / model: success
safety / clippy-linux: success
linux / linux-aarch64-musl: success
linux / linux-x86_64-musl: success
macos / build-x86_64: success
linux / linux-x86_64-gnu: success
macos / build-arm64: success
linux / linux-aarch64-gnu: success
bench: success
reports / safety-report: success
reports / sbom: success
macos / universal: success
macos / mount-smoke: success
macos / test-x86_64: success
macos / test-arm64: success
assemble: success
attest: success
draft: skipped
tag: skipped
publish: skipped
```

Dispatch 1 (48735199029): `bench: success steps=7`, `attest: cancelled steps=0`, `assemble: cancelled steps=0` (`dispatch1/write-adjacent-jobs.txt`). Dispatch 2 (48737163843): `assemble`, `attest` skipped (`dispatch2/dispatch2-jobs.txt`).

### `dryrun.rc` and the `DRYRUN ok` line

```
0
DRYRUN ok run=48741227686 sha=4f4b95829a0b7814acc991645cdbde68480de616 conclusion=success releases=unchanged tags=unchanged write-jobs=skipped out=/Users/alexanderfedin/projects/slicefs-50-05/target/release-evidence/50-05/dryrun-out
```

### Before and after (identical; `diff` printed `SAME`)

`before-releases.json` = `after-releases.json`:

```
[]
```

`before-tags.txt` = `after-tags.txt` (`git ls-remote --tags origin | sort`):

```
002805c14d0bcbea31beb92308352f60861a3755	refs/tags/archive/dedup-index
1416a373d5531bb20be8a33b65f0f7ff2ab76ea3	refs/tags/v2.0.0
4515d3ed13ef8d3e1d6ba0844e69bbb22993ba7a	refs/tags/v2.0.1^{}
4eeba95be403f5241ac12c0f7c8bad05bdc2d684	refs/tags/v2.1.0
582a41d40a4f824882a9f65b6e4af19125e9e037	refs/tags/v2.3.0^{}
69315eaf7ee70d3497722fb3e6f680bccab9e163	refs/tags/v2.1.0^{}
902953a4cbe86571cf848395d8d4f5e5c25b68ab	refs/tags/v2.3.0
9dc2afb0519a479b122a9febb329d0dad6fbce47	refs/tags/v2.2.0
c127085e67177789448c6b08ee4d5bf4874c5ed3	refs/tags/archive/dedup-index^{}
e98ab1c754ff8d136596ff162a0106eb05e95cbc	refs/tags/v2.0.1
ee2d0ecdf9641597c859664953e3fe87d6398475	refs/tags/v2.2.0^{}
f9b1fa75a16641a94d723a165143bd05ca6bdb00	refs/tags/v2.0.0^{}
```

### `shasum -a 256 -c SHA256SUMS` (dist of 48741227686)

```
SAFETY-REPORT.md: OK
safety-reports-v0.1.0.tar.gz: OK
slicefs-v0.1.0-linux-aarch64-gnu.tar.gz: OK
slicefs-v0.1.0-linux-aarch64-musl.tar.gz: OK
slicefs-v0.1.0-linux-x86_64-gnu.tar.gz: OK
slicefs-v0.1.0-linux-x86_64-musl.tar.gz: OK
slicefs-v0.1.0-macos-universal.tar.gz: OK
slicefs-v0.1.0.cdx.json: OK
```

### `gh attestation verify -R o2alexanderfedin/slicefs`

```
ok dist/slicefs-v0.1.0-linux-aarch64-gnu.tar.gz
ok dist/slicefs-v0.1.0-linux-aarch64-musl.tar.gz
ok dist/slicefs-v0.1.0-linux-x86_64-gnu.tar.gz
ok dist/slicefs-v0.1.0-linux-x86_64-musl.tar.gz
ok dist/slicefs-v0.1.0-macos-universal.tar.gz
verified=5
```

Signer of `linux-x86_64-gnu` (JSON): `sourceRepositoryRef` `refs/heads/feature/50-05-publish`, `runInvocationURI` `.../actions/runs/48741227686/attempts/1`, `sourceRepositoryDigest` `4f4b95829a0b7814acc991645cdbde68480de616`.

### Notes sections (`release-meta/RELEASE-NOTES.md`, 27553 bytes)

Headings: `# SliceFS v0.1.0`, `## Store format`, `## Runtime needs`, `## Build`, `## Verify`, `## Safety gates` (the safety report, headings demoted), `## Benchmarks`.

```
# SliceFS v0.1.0

Dry run of 4f4b958: the release text is written before the real release.

## Store format

This release reads and writes store format 10 only.

## Runtime needs

Linux: use the glibc build, `slicefs-v0.1.0-linux-x86_64-gnu.tar.gz` or `slicefs-v0.1.0-linux-aarch64-gnu.tar.gz`. It needs glibc 2.34 or later.

Use the musl build, `slicefs-v0.1.0-linux-x86_64-musl.tar.gz` or `slicefs-v0.1.0-linux-aarch64-musl.tar.gz`, only on Alpine or on a host with an older glibc. The musl binary is static. It is slower than the glibc build. With 2 workers, the musl build reads at about 0.16 of the glibc speed, and random checks and metadata operations run at about half of the glibc speed. Writes run at about the same speed. (Measured on x86_64 in Docker on one host, 3 rounds.)

Each Linux build needs `fuse3` (`fusermount3`) and `/dev/fuse`.

macOS: `slicefs-v0.1.0-macos-universal.tar.gz` needs macOS 26 or later and FUSE-T 1.2 or later with its FSKit backend. The binary is not signed.
```

Safety summary (from `## Safety gates`):

```
#### Results

| Tool | Result | Counts |
|---|---|---|
| clippy (linux) | pass | os=Linux toolchain=1.100.0 |
| clippy (macos) | pass | os=Darwin toolchain=1.100.0 |
| unsafe count | pass | linux files=34 tokens=135; macos files=34 tokens=135 |
| model (loom) | pass | chunk-store passed=1; slicefs passed=11 |
| miri | pass | chunk-store passed=29 ignored=0; metadata passed=18 ignored=1 |
| tsan | pass | targets=10 passed=114 reports=0 |
| deadlock | pass | long_run max_inflight=8; serialize_off_target ok |
| kani | pass | harnesses=9 |
| coverage | pass | floor=95.00 workspace=95.26 |
```

```
## Benchmarks

Runner: Linux x86_64, ubuntu24, 4 CPUs, AMD EPYC 9V74 80-Core Processor (indicative: shared runner)

| Workers | Write MiB/s | Read MiB/s | Random write MiB/s | Random check MiB/s | Metadata files/s | Peak RSS MiB |
|---|---|---|---|---|---|---|
| 1 | 47.4 | 450.7 | 93.8 | 242.4 | 6711.4 | 47 |
| 2 | 73.1 | 744.2 | 126.0 | 254.0 | 6849.3 | 53 |

Dedup: the second copy of the same 3000000-byte file added 994 bytes to the store; the first copy added 3023035 bytes. File dedup ratio after the second copy: 2.00x.
```

## What only the first real run (Phase 51) can prove

- The upload to a draft by its tag name, the asset read-back fields, `gh release edit --draft=false --verify-tag`, the release body limit on GitHub.
- The `tag` stage: tag ruleset 29175082 blocks `v*` tags, so it fails while the ruleset blocks the workflow token; the owner decides about the ruleset.
- The crash gate stopping a run (enforced only in release mode). Nightly crash runs are listed under `main`, so only manual/push runs on `develop` count.
- The guard on the real `main` + `workflow_dispatch` + `MODE=release` path.

## Deviations from Plan

1. **Three dispatches, not one.** Plan: "dispatch only once". Dispatch 1 was cancelled after a bug in my bench commit (`reports` condition referenced `needs.bench`, which `reports` does not need; fixed in `ffbcecf3`). Dispatch 2 failed for an outside cause (#462). Neither reached `attest` (no public attestation entry from them). Dispatch 3 passed. No other dispatch.
2. `assemble.sh` has a 4th argument `META_DIR` (min-glibc, bench.md go there, not into dist).
3. Assemble and notes fixtures are made at run time; no `testdata/assemble` or `testdata/notes`.
4. README drift guard matches "FUSE-T 1.2 or later" (README line 55); plan said "FUSE-T 1.2.x" at README:46-47. `FORMAT_NUMBER` is at `header.rs` line 52, not 51.
5. New `crash-gate.sh` and `actions: read` on job `check` (owner request).
6. `check-version.sh free` fix (open item 2 of 50-01).
7. Glibc-first notes/docs/README per owner; numbers from the third table of 50-06-SUMMARY. musl keeps the system allocator (50-06 stopped).
8. The notes limit is checked in bytes. The `edit` is the last *write* call; a read-back follows.
9. `scripts/docs-check.py` FLAGS_OTHER gets `--verify-tag` and `--tags`.
10. The publish self-test copies one template clone pair (Mac file creation and git calls are slow).
11. `50-03-SUMMARY.md` does not exist in the phase folder (reported, not created).
12. GSD STATE/ROADMAP/REQUIREMENTS updates skipped (owner exec rules).
13. Docs line about the ruleset states the fact only (owner gave no advice to change it).
14. Exec rule "selftest (Mac and Linux) and check-workflow before each push": for `ffbcecf3` only the Linux image selftest ran before the push; for `4f4b9582` (docs only) no selftest ran before the push, and `check-workflow.py` ran after it (`WORKFLOW ok jobs=15 write=draft,publish,tag`). The CI job `tests / Release scripts (self-tests)` passed on `4f4b9582` in run 48741227686. A Mac selftest on `4f4b9582` ran after the push (see Tests run).
15. The PR head does not contain the newest `develop`: `git merge-base --is-ancestor origin/develop HEAD` exit 1 (develop got #454, #457, #459, #464 after the branch point). Not merged in: a new head would have no dry-run evidence, and no fourth dispatch is allowed.

## Issues filed

- #455 (bug): Mac selftest flake in `safety-report.sh` "model row".
- #462 (bug): release Linux musl leg, `apt-get update` 403 from `packages.microsoft.com`.

## Crash test

Not run: no change under `crates/` and no `Cargo.lock` change.

## af:plain

| Page | Change | af:plain | same-facts |
|---|---|---|---|
| docs/design/release-pipeline.md | new | yes | ok |
| README.md | changed | yes | ok |

## Self-Check: PASSED
