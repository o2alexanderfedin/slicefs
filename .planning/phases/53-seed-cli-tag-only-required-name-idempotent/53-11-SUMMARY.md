---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 11
subsystem: docs
status: complete
tags: [docs, seed, import, store-create, "#622", "#623", af-plain]

requires:
  - "53-03: the #623 texts of seed, the hash-only pass, the seed --tar-view repeat rule"
  - "53-04: import on the #623 rules, store create --format-line, no v2.6.1 warnings, damaged-note error"
  - "53-05: the no-store refusal text, no seed branch path, the removed public wrappers"
provides:
  - "docs/user/README.md: seed and import sections on the new rules (usage with --name, the #623 table, no-store text, repeat cost and scratch, tar-view rule)"
  - "README.md: quick start note and command rows for seed and import"
  - "docs/releases/whats-new.md: section 'Changed: seed and import'"
  - "docs/design/chunk-store.md: section 'The hash-only front'"
affects: [53-12 (composition-root.md names the embed steps that 53-12 makes true in examples/embed.rs)]

actuals:
  tokens: 5800
  tasks: 3
  commits: 5
plan_head_before: 373a4676aaa006377be8c7825e4ffca09ac0b02c
plan_head_after: 58b78e4406f24b8b55288e870a31c517ea3f5ef5

tech-stack:
  added: []
  patterns:
    - "per page: fact edit, DRAFT copy, af:plain pass on the changed sections, same-facts DRAFT FINAL"

key-files:
  created: []
  modified:
    - README.md
    - docs/user/README.md
    - docs/user/install.md
    - docs/releases/whats-new.md
    - docs/user/roots.md
    - docs/user/refs-overview.md
    - docs/user/limits.md
    - docs/design/refs.md
    - docs/design/tar-view.md
    - docs/design/store-format.md
    - docs/design/storage-many-writers.md
    - docs/design/chunk-store.md
    - docs/design/composition-root.md

key-decisions:
  - "The same-tree note and the taken error differ by command: seed and import print 'note: tag N ...' and 'tag N is taken by another tree'; root commit --snapshot and root clone keep 'note: the tag N ...' and NameTaken. The docs split the shared rule and do not replace the text everywhere"
  - "M18 is described as a library check that no CLI command prints now (store create gives its own 'exists with other settings' text); M16 and M22 name only mount"
  - "The user pages name only the scratch folder slicefs-seed in the temporary folder of the system; SeedOptions.scratch is no CLI option"
  - "whats-new.md: the v2.6.1 deprecated-forms section is replaced, and the v2.6.1 Fixes bullet about a seed without --name is removed (false now); the other sections stay for the release owner"

requirements-completed: []
requirements-partial: ["CLI-03 (docs part: the docs and the operator guide show the new commands)"]

duration: 10min (measured from a stamp written after the first reads of the plan, the SUMMARYs and the code; the reads before it are not counted)
completed: 2026-12-15
---

# Phase 53 Plan 11: Docs and the operator guide for store create, seed --name and root clone Summary

The operator guide, the README, the install page, the release notes and nine design and user pages now show the flow `slicefs store create` → `slicefs seed --name` → `slicefs root clone --name <branch>`, the #623 table with its exact texts and exit codes, and the no-store refusal. No page shows a seed with a store-setting flag, a seed with no name, or the old section about deprecated forms.

## What was changed

- **`docs/user/README.md` (the operator guide).** The seed section has the usage line `slicefs seed [OPTIONS] --name <NAME> <STORE> <SOURCE_DIR>`, the statement "Only `slicefs root create` and `slicefs root clone` make a branch", a new subsection "Run the same seed again" with the #623 table (stdout, stderr, exit code, what is written), the no-store text `slicefs seed error: no store at STORE; run slicefs store create STORE`, the repeat cost (reads the whole source again, no writer, no lease, no `dedup-from:` line) and its scratch use, the deleted-name text, the damaged-tag error, and the looser `seed --tar-view` repeat rule. The import section has the same rules with `import` texts, and the stricter view-root rule. The section "Deprecated forms of seed and import" and its two links are gone. The exit-status row 2 names a missing `--name`.
- **`README.md`.** The v2.6.1 paragraph on old forms is replaced by a short note and a link to the seed section. The command rows of `seed` and `import` describe the new rules.
- **`docs/user/install.md`.** The Docker example is `store create`, `seed --name files-1`, `root clone --name main`, with the same image and volume names.
- **`docs/releases/whats-new.md`.** New section "Changed: `seed` and `import`": `--name` necessary (exit 2), no-store refusal, tag only and no effect of `--branch`, the store flags (and the hidden `--format-line`) only on `store create`, the v2.6.1 warnings gone, the #623 table, and "What to change in a script" with the three commands.
- **`docs/user/roots.md`, `refs-overview.md`.** The shared same-tree rule is split: root commands keep `note: the tag N ...`; seed and import have `note: tag N ...` and `tag N is taken by another tree`. Seed and import make only tags. A seed or an import whose name is a live tag takes no lease.
- **`docs/user/limits.md`.** A repeat reads the whole source again and keeps metadata nodes as files in a new folder in `slicefs-seed` until it ends.
- **`docs/design/refs.md`.** The no-name sentence is gone. The section "Names at a commit" has the #623 table, `RefMap::look_tag` before any writer, the hash-only pass, `RefMap::oldest_tag_of_tree`, and the damaged-tag error.
- **`docs/design/tar-view.md`.** The repeat table has one column for `seed --tar-view` and one for `import --tar-view`, and a paragraph that says why the seed check is looser (no file content on the hash-only content front, so no view is built; an import builds its view from the tar bytes and compares view roots).
- **`docs/design/store-format.md`.** The header options are options of `store create` (and its hidden `--format-line`); seed and import refuse a path with no store; the header examples name `store create`; M16 and M22 name `mount` only; M18 is a library check that no command prints now; M20 no longer says "a store with data".
- **`docs/design/chunk-store.md`.** The profile and the hash refusal name `store create`. New section "The hash-only front": `ChunkStore::hash_only`, the `Keep` table, kept objects on host scratch, and the use by the seed repeat (`open::hash_only_fronts`).
- **`docs/design/storage-many-writers.md`.** Snapshot objects: no "last commit of `seed`". A repeat takes no lease and opens no writer.
- **`docs/design/composition-root.md`.** The embed example steps are `store_create::create`, `seed::run_seed_opts`, `roots::clone`; the bare-open list names the store probe and no longer names a branch check of `seed`.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | eb365ea1 | docs(53-11): operator guide, README, install and release notes on the tag-only seed |
| 2 | 69cabeb8 | docs(53-11): refs, limits and tar-view docs on the #623 rules |
| 3 | 7955232c | docs(53-11): store-format, chunk-store, many-writers and composition-root design docs |
| summary | 10fa5744 | docs(53-11): summary of the docs plan for the tag-only seed |
| fix | 58b78e44 | docs(53-11): fix the deleted-name sentence and drop an unsourced size claim |

The `commits: 5` count includes the first summary commit and the fix commit. It does not include the commit that updates this summary.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| README.md | changed | yes | ok |
| docs/user/README.md | changed | yes | ok |
| docs/user/install.md | changed | yes | ok |
| docs/releases/whats-new.md | changed | yes | ok |
| docs/user/roots.md | changed | yes | ok |
| docs/user/refs-overview.md | changed | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/design/refs.md | changed | yes | ok |
| docs/design/tar-view.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |
| docs/design/storage-many-writers.md | changed | yes | ok |
| docs/design/chunk-store.md | changed | yes | ok |
| docs/design/composition-root.md | changed | yes | ok |

Each DRAFT (the page after the fact edit) is in the scratchpad folder `53-11`. `same-facts DRAFT FINAL` passed for each page.

## Verification

- `python3 -I scripts/docs-check.py pages` on all 15 pages of the plan, at HEAD after the fix commit: `pages: ok`.
- `python3 -I scripts/docs-check.py inbound` on all 15 pages, at the same HEAD: `inbound: ok`.
- A grep for `seed` in the other pages of `README.md` and `docs/` (not research, archive or old plans): `storage-backends.md` (the seed of a fault test), `adr/0002-composition-root.md` (a plan row) and `config.md` (the store settings have no configuration key; this is still true). No change was needed.
- `python3 -I scripts/docs-check.py summary` of this file against `git merge-base HEAD origin/develop`: ok (see below).
- `Deprecated forms` in `README.md`, `docs/user/README.md`, `docs/releases/whats-new.md`: 0.
- `docs/user/README.md`: `is taken by another tree` 2, `the tree is the same as tag` 2, `error: no store at` 2; the `root create ... root clone ... make a branch` awk gate: 1.
- `docs/user/install.md` `store create`: 1. `docs/releases/whats-new.md` `is taken by another tree`: 1.
- `docs/design/refs.md` `With no name, the name of the tag is the text of its ID`: 0.
- `docs/user/limits.md` `repeat`: 1. `docs/design/tar-view.md` `repeat` lines: 6.
- The store-flag gate on the five Task 3 pages (`seed[^|]*--(hash|chunk-profile|boundary-salt)` without `store create`): 0.
- `docs/design/chunk-store.md` `hash-only`: 3. `docs/design/composition-root.md` `store_create::create`: 1; `run_seed` wrappers: 0.
- A grep of `README.md` and `docs/` (not research or archive) for `run_seed`, `seed_on_branch` and deprecated seed forms finds only the release-notes sentence that says the v2.6.1 warnings are gone.

## Deviations from Plan

1. **[Plan detail] `docs/user/upgrade.md` and `docs/design/write-log.md` are not changed.** The copy steps of `upgrade.md` already use `store create`, then `seed --name copy`, then `root clone`. Each `seed` in `write-log.md` is the random seed of the crash tests, not the `slicefs seed` command. No statement there is false, so the pages were not edited and need no af:plain row.
2. **[Rule 1] The Fixes bullet of `whats-new.md` about a seed without `--name` is removed.** It described the v2.6.1 behavior of a seed with no name, which is now a usage error. The other v2.6.1 sections (`New: slicefs store create`, the format-10 fix, Known limits) stay for the release owner.
3. **[Rule 1] Two texts, not one.** The plan's fact list gives one same-tree note. `root commit --snapshot` and `root clone --kind tag` still print `note: the tag N exists with the same tree; nothing was made` (`roots.rs`) and `NameTaken`, while seed and import print `note: tag N ...` and `tag N is taken by another tree` (`seed.rs`). `roots.md` and `refs.md` now give both.
4. **[Rule 1] M16, M18, M22 rows.** `check_profile` (M16) and `select_hash` (M22) have only `mount` callers. `check_salt` (M18) has no CLI caller now. The rows say so, and they quote the own text of `store create`.
5. **[Rule 1] `composition-root.md` bare-open list.** "the branch check of `seed`" was false (53-05 removed it). The list now names the store probe of `store create`, `seed` and `import`, which reads the header through the bare open of `header.rs`.
6. **[Rule 1] Review fixes (commit 58b78e44).** The operator guide said that the seed fails after the collector frees a deleted name; it now says that the seed fails while the name is taken. `limits.md` had a claim about the size of the repeat scratch files that no source gave (with `--tar-view` the content front also keeps the file manifest nodes); it is removed. Both pages passed `same-facts` again against a new DRAFT.
7. **[Additions from the launch message]** The deleted-name text and the damaged-tag error (`the tag NAME: its note does not read: CAUSE`, from `RefMap::look_tag` after 53-04) are in the operator guide and in `refs.md`.
8. **[Process] Branch.** The commits are on `feature/53-11`, as the launch message says. The executor's agent-branch allow-list does not match this name (as in 53-03 to 53-05). The protected-branch check passed. No ROADMAP, STATE or REQUIREMENTS update, as the launch message says.

## Known Stubs

None.

## Threat Flags

None. T-53-21: `docs-check.py pages` found no home path; no page names a user, a work-side project or an e-mail address. T-53-22: the quoted texts were copied from `seed.rs`, `roots.rs`, `names.rs`, `store_create.rs` and `header.rs`, and are in backticks, so `same-facts` protected them.

## Self-Check: PASSED

- FOUND: all 13 modified pages; `docs/design/chunk-store.md` has `## The hash-only front`; `docs/user/README.md` has `### Run the same seed again`.
- FOUND: commits eb365ea1, 69cabeb8, 7955232c, 10fa5744, 58b78e44 are ancestors of HEAD.
