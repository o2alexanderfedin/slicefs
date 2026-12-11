---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 03
status: complete
pr: 447
merged: 2026-12-11
requirements: [REL-01, REL-02, REL-03]
---

# 50-03 SUMMARY: macOS universal binary

Merged as PR #447 (merge commit `5407c552`). This SUMMARY was written after the merge, from the commits of the PR.

## What was done

- `scripts/release/macos-check.sh` (new, 122 lines): checks of the macOS binary, with a self-test that was written first (`21eac773`).
- `.github/workflows/release-macos.yml`: native builds on arm64 and x86_64, joined with `lipo`; `lipo` and `otool` checks of the universal binary (`bcd3fc2c`, #179).
- An x86_64 test of the universal binary, and an FSKit mount smoke that is reported but is not a required gate (`16f489f3`, #183).
- A temporary commit made the mount-smoke summary step fail on purpose, to show that the report works. It was reverted in the same PR (`4c8ab024`, `2254d072`).

## Notes

- The binary is not signed (#191 is deferred to 2027-11-18).
- The macOS archive is used by the release dry run of plan 50-05 (PR #456).
