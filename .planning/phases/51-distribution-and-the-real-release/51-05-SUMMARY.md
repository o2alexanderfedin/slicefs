---
phase: 51-distribution-and-the-real-release
plan: 05
subsystem: release
tags: [release, ci, musl, apt, rel-07]
status: complete
requires: []
provides:
  - musl install step of release-linux.yml that reads only the Ubuntu package lists
affects: [51-07, 51-09, 51-10]
key-files:
  modified:
    - .github/workflows/release-linux.yml
decisions:
  - "Refresh only ubuntu.sources (Dir::Etc::sourcelist=/dev/null, Dir::Etc::sourceparts=<temp folder>, APT::Get::List-Cleanup=0); no retry, no longer timeout"
metrics:
  completed: 2026-12-14
actuals:
  tasks: 2
  commits: 1
---

# Phase 51 Plan 05: musl leg reads only the Ubuntu package lists (#462) Summary

Written after the merge by the 51-07 executor, from PR #596. The 51-05 executor wrote no SUMMARY.

## PR

- PR #596 (`fix/462-musl-apt` into `develop`), head `26745d1a`, merged 2026-12-14T06:55:10Z, merge commit `0d711ff7`.
- Commit `720a9a58` `fix(51-05): musl leg refreshes only the Ubuntu package lists` (message has `Fixes #462`), then `26745d1a` (merge of `develop`).
- File: `.github/workflows/release-linux.yml` (+14 -2).

## Cause and fix

The step "Install musl-tools" ran a bare `sudo apt-get update`, which reads every list of the runner. In dry run 48737163843 the list of packages.microsoft.com returned 403, `apt-get update` exited 100, the musl leg failed, and `bench`, `assemble` and `attest` did not run.

The step now prints the names in `/etc/apt/sources.list.d`, stops with a clear error if `ubuntu.sources` is missing, copies `ubuntu.sources` into a temp folder, refreshes only that folder, and installs `musl-tools` with `--no-install-recommends`.

## Tests

- In a `ubuntu:24.04` container with one more list that has no Release file: the bare `apt-get update` exits 100; the new step body exits 0 and installs `musl-gcc`.
- PR runs of `release.yml`: 49226414865 (head `720a9a58`) and 49228718319 (head `26745d1a`), both success. In 49228718319: `linux / linux-x86_64-musl` success, `linux / linux-aarch64-musl` success, `assemble` success; `bench` and `attest` skipped (PR mode).
- `check-workflow.py` on `release.yml` and `scripts/release/selftest.sh`: ok.

## Open

The proof that `bench`, `assemble` and `attest` run green after both musl legs in a full run is the dispatch dry run of plan 51-07 (see 51-07-SUMMARY.md).

## Deviations from Plan

- Branch `fix/462-musl-apt`, not `fix/462-musl-apt-lists`.
- No SUMMARY by the 51-05 executor; this file is a reconstruction from the PR.
