---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 02
subsystem: release-pipeline
tags: [release, github-actions, musl, glibc, completions, man-page, mount-smoke]
requires: [50-01]
provides:
  - release.yml job assets (completions and man pages)
  - release-linux.yml with 4 native legs and artifacts pkg-linux-<platform>
  - scripts/release build.sh, assets.sh, package.sh, check-archive.sh, check-binary.sh, min-glibc.sh, smoke-linux.sh
  - mt-linux.sh EXPECT_ALLOCATOR switch
affects: [50-03, 50-05]
key-files:
  created:
    - crates/slicefs-cli/examples/gen_assets.rs
    - scripts/release/{assets,build,package,check-archive,check-binary,min-glibc,smoke-linux}.sh
    - scripts/release/glibc-max.txt
    - scripts/release/smoke/Dockerfile.debian
    - scripts/release/smoke/Dockerfile.alpine
    - scripts/release/testdata/{package,binary,glibc}/
  modified:
    - crates/slicefs-cli/Cargo.toml
    - Cargo.lock
    - .github/workflows/release.yml
    - .github/workflows/release-linux.yml
    - scripts/docker-linux-test/mt-linux.sh
status: checkpoint
stopped_at: "Task 3 step 4: the allocator rule says musl needs another allocator; PR #424 held as a draft"
commits: 8
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: fb8150ca15d5dbefa021381b7858ab588c85d917
actuals:
  tokens: 12300
  tasks: 2
  commits: 8
---

# Phase 50 Plan 02: Linux release builds Summary

Four native Linux legs (x86_64/aarch64, musl/glibc, all with `--features s3`) build, pack, check and mount-smoke the shipped binary before upload; every archive has completions and 21+1 man pages. Tasks 1 and 2 are done and green. Task 3 stopped at step 4: the musl allocator rule failed, so the PR stays a draft for an owner decision.

PR: https://github.com/o2alexanderfedin/slicefs/pull/424 (draft, into `develop`). Head SHA `fb8150ca15d5dbefa021381b7858ab588c85d917`. Branch `feature/50-02-linux-builds`, worktree `slicefs-50-02`. Not merged, CI not re-run, no tag, no release, no draft release, no dispatch.

## Status of the plan

| Task | Result |
|---|---|
| 1 (tracer): x86_64 musl leg end to end | DONE. Local end to end ok; PR run 48535713338 leg `linux / linux-x86_64-musl` success |
| 2: aarch64 musl, both glibc legs, min glibc, Alpine | DONE. Run 48535713338: verify prints `4 4` |
| 3: allocator spike | STOPPED at step 4. Rule says "musl needs another allocator". No allocator added (plan: own plan, package gate, crash gate). PR not marked ready (step 6 not done) |

## Commits (ledger: `git rev-list --count 54f2c6f6..HEAD` = 8)

| # | Hash | Message |
|---|------|---------|
| 1 | 25be7cda | test(50-02): tests of the release assets, the archive layout and the binary check |
| 2 | 4209640e | feat(50-02): completions and man pages from the clap CLI (#190) |
| 3 | e51359c1 | feat(50-02): EXPECT_ALLOCATOR in the Linux mount smoke |
| 4 | c4437a4b | feat(50-02): x86_64 musl release leg with archive check and mount smoke |
| 5 | b36b4be4 | test(50-02): self-test of the minimum glibc check |
| 6 | 31a8c96a | feat(50-02): aarch64 musl and both glibc legs with the minimum glibc (#180, #181) |
| 7 | adaef14e | test(50-02): check-archive.sh must read the whole tar listing |
| 8 | fb8150ca | fix(50-02): check-archive.sh reads the whole tar listing |

Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.

## Red outputs

- Example (before the dev-dependencies): `error[E0432]: unresolved import clap_complete` at `crates/slicefs-cli/examples/gen_assets.rs:21:5`; `error: could not compile slicefs-cli (example "gen_assets" test)`, exit 101.
- Stubs: `SELFTEST FAILED: check-archive.sh 10 of 20 cases`, `SELFTEST FAILED: check-binary.sh 5 of 11 cases`, `SELFTEST FAILED: package.sh 9 of 15 cases`.
- `mt-linux.sh` (old script, static musl binary, Debian image, `SLICEFS_WORKERS=4`): all 19 mount steps ok, `workers-line: Workers: 4 (set)`, then `allocator-line: Allocator: system default` / `allocator-line: FAIL (glibc daemon start)`, `mt-exit=1`.
- `min-glibc.sh` stub: `SELFTEST FAILED: min-glibc.sh 8 of 12 cases`.
- Tar listing (deviation 1): in the Linux image `FAIL: a long listing with slicefs first (exit 141, want 0)`; `SELFTEST FAILED: check-archive.sh 2 of 22 cases`.

Green: `cargo test -p slicefs-cli --example gen_assets` -> `test result: ok. 1 passed`. `selftest.sh` -> `SELFTEST ok files=15` on the Mac (`/bin/bash` 3.2.57 + bsdtar 3.5.3, and bash 5.2) and in `slicefs-fusetest` (bash 5, GNU tar). Cases: check-archive 22, check-binary 11, package 15, min-glibc 12. `check-workflow.py release.yml` -> `WORKFLOW ok jobs=10 write=tag`.

## clap lock result (RESEARCH A4)

`cargo update -w` would take `clap_complete` 4.6.12 / `clap_mangen` 0.3.4, which need `clap ^4.6.6` and move `clap`, `clap_builder`, `clap_derive` 4.6.0 -> 4.6.7 (that changes the shipped binary). The crates.io index shows `clap_complete` <= 4.6.9 and `clap_mangen` <= 0.3.1 accept `clap ^4.5.20` / `^4.0.0`. Taken: `clap_complete` 4.6.9, `clap_mangen` 0.3.1, plus `roff` 1.1.1. The lock diff adds only these three packages and two lines in the `slicefs-cli` dependency list; `clap` stays 4.6.0.

Recipe (replaces plan rule 11, whose `cargo update -p ...` would move `clap`): take the lock of `develop`; set `clap_complete = "=4.6.9"` and `clap_mangen = "=0.3.1"` in `crates/slicefs-cli/Cargo.toml`; run `cargo metadata --format-version 1 >/dev/null`; set them back to `"4.6"` and `"0.3"`; check `cargo metadata --locked` passes.

## Local end to end (Task 1 step 5)

- Build in `rust:1.100.0-bookworm` + `musl-tools`, `build.sh x86_64-unknown-linux-musl`: `ring v0.17.14` and `zstd-sys v2.2.0+zstd.1.6.0` built with `CC_x86_64_unknown_linux_musl=musl-gcc` (first proof of `--features s3` on musl). 83 s, 230 crates.
- `file`: `ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), static-pie linked, ... not stripped`; 26,955,776 bytes. `--version`: `slicefs 0.1.0`. `stats s3://release-check/x`: `slicefs error: an s3:// store needs --local-dir DIR: ...` on stderr, exit 1.
- On the Mac host (`/bin/bash` 3.2.57, bsdtar 3.5.3): `package.sh` -> 9,314,066-byte archive; `check-archive.sh` -> `ARCHIVE ok slicefs-v0.1.0-linux-x86_64-musl.tar.gz members=29`.
- `smoke-linux.sh <archive> debian none`: `BINARY ok version=v0.1.0 s3=yes`, all steps ok, `Allocator: system default`, `SMOKE ok image=debian allocator=none version=v0.1.0`. Same in `alpine`: `SMOKE ok image=alpine allocator=none`.
- Glibc x86_64 (Debian 12 builder, 91 s, 28,447,864 bytes, `ldd`: libgcc_s, libm, libc, ld-linux): `MINGLIBC 2.34`; `smoke-linux.sh ... debian glibc` -> `SMOKE ok`. `mt-linux.sh` with no `EXPECT_ALLOCATOR` on this binary: all ok, `mt-exit=0`. `EXPECT_ALLOCATOR=jemalloc`: `mt-linux.sh: EXPECT_ALLOCATOR must be glibc or none, not 'jemalloc'`, exit 1.

## PR runs of release.yml

- Run 48533958103 (head c4437a4b, x86_64 musl only): FAILURE in `Check the archive layout` with `tar: stdout: write error` (deviation 1). Build, static check and package passed.
- Run 48535713338 (head fb8150ca): SUCCESS.

| Job | Conclusion | Time |
|---|---|---|
| assets | success | 34 s (cache hit; 2 min 6 s in the first run) |
| linux / linux-x86_64-musl (ubuntu-24.04) | success | 4 min 40 s (build 2m20s) |
| linux / linux-aarch64-musl (ubuntu-24.04-arm) | success | 4 min 58 s (build 2m17s) |
| linux / linux-x86_64-gnu (ubuntu-22.04) | success | 3 min 47 s (build 2m22s) |
| linux / linux-aarch64-gnu (ubuntu-22.04-arm) | success | 2 min 43 s (build 1m28s) |
| plan, check, audit, macos / not-built, reports / not-built | success | |
| tests, safety, tag | skipped | |

`file` lines on the runners:
- x86_64 musl: `ELF 64-bit LSB pie executable, x86-64, version 1 (SYSV), static-pie linked, ... not stripped`
- aarch64 musl: `ELF 64-bit LSB executable, ARM aarch64, version 1 (SYSV), statically linked, ... not stripped` (not PIE; accepted by the check)

`MINGLIBC`: x86_64 gnu `2.34`, aarch64 gnu `2.34` (cap 2.35). `ring v0.17.14` built on all four legs. Smoke: every leg `BINARY ok version=v0.1.0 s3=yes`; musl legs `SMOKE ok image=debian allocator=none` and `SMOKE ok image=alpine allocator=none`; gnu legs `SMOKE ok image=debian allocator=glibc`. No aarch64 fallback was needed: Docker `/dev/fuse` mounts work on `ubuntu-24.04-arm` and `ubuntu-22.04-arm` (RESEARCH A2 holds).

`gh pr checks 424` at the end: all pass or skipping (Linux CI 15m59s, macOS CI 11m25s, FUSE-T mount 2m11s, release scripts 13s).

## Allocator spike (Task 3) and decision

Host: local Docker (OrbStack) on the dev Mac, 32 CPUs, image `slicefs-fusetest`, run.sh container options, one new container per run, 45 s wait. Binaries: x86_64 musl (Task 1) and x86_64 glibc, both `--release --features s3`. `POOL_BENCH_QUICK=1 pool-bench.sh` (4 clients, 8 MiB files, workers 1 and 2) and `bigwrite.sh 256`, 3 rounds each, order musl/gnu alternating, 11:32-11:49 UTC. All 12 runs exited 0, no mismatch.

| Phase | Kind | musl (r1, r2, r3) | glibc (r1, r2, r3) | musl median | glibc median | musl/glibc | Rule |
|---|---|---|---|---|---|---|---|
| pool n=1 write MiB/s | tput | 17.3, 14, 18.6 | 22.3, 14.5, 55.7 | 17.3 | 22.3 | 0.78 | FAIL |
| pool n=1 read MiB/s | tput | 367.8, 363.6, 344.1 | 711.1, 711.1, 666.7 | 363.6 | 711.1 | 0.51 | FAIL |
| pool n=1 random write MiB/s | tput | 73.2, 30.9, 33.8 | 65.7, 25.9, 27 | 33.8 | 27.0 | 1.25 | ok |
| pool n=1 random check MiB/s | tput | 228.6, 242.4, 258.1 | 313.7, 320, 316.8 | 242.4 | 316.8 | 0.77 | FAIL |
| pool n=1 metadata files/s | tput | 3030.3, 3030.3, 3257.3 | 4201.7, 4255.3, 4902 | 3030.3 | 4255.3 | 0.71 | FAIL |
| pool n=2 write MiB/s | tput | 17, 14.7, 14.1 | 35.8, 19.5, 58.6 | 14.7 | 35.8 | 0.41 | FAIL |
| pool n=2 read MiB/s | tput | 231.9, 246.2, 238.8 | 800, 450.7, 941.2 | 238.8 | 800.0 | 0.30 | FAIL |
| pool n=2 random write MiB/s | tput | 44.1, 30.5, 38.9 | 28, 29.5, 113.5 | 38.9 | 29.5 | 1.32 | ok |
| pool n=2 random check MiB/s | tput | 128.5, 177.8, 150.2 | 323.2, 316.8, 363.6 | 150.2 | 323.2 | 0.46 | FAIL |
| pool n=2 metadata files/s | tput | 3105.6, 2941.2, 3278.7 | 5000, 5154.6, 5291 | 3105.6 | 5154.6 | 0.60 | FAIL |
| bigwrite cp 256 MiB MiB/s | tput | 32, 36.6, 23.3 | 21.3, 28.4, 23.3 | 32.0 | 23.3 | 1.38 | ok |
| bigwrite random write 512 MiB MiB/s | tput | 8.4, 6.9, 9.5 | 9.7, 8, 12.8 | 8.4 | 9.7 | 0.87 | ok |
| bigwrite cmp 256 MiB MiB/s (whole seconds) | tput | 64, 51.2, 42.7 | 85.3, 128, 128 | 51.2 | 128.0 | 0.40 | FAIL |
| pool n=1 VmHWM A/B/M/V MiB | rss | 44/42/12/7 (medians) | 47/43/14/9 | | | 0.78-0.98 | ok |
| pool n=2 VmHWM A/B/M/V MiB | rss | 47/43/12/7 (medians) | 50/55/14/9 | | | 0.78-0.94 | ok |
| bigwrite VmHWM after cp / rw / cmp MiB | rss | 74/124/124 (medians) | 78/138/138 | | | 0.90-0.95 | ok |

Rule (step 3): musl keeps the system allocator when every phase has median throughput >= 80% of glibc and median peak RSS <= 1.5x glibc. RSS: all 11 rows pass (musl uses less). Throughput: 9 of 13 rows fail. **Decision by the rule: musl needs another allocator.** Per step 4 no allocator was added; the work stops here for an owner decision.

Caveats for the follow-up plan:
- This compares the musl build with the glibc build, not the allocators alone. Other musl routines (for example `memcpy`, `musl` malloc locks under threads) can cause the read and metadata gaps. The follow-up must first show that an allocator swap (behind `cfg(target_env = "musl")` in `crates/slicefs/src/alloc_tune.rs`) recovers the throughput.
- `POOL_BENCH_QUICK` phases last under a second; the bigwrite rows come from whole-second times (cmp is 2-6 s). The read and metadata gaps are the same in all three rounds.
- The musl binaries are correct: all mount smokes pass.

Logs: scratch `spike/r{1,2,3}-{musl,gnu}.log`, table script `spike/table.py` (not committed). A first spike start was aborted: `pool-bench.sh` requires the daemon process name `slicefs` and the binaries were named `slicefs-musl`/`slicefs-gnu`; renamed to `musl/slicefs` and `gnu/slicefs` and re-run from round 1.

## Script usage lines (for plan 50-03)

- `build.sh TARGET` -> stdout: the binary path only (log on stderr). Env `CARGO_TARGET_DIR`, `RUST_STABLE`. Builds `-p slicefs-cli --bin slicefs --release --locked --target TARGET --features "$(release_features)"`; sets `CC_<target>=musl-gcc` for `*-linux-musl`. Works under macOS `/bin/bash` 3.2 (sourcing `toolchains.sh` to stderr).
- `assets.sh OUT` -> `ASSETS ok dir=OUT pages=N`. OUT must be new or empty; writes `slicefs.1`, `completions/`, `man/`.
- `package.sh V PLATFORM BIN ASSETS_DIR OUT_DIR` -> stdout: archive path. PLATFORM in `linux-{x86_64,aarch64}-{musl,gnu}`, `macos-universal`. Uses `COPYFILE_DISABLE=1`; fixed modes (dirs 0755, files 0644, `slicefs` 0755).
- `check-archive.sh ARCHIVE PLATFORM V` -> `ARCHIVE ok <file> members=<n>` (29 today); one line per problem on stderr.
- `check-binary.sh BIN V` -> `BINARY ok version=V s3=yes`. On macOS the binary needs FUSE-T installed even for `--version` (RESEARCH pitfall 5).
- `min-glibc.sh BIN` -> `MINGLIBC x.y` (Linux gnu only). `smoke-linux.sh ARCHIVE debian|alpine glibc|none` (Linux only).

## Deviations from Plan

**1. [Rule 1 - Bug] `check-archive.sh` failed on the runner with `tar: stdout: write error`.** Found in PR run 48533958103. The mode check used `awk '... {print; exit}'`; GNU tar fails when its reader stops early (bsdtar on the Mac and the small fixture did not show it). Test first (commit adaef14e: 3,000 man pages, `slicefs` first, `--no-recursion` for a fixed order; exit 141 in the Linux image), fix second (fb8150ca: awk reads to the end).

**2. [Process] Task 2 was pushed together with the fix of deviation 1, before a green run of the Task 1 leg alone.** The x86_64 musl leg had already passed locally end to end; the matrix rows are independent (`fail-fast: false`). The single run 48535713338 proves both tasks.

**3. [Rule 3] Lock recipe differs from plan rule 11** (see "clap lock result"): `cargo update -p clap_complete -p clap_mangen` fails (new packages) and `cargo update -w` would move `clap`.

**4. [Minor] `check-binary.sh` runs inside the smoke container**, not on the host: on the Mac the Linux ELF cannot run, and in Alpine it tests the binary in a musl system. The leg has no separate host step for it.

**5. [Minor] Workflow details.** The job name of a leg is the platform (`linux / linux-x86_64-musl`), so the plan's jq filters match exactly once. `sudo apt-get update` runs before `apt-get install musl-tools`. The matrix is written in block style (the parser of `check-workflow.py` refuses flow mappings).

**6. [Process] GSD executor steps that conflict with the owner rules were skipped**: no agent-branch guard, no `gsd_run` commit, no STATE.md / ROADMAP.md / REQUIREMENTS.md update, this SUMMARY is in the main checkout and not committed.

## Pre-push gates

`storage-inventory.sh --self-test` and `--gate`: exit 0. `cargo clippy -p slicefs-cli --all-targets`: exit 0, no warning in `examples/gen_assets.rs`. `scripts/safety/clippy.sh` (whole workspace, `-D warnings`): `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=135 result=ok`. `git diff origin/develop --stat -- crates/slicefs/`: empty.

## Known Stubs

None. (`release-linux.yml` job `not-built` was replaced.)

## Threat Flags

None beyond the plan's threat model. T-50-07: upload is the last step; smoke on the extracted final archive. T-50-08: `--bin slicefs` only; `clap_complete`/`clap_mangen` are dev-dependencies. T-50-09: `min-glibc.sh` + cap file + pinned 22.04 runners. T-50-10: `check-binary.sh` requires the NEEDS_LOCAL refusal. T-50-SC: only the two audited crates (+ `roff`, their dependency); `musl-tools` is a distro package; no allocator crate.

## Self-Check: PASSED

- Files exist on the branch (`git ls-files` in the worktree): the 7 scripts, `glibc-max.txt`, both Dockerfiles, `gen_assets.rs`, the three testdata folders.
- All 8 commits are ancestors of `HEAD` and pushed (`origin/feature/50-02-linux-builds` = `fb8150ca`).
- Worktree clean.
