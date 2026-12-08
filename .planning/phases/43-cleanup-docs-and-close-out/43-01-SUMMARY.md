---
phase: 43-cleanup-docs-and-close-out
plan: 01
subsystem: test-tooling
status: complete
tags: [coverage, docker, docs-check, af-plain, follow-ups]
requires: [42.1-10]
provides:
  - "The test children of config_file_tests.rs and storage-cli/tests/s3.rs keep the LLVM_* variables of the parent (issue #376)"
  - "The Docker test image has toolchain 1.85 of vendor/fuser/rust-toolchain (issue #380)"
  - "docs-check.py: usage and exit 2 on too few arguments; summary SUMMARY BASE HEAD"
  - "af:plain tables of the 42.1-09 and 42.1-10 SUMMARYs"
affects: [43-02, 43-03, 43-04, 43-05, 43-06, 43-07, 43-08, 43-09]
tech-stack:
  added: []
  patterns: ["env_clear plus an allow-list of the LLVM_* variables for an instrumented child"]
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-01-SUMMARY.md
  modified:
    - crates/slicefs-cli/tests/config_file_tests.rs
    - crates/storage-cli/tests/s3.rs
    - scripts/docker-linux-test/Dockerfile
    - scripts/docs-check.py
    - docs/design/composition-root.md
    - docs/design/adr/0002-composition-root.md
    - .planning/phases/42.1-composition-root-di-ioc-wiring-in-main/42.1-09-SUMMARY.md
    - .planning/phases/42.1-composition-root-di-ioc-wiring-in-main/42.1-10-SUMMARY.md
decisions:
  - "A test child gets only PATH (or its own fixed variables) and the LLVM_* variables of the parent; no other host variable passes"
  - "summary SUMMARY BASE HEAD checks git diff BASE...HEAD only, so an old SUMMARY can be checked in the tree with no extra worktree"
requirements: [QUAL-01, QUAL-03]
metrics:
  duration: "about 1 h 30 min (most of it the gates)"
  completed: 2026-12-08
actuals:
  tokens: 9000
  tasks: 3
  commits: 4
plan_head_before: ae5d90af74fac986dbb673b562f21691829b377d
plan_head_after: 45ab8dec4c1ebe5b44a4593e2018347ad56168e5
---

# Phase 43 Plan 01: Follow-ups of Phase 42.1 Summary

The coverage run passes again (95.18%, floor 95.00%): the instrumented test children keep `LLVM_PROFILE_FILE`. The Docker test image has toolchain 1.85, so a test run downloads no toolchain. `docs-check.py` prints its usage on a short argument list. The two composition root pages went through af:plain, and the 42.1-09 and 42.1-10 SUMMARYs have their af:plain tables.

The `commits` count and `plan_head_after` are measured before the commit of this SUMMARY.

## What changed

- `crates/slicefs-cli/tests/config_file_tests.rs`: the helper `slicefs()` keeps `env_clear()` and `PATH`, and copies each variable of the parent whose name starts with `LLVM_`. The module doc says so.
- `crates/storage-cli/tests/s3.rs`: the new helper `coverage_vars()` gives the `LLVM_*` variables of the parent. Both commands use it after `env_clear()`. The AWS variables and `HOME` are as before.
- `scripts/docker-linux-test/Dockerfile`: `RUN rustup toolchain install 1.85 --profile minimal` after the llvm-tools line. The default toolchain stays 1.100.0.
- `scripts/docs-check.py`: `facts` (fewer than 1 argument), `same-facts` (fewer than 2) and `summary` (fewer than 1) print the usage and exit 2. `summary SUMMARY BASE HEAD` lists the pages of `git diff --name-only BASE...HEAD` only. New selftest cases: the three short argument lists, a range page with no row, an untracked page outside the range, a range with all rows.
- `docs/design/composition-root.md`: the whole page through af:plain (two calls).
- `docs/design/adr/0002-composition-root.md`: the Status line, the I and D items of SOLID, and the row of plan 10 through af:plain. The doc comment of `MountServices` is in a fenced block, so it stays as it is.
- The two 42.1 SUMMARYs: a `## af:plain` table at the end. Nothing else changed.

## Gates

| Gate | Command | Result |
|---|---|---|
| Host tests | `cargo test --workspace` | exit 0; 147 `test result: ok` lines, no failure |
| Docker Linux tests and FUSE smoke | `scripts/docker-linux-test/run.sh all` | exit 0; 148 `test result: ok` lines; `mt-linux`, `dedup-probe`, `roots-smoke` ok |
| Coverage (the proof of #376) | `scripts/safety/coverage.sh` (it runs `run.sh coverage` with the floor 95.00), at `75ab4494` | exit 0; `config_file_tests::a_bad_key_exits_1_and_names_the_key ... ok` |
| No download of 1.85 (#380) | rebuild of the image, then `run.sh all` | 0 rustup download lines in the log |
| Toolchain offline | `docker run --rm --network none ... cd /tmp/fuser && rustc -V` | `rustc 1.85.1`, exit 0 |
| Clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Clippy, s3 | `cargo +1.100.0 clippy -p slicefs-cli --all-targets --features s3 -- -D warnings`, same for `-p slicefs` | exit 0, exit 0 |
| Daemon has no S3 crate | `scripts/storage-s3/check-daemon.sh` | exit 0 |
| docs-check selftest | `python3 -I scripts/docs-check.py selftest` | `SELFTEST ok` |
| Usage | `python3 -I scripts/docs-check.py summary` | exit 2, no traceback |
| Old SUMMARYs | `summary 42.1-09-SUMMARY.md 1a7fa442 8dc73b72`, `summary 42.1-10-SUMMARY.md 8dc73b72 5baec307` | `summary: ok`, exit 0 (both) |

After `75ab4494` only docs, the two SUMMARYs and `scripts/docs-check.py` changed (no Rust file, no Docker file). Thus the coverage result is true for the head of this plan.

Coverage lines:

```
COVERAGE tests workspace=95.18 cas-local=98.42 chunk-store=96.16 metadata=96.08 object-core=95.97 prolly=97.69 slicefs=93.72 slicefs-cli=92.63 slicefs-traits=100.00 storage=98.19 storage-cli=89.73 storage-engine=96.01 storage-s3=94.33 fuse_callbacks=84.79
COVERAGE floor=95.00 result=ok
COVERAGE merged workspace=95.18 fuse_callbacks=84.90
```

The image toolchains (`docker run --rm slicefs-fusetest rustup toolchain list`):

```
1.85-x86_64-unknown-linux-gnu
1.100.0-x86_64-unknown-linux-gnu (active, default)
```

The link-only rows of 42.1-09: the six pages differ between `1a7fa442` and `8dc73b72` only by the path `crates/slicefs-cli/src` to `crates/slicefs/src` (the check of the plan prints 0 lines).

same-facts and pages:

```
same-facts <draft> docs/design/composition-root.md: same-facts: ok
same-facts <draft> docs/design/adr/0002-composition-root.md: same-facts: ok
pages docs/design/composition-root.md docs/design/adr/0002-composition-root.md: pages: ok
inbound docs/design/composition-root.md docs/design/adr/0002-composition-root.md: inbound: ok
```

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/composition-root.md | paragraph | yes | ok |
| docs/design/adr/0002-composition-root.md | paragraph | yes | ok |

## Deviations from Plan

1. **Branch name and merge (user rule).** The branch is `fix/43-01-followups`, not `fix/43-01-follow-ups`. The PR is not merged and the worktree is not removed: the user merges.
2. **Phase and plan numbers stay in the two pages.** Rule 5 of the plan says no plan or phase numbers in a page. The pages name Phase 42.1 and the plans 01 to 10. To remove them makes `same-facts` fail (a lost number), and the pass must keep each fact. They stay.
3. **The docs-check test and fix are in one commit.** The selftest cases were written first and failed (`TypeError: check_summary() takes 3 positional arguments but 4 were given`). Then the fix was made. Both are in `34c7882c`.
4. **More gates than the plan.** The user asked for `run.sh all` and a clippy run with 1.100.0. The s3 clippy runs and `check-daemon.sh` come from the gates of 43-CONTEXT.md.

## Known Stubs

None.

## Commits

- `b4238005` fix(43-01): keep the LLVM_* variables in the test children (#376)
- `75ab4494` fix(43-01): install toolchain 1.85 in the Docker test image (#380)
- `34c7882c` fix(43-01): docs-check prints the usage on too few arguments; summary takes HEAD
- `45ab8dec` docs(43-01): af:plain pass on the composition root pages; af:plain tables of 42.1-09/10

## Self-Check: PASSED

- The 8 changed files exist; `grep -c LLVM_` is 4 and 3 in the two test files; `env_clear` count is 3.
- `b4238005`, `75ab4494`, `34c7882c` and `45ab8dec` are on the branch.
