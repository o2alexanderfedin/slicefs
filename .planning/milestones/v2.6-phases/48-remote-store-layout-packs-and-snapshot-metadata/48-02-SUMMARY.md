---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 02
subsystem: docs (store layout)
tags: [419, obj-01, layout, inventory, provisional]
requires: []
provides: [inventory of the keys and paths of each backend, provisional section "Store layout (format 11)" in docs/design/store-format.md]
affects: [48-05, 48-06, 48-08, 48-10, 48-14]
key-files:
  created: []
  modified: [docs/design/store-format.md]
decisions:
  - "The layout section is provisional (status line word for word); no owner answer of 48-03 is assumed; pack kinds, the hash input of a key, 412 behavior and which commits get a snap/ object are left open"
  - "Old layer (Packs/Roots/open_writer/PackId/RootKey) has no product user at 34a0698e: hits only in crates/storage and crates/storage-s3 (lib.rs, tests/stub.rs); other crates only in comments"
status: complete
completed: 2026-12-11
pr: 504
plan_head_before: 34a0698e9f52e038dc4d540807e2a307996080e2
plan_head_after: e6d5a460159423058a9fa41fceebf88b9f1093e8
actuals:
  tokens: 1157
  tasks: 2
  commits: 2
---

# Phase 48 Plan 02: One store layout for format 11 (#419 part 1) Summary

Inventory of every key and path that the directory and S3 backends write (file:line at develop 34a0698e), and a provisional section "Store layout (format 11)" in `docs/design/store-format.md`: `pack/<h2>/<hex>` and `snap/<h2>/<hex>` for both backends, value spaces and header as today, the per-medium parts by name, and the format 10 names that go. No code change.

- PR: #504 (head e6d5a460, base develop, not merged)
- #419 comment: https://github.com/o2alexanderfedin/slicefs/issues/419#issuecomment-7633392774 (issue stays OPEN)

## Commits

- 1444fd3a docs(48-02): one store layout for format 11 (#419)
- e6d5a460 docs(48-02): fix the layout section (a `.new` pack file is a complete pack, not a per-medium part; the status line on one line for plan 48-05)

## Inventory of keys and paths (develop 34a0698e)

| What | Directory backend | S3 backend | Source (file:line at 34a0698e) |
|---|---|---|---|
| Packs | `pack/<writer>/<num>-<len>` (`<writer>` 32 hex, `<num>` 16 hex, `<len>` hex) | `PREFIX/packs/<writer>/<num>-<len>` | `crates/storage/src/shared_dir.rs:160-169`; `crates/storage/src/shared.rs:46-47,68-71` (`tail`, `Display`); `crates/storage-s3/src/shared.rs:15-21` |
| Pack temp names | `pack/<writer>/<num>-<len>.part` while the pack is written (not a pack); then `.new` (a complete pack: reads and lists use it); then the final name | none (one `PUT` with `If-None-Match: *`; object metadata `slicefs-mark`) | `crates/storage/src/shared_dir.rs:4-5,42-43,189-195,238-255,373-376`; `crates/storage-s3/src/shared.rs:92-96`, `crates/storage-s3/src/lib.rs:58` |
| Value spaces | `name/`, `lease/`, `gc/`, `branch/`, `moved/` + `<key>` | `PREFIX/<space>/<key>` (same space names) | `crates/storage/src/shared.rs:127-135` (`Space::dir`); `crates/storage/src/shared_dir.rs:257-259`; `crates/storage-s3/src/shared.rs:23-25` |
| Value key text | `encode(text)`: `[a-z0-9_-.]`, other bytes as `%hh` | same | `crates/storage/src/shared.rs:177-187`, `MAX_KEY` 240 at `:139` |
| Value bytes | 24-byte version, then the value | 24-byte mark, then the value | `crates/storage/src/shared_dir.rs:40,279-280`; `crates/storage-s3/src/lib.rs:56,570-571` |
| `moved/` key | `encode("<writer>/<num>-<len>")` (the `/` becomes `%2f`) | same | `crates/storage-engine/src/store.rs:445` |
| Header | the tag `sys/format` in the name space; the object is a `K_FORMAT` engine object in a pack | same | `crates/slicefs/src/header.rs:46,52` (`FORMAT_TAG`, `FORMAT_NUMBER` 10) |
| Folders made at open | `pack name lease gc branch moved temp` | none (prefixes) | `crates/storage/src/shared_dir.rs:114` |
| `STORE_DIRS` (CLI) | the 7 above and `local` | n/a | `crates/slicefs/src/backend/dir.rs:15` |
| Value temp file | `temp/<space>` (one file per space, under the lock) | none | `crates/storage/src/shared_dir.rs:276` |
| Lock files | `lock-pack`, `lock-name`, `lock-lease`, `lock-gc`, `lock-branch`, `lock-moved` in the store folder | none | `crates/storage/src/shared_dir.rs:9,154-157,245,269` |
| Home of an S3 store (`<home>`) | n/a | `<local-dir>/<digest>/`: the folder of the store in `--local-dir` | `crates/slicefs/src/location.rs:113-117` |
| Store lock | a flock on the store folder itself (no file) | `<home>/store.lock` | `crates/slicefs/src/header.rs:1067-1072` |
| Local folder | `local/` in the store folder (default; `--local-dir` can move it) | `<local-dir>/<digest>/` (`--local-dir` is required) | `crates/slicefs/src/app.rs:163-166`; `crates/slicefs/src/location.rs:113-117` |
| Scratch | `local/scratch` | `<home>/scratch` | `crates/chunk-store/src/engine.rs:217`; `crates/slicefs/src/backend/s3.rs:101` |
| Write log of a branch | `local/<key>.journal/` with `journal`, `journal.new`, `journal.lock`; `local/<key>.lock`; `local/<key>.aside-<n>` | the same files in `<home>/` | `crates/storage-engine/src/branch_log.rs:92,99,113,493`; `crates/storage/src/journal.rs:99,116,152` |
| Request spool | `ctl/` in the store folder | `<home>/ctl/` | `crates/slicefs/src/app.rs:185-189`; `crates/slicefs/src/ctl.rs:70` |
| Old header file | `FORMAT` (an older SliceFS; refused with M21, never written) | n/a | `crates/slicefs/src/header.rs:44` |
| Old layer: packs | `packs/`, `parts/` (`LocalPacks`) | `PREFIX/pack/<id>` | `crates/storage/src/local.rs:176-177`; `crates/storage-s3/src/lib.rs:440-446` |
| Old layer: roots | `roots/` with `lock`, `new` (`LocalRoots`) | `PREFIX/root/<key>` | `crates/storage/src/local.rs:329,363,369`; `crates/storage-s3/src/lib.rs:593-595` |

Old-layer users: `grep -rln 'open_writer\|LocalPacks\|LocalRoots\|dyn Packs\|dyn Roots' crates --include='*.rs'` gives only `crates/storage/src/{lib,local,retire,conformance}.rs` and `crates/storage/tests/{backends,bounded_memory}.rs` at 34a0698e (no product code). The S3 side of the layer is in `crates/storage-s3/src/lib.rs` (impl of `Packs`/`Roots`).

## Differences from RESEARCH

1. RESEARCH writes the S3 pack key as `PREFIX/packs/<name>`. `<name>` is `<writer>/<num>-<len>` (`PackName` Display), so the two pack forms differ only in `pack` against `packs`.
2. RESEARCH lists `journal` and `journal.lock` as directory-only. They are in the local folder, inside `<key>.journal/`, on both backends; there are also `<key>.lock` and `<key>.aside-<n>`.
3. RESEARCH does not list `ctl/` for the directory backend. A directory store has `ctl/` in the store folder (`app.rs:187`); it is not in `STORE_DIRS`.
4. RESEARCH names only the S3 old layer. The directory side of it also exists (`LocalPacks`: `packs/`, `parts/`; `LocalRoots`: `roots/`) and has no product user either.
5. RESEARCH gives the key length as 69 characters (2 + 1 + 66). With the `pack/` part it is 74 (5 + 2 + 1 + 66), as the plan says.
6. Line numbers moved: the folders of open are at `shared_dir.rs:114` (RESEARCH: 99-100), the pack paths at `:160-169` (RESEARCH: 145-153).
7. The `moved/` key is written at `crates/storage-engine/src/collect.rs:1246` (`write_moved`, `encode(&name.to_string())`) and read at `crates/storage-engine/src/store.rs:445`.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-format.md | changed | yes | ok |

## Checks

- `python3 -I scripts/docs-check.py pages docs/design/store-format.md`: `pages: ok`
- `python3 -I scripts/docs-check.py same-facts <draft> <af:plain text>`: `same-facts: ok` (the same-facts of the draft against the whole page fails only on "the fenced blocks are not the same sequence", because the page has fenced blocks outside the new section)
- Acceptance greps: `^## Store layout (format 11)` 1, `^Status: provisional` 1, `pack/<h2>/<hex>` 3, `snap/<h2>/<hex>` 2, `journal.lock` 1
- `git diff --stat origin/develop -- crates`: empty (no code change); no cargo test, storage-inventory gate or clippy needed
- `gh issue view 419 --json state`: OPEN; `git merge-base --is-ancestor origin/develop HEAD`: 0

## Deviations from Plan

1. [Rule 1 - code wins] The per-medium list follows the code, not the plan text: the journal files are in the local folder on both backends (`local/<key>.journal/`), plus `<key>.lock` and `<key>.aside-<n>`; `ctl/` exists for both backends; the store lock of a directory store is a lock on the folder, not a file.
2. [Pending owner answer] The plan listed the pack kinds ("small-object packs, ordinary packs, one-entry packs of large chunks") and said the pack length is in "the pack dictionary of a snapshot object". Both depend on 48-03 answers, so the page says "all packs; the kinds wait for the owner decision" and "the records that name a pack contain its length".
3. The page does not cite plan numbers (48-14 etc.); it says "#419 adds a test of this copy". Design docs do not reference plan numbers.
4. Added the strict-form rule for `pack/` and `snap/` names (threat T-48-03).
5. Added the directory side of the old layer (`packs/`, `parts/`, `roots/`), which RESEARCH did not list.
6. STATE.md / ROADMAP.md / REQUIREMENTS.md not updated and no metadata commit (plan execution rule 1; owner rule: SUMMARY written in the main checkout, not committed).
7. [Rule 1 - Bug, found in review before the report] The first commit grouped `.new` with `.part` as "not a pack of the store". Reads (`shared_dir.rs:189-195`) and lists (`:373-376`) treat a `.new` file as a complete pack, so a copy that skipped it would lose packs. Fixed in e6d5a460; the PR body and the #419 comment were edited to match.
8. The status line is on one line (the rest of the section is wrapped at 76), so plan 48-05 removes one line.
9. The PR body and the #419 comment were written under the af:plain (STE) rules in this session, with no separate af:plain run for each.

## Known Stubs

None.

## Self-Check: PASSED

- docs/design/store-format.md has the section (FOUND)
- commits 1444fd3a and e6d5a460 are ancestors of the PR head (FOUND)
- PR #504 open into develop; #419 comment posted
