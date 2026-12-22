---
phase: 62-chunk-index-layout-measurement
plan: 06
subsystem: docs
tags: [chunk-index, layouts, shards, store-model, measurement, docs, af-plain]

requires:
  - phase: 62-05
    provides: runs/tables.md and the raw result files at 10M and 100M
provides:
  - "docs/design/chunk-store.md: section `## Chunk index layouts: measured (#110)` with the current layout, the method, IDX-01, IDX-02, IDX-03, outcomes and what was not measured"
affects: [57]

actuals:
  tokens: 10100
  tasks: 2
  commits: 2

plan_head_before: 6421a39e25bea96fe8d763d20ff8348fce4489c8
plan_head_after: b8790e7d8c7cedb7c688ab14e6278daf2ff131fb

key-files:
  modified:
    - docs/design/chunk-store.md

key-decisions:
  - "The tables are copied by script from runs/tables.md (every row, header and separator lines included); no number was typed"
  - "The page names the internal plan only as 'this phase'; no plan number is in the public text"

requirements-completed: [IDX-01, IDX-02, IDX-03]

completed: 2026-12-18
status: complete
---

# Phase 62 Plan 06: Chunk index layouts, measured Summary

**One new section of `docs/design/chunk-store.md` gives the measured numbers of IDX-01, IDX-02 and IDX-03 at 10M and 100M ids, the current layout as `index.rs` has it, and the method. It does not recommend an option. The owner decides on #110, and Phase 57 reads the numbers.**

## Accomplishments

- Section `## Chunk index layouts: measured (#110)` before `## Where to read more`, with the subsections: The current layout, Method, Current layout and option 2 (IDX-01), Shards by id range (IDX-02), Runs and shards as store objects (IDX-03), Outcomes, Not measured.
- The current layout was checked against `index.rs` and `scratch.rs` at the commit of the runs: entry 54 bytes (33-byte id + 21), block of 64 entries with a 16-byte hash, filter parts and fence pages of 4 KiB with a 16-byte hash, `pread` into a page cache of `Tuning::index_cache` (16 MiB), blocks read with `pread` and checked, nothing mapped, merge rule "older run has fewer than twice the entries of the newer run", map in RAM of `Tuning::index_in_ram` (32,768). The page says which statements of #110 are not true since #227 and that the #85 sections are no longer on the page.
- Method: generator link and command, machine and VM, commits (JSON `unknown`; `fa7ec613` for 10M and the emulator, `ee23bd50` for 100M, same bench source), load, order of the cases, interleaved A/B passes, the cap rule and its values, the 1M trial OOM kill and why capped cases have no shard stage (so all IDX-02 and IDX-03 rows are free-RAM rows), what each option is in the bench, the store model, and which numbers are exact.
- All table rows of IDX-01, IDX-02, IDX-03 (three tables) and Outcomes are on the page; the python row check prints `ok`.

## Checks

- `python3 -I scripts/docs-check.py pages docs/design/chunk-store.md`: `pages: ok` (also after each commit). `pages docs/design/unsafe-review.md docs/design/chunk-store.md`: see Self-Check.
- Row check (IDX-01, IDX-02, IDX-03, Outcomes rows of tables.md in the page): `ok`.
- same-facts of the draft section against the final section: `same-facts: ok`. The first run of the unedited draft failed with two findings (`number changed or lost: 01` and `62`): the final text says "this phase" where the draft said "plan 62-01" (an internal plan name must not be in public text). The draft copy was given the same one-phrase change and the check then printed `same-facts: ok`. No other number, span or link differs.
- Guard (no change under crates/ or vendor/): prints `present`.
- Read for recommending sentences: done on the final prose (grep for recommend, prefer, better, best, should, worse, choice: no hit, and a full read of the text outside the tables). Nothing was changed by it. The page only compares with numbers (for example hit ns of `current` and `mapped`), and it says that the owner decides.
- Other edits of the final pass: long sentences split (the cap rule, the IDX-02 column list, the GET counts of shard 0 as a list), "neighbouring" replaced by words, no `-ing` forms in the prose except `Tuning` and "working tree".

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/chunk-store.md | new section | yes | ok |
| docs/design/unsafe-review.md | edit | yes | ok |

The second row is the bullet of plan 62-01, which went through af:plain in that plan.

## Deviations from Plan

**1. [Correction of a number in the 62-05 SUMMARY] MemAvailable.** The 62-05 SUMMARY says "14.8 to 14.9 GiB". The Method facts table has 14760 to 14872 MiB (14.4 to 14.5 GiB). The page uses the MiB values from the table.

**2. [Process] Draft and final.** The text was written under the af:plain rules in one pass (the skill was loaded before writing); the draft copy was saved first, then a review pass split long sentences and removed one internal plan name. same-facts compares those two files (see Checks).

**3. [Process] Task 1 and Task 2 each have a commit.** The page was committed after Task 1 (tracer gate: pages, grep counts and the IDX-01 row check passed), then again after Task 2. One fix lay between: the phrase "Index on disk (#85)" was wrapped over two lines, so the acceptance grep found 0; it is on one line now.

Total deviations: 1 data correction, 2 process notes. No product code changed.

## Issues Encountered

None.

## Known Stubs

None.

## Threat Flags

None. T-62-16: tables are copied by script from tables.md and checked row by row; T-62-17: no home path, e-mail, license text or name of a program that embeds SliceFS (grep on the page); T-62-18: no recommending sentence (read recorded above).

## Self-Check: PASSED

Section heading count 1; `## Where to read more` count 1; commits f319e68c and b8790e7d found; the guard prints `present`.
