---
phase: 43-cleanup-docs-and-close-out
plan: 02
subsystem: workspace
status: complete
tags: [dead-code, qual-04, coverage, cargo]
requires: [43-01]
provides:
  - "The workspace has no crate cas-local"
  - "slicefs-traits has only the modules key and metadata"
  - "fastbloom, libm and siphasher are not in Cargo.lock"
affects: [43-03, 43-04, 43-05, 43-06, 43-07, 43-08, 43-09]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-02-SUMMARY.md
  modified:
    - Cargo.toml
    - Cargo.lock
    - crates/slicefs-traits/Cargo.toml
    - crates/slicefs-traits/src/lib.rs
    - README.md
  deleted:
    - crates/cas-local (whole crate, 7 files)
    - crates/slicefs-traits/src/{block_store,chunk,dedup_index,error,hash}.rs
decisions:
  - "A changed line in a fenced block gets its same-facts check as prose (draft line against final line); same-facts of the whole file compares fenced blocks byte for byte"
requirements: [QUAL-04, QUAL-01, QUAL-03]
metrics:
  duration: "about 1 h 10 min (most of it the gates)"
  completed: 2026-12-08
actuals:
  tokens: 20000
  tasks: 2
  commits: 2
plan_head_before: dcd00ede203d6315eeecf5d4231b0ca55c52d712
plan_head_after: 58e67ba9b84675623fbfd6fa58f98baf3f0676dd
---

# Phase 43 Plan 02: Delete the dead CAS crate and traits Summary

The crate `crates/cas-local` and the five dead modules of `slicefs-traits` (`block_store`, `chunk`, `dedup_index`, `error`, `hash`) are deleted. `slicefs-traits` keeps `key` and `metadata`. The workspace builds, all tests pass, and the coverage is 95.12% (floor 95.00%).

The `commits` count and `plan_head_after` are measured before the commit of this SUMMARY.

## What changed

- `Cargo.toml`: the member `crates/cas-local` and `fastbloom` in `[workspace.dependencies]` are removed.
- `Cargo.lock`: the packages `cas-local`, `fastbloom`, `libm` and `siphasher` are removed. `git diff --numstat` shows `0 36 Cargo.lock` (no added line, so no version of a kept package changed).
- `crates/slicefs-traits/Cargo.toml`: the description is "Metadata trait contracts and the object key of SliceFS (MetadataStore, ObjectKey)".
- `crates/slicefs-traits/src/lib.rs`: only `pub mod key`, `pub mod metadata` and their `pub use` lines. The crate doc names the metadata types, `ObjectKey` and the three size constants.
- `README.md` "Repo layout": the line of `cas-local` is removed. The comment of `slicefs-traits/` is now "The metadata traits (MetadataStore, MetaError, InodeMeta, DirEntry) and ObjectKey" (through af:plain).

## Grep at the execution base

The grep of step 1 of Task 1 at `dcd00ede` (`crates benchmarks labs scripts .github`, without the two crates):

```
scripts/storage-inventory.sh:82:    crates/cas-local/*) echo dead-crate ;;
```

That is the only hit, and plan 43-03 rewrites that script. `key.rs` and `metadata.rs` name no deleted type. The users of `slicefs-traits` are `metadata`, `slicefs`, `slicefs-cli` and `prolly-bench`; they import only `key` and `metadata` items, so nothing of those two modules is deleted.

Acceptance checks after the delete:

| Check | Result |
|---|---|
| `test -d crates/cas-local` | exit 1 |
| `grep -c cas-local Cargo.toml` | 0 |
| `grep -c 'name = "cas-local"' Cargo.lock` | 0 |
| `fastbloom` in `Cargo.toml` and `Cargo.lock` | 0 and 0 |
| `ls crates/slicefs-traits/src` | `key.rs lib.rs metadata.rs` |
| `grep -rnE 'BlockStore\|DedupIndex\|ContentHasher\|ChunkHash\|CasError' crates benchmarks \| wc -l` | 0 |
| `grep -cE 'cas-local\|BlockStore\|DedupIndex' README.md` | 0 |

## Gates

All gates ran on the code head `58e67ba9`. The later commits change only this SUMMARY.

| Gate | Command | Result |
|---|---|---|
| Build | `cargo build --workspace --all-targets` | exit 0 |
| Host tests | `cargo test --workspace` | exit 0; 145 `test result: ok` lines, 0 failed |
| Locked build | `cargo build --locked` | exit 0 |
| Docker Linux tests and FUSE smoke | `scripts/docker-linux-test/run.sh all` | exit 0; 146 `test result: ok` lines, 0 failed |
| Coverage | `scripts/safety/coverage.sh` (it runs `run.sh coverage`) | exit 0; `result=ok`, 145 `test result: ok` lines, 0 failed |
| Clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Clippy, s3 | `cargo +1.100.0 clippy -p slicefs --all-targets --features s3 -- -D warnings`, same for `-p slicefs-cli` | exit 0, exit 0 |
| Safety clippy | `scripts/safety/clippy.sh` | exit 0; `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=137 result=ok` |
| Daemon has no S3 crate | `scripts/storage-s3/check-daemon.sh` | exit 0 |
| README | `docs-check.py pages README.md` | `pages: ok` (also `ok` on the base) |

The first coverage run failed. It ran at the same time as the host test run, and three timed lease tests of `crates/slicefs-cli/tests/lease_tests.rs` went over their time (`a_same_host_remount_after_a_kill_is_fast`, `a_remount_after_a_kill_needs_no_machine_id`, `a_restart_with_a_configured_machine_id_is_taken_after_one_renew`; 3.8 s to 4.1 s). That is the load flake of issue #332. No bound was changed. The second run, with nothing else on the machine, passed with no failure.

Coverage before (43-01, at `75ab4494`):

```
COVERAGE tests workspace=95.18 cas-local=98.42 chunk-store=96.16 metadata=96.08 object-core=95.97 prolly=97.69 slicefs=93.72 slicefs-cli=92.63 slicefs-traits=100.00 storage=98.19 storage-cli=89.73 storage-engine=96.01 storage-s3=94.33 fuse_callbacks=84.79
COVERAGE floor=95.00 result=ok
```

Coverage after (this plan, at `58e67ba9`):

```
COVERAGE tests workspace=95.12 chunk-store=96.16 metadata=96.08 object-core=95.97 prolly=97.69 slicefs=93.73 slicefs-cli=92.63 slicefs-traits=100.00 storage=98.19 storage-cli=89.73 storage-engine=96.01 storage-s3=94.33 fuse_callbacks=84.79
COVERAGE floor=95.00 result=ok
COVERAGE merged workspace=95.12 fuse_callbacks=84.90
```

The delete lowered the workspace number by 0.06 points. It stays above the floor, so this plan adds no test. The floor file is not changed.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| README.md | paragraph | yes | ok |

The changed comment is in a fenced block. `same-facts` of the whole file compares fenced blocks byte for byte, so it fails on any af:plain change in a fence. The check was run on the comment as prose: the draft "Metadata trait contracts (`MetadataStore`, `MetaError`, `InodeMeta`, `DirEntry`) and `ObjectKey`" against the final "The metadata traits (`MetadataStore`, `MetaError`, `InodeMeta`, `DirEntry`) and `ObjectKey`" gives `same-facts: ok`. For that check the type names have backticks, so `same-facts` compares them as spans; the README line has no backticks. Both lines name the same five types. The file-level `same-facts` (draft README against final README) fails with "the fenced blocks are not the same sequence".

## Deviations from Plan

1. **No merge (user rule).** The PR is not merged and the worktree is not removed: the user merges. No `gh run rerun` (user rule).
2. **Branch name.** The branch `chore/43-02-dead-code` is the name of the plan and the user. It is not in the `agent-*` namespace of the executor defaults.
3. **Clippy toolchain.** The user asked for `cargo +1.100.0 clippy`. The plan asked for `scripts/safety/clippy.sh`. Both ran.
4. **same-facts of a fenced line.** The file-level `same-facts` of `README.md` fails, because the changed line is in a fenced block. The `ok` in the af:plain table comes from the check of the line as prose (see the af:plain section). The owner decides if that is enough.
5. **More packages left the lock file.** The plan named `cas-local` and `fastbloom`. `libm` and `siphasher` were only dependencies of `fastbloom`, so cargo removed them too. No package was added or changed.

## Known Stubs

None.

## Commits

- `9d3fb774` chore(43-02): delete the dead cas-local crate and the dead CAS traits
- `58e67ba9` docs(43-02): README repo layout without the dead crate and traits

## Self-Check: PASSED

- `crates/cas-local` does not exist; `crates/slicefs-traits/src` has `key.rs lib.rs metadata.rs`.
- `9d3fb774` and `58e67ba9` are on the branch.
