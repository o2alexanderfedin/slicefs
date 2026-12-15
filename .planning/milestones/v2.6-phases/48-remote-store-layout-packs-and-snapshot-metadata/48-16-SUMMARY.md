---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 16
subsystem: design and user docs
status: complete
tags: [OBJ-01, OBJ-02, OBJ-08, D-03, D-05, D-06, D-09, D-12, D-18, format-11, docs]
requires: [48-03, 48-05, 48-15]
provides:
  - "docs/design/store-format.md: ## Store format 11, Changes from format 10, Pack tail, Snapshot object bytes, Records, 164-byte root record"
  - "docs/user/upgrade.md: format 11, M2 text for a format 10 store"
affects: [49]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - docs/design/store-format.md
    - docs/design/chunk-store.md
    - docs/design/storage-many-writers.md
    - docs/design/refs.md
    - docs/design/metadata-maps.md
    - docs/design/limits.md
    - docs/user/limits.md
    - docs/user/upgrade.md
    - docs/user/README.md
    - README.md
key-decisions:
  - "Heading '### Format 10 names' renamed '### Old names' (no inbound anchor); '## The five trees' renamed '## The four trees' (no inbound anchor)"
  - "Phase 25 scale table kept as history with its refcounts row; a line adds the four-map sum 12,488,589 from the same measurement"
  - "The #531 exception is written on both pages (store-format.md Retention, storage-many-writers.md Where objects are found)"
  - "PR body: Fixes #419, Part of #281, Part of #165"
pr: 534
metrics:
  duration: "about 75 min"
  completed: 2026-12-12
estimate:
  tokens: 95000
actuals:
  tokens: 19400    # 77715 chars / 4 of git diff plan_head_before..plan_head_after
  tasks: 3
  commits: 4
plan_head_before: f03cfe368ec476b02e87bfb177fe4ac529b46c4e
plan_head_after: 07e7ac1b58620cf272acce0a1a231e6776ee9a77
---

# Phase 48 Plan 16: Docs for store format 11 Summary

The design and user pages describe store format 11 as built on `develop` (f03cfe36): the header `slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)`, byte tables of the pack tail, the snapshot object and the engine records copied from the code, four metadata maps with a 164-byte root record, rehash with new snapshot objects, the lean writer order, and the #531 exception.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/534 (head 07e7ac1b, base develop, not merged; head contains origin/develop f03cfe36). `gh pr checks 534` at the last look: Linux, macOS and Release scripts pending (not waited for).
- No crash run (docs only).

## Commits

| Task | Hash | Message |
|------|------|---------|
| 1 | ab05bffc | docs(48-16): store-format.md for format 11: header, root record, four maps |
| 2 | c4c3c73f | docs(48-16): format 11 byte tables, rehash and the writers page |
| 3 | b0f0af55 | docs(48-16): format 11 in the user and design pages |
| review | 07e7ac1b | docs(48-16): fix format 11 facts in refs and limits; af:plain pass |

## Fixes (all tasks)

Notes of the 48-15 SUMMARY, each covered:

- `store-format.md` "Per-medium parts": `lock-snap`, `temp/<hex>.part`, `temp/snap-<hex>.part` added; `.new` packs described; a snapshot object has no `.new` name.
- `store-format.md` stale texts removed: "does not write them yet", "Format 10 names" (now "Old names", past tense), "does not use them yet" (retention section).
- `store-format.md` `Gc` byte table with the two snapshot lists after `doomed`; the note that a format 10 `gc/state` does not parse.
- `store-format.md` snapshot object byte tables (head, entries, index, roots, tail) from `snapshot.rs`.
- `store-format.md` count-table lines of the 48-18 list: the `REFCOUNTS` bullet (:154), the layout text (:868, :880), the root record (:987), the kinds table (:1205, :1207). The Phase 25 research lines stay as history.
- `small_object_max`: the classes table and text name the `Tuning` fields (`small_object_max`, `large_object_min`, `small_pack_bytes`, `pack_bytes`) and the chunk store rule.
- `storage-many-writers.md`: the engine writes snapshot objects (`snap_make`); new "A lean writer" order (lease, `gc/state`, map from location tables, table read at the first hit in a pack, no lock held); `snap/` and `moved/` rows in the store table; `gc/state` row names the snapshot lists; the #531 exception.
- `docs/user/upgrade.md`: format 11; the M2 text for a format 10 store (quoted from `msg_older`); the newer-format text with 11. M19 and the M9 reasons are quoted only in `store-format.md`; they say 11 there.
- `docs/user/README.md`: `Store format     : 11`; rehash example without the stale count line. `refcount_distribution` kept: `stats.rs` still produces it (content sharing, not the count table).
- `chunk-store.md` "Rehash": new packs and new snapshot objects under the new hash; a copied tag gets a new snapshot object, a pin or a branch does not; no `pack/` or `snap/` name of the source stays. Count rows, the count sort RAM and the stale line removed; the snapshot build buffers (`Tuning::snapshot`) named.
- `metadata-maps.md`, both `limits.md`: four maps; `metadata-maps.md` has no `refcount`.
- `refs.md`: format 11; directory layout `pack/<h2>/<hex>`, `snap/<h2>/<hex>`, `lock-snap`, temp parts; `moved/` key = pack `<hex>`; `snap` field of the commit; `gc/state` lists; pointer to store-format.md layout.
- `docs/design/limits.md`: root record 164 bytes (`root_rec::SIZE`); new rows small pack (8 MiB default) and snapshot object (5 TiB, `MAX_SNAP`).
- `docs/user/limits.md`, root `README.md`: format 11.
- `store-format.md` snapshot entries: node kind = object kind of the node; location kind = stored form (0 / 1 zstd).
- `store-format.md` Kept snapshots: a live commit also includes a `Committing` tag of a lease (from `collect.rs` roots, 48-12).

## Facts that differed from the code

1. Snapshot location entry: page said 45 bytes (two places); code `LOC_ENTRY` = 50.
2. Snapshot head: page said it holds "the counts"; the counts are in the tail (head = magic, format, tag, page size, zeros).
3. Tree nodes: page said they go "into packs by object kind"; `Writer::put_as` sends every node to an ordinary pack (classes are only small / ordinary / large).
4. Object class "large": page said "chunks"; the code classes any object by raw size (`n >= large_object_min`).
5. "Store layout (format 11)", "Pack retention" and storage-many-writers.md said the build does not write the format 11 names, rules and snapshot objects yet.
6. "Kept snapshots" listed tag, hold and branch head only; the collector also counts a lease `committing` commit (`collect.rs` `of_leases`).
7. `refs.md` gave the format 10 layout `pack/<writer>/<pack>`, no `snap/`, no `lock-snap`, and a `moved/` key as an encoded pack name; its commit table had no `snap`.
8. `docs/design/limits.md` gave a root record of 197 bytes (code: 164).

## Deviations from Plan

1. **Root `README.md`** changed (outside `files_modified`): it said "writes stores of format 10 only". Must-have "every page that says the current format is 10 says 11".
2. **Branch name** `feature/48-16-format-11-docs` (owner rule and plan) is outside the executor's `agent-*` allow-list; commits made there by the owner rule.
3. **Headings renamed:** "Format 10 names" -> "Old names", "The five trees" -> "The four trees"; `inbound` found no link to either anchor.
4. **New subsections** in store-format.md: "Changes from format 10", "Pack tail", "Snapshot object bytes" (level 4), "Records".
5. **af:plain:** the writing-plainly (STE) rules were applied while drafting (tasks 1 to 3; there `same-facts` compared the saved draft with an identical final). A second af:plain pass on the added prose of `store-format.md`, `storage-many-writers.md`, `chunk-store.md` and `upgrade.md` was made after review (07e7ac1b: `-ing` form removed, "does not get lost" -> "is not lost", "A miss of the map" rewritten, part-file sentence split). `same-facts <task commit> <final>`: ok for chunk-store, storage-many-writers, upgrade; store-format, refs and limits report only the intended fact fixes of 07e7ac1b (numbers 8 and 10 of "Formats 8 to 10"; the refs layout fence; 197). The other pages (metadata-maps, user limits, user README, README) changed a number or lost a row in Task 3, so same-facts against the original is not meaningful there.
6. **GSD state steps skipped** per the owner rules: no STATE.md, ROADMAP.md, REQUIREMENTS.md, windows ledger or docs commit; this SUMMARY is in the main checkout and not committed.

## Verification

- `python3 -I scripts/docs-check.py pages` on all 10 changed pages: `pages: ok` (baseline before edits: ok).
- `inbound` on `store-format.md`, `storage-many-writers.md`, `metadata-maps.md`, `upgrade.md`: `inbound: ok`.
- `same-facts <draft> <final>` on each changed page: ok.
- Tracer (Task 1) verify re-run after its commit: `pages: ok`, `inbound: ok`.
- After 07e7ac1b: `pages` and `inbound` on all 10 pages ok; `git diff f03cfe36 HEAD -- docs/design/store-format.md | grep '^[-+].*decision '` prints nothing (the seven decision lines of #281 are unchanged).
- Acceptance greps: `^## Store format 11` 1; `REFCOUNTS` 0; `snapshot object` in chunk-store.md 4; `Stale refcount` in chunk-store.md 0 and in docs/user/README.md 0; `origin` in store-format.md 11; `format 11` in upgrade.md >= 1; `refcount` in metadata-maps.md 0; the format-10-only grep over refs/limits/user limits/upgrade 0; PR count 1; `git merge-base --is-ancestor origin/develop HEAD` exit 0.
- No code changed: no cargo test, no clippy.sh, no storage-inventory gate, no crash run.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-format.md | changed | yes | ok |
| docs/design/chunk-store.md | changed | yes | ok |
| docs/design/storage-many-writers.md | changed | yes | ok |
| docs/design/refs.md | changed | yes | ok |
| docs/design/metadata-maps.md | changed | yes | ok |
| docs/design/limits.md | changed | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/user/upgrade.md | changed | yes | ok |
| docs/user/README.md | changed | yes | ok |
| README.md | changed | yes | ok |
| PR #534 body | new | yes | n/a |

## Known Stubs

None.

## Issues filed

None. No flake seen (no tests run).

## Self-Check: PASSED

- FOUND: ab05bffc, c4c3c73f, b0f0af55 (ancestors of the pushed head 07e7ac1b)
- FOUND: `## Store format 11` in docs/design/store-format.md on the branch
- FOUND: 07e7ac1b (pushed head)
- PR #534 open into develop
