---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 05
subsystem: docs (store format, many writers)
tags: [OBJ-08, retention, pack-key, snapshot-object, format-11]
status: complete
requires: [48-02, 48-03]
provides:
  - "the 7 owner decision lines in docs/design/store-format.md (code spans, one per line)"
  - "the O1 retention rule, pack keys, the 412 rule, object classes and the snapshot object overview in the design docs"
affects: [48-07, 48-08, 48-09, 48-10, 48-11, 48-12, 48-13, 48-14, 48-15, 48-16]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified: [docs/design/store-format.md, docs/design/storage-many-writers.md]
key-decisions:
  - "O1 freeze covers only packs that a kept snapshot names; other packs keep the format 10 copy and moved/ rules (from RESEARCH: the collector skips pick for snapshot-named packs)"
  - "One 412 wording on both pages: own mark read back = own request landed; any other 412 on a pack or snap key is an error"
  - "One term, 'kept snapshot', defined once on each page"
pr: 508
completed: 2026-12-11
actuals:
  tokens: 9000
  tasks: 2
  commits: 2
plan_head_before: ba86db1e
plan_head_after: ee2fcfd0868d86ac588b61bb635dbe268a7d7687
---

# Phase 48 Plan 05: Pack retention and the format 11 rules in the design docs Summary

The owner answers of plan 48-03 are in the design docs: `store-format.md` has the 7 decision lines, the O1 Freeze retention rule, pack keys (variant B, a 412 on a pack is an error), three object classes, which commits write a snapshot object and the snapshot object overview; `storage-many-writers.md` has the format 11 notes for words, keys, the 412 rule, collect, the proof, lookup and costs. The provisional status line of "Store layout (format 11)" is gone.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/508 (head ee2fcfd0868d86ac588b61bb635dbe268a7d7687, base develop, not merged)
- #281 comment: https://github.com/o2alexanderfedin/slicefs/issues/281#issuecomment-7642547173

## Commits

- efe90f25 docs(48-05): pack retention and the format 11 rules (OBJ-08)
- ee2fcfd0 docs(48-05): keys, the 412 rule and collect for format 11

## Decision lines as written (store-format.md)

- `decision retention = O1`
- `decision pack-key = B`
- `decision large-chunk = one-entry-pack`
- `decision snapshot-object = seed-tag-snapshot`
- `decision tiers = three-class`
- `decision large_object_min = 1 MiB`
- `decision d17 = accepted`

replan = none (all answers are the recommendations; the layout names stay, so the status line was removed)

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-format.md | changed | yes | ok |
| docs/design/storage-many-writers.md | changed | yes | ok |

## Checks

- `python3 -I scripts/docs-check.py pages docs/design/store-format.md docs/design/storage-many-writers.md`: `pages: ok`
- `same-facts <draft page> <final page>`: `ok` for both pages (draft = full page with the raw text, so the fenced blocks match)
- Decision-line loop, run with the absolute path of the 48-03 SUMMARY in the main checkout (the file is not in the worktree, so the relative path would pass with 0 lines): 7 lines checked, none missing
- store-format.md greps: `^## Pack retention and the format 11 rules` 1, `^Status: provisional` 0, `decision retention = ` 1, `retention` (case-insensitive) 6, `checkpoint` 0
- storage-many-writers.md greps: `If-None-Match` 1, `snap/` 1, `retention` 1, `checkpoint` 0
- `gh pr list --head feature/48-05-retention-doc --base develop --json number --jq length`: 1
- `git merge-base --is-ancestor origin/develop HEAD`: 0 after the push
- No crates/ change: no cargo test, storage-inventory gate or clippy needed

## Deviations from Plan

1. **Freeze scope stated explicitly.** The page says that a pack no kept snapshot names keeps the format 10 rules (copy of live objects, `moved/` record). The decision text only covers snapshot-named packs; the scope comes from RESEARCH ("collector skips `pick` for them") and the kept `moved/` space of the layout.
2. **412 wording.** The plan text says "a 412 on its own earlier try is a success". The pages say: after an unclear answer the writer reads its mark back; its own mark = its own request landed; any other 412 is an error. This matches `put_pack` (`crates/storage-s3/src/shared.rs`, `look_pack`, `Found::Mine`) and `write_pack` (new number after an unclear answer).
3. **Location table lists every packed object, nodes too**, as on #281 (RESEARCH said small objects only; #281 wins).
4. **The `pack/<h2>/<hex>` table row** of the layout section said the pack kinds wait for the owner; it now names the three classes.
5. The decision lines of `d17` are explained in plain words from the "accepted with no objection" list of #281; no plan or D-numbers are on the pages.
6. GSD state updates (STATE.md, ROADMAP progress, requirements mark-complete) not run: the exec rules forbid `.planning` edits in the main checkout except this SUMMARY.

## Open points (not in this plan)

- `storage-many-writers.md` "A local directory" argues from "each writer has a directory of its own". In format 11 `pack/<h2>/` is shared by all writers, so that section needs a review in the directory-layout plan.
- `small_object_max` is named on the page (from #281) but is not a `Tuning` field yet.

## Known Stubs

None.

## Self-Check: PASSED

- docs/design/store-format.md and docs/design/storage-many-writers.md changed on the PR head (FOUND)
- commits efe90f25 and ee2fcfd0 are ancestors of the PR head (FOUND)
- PR #508 open into develop; #281 comment 7642547173 posted
