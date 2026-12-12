---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 03
subsystem: planning / store format decisions
tags: [owner-decision, OBJ-08, retention, pack-key, snapshot-object, tiers]
status: complete
requires: []
provides:
  - "owner answers of the four Phase 48 one-way questions as fixed decision lines"
  - "approved text of OBJ-01, OBJ-02, OBJ-08 and Phase 48 success criteria 2 and 3 (PR #507)"
affects: [48-05, 48-06, 48-07, 48-08, 48-09, 48-10, 48-11, 48-12, 48-13, 48-14, 48-15, 48-16]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - .planning/REQUIREMENTS.md (in PR #507)
    - .planning/ROADMAP.md (in PR #507)
key-decisions:
  - "Retention O1 Freeze (owner: safe path, mind GC compatibility with a decentralized model)"
  - "Pack key variant B; large chunk = one-entry pack; snapshot objects carry an origin"
  - "Snapshot metadata object only for seed, tag and explicit snapshot"
  - "Three size classes, large_object_min 1 MiB"
  - "D-17 list accepted; format number 10 to 11 is a number change, not the #156 freeze"
metrics:
  completed: 2026-12-11
actuals:
  tokens: 3632
  tasks: 3
  commits: 1
plan_head_before: 1029cf83
plan_head_after: 7fabe9ec685cbd8aec947fa01a858f1b2f4b9498
---

# Phase 48 Plan 03: Owner decisions for the remote store layout Summary

The owner fixed the four one-way questions of Phase 48 on 2026-12-11: O1 Freeze retention, pack key variant B with one-entry packs for large chunks, a snapshot metadata object only for seed/tag/explicit snapshot, and three size classes with `large_object_min` 1 MiB. All answers follow the recommendations, so no plan is re-planned.

## Owner answers (2026-12-11, given to the orchestrator in chat)

1. Retention (OBJ-08), owner verbatim: "Choose safe path. Mind potential GC compatibility with decentralized model."
   Interpretation by the orchestrator: O1 Freeze. A pack named by a kept snapshot stays whole; GC never moves or rewrites it. Reasons: the crash-safety proof of the collector does not change (no new swap or redirect path); packs stay immutable and content-addressed, so peers in a future decentralized model can hold and verify them with no `moved/` redirect records to coordinate; O1 can later grow into O4 (hybrid by live ratio) with no format change. O2 and O3 are rejected because they add mutable or coordinated state. The #281 comment invites the owner to object before plan 48-05 merges.
2. Which commits write a full snapshot metadata object: "only seed, tag and an explicit --snapshot" (recommended). OBJ-02 and criterion 3 reworded.
3. Size classes: "three classes" (small packs; nodes packed by kind; one-entry pack only from `large_object_min`, 1 MiB) (recommended). OBJ-01 and criterion 2 reworded.
4. "Accept all" recommended points: pack key = hash of the whole pack, writer id and number inside the pack (a 412 on a pack is an error); snapshot objects carry an origin (writer id and number); one metadata object per snapshot even at 1B files; node bytes stored twice accepted; format bump 10 to 11 as a number, not the #156 freeze.

## Decision lines

decision retention = O1
decision pack-key = B
decision large-chunk = one-entry-pack
decision snapshot-object = seed-tag-snapshot
decision tiers = three-class
decision large_object_min = 1 MiB
decision d17 = accepted

replan = none
wording = OBJ-02 and criterion 3, OBJ-01 and criterion 2, OBJ-08 (done in PR #507)

## Links

- Decision record on #281 (questions, options, answers, decision lines): https://github.com/o2alexanderfedin/slicefs/issues/281#issuecomment-7641648153
- Wording PR into develop: https://github.com/o2alexanderfedin/slicefs/pull/507 (head 7fabe9ec685cbd8aec947fa01a858f1b2f4b9498, not merged)

## Wording changes (PR #507)

| Item | New text |
|---|---|
| OBJ-08 | adds "Decided 2026-12-11: O1 Freeze. A pack stays whole while a kept snapshot names it; the collector never moves or rewrites it." Box stays open, row stays Pending (48-05 writes the design doc). |
| OBJ-01, criterion 2 | "larger files keep one object per chunk" becomes "A chunk of at least `large_object_min` (default 1 MiB) keeps one object (a one-entry pack); smaller chunks go into packs." |
| OBJ-02, criterion 3 | "Each snapshot has one metadata object" becomes "A seed, a tag and an explicit snapshot (`slicefs root commit --snapshot`) each have one metadata object", plus "A timed branch commit writes only its changed nodes, into packs by object kind." |

Left as is (not in the approved scope): criterion 1, the Phase 48 goal line, the Phase 48 one-line summary in the phase list ("one metadata object with a location table per snapshot"), and "BLAKE3 of the pack" (still true under variant B: the hash covers the whole pack).

## Deviations from Plan

1. **Brief and answer folded into one #281 comment.** Task 1 (the question brief) was never posted; the owner answered in chat first. One comment now holds the four question sections with their option tables, the answers, the D-17 list, the two consequences ("stored twice", snapshot origin) and the decision lines. The Task 1 and Task 3 greps both pass on it (4 headings; `decision pack-key = `, `stored twice`, `decision retention = ` each found).
2. **REQUIREMENTS.md and ROADMAP.md edited by the executor**, against plan rule 1 and the "no repo file changed" check, on the orchestrator's explicit instruction, in PR #507 (worktree `../slicefs-48-03`, branch `feature/48-03-owner-decisions`).
3. **Plan verify command fixed in use.** `gh issue view 281 --comments --json comments` fails on the installed gh ("specify only one of --comments or --json"); the check ran as `gh issue view 281 --json comments --jq '.comments[-1].body'`.
4. GSD state updates (STATE.md, ROADMAP progress, requirements mark-complete) were not run: the exec rules forbid `.planning` edits in the main checkout except this SUMMARY, and OBJ-08 is complete only after plan 48-05.

## Self-Check: PASSED

- 7 decision lines, one `replan = ` line, one `wording = ` line in this file
- PR #507 exists, head 7fabe9ec is on origin/feature/48-03-owner-decisions
- #281 comment 7641648153 reads back with the same decision lines
