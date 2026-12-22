---
phase: 57-branch-open-at-scale
plan: 03
subsystem: cli-docs
tags: [chunk-profile, help-text, docs, large-chunks, bopen-04]

requires: []
provides:
  - "the large-chunk rule in the long help of `--chunk-profile` on `store create`, `mount` and `rehash`"
  - "a test that renders the three long helps and finds the rule"
  - "the same rule, with the same numbers, in docs/user/README.md and docs/user/limits.md"
affects: [59]

actuals:
  tokens: 2200
  tasks: 2
  commits: 2

plan_head_before: 2d496ce92119b25ddfea620e721b0b98e0d8f799
plan_head_after: 4167a321d1cb59211bc05732373b67dcf1cdb957

tech-stack:
  added: []
  patterns: ["a help test that flattens white space before it matches, so line wrap cannot hide the phrase"]

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/cli.rs
    - docs/user/README.md
    - docs/user/limits.md

key-decisions:
  - "The rule has three sentences: the class rule (1 MiB (1024 KiB) or more), the MIN case (one object for each chunk) and the AVG/MAX case (one object for some chunks). All three are facts of `large_object_min = 1 << 20` (store.rs:331, writer.rs:976-981)."
  - "On `mount`, the first paragraph of the doc comment (the short help) is unchanged; the rule is a second paragraph in the long help."

requirements-completed: [BOPEN-04]

status: complete
---

# Phase 57 Plan 03: `--chunk-profile` help and docs Summary

The long help of `--chunk-profile` (`store create`, `mount`, `rehash`) and the two user pages now say: each chunk of 1 MiB (1024 KiB) or more goes into its own object; a profile with a MIN of 1024 or more gives one object for each chunk; a profile with an AVG or MAX of 1024 or more gives one object for some chunks.

Text only. No flag, default or value parser changed. The text states no claim on speed: BOPEN-05 (the first-commit gap, 57-02) is not met yet, and part 2 comes in 57-07.

## What changed

| Where | Change |
|---|---|
| `crates/slicefs-cli/src/cli.rs` | Rule added as a second paragraph of the doc comment of `chunk_profile` on `Mount`, `Rehash` and `Store Create` (3 sites). New test `chunk_profile_help_states_the_large_chunk_rule`. |
| `docs/user/README.md` line 36 | The `--chunk-profile` bullet of `store create` has the rule and the effect (many more objects than the default profile for the same data). One bullet. |
| `docs/user/limits.md` line 130 | The row "Chunk sizes (FastCDC)" has the rule. |

The help sentences went through af:plain in Task 1. The af:plain text was used as it came back, then applied to the three doc comments and to the two pages. `cli.rs` is not a page and has no row below.

## Checks

- `cargo test -q -p slicefs-cli --lib -- cli::tests::chunk_profile_help_states_the_large_chunk_rule cli::tests::test_chunk_profile_flag`: 2 passed, 0 failed.
- `slicefs store create --help | grep -c "1024 KiB"` prints 1. `slicefs mount --help` shows the second paragraph under `--chunk-profile`.
- `grep -c "1 MiB (1024 KiB) or more" crates/slicefs-cli/src/cli.rs` prints 4; `docs/user/README.md` 1; `docs/user/limits.md` 1.
- `python3 -I scripts/docs-check.py same-facts` (draft against final, each page):
  - README bullet: `same-facts: ok`
  - limits row: `same-facts: ok`
- `python3 -I scripts/docs-check.py pages docs/user/README.md docs/user/limits.md`: `pages: ok`
- `python3 -I scripts/docs-check.py summary .planning/phases/57-branch-open-at-scale/57-03-SUMMARY.md origin/develop`: `summary: ok`

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/README.md | edit | yes | ok |
| docs/user/limits.md | edit | yes | ok |
| docs/design/store-index.md | new (plan 57-01) | yes | ok |

The row of `docs/design/store-index.md` is the row of plan 57-01 (its SUMMARY has the same row and the same-facts run). The page is not changed in this plan; it is on the branch diff only. Plan 57-11 writes the final rows for all pages.

## Deviations from Plan

None - plan executed as written. One process note: the first run of this plan ended after the af:plain call and returned a draft; the coordinator asked to continue, and the work was done after that.

## Known Stubs

None.

## Threat Flags

None. Text and one test; no new surface (T-57-07, T-57-08 mitigated: one phrase in all places, a help test, `docs-check pages` passes).

## Self-Check: PASSED

Found: commits 655164ed and 4167a321; `crates/slicefs-cli/src/cli.rs`, `docs/user/README.md`, `docs/user/limits.md`.
