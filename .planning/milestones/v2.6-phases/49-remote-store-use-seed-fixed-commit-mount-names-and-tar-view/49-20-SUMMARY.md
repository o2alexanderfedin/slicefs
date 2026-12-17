---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 20
subsystem: docs
tags: [docs, store-format, tar-view, pack-list, ste]
status: complete
requires: [49-01, 49-02, 49-03, 49-04, 49-05, 49-06, 49-07, 49-08, 49-09, 49-10, 49-11, 49-12, 49-13, 49-14, 49-15, 49-16, 49-17, 49-18, 49-19]
provides: [Phase 49 design and user docs, docs/design/tar-view.md, decision lines on #281]
affects: [docs/design, docs/user]
tech-stack:
  added: []
  patterns: [byte tables copied from module docs and constants, docs-check pages/inbound/facts/summary]
key-files:
  created: [docs/design/tar-view.md]
  modified: [docs/design/store-format.md, docs/design/storage-many-writers.md, docs/design/refs.md, docs/design/storage-backends.md, docs/design/limits.md, docs/user/roots.md, docs/user/refs-overview.md, docs/user/limits.md, docs/user/README.md]
decisions:
  - "D-10 line taken from 49-OWNER-DECISIONS: decision commit-pack-list = paged-object-all-commits (not the planner fallback)"
  - "The three coordinator lines (pax-non-utf8, rdev, issue-515-scope) are not owner decisions: tar-view.md gives the first two as the state of Q-49-1 and Q-49-2; the #281 comment has the eight owner lines only"
  - "The #531 rule text stays (it is the current rule after #540); only the issue numbers went, so grep #531 is 0"
metrics:
  duration: about 2.5 h
  completed: 2026-12-13
actuals:
  tokens: 12100
  tasks: 3
  commits: 15
plan_head_before: 9646ef3e
plan_head_after: f320c333418bd786b422f1b16637e561dd32d3c2
---

# Phase 49 Plan 20: Phase 49 docs and close-out Summary

The design and user pages now give the format 11 additions of Phase 49 (pack-list objects, the commit record with `snap` and `list`, commit object version 2 with the tar view link, names as bytes), the new `docs/design/tar-view.md`, and the user commands `seed --tar-view`, `slicefs import`, `slicefs root tar` and `mount --root REF --tar`, with the stated limits and their issues.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/577 (PR #577, base develop, head f320c333, contains origin/develop 757016b1; not merged). "Part of #281".
- #281 comment: https://github.com/o2alexanderfedin/slicefs/issues/281#issuecomment-7670753602
- #446 comment (code-side text that does not match): https://github.com/o2alexanderfedin/slicefs/issues/446#issuecomment-7670753855
- Branch `docs/49-20-phase-49-docs`; it contains origin/develop `757016b1` (merge of #576, `mount --tar`).
- No crash run: no product code changed.

## Commits

| Hash | Message |
|---|---|
| f9ee618d | docs(49-20): store-format.md for the Phase 49 format 11 additions |
| 5a85e2f3 | docs(49-20): design pages for pack lists, names and the tar view |
| 02e1ef39 | docs(49-20): user pages for seed, import, root tar and mount --tar |
| 5e3acc59 | Merge remote-tracking branch 'origin/develop' (#576) |
| f320c333 | docs(49-20): header-read GET, seed scratch folder, first read, shorter sentences |

## What each page got

| Page | Main changes (old text -> what the code says) |
|---|---|
| docs/design/store-format.md | Snapshot head offset 13 "3 zero bytes" -> role `u8` + 2 zero bytes (`snapshot.rs:173`); new "Pack-list object" section (roles 1 and 2, 41-byte page entries, 49-byte index values, cut rule 4096/65,536, `MAX_PAGE_ENTRIES`, shared pages, origin floor, RAM); commit record "packs: pack list" -> `snap` and `list` object names (`record.rs:186`); commit object version 1 only -> version 1 or 2 with view kind and root, `MAX_COMMIT_BYTES` 74,032 -> 74,066 (`commit.rs:63`); dirent names "UTF-8" -> bytes (`check_name_bytes`); seed into a store with data "refused (M20)" -> a new tag (`seed.rs:301`); M20 row now only the header create; "a clone does not write a snapshot object" -> a clone of kind tag does (#525); the 8 decision lines and their points; `d17` point about the pack length corrected; kind 2 row links the view root; "#531, #540" numbers removed from the rule text |
| docs/design/storage-many-writers.md | Words and store tables name pack-list objects; "No command opens a lean writer yet" -> seed into a store with data, seed --name and import do; new step 5 (base lookup, D-9) and the counts line; "seed does not renew" -> `RenewThread`; collector lifecycle of list objects (kept at steps 4 and 8, shared pages, origin floor, external sort, `lists_damaged`), #557 and #569; one GET of a snapshot reader, 64 MiB cache, #573; #531 numbers removed |
| docs/design/refs.md | Commit table `packs` -> `list`; new "Names at a commit" (D-6, `same_tree_tag`, the note, `existed` in `root clone --json`, view rule, seed/import tags, clone tags #525); commit object view fields |
| docs/design/storage-backends.md | Pack-list objects on NVMe 2.0 KV: key class, value sizes (page about 2.5 MiB at 65,536 packs, index entry 87 bytes), writes, reads, collector; #558 |
| docs/design/tar-view.md | New: the 14 rules of the v1 writer, the walk, the stored view, the import view (scanner and D-5 tree rules), `root tar`, `mount --tar`, Q-49-1 and Q-49-2 state, limits |
| docs/design/limits.md | Name rule as bytes; new rows: new names on a writable mount (#555), packs of one commit (no limit; about 453,000 before #515), packs per list page, `MAX_META`; O(packs) holders #569 and #557 |
| docs/user/README.md | `seed --tar-view`, the seed file facts (symlinks, hard links, dir mtimes, raw names, FIFOs, devices, skipped sockets and the note), the counts line; new section `slicefs import`; `--root REF --tar` row |
| docs/user/roots.md | Names at a commit (D-6 note), seed and import tags, clone tags get a snapshot object, new `slicefs root tar` section, kernel cache with no expiry for a tag mount, new `--tar` section with the refusals |
| docs/user/refs-overview.md | Commands that make tags; what a commit keeps (tree, view, pack-list or snapshot object); seed and import renew their lease |
| docs/user/limits.md | Name as bytes; new names on a writable mount (#555); import metadata limit; known issues #555, #547, #566, #573, #557 and #569 |

## Fact check

| id | page | claim | source | token |
|---|---|---|---|---|
| H1 | `docs/design/store-format.md` | The role byte of the head is at offset 13 | `crates/storage-engine/src/snapshot.rs:173` | `H_ROLE: usize = 13` |
| H2 | `docs/design/store-format.md` | Role 1 is the index of a pack list | `crates/storage-engine/src/snapshot.rs:169` | `ROLE_LIST_INDEX: u8 = 1` |
| H3 | `docs/design/store-format.md` | Role 2 is a page of a pack list | `crates/storage-engine/src/snapshot.rs:171` | `ROLE_LIST_PAGE: u8 = 2` |
| H4 | `docs/design/store-format.md` | Page cut defaults 4096 and 65,536 | `crates/storage-engine/src/pack_list.rs:97` | `cut_one_in: 4096, max_entries: 65_536` |
| H5 | `docs/design/store-format.md` | A reader takes at most 1,048,576 packs in one page | `crates/storage-engine/src/pack_list.rs:77` | `MAX_PAGE_ENTRIES: usize = 1 << 20` |
| H6 | `docs/design/store-format.md` | A builder holds at most 32 index entries | `crates/storage-engine/src/pack_list.rs:82` | `INDEX_BUFFER: usize = 32` |
| H7 | `docs/design/store-format.md` | The commit record ends with snap then list, no pack list | `crates/storage-engine/src/record.rs:186` | `self.snap(c.list.as_ref())` |
| H8 | `docs/design/store-format.md` | Commit object version 2 has a view | `crates/metadata/src/commit.rs:46` | `COMMIT_VERSION_VIEW: u8 = 2` |
| H9 | `docs/design/store-format.md` | View kind 1 is a tar view | `crates/metadata/src/commit.rs:50` | `VIEW_TAR_V1: u8 = 1` |
| H10 | `docs/design/store-format.md` | MAX_COMMIT_BYTES adds the 34 view bytes (74,066) | `crates/metadata/src/commit.rs:63` | `MAX_MESSAGE + VIEW_BYTES` |
| H11 | `docs/design/store-format.md` | The name byte rule | `crates/metadata/src/store.rs:238` | `fn check_name_bytes` |
| H12 | `docs/design/store-format.md` | A store has data with the header and a ref | `crates/slicefs/src/seed.rs:301` | `has_refs(app, store_path)` |
| H13 | `docs/design/storage-many-writers.md` | Base lookup page cache 32 MiB | `crates/storage-engine/src/store.rs:337` | `base_page_cache_bytes: 32 << 20` |
| H14 | `docs/design/storage-many-writers.md` | Snapshot page cache 64 MiB | `crates/storage-engine/src/store.rs:334` | `snapshot_cache: 64 << 20` |
| H15 | `docs/design/storage-many-writers.md` | The counts line of --dedup-from | `crates/slicefs/src/seed.rs:463` | `objects found in the base snapshots` |
| H16 | `docs/design/refs.md` | The note of a same-tree name | `crates/slicefs/src/roots.rs:332` | `exists with the same tree; nothing was made` |
| H17 | `docs/design/refs.md` | The list field of a commit | `crates/storage-engine/src/record.rs:43` | `pub list: Option<SnapName>` |
| H18 | `docs/design/refs.md` | A view kind other than 1 is refused | `crates/metadata/src/commit.rs:50` | `VIEW_TAR_V1` |
| H19 | `docs/design/tar-view.md` | hdrcharset=BINARY first for raw pax values | `crates/slicefs/src/tar/canon.rs:62` | `hdrcharset=BINARY` |
| H20 | `docs/design/tar-view.md` | rdev decode of new_encode_dev | `crates/slicefs/src/tar/tree.rs:47` | `fn rdev_numbers` |
| H21 | `docs/design/tar-view.md` | Import metadata limit 1 MiB | `crates/slicefs/src/tar/scan.rs:74` | `MAX_META: usize = 1 << 20` |
| H22 | `docs/design/tar-view.md` | The tar file is inode 2 | `crates/slicefs/src/tar/mount.rs:38` | `FILE_INO: u64 = 2` |
| H23 | `docs/design/tar-view.md` | The tar file has mode 0444 | `crates/slicefs/src/tar/mount.rs:149` | `0o444` |
| H24 | `docs/design/tar-view.md` | TTL of 365 days | `crates/slicefs/src/filesystem.rs:2597` | `365 * 24 * 60 * 60` |
| H25 | `docs/design/tar-view.md` | The refusal of a commit with no view | `crates/slicefs/src/mount.rs:975` | `has no stored tar view` |
| H26 | `docs/design/tar-view.md` | The start line of a tar mount | `crates/slicefs/src/mount.rs:970` | `Tar view: ` |
| H27 | `docs/design/tar-view.md` | A same-tree tag with another view is refused | `crates/slicefs/src/seed.rs:440` | `has another tar view` |
| H28 | `docs/design/tar-view.md` | The import error names the byte of the member | `crates/slicefs/src/import.rs:213` | `the member at byte` |
| H29 | `docs/design/limits.md` | New raw names refused on a writable mount | `crates/slicefs/src/handlers.rs:230` | `fn write_name` |
| H30 | `docs/design/limits.md` | Page size of a pack list | `crates/storage-engine/src/pack_list.rs:77` | `MAX_PAGE_ENTRIES` |
| H31 | `docs/design/limits.md` | Import metadata limit | `crates/slicefs/src/tar/scan.rs:74` | `MAX_META` |
| H32 | `docs/design/storage-backends.md` | Page of a pack list has 65,536 packs by default | `crates/storage-engine/src/pack_list.rs:97` | `max_entries: 65_536` |
| H33 | `docs/design/storage-backends.md` | Role of the index object | `crates/storage-engine/src/snapshot.rs:169` | `ROLE_LIST_INDEX` |
| H34 | `docs/design/storage-backends.md` | Role of a page object | `crates/storage-engine/src/snapshot.rs:171` | `ROLE_LIST_PAGE` |
| H35 | `docs/user/README.md` | seed --tar-view | `crates/slicefs-cli/src/cli.rs:389` | `tar_view: bool` |
| H36 | `docs/user/README.md` | The socket note of seed | `crates/slicefs/src/seed.rs:333` | `seed: skipped 1 socket` |
| H37 | `docs/user/README.md` | The import error text | `crates/slicefs/src/import.rs:213` | `import: the member at byte` |
| H38 | `docs/user/roots.md` | The refusal of a commit with no view | `crates/slicefs/src/mount.rs:975` | `has no stored tar view` |
| H39 | `docs/user/roots.md` | The start line of a tar mount | `crates/slicefs/src/mount.rs:970` | `Tar view: ` |
| H40 | `docs/user/roots.md` | The note of a same-tree name | `crates/slicefs/src/roots.rs:332` | `exists with the same tree` |
| H41 | `docs/user/limits.md` | New raw names refused on a writable mount | `crates/slicefs/src/handlers.rs:230` | `fn write_name` |
| H42 | `docs/user/limits.md` | Import metadata limit 1 MiB | `crates/slicefs/src/tar/scan.rs:74` | `MAX_META: usize = 1 << 20` |
| H43 | `docs/user/limits.md` | TTL of a fixed-commit mount | `crates/slicefs/src/filesystem.rs:2597` | `FIXED_TTL` |
| H44 | `docs/user/refs-overview.md` | A seed renews its lease from a thread | `crates/slicefs/src/seed.rs:26` | `RenewThread` |
| H45 | `docs/user/refs-overview.md` | The list field of a commit | `crates/storage-engine/src/record.rs:43` | `pub list` |
| H46 | `docs/user/refs-overview.md` | View link version | `crates/metadata/src/commit.rs:46` | `COMMIT_VERSION_VIEW` |
| H47 | `docs/design/store-format.md` | A small snapshot object is read whole up to 64 MiB (`Tuning::snapshot_whole_max`) | `crates/storage-engine/src/store.rs:282` | `pub snapshot_whole_max` |
| H48 | `docs/user/limits.md` | A `--tar-view` build uses its own scratch folder | `crates/slicefs-cli/src/cli.rs:389` | `tar_view: bool` |
| H49 | `docs/design/store-format.md` | The first read of a ranged open is 1/32 of the length, at most 4 MiB | `crates/storage-engine/src/snap_file.rs:40` | `(len / 32).min(4 << 20)` |
| G1 | `docs/design/store-format.md` | `crates/slicefs/src/header.rs` is a file of the repo | `crates/slicefs/src/header.rs:1` | `//! The store header: th` |
| G2 | `docs/design/store-format.md` | `crates/slicefs/src/backend/dir.rs` is a file of the repo | `crates/slicefs/src/backend/dir.rs:1` | `//! The steps of a store` |
| G3 | `docs/design/store-format.md` | `crates/storage/src/shared_dir.rs` is a file of the repo | `crates/storage/src/shared_dir.rs:1` | `//! A shared store in a` |
| G4 | `docs/design/store-format.md` | `--local-dir` is an option of slicefs (clap field `local_dir`) | `crates/slicefs-cli/src/cli.rs:102` | `local_dir:` |
| G5 | `docs/design/store-format.md` | `chunk_store::Options` is in the code | `crates/chunk-store/src/engine.rs:57` | `Options` |
| G6 | `docs/design/store-format.md` | `--hash` is an option of slicefs (clap field `hash`) | `crates/slicefs-cli/src/cli.rs:219` | `hash:` |
| G7 | `docs/design/store-format.md` | `--chunk-profile` is an option of slicefs (clap field `chunk_profile`) | `crates/slicefs-cli/src/cli.rs:225` | `chunk_profile:` |
| G8 | `docs/design/store-format.md` | `--compression` is an option of slicefs (clap field `compression`) | `crates/slicefs-cli/src/cli.rs:213` | `compression:` |
| G9 | `docs/design/store-format.md` | `--cache-size` is an option of slicefs (clap field `cache_size`) | `crates/slicefs-cli/src/cli.rs:167` | `cache_size:` |
| G10 | `docs/design/store-format.md` | `crates/storage-s3/tests/layout.rs` is a file of the repo | `crates/storage-s3/tests/layout.rs:1` | `//! One layout on all ba` |
| G11 | `docs/design/store-format.md` | `--dedup-from` is an option of slicefs (clap field `dedup_from`) | `crates/slicefs-cli/src/cli.rs:378` | `dedup_from:` |
| G12 | `docs/design/store-format.md` | `crates/storage-engine/src/pack.rs` is a file of the repo | `crates/storage-engine/src/pack.rs:1` | `//! The bytes of a pack:` |
| G13 | `docs/design/store-format.md` | `crates/storage-engine/src/store.rs` is a file of the repo | `crates/storage-engine/src/store.rs:1` | `//! A store, and what al` |
| G14 | `docs/design/store-format.md` | `Writer::put_as` is in the code | `crates/storage-engine/src/writer.rs:954` | `put_as` |
| G15 | `docs/design/store-format.md` | `crates/storage-engine/src/writer.rs` is a file of the repo | `crates/storage-engine/src/writer.rs:1` | `//! A writer: it stores` |
| G16 | `docs/design/store-format.md` | `crates/chunk-store/src/engine.rs` is a file of the repo | `crates/chunk-store/src/engine.rs:1` | `//!` |
| G17 | `docs/design/store-format.md` | `--kind` is an option of slicefs (clap field `kind`) | `crates/slicefs-cli/src/cli.rs:578` | `kind:` |
| G18 | `docs/design/store-format.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G19 | `docs/design/store-format.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G20 | `docs/design/store-format.md` | `--commit-interval` is an option of slicefs (clap field `commit_interval`) | `crates/slicefs-cli/src/cli.rs:201` | `commit_interval:` |
| G21 | `docs/design/store-format.md` | `crates/storage-engine/src/snapshot.rs` is a file of the repo | `crates/storage-engine/src/snapshot.rs:1` | `//! The snapshot metadat` |
| G22 | `docs/design/store-format.md` | `snapshot::FORMAT` is in the code | `crates/storage-engine/src/snapshot.rs:117` | `FORMAT` |
| G23 | `docs/design/store-format.md` | `SnapshotReader::role` is in the code | `crates/storage-engine/src/snapshot.rs:1033` | `fn role` |
| G24 | `docs/design/store-format.md` | `crates/storage-engine/src/pack_list.rs` is a file of the repo | `crates/storage-engine/src/pack_list.rs:1` | `//! The pack-list object` |
| G25 | `docs/design/store-format.md` | `Tuning::pack_list` is in the code | `crates/storage-engine/src/store.rs:276` | `pack_list` |
| G26 | `docs/design/store-format.md` | `ListBuilder::merge` is in the code | `crates/storage-engine/src/pack_list.rs:358` | `merge` |
| G27 | `docs/design/store-format.md` | `crates/storage-engine/src/record.rs` is a file of the repo | `crates/storage-engine/src/record.rs:1` | `//! The small values of` |
| G28 | `docs/design/store-format.md` | `--boundary-salt` is an option of slicefs (clap field `boundary_salt`) | `crates/slicefs-cli/src/cli.rs:357` | `boundary_salt:` |
| G29 | `docs/design/store-format.md` | `--format-line` is an option of slicefs (clap field `format_line`) | `crates/slicefs-cli/src/cli.rs:362` | `format_line:` |
| G30 | `docs/design/store-format.md` | `--branch` is an option of slicefs (clap field `branch`) | `crates/slicefs-cli/src/cli.rs:92` | `branch:` |
| G31 | `docs/design/store-format.md` | `--to` is an option of slicefs (clap field `to`) | `crates/slicefs-cli/src/cli.rs:474` | `to:` |
| G32 | `docs/design/store-format.md` | `--root` is an option of slicefs (clap field `root`) | `crates/slicefs-cli/src/cli.rs:272` | `root:` |
| G33 | `docs/design/store-format.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G34 | `docs/design/store-format.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G35 | `docs/design/store-format.md` | `--follow-interval` is an option of slicefs (clap field `follow_interval`) | `crates/slicefs-cli/src/cli.rs:305` | `follow_interval:` |
| G36 | `docs/design/store-format.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G37 | `docs/design/store-format.md` | `Tuning::hold_renew_every` is in the code | `crates/storage-engine/src/store.rs:367` | `hold_renew_every` |
| G38 | `docs/design/store-format.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G39 | `docs/design/store-format.md` | `header::Flock` is in the code | `crates/slicefs/src/header.rs:1018` | `Flock` |
| G40 | `docs/design/store-format.md` | `--dry-run` is an option of slicefs (clap field `dry_run`) | `crates/slicefs-cli/src/cli.rs:482` | `dry_run:` |
| G41 | `docs/design/store-format.md` | `crates/slicefs/src/ctl.rs` is a file of the repo | `crates/slicefs/src/ctl.rs:1` | `//! The request spool of` |
| G42 | `docs/design/store-format.md` | `ctl::record_pid` is in the code | `crates/slicefs/src/ctl.rs:219` | `record_pid` |
| G43 | `docs/design/store-format.md` | `MountOptions::record_pid` is in the code | `crates/slicefs/src/mount.rs:716` | `record_pid` |
| G44 | `docs/design/store-format.md` | `slicefs_cli::run_main` is in the code | `crates/slicefs-cli/src/lib.rs:24` | `run_main` |
| G45 | `docs/design/store-format.md` | `--store` is an option of slicefs (clap field `store`) | `crates/slicefs-cli/src/cli.rs:161` | `store:` |
| G46 | `docs/design/store-format.md` | `ctl::mount_pid` is in the code | `crates/slicefs/src/ctl.rs:231` | `mount_pid` |
| G47 | `docs/design/store-format.md` | `--json` is an option of slicefs (clap field `json`) | `crates/slicefs-cli/src/cli.rs:85` | `json:` |
| G48 | `docs/design/store-format.md` | `crates/prolly` is a folder of the repo; it holds crates/prolly/Cargo.toml | `crates/prolly/Cargo.toml:1` | `[package]` |
| G49 | `docs/design/store-format.md` | `scripts/prolly-bench/layout.sh` is a file of the repo | `scripts/prolly-bench/layout.sh:1` | `#!/bin/bash` |
| G50 | `docs/design/store-format.md` | `scripts/prolly-bench/decide.py` is a file of the repo | `scripts/prolly-bench/decide.py:1` | `#!/usr/bin/env python3` |
| G51 | `docs/design/store-format.md` | `crates/metadata/src/inode.rs` is a file of the repo | `crates/metadata/src/inode.rs:1` | `//! InodeMeta binary ser` |
| G52 | `docs/design/store-format.md` | `crates/metadata/src/store.rs` is a file of the repo | `crates/metadata/src/store.rs:1` | `//!` |
| G53 | `docs/design/store-format.md` | `crates/prolly/src/rule_table.rs` is a file of the repo | `crates/prolly/src/rule_table.rs:1` | `//! The fixed-point tabl` |
| G54 | `docs/design/store-format.md` | `scripts/prolly-table/gen_table.py` is a file of the repo | `scripts/prolly-table/gen_table.py:1` | `#!/usr/bin/env python3` |
| G55 | `docs/design/store-format.md` | `crates/metadata/src/pmap.rs` is a file of the repo | `crates/metadata/src/pmap.rs:1` | `//! A metadata map as a` |
| G56 | `docs/design/store-format.md` | `--meta-cache-size` is an option of slicefs (clap field `meta_cache_size`) | `crates/slicefs-cli/src/cli.rs:259` | `meta_cache_size:` |
| G57 | `docs/design/store-format.md` | `metadata::refs::SliceRefs` is in the code | `crates/metadata/src/refs.rs:38` | `SliceRefs` |
| G58 | `docs/design/store-format.md` | `crates/metadata/src/kinds.rs` is a file of the repo | `crates/metadata/src/kinds.rs:1` | `//! The kinds of the obj` |
| G59 | `docs/design/store-format.md` | `chunk_store::file` is the module crates/chunk-store/src/file.rs | `crates/chunk-store/src/file.rs:1` | `//! File content on the` |
| G60 | `docs/design/store-format.md` | `crates/metadata/src/manifest_pages.rs` is a file of the repo | `crates/metadata/src/manifest_pages.rs:1` | `//! The manifest list of` |
| G61 | `docs/design/store-format.md` | `ObjectKey::ZERO` is in the code | `crates/slicefs-traits/src/key.rs:21` | `ZERO` |
| G62 | `docs/design/store-format.md` | `crates/metadata/src/commit.rs` is a file of the repo | `crates/metadata/src/commit.rs:1` | `//! The commit object: o` |
| G63 | `docs/design/store-format.md` | `Commit::encode` is in the code | `crates/metadata/src/commit.rs:129` | `encode` |
| G64 | `docs/design/store-format.md` | `Commit::decode` is in the code | `crates/metadata/src/commit.rs:157` | `decode` |
| G65 | `docs/design/store-format.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G66 | `docs/design/storage-many-writers.md` | `--kind` is an option of slicefs (clap field `kind`) | `crates/slicefs-cli/src/cli.rs:578` | `kind:` |
| G67 | `docs/design/storage-many-writers.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G68 | `docs/design/storage-many-writers.md` | `--for` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:658` | `--for` |
| G69 | `docs/design/storage-many-writers.md` | `--machine-id-file` is an option of slicefs (clap field `machine_id_file`) | `crates/slicefs-cli/src/cli.rs:112` | `machine_id_file:` |
| G70 | `docs/design/storage-many-writers.md` | `Tuning::hold_renew_every` is in the code | `crates/storage-engine/src/store.rs:367` | `hold_renew_every` |
| G71 | `docs/design/storage-many-writers.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G72 | `docs/design/storage-many-writers.md` | `Writer::open_lean` is in the code | `crates/storage-engine/src/writer.rs:492` | `open_lean` |
| G73 | `docs/design/storage-many-writers.md` | `Tuning::dedup_snapshots` is in the code | `crates/storage-engine/src/store.rs:295` | `dedup_snapshots` |
| G74 | `docs/design/storage-many-writers.md` | `Tuning::small_object_max` is in the code | `crates/storage-engine/src/store.rs:249` | `small_object_max` |
| G75 | `docs/design/storage-many-writers.md` | `Tuning::dedup_map_bytes` is in the code | `crates/storage-engine/src/store.rs:301` | `dedup_map_bytes` |
| G76 | `docs/design/storage-many-writers.md` | `Tuning::base_page_cache_bytes` is in the code | `crates/storage-engine/src/store.rs:307` | `base_page_cache_bytes` |
| G77 | `docs/design/storage-many-writers.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G78 | `docs/design/storage-many-writers.md` | `--dedup-from` is an option of slicefs (clap field `dedup_from`) | `crates/slicefs-cli/src/cli.rs:378` | `dedup_from:` |
| G79 | `docs/design/storage-many-writers.md` | `Tuning::MAX_OBJECT_LIMIT` is in the code | `crates/storage-engine/src/store.rs:373` | `MAX_OBJECT_LIMIT` |
| G80 | `docs/design/storage-many-writers.md` | `Tuning::snapshot_whole_max` is in the code | `crates/storage-engine/src/store.rs:282` | `snapshot_whole_max` |
| G81 | `docs/design/storage-many-writers.md` | `Tuning::snapshot_cache` is in the code | `crates/storage-engine/src/store.rs:289` | `snapshot_cache` |
| G82 | `docs/design/storage-many-writers.md` | `--name-grace` is an option of slicefs (clap field `name_grace`) | `crates/slicefs-cli/src/cli.rs:450` | `name_grace:` |
| G83 | `docs/design/storage-many-writers.md` | `slicefs::lease::RenewThread` is in the code | `crates/slicefs/src/lease.rs:213` | `RenewThread` |
| G84 | `docs/design/storage-many-writers.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G85 | `docs/design/storage-many-writers.md` | `--force-takeover` is an option of slicefs (clap field `force_takeover`) | `crates/slicefs-cli/src/cli.rs:289` | `force_takeover:` |
| G86 | `docs/design/storage-many-writers.md` | `crates/storage-engine/tests/each_step.rs` is a file of the repo | `crates/storage-engine/tests/each_step.rs:1` | `//! One fault at each si` |
| G87 | `docs/design/storage-many-writers.md` | `crates/storage-engine/tests/model.rs` is a file of the repo | `crates/storage-engine/tests/model.rs:1` | `//! Many writers, collec` |
| G88 | `docs/design/storage-many-writers.md` | `crates/storage-cli/tests/processes.rs` is a file of the repo | `crates/storage-cli/tests/processes.rs:1` | `//! Real processes on on` |
| G89 | `docs/design/storage-many-writers.md` | `crates/storage-engine/tests/takeover.rs` is a file of the repo | `crates/storage-engine/tests/takeover.rs:1` | `//! The takeover of a br` |
| G90 | `docs/design/storage-many-writers.md` | `crates/storage-engine/tests/branch_log_faults.rs` is a file of the repo | `crates/storage-engine/tests/branch_log_faults.rs:1` | `//! Faults of the journa` |
| G91 | `docs/design/storage-many-writers.md` | `crates/slicefs-cli/tests/lease_tests.rs` is a file of the repo | `crates/slicefs-cli/tests/lease_tests.rs:1` | `//! The lease lifecycle` |
| G92 | `docs/design/refs.md` | `crates/metadata/src/names.rs` is a file of the repo | `crates/metadata/src/names.rs:1` | `//! SliceFS refs on engi` |
| G93 | `docs/design/refs.md` | `crates/metadata/src/commit.rs` is a file of the repo | `crates/metadata/src/commit.rs:1` | `//! The commit object: o` |
| G94 | `docs/design/refs.md` | `crates/storage-engine/src/record.rs` is a file of the repo | `crates/storage-engine/src/record.rs:1` | `//! The small values of` |
| G95 | `docs/design/refs.md` | `crates/storage-engine/src/store.rs` is a file of the repo | `crates/storage-engine/src/store.rs:1` | `//! A store, and what al` |
| G96 | `docs/design/refs.md` | `crates/storage-engine/src/writer.rs` is a file of the repo | `crates/storage-engine/src/writer.rs:1` | `//! A writer: it stores` |
| G97 | `docs/design/refs.md` | `crates/storage-engine/src/collect.rs` is a file of the repo | `crates/storage-engine/src/collect.rs:1` | `//! The collector. The s` |
| G98 | `docs/design/refs.md` | `crates/storage/src/shared.rs` is a file of the repo | `crates/storage/src/shared.rs:1` | `//! A store that many wr` |
| G99 | `docs/design/refs.md` | `crates/storage/src/shared_dir.rs` is a file of the repo | `crates/storage/src/shared_dir.rs:1` | `//! A shared store in a` |
| G100 | `docs/design/refs.md` | `crates/storage-s3/src/lib.rs` is a file of the repo | `crates/storage-s3/src/lib.rs:1` | `//! The reference S3 bac` |
| G101 | `docs/design/refs.md` | `crates/storage-s3/src/shared.rs` is a file of the repo | `crates/storage-s3/src/shared.rs:1` | `//! A shared store on S3` |
| G102 | `docs/design/refs.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G103 | `docs/design/refs.md` | `Tag::Live` is in the code | `crates/storage-engine/src/record.rs:86` | `Live` |
| G104 | `docs/design/refs.md` | `Tag::Dead` is in the code | `crates/storage-engine/src/record.rs:88` | `Dead` |
| G105 | `docs/design/refs.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G106 | `docs/design/refs.md` | `--kind` is an option of slicefs (clap field `kind`) | `crates/slicefs-cli/src/cli.rs:578` | `kind:` |
| G107 | `docs/design/refs.md` | `--json` is an option of slicefs (clap field `json`) | `crates/slicefs-cli/src/cli.rs:85` | `json:` |
| G108 | `docs/design/refs.md` | `RefMap::same_tree_tag` is in the code | `crates/metadata/src/names.rs:1081` | `same_tree_tag` |
| G109 | `docs/design/refs.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G110 | `docs/design/refs.md` | `--ttl` is an option of slicefs (clap field `ttl`) | `crates/slicefs-cli/src/cli.rs:777` | `ttl:` |
| G111 | `docs/design/refs.md` | `RefMap::list` is in the code | `crates/metadata/src/names.rs:853` | `list` |
| G112 | `docs/design/storage-backends.md` | `Tuning::pack_bytes` is in the code | `crates/storage-engine/src/store.rs:205` | `pack_bytes` |
| G113 | `docs/design/storage-backends.md` | `S3Store::connect_with_timer` is in the code | `crates/storage-s3/src/lib.rs:310` | `connect_with_timer` |
| G114 | `docs/design/storage-backends.md` | `crates/storage-s3/src/clock.rs` is a file of the repo | `crates/storage-s3/src/clock.rs:1` | `//! A [` |
| G115 | `docs/design/storage-backends.md` | `scripts/storage-s3/check-daemon.sh` is a file of the repo | `scripts/storage-s3/check-daemon.sh:1` | `#!/bin/bash` |
| G116 | `docs/design/storage-backends.md` | `crates/slicefs/src/backend.rs` is a file of the repo | `crates/slicefs/src/backend.rs:1` | `//! The kinds of storage` |
| G117 | `docs/design/storage-backends.md` | `chunk_store::engine::dir_store` is in the code | `crates/chunk-store/src/engine.rs:209` | `dir_store` |
| G118 | `docs/design/storage-backends.md` | `crates/slicefs/src/backend/s3.rs` is a file of the repo | `crates/slicefs/src/backend/s3.rs:1` | `//! The stores in an S3` |
| G119 | `docs/design/storage-backends.md` | `App::open_store` is in the code | `crates/slicefs/src/app.rs:19` | `open_store` |
| G120 | `docs/design/storage-backends.md` | `--local-dir` is an option of slicefs (clap field `local_dir`) | `crates/slicefs-cli/src/cli.rs:102` | `local_dir:` |
| G121 | `docs/design/storage-backends.md` | `AppBuilder::backend` is in the code | `crates/slicefs/src/app.rs:134` | `backend` |
| G122 | `docs/design/storage-backends.md` | `crates/slicefs/src/backend/dir.rs` is a file of the repo | `crates/slicefs/src/backend/dir.rs:1` | `//! The steps of a store` |
| G123 | `docs/design/storage-backends.md` | `storage::conformance` is the module crates/storage/src/conformance.rs | `crates/storage/src/conformance.rs:1` | `//! The tests that every` |
| G124 | `docs/design/storage-backends.md` | `crates/storage/tests/backends.rs` is a file of the repo | `crates/storage/tests/backends.rs:1` | `//! The conformance test` |
| G125 | `docs/design/storage-backends.md` | `crates/storage-s3/tests/stub.rs` is a file of the repo | `crates/storage-s3/tests/stub.rs:1` | `//! The backend on a sma` |
| G126 | `docs/design/storage-backends.md` | `crates/storage-s3/tests/emulator.rs` is a file of the repo | `crates/storage-s3/tests/emulator.rs:1` | `//! The conformance test` |
| G127 | `docs/design/storage-backends.md` | `crates/slicefs/tests/backend_conformance.rs` is a file of the repo | `crates/slicefs/tests/backend_conformance.rs:1` | `//! Each backend passes` |
| G128 | `docs/design/storage-backends.md` | `crates/chunk-store/tests/front_bounded_memory.rs` is a file of the repo | `crates/chunk-store/tests/front_bounded_memory.rs:1` | `//! INT-07 for the engin` |
| G129 | `docs/design/storage-backends.md` | `scripts/storage-s3/emulator.sh` is a file of the repo | `scripts/storage-s3/emulator.sh:1` | `#!/bin/bash` |
| G130 | `docs/design/storage-backends.md` | `Location::parse` is in the code | `crates/slicefs/src/location.rs:24` | `parse` |
| G131 | `docs/design/storage-backends.md` | `SharedPacks::read` is in the code | `crates/storage/src/shared.rs:160` | `fn read` |
| G132 | `docs/design/storage-backends.md` | `Values::list` is in the code | `crates/storage/src/shared.rs:281` | `fn list` |
| G133 | `docs/design/storage-backends.md` | `Values::swap` is in the code | `crates/storage/src/shared.rs:264` | `fn swap` |
| G134 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/` is a folder of the repo; it holds crates/slicefs/src/tar/canon.rs | `crates/slicefs/src/tar/canon.rs:1` | `//! The canonical tar wr` |
| G135 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/canon.rs` is a file of the repo | `crates/slicefs/src/tar/canon.rs:1` | `//! The canonical tar wr` |
| G136 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/tree.rs` is a file of the repo | `crates/slicefs/src/tar/tree.rs:1` | `//! The canonical tar of` |
| G137 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/view.rs` is a file of the repo | `crates/slicefs/src/tar/view.rs:1` | `//! The stored tar view` |
| G138 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/scan.rs` is a file of the repo | `crates/slicefs/src/tar/scan.rs:1` | `//! The tar import scann` |
| G139 | `docs/design/tar-view.md` | `crates/slicefs/src/import.rs` is a file of the repo | `crates/slicefs/src/import.rs:1` | `//!` |
| G140 | `docs/design/tar-view.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G141 | `docs/design/tar-view.md` | `crates/slicefs/src/tar/mount.rs` is a file of the repo | `crates/slicefs/src/tar/mount.rs:1` | `//! The stored tar view` |
| G142 | `docs/design/tar-view.md` | `--tar` is an option of slicefs (clap field `tar`) | `crates/slicefs-cli/src/cli.rs:314` | `tar:` |
| G143 | `docs/design/tar-view.md` | `crates/slicefs/tests/fixtures/tar-v1/` is a folder of the repo; it holds crates/slicefs/tests/fixtures/tar-v1/SHA256SUMS | `crates/slicefs/tests/fixtures/tar-v1/SHA256SUMS:1` | `f3563ad9cd1948646ba744f6` |
| G144 | `docs/design/tar-view.md` | `FileWriter::push_chunk` is in the code | `crates/chunk-store/src/file.rs:352` | `push_chunk` |
| G145 | `docs/design/tar-view.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G146 | `docs/design/tar-view.md` | `--root` is an option of slicefs (clap field `root`) | `crates/slicefs-cli/src/cli.rs:272` | `root:` |
| G147 | `docs/design/tar-view.md` | `--store` is an option of slicefs (clap field `store`) | `crates/slicefs-cli/src/cli.rs:161` | `store:` |
| G148 | `docs/design/tar-view.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G149 | `docs/design/tar-view.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G150 | `docs/design/tar-view.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G151 | `docs/design/tar-view.md` | `--follow-interval` is an option of slicefs (clap field `follow_interval`) | `crates/slicefs-cli/src/cli.rs:305` | `follow_interval:` |
| G152 | `docs/design/tar-view.md` | `--force-takeover` is an option of slicefs (clap field `force_takeover`) | `crates/slicefs-cli/src/cli.rs:289` | `force_takeover:` |
| G153 | `docs/design/limits.md` | `crates/slicefs/src/filesystem.rs` is a file of the repo | `crates/slicefs/src/filesystem.rs:1` | `//!` |
| G154 | `docs/design/limits.md` | `crates/metadata/src/inode_alloc.rs` is a file of the repo | `crates/metadata/src/inode_alloc.rs:1` | `//! InodeAlloc: the inod` |
| G155 | `docs/design/limits.md` | `docs/design/store-format.md` is a file of the repo | `docs/design/store-format.md:1` | `# Store header and forma` |
| G156 | `docs/design/limits.md` | `crates/metadata/src/store.rs` is a file of the repo | `crates/metadata/src/store.rs:1` | `//!` |
| G157 | `docs/design/limits.md` | `crates/slicefs/src/handlers.rs` is a file of the repo | `crates/slicefs/src/handlers.rs:1` | `//! Testable handler fun` |
| G158 | `docs/design/limits.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G159 | `docs/design/limits.md` | `crates/slicefs/src/ctl.rs` is a file of the repo | `crates/slicefs/src/ctl.rs:1` | `//! The request spool of` |
| G160 | `docs/design/limits.md` | `crates/slicefs/src/header.rs` is a file of the repo | `crates/slicefs/src/header.rs:1` | `//! The store header: th` |
| G161 | `docs/design/limits.md` | `crates/storage-engine/src/record.rs` is a file of the repo | `crates/storage-engine/src/record.rs:1` | `//! The small values of` |
| G162 | `docs/design/limits.md` | `RefMap::list` is in the code | `crates/metadata/src/names.rs:853` | `list` |
| G163 | `docs/design/limits.md` | `crates/metadata/src/names.rs` is a file of the repo | `crates/metadata/src/names.rs:1` | `//! SliceFS refs on engi` |
| G164 | `docs/design/limits.md` | `crates/storage/src/shared.rs` is a file of the repo | `crates/storage/src/shared.rs:1` | `//! A store that many wr` |
| G165 | `docs/design/limits.md` | `--ttl` is an option of slicefs (clap field `ttl`) | `crates/slicefs-cli/src/cli.rs:777` | `ttl:` |
| G166 | `docs/design/limits.md` | `crates/metadata/src/commit.rs` is a file of the repo | `crates/metadata/src/commit.rs:1` | `//! The commit object: o` |
| G167 | `docs/design/limits.md` | `crates/storage/src/lib.rs` is a file of the repo | `crates/storage/src/lib.rs:1` | `//! The storage layer: t` |
| G168 | `docs/design/limits.md` | `Tuning::max_object` is in the code | `crates/storage-engine/src/store.rs:209` | `max_object` |
| G169 | `docs/design/limits.md` | `Tuning::MAX_OBJECT_LIMIT` is in the code | `crates/storage-engine/src/store.rs:373` | `MAX_OBJECT_LIMIT` |
| G170 | `docs/design/limits.md` | `crates/storage-engine/src/store.rs` is a file of the repo | `crates/storage-engine/src/store.rs:1` | `//! A store, and what al` |
| G171 | `docs/design/limits.md` | `Tuning::for_chunk_max` is in the code | `crates/storage-engine/src/store.rs:386` | `for_chunk_max` |
| G172 | `docs/design/limits.md` | `Tuning::small_pack_bytes` is in the code | `crates/storage-engine/src/store.rs:261` | `small_pack_bytes` |
| G173 | `docs/design/limits.md` | `Commit::list` is in the code | `crates/storage-engine/src/record.rs:43` | `pub list` |
| G174 | `docs/design/limits.md` | `crates/storage-engine/src/pack_list.rs` is a file of the repo | `crates/storage-engine/src/pack_list.rs:1` | `//! The pack-list object` |
| G175 | `docs/design/limits.md` | `ChunkProfile::MAX_LIMIT` is in the code | `crates/object-core/src/lib.rs:94` | `MAX_LIMIT` |
| G176 | `docs/design/limits.md` | `crates/object-core/src/lib.rs` is a file of the repo | `crates/object-core/src/lib.rs:1` | `//! The object id, the h` |
| G177 | `docs/design/limits.md` | `crates/prolly/src/lib.rs` is a file of the repo | `crates/prolly/src/lib.rs:1` | `//! A prolly-tree map (a` |
| G178 | `docs/design/limits.md` | `root_rec::SIZE` is in the code | `crates/metadata/src/store.rs:82` | `SIZE` |
| G179 | `docs/design/limits.md` | `crates/metadata/src/manifest_pages.rs` is a file of the repo | `crates/metadata/src/manifest_pages.rs:1` | `//! The manifest list of` |
| G180 | `docs/design/limits.md` | `crates/slicefs/src/tar/scan.rs` is a file of the repo | `crates/slicefs/src/tar/scan.rs:1` | `//! The tar import scann` |
| G181 | `docs/design/limits.md` | `crates/metadata/src/xattr.rs` is a file of the repo | `crates/metadata/src/xattr.rs:1` | `//! Extended attributes` |
| G182 | `docs/design/limits.md` | `crates/metadata/src/closure.rs` is a file of the repo | `crates/metadata/src/closure.rs:1` | `//! The closure check of` |
| G183 | `docs/design/limits.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G184 | `docs/design/limits.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G185 | `docs/design/limits.md` | `crates/slicefs/src/mount_target.rs` is a file of the repo | `crates/slicefs/src/mount_target.rs:1` | `//! The recovery of a wr` |
| G186 | `docs/design/limits.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G187 | `docs/design/limits.md` | `storage_engine::collect` is the module crates/storage-engine/src/collect.rs | `crates/storage-engine/src/collect.rs:1` | `//! The collector. The s` |
| G188 | `docs/design/limits.md` | `metadata::refs::SliceRefs` is in the code | `crates/metadata/src/refs.rs:38` | `SliceRefs` |
| G189 | `docs/design/limits.md` | `object_core::extsort` is the module crates/object-core/src/extsort.rs | `crates/object-core/src/extsort.rs:1` | `//! External sort of fix` |
| G190 | `docs/design/limits.md` | `Tuning::index_in_ram` is in the code | `crates/storage-engine/src/store.rs:211` | `index_in_ram` |
| G191 | `docs/design/limits.md` | `Tuning::index_cache` is in the code | `crates/storage-engine/src/store.rs:217` | `index_cache` |
| G192 | `docs/design/limits.md` | `crates/slicefs/src/collector.rs` is a file of the repo | `crates/slicefs/src/collector.rs:1` | `//! The engine collector` |
| G193 | `docs/user/roots.md` | `--ttl` is an option of slicefs (clap field `ttl`) | `crates/slicefs-cli/src/cli.rs:777` | `ttl:` |
| G194 | `docs/user/roots.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G195 | `docs/user/roots.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G196 | `docs/user/roots.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G197 | `docs/user/roots.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G198 | `docs/user/roots.md` | `--kind` is an option of slicefs (clap field `kind`) | `crates/slicefs-cli/src/cli.rs:578` | `kind:` |
| G199 | `docs/user/roots.md` | `--branch` is an option of slicefs (clap field `branch`) | `crates/slicefs-cli/src/cli.rs:92` | `branch:` |
| G200 | `docs/user/roots.md` | `--json` is an option of slicefs (clap field `json`) | `crates/slicefs-cli/src/cli.rs:85` | `json:` |
| G201 | `docs/user/roots.md` | `--message` is an option of slicefs (clap field `message`) | `crates/slicefs-cli/src/cli.rs:716` | `message:` |
| G202 | `docs/user/roots.md` | `--force` is an option of slicefs (clap field `force`) | `crates/slicefs-cli/src/cli.rs:193` | `force:` |
| G203 | `docs/user/roots.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G204 | `docs/user/roots.md` | `--output` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:1339` | `--output` |
| G205 | `docs/user/roots.md` | `--ref` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:754` | `--ref` |
| G206 | `docs/user/roots.md` | `--store` is an option of slicefs (clap field `store`) | `crates/slicefs-cli/src/cli.rs:161` | `store:` |
| G207 | `docs/user/roots.md` | `--root` is an option of slicefs (clap field `root`) | `crates/slicefs-cli/src/cli.rs:272` | `root:` |
| G208 | `docs/user/roots.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G209 | `docs/user/roots.md` | `--local-dir` is an option of slicefs (clap field `local_dir`) | `crates/slicefs-cli/src/cli.rs:102` | `local_dir:` |
| G210 | `docs/user/roots.md` | `--tar` is an option of slicefs (clap field `tar`) | `crates/slicefs-cli/src/cli.rs:314` | `tar:` |
| G211 | `docs/user/roots.md` | `--follow-interval` is an option of slicefs (clap field `follow_interval`) | `crates/slicefs-cli/src/cli.rs:305` | `follow_interval:` |
| G212 | `docs/user/roots.md` | `--force-takeover` is an option of slicefs (clap field `force_takeover`) | `crates/slicefs-cli/src/cli.rs:289` | `force_takeover:` |
| G213 | `docs/user/roots.md` | `--grace` is an option of slicefs (clap field `grace`) | `crates/slicefs-cli/src/cli.rs:446` | `grace:` |
| G214 | `docs/user/roots.md` | `--name-grace` is an option of slicefs (clap field `name_grace`) | `crates/slicefs-cli/src/cli.rs:450` | `name_grace:` |
| G215 | `docs/user/roots.md` | `--for` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:658` | `--for` |
| G216 | `docs/user/roots.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G217 | `docs/user/refs-overview.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G218 | `docs/user/refs-overview.md` | `--kind` is an option of slicefs (clap field `kind`) | `crates/slicefs-cli/src/cli.rs:578` | `kind:` |
| G219 | `docs/user/refs-overview.md` | `--branch` is an option of slicefs (clap field `branch`) | `crates/slicefs-cli/src/cli.rs:92` | `branch:` |
| G220 | `docs/user/refs-overview.md` | `--force-takeover` is an option of slicefs (clap field `force_takeover`) | `crates/slicefs-cli/src/cli.rs:289` | `force_takeover:` |
| G221 | `docs/user/refs-overview.md` | `DirHome::lock` is in the code | `crates/storage-engine/src/branch_log.rs:47` | `lock` |
| G222 | `docs/user/refs-overview.md` | `--machine-id-file` is an option of slicefs (clap field `machine_id_file`) | `crates/slicefs-cli/src/cli.rs:112` | `machine_id_file:` |
| G223 | `docs/user/refs-overview.md` | `--local-dir` is an option of slicefs (clap field `local_dir`) | `crates/slicefs-cli/src/cli.rs:102` | `local_dir:` |
| G224 | `docs/user/refs-overview.md` | `--wal-strategy` is an option of slicefs (clap field `wal_strategy`) | `crates/slicefs-cli/src/cli.rs:186` | `wal_strategy:` |
| G225 | `docs/user/refs-overview.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G226 | `docs/user/refs-overview.md` | `--name-grace` is an option of slicefs (clap field `name_grace`) | `crates/slicefs-cli/src/cli.rs:450` | `name_grace:` |
| G227 | `docs/user/refs-overview.md` | `--for` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:658` | `--for` |
| G228 | `docs/user/refs-overview.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G229 | `docs/user/limits.md` | `--wal-strategy` is an option of slicefs (clap field `wal_strategy`) | `crates/slicefs-cli/src/cli.rs:186` | `wal_strategy:` |
| G230 | `docs/user/limits.md` | `--commit-interval` is an option of slicefs (clap field `commit_interval`) | `crates/slicefs-cli/src/cli.rs:201` | `commit_interval:` |
| G231 | `docs/user/limits.md` | `--snapshot` is an option of slicefs (clap field `snapshot`) | `crates/slicefs-cli/src/cli.rs:720` | `snapshot:` |
| G232 | `docs/user/limits.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G233 | `docs/user/limits.md` | `--ref` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:754` | `--ref` |
| G234 | `docs/user/limits.md` | `--chunk-profile` is an option of slicefs (clap field `chunk_profile`) | `crates/slicefs-cli/src/cli.rs:225` | `chunk_profile:` |
| G235 | `docs/user/limits.md` | `--dirty-budget` is an option of slicefs (clap field `dirty_budget`) | `crates/slicefs-cli/src/cli.rs:235` | `dirty_budget:` |
| G236 | `docs/user/limits.md` | `--dirty-limit` is an option of slicefs (clap field `dirty_limit`) | `crates/slicefs-cli/src/cli.rs:243` | `dirty_limit:` |
| G237 | `docs/user/limits.md` | `--meta-cache-size` is an option of slicefs (clap field `meta_cache_size`) | `crates/slicefs-cli/src/cli.rs:259` | `meta_cache_size:` |
| G238 | `docs/user/limits.md` | `--workers` is an option of slicefs (clap field `workers`) | `crates/slicefs-cli/src/cli.rs:265` | `workers:` |
| G239 | `docs/user/limits.md` | `--cache-size` is an option of slicefs (clap field `cache_size`) | `crates/slicefs-cli/src/cli.rs:167` | `cache_size:` |
| G240 | `docs/user/limits.md` | `--help` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:28` | `--help` |
| G241 | `docs/user/limits.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G242 | `docs/user/limits.md` | `--root` is an option of slicefs (clap field `root`) | `crates/slicefs-cli/src/cli.rs:272` | `root:` |
| G243 | `docs/user/limits.md` | `--branch` is an option of slicefs (clap field `branch`) | `crates/slicefs-cli/src/cli.rs:92` | `branch:` |
| G244 | `docs/user/limits.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G245 | `docs/user/limits.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G246 | `docs/user/limits.md` | `--jobs` is an option of slicefs (clap field `jobs`) | `crates/slicefs-cli/src/cli.rs:383` | `jobs:` |
| G247 | `docs/user/README.md` | `--help` is named in the slicefs sources | `crates/slicefs-cli/src/cli.rs:28` | `--help` |
| G248 | `docs/user/README.md` | `--branch` is an option of slicefs (clap field `branch`) | `crates/slicefs-cli/src/cli.rs:92` | `branch:` |
| G249 | `docs/user/README.md` | `--name` is an option of slicefs (clap field `name`) | `crates/slicefs-cli/src/cli.rs:371` | `name:` |
| G250 | `docs/user/README.md` | `--dedup-from` is an option of slicefs (clap field `dedup_from`) | `crates/slicefs-cli/src/cli.rs:378` | `dedup_from:` |
| G251 | `docs/user/README.md` | `--jobs` is an option of slicefs (clap field `jobs`) | `crates/slicefs-cli/src/cli.rs:383` | `jobs:` |
| G252 | `docs/user/README.md` | `--tar-view` is an option of slicefs (clap field `tar_view`) | `crates/slicefs-cli/src/cli.rs:389` | `tar_view:` |
| G253 | `docs/user/README.md` | `--tar` is an option of slicefs (clap field `tar`) | `crates/slicefs-cli/src/cli.rs:314` | `tar:` |
| G254 | `docs/user/README.md` | `--hash` is an option of slicefs (clap field `hash`) | `crates/slicefs-cli/src/cli.rs:219` | `hash:` |
| G255 | `docs/user/README.md` | `--chunk-profile` is an option of slicefs (clap field `chunk_profile`) | `crates/slicefs-cli/src/cli.rs:225` | `chunk_profile:` |
| G256 | `docs/user/README.md` | `--boundary-salt` is an option of slicefs (clap field `boundary_salt`) | `crates/slicefs-cli/src/cli.rs:357` | `boundary_salt:` |
| G257 | `docs/user/README.md` | `--commit-interval` is an option of slicefs (clap field `commit_interval`) | `crates/slicefs-cli/src/cli.rs:201` | `commit_interval:` |
| G258 | `docs/user/README.md` | `--wal-strategy` is an option of slicefs (clap field `wal_strategy`) | `crates/slicefs-cli/src/cli.rs:186` | `wal_strategy:` |
| G259 | `docs/user/README.md` | `--compression` is an option of slicefs (clap field `compression`) | `crates/slicefs-cli/src/cli.rs:213` | `compression:` |
| G260 | `docs/user/README.md` | `--workers` is an option of slicefs (clap field `workers`) | `crates/slicefs-cli/src/cli.rs:265` | `workers:` |
| G261 | `docs/user/README.md` | `--dirty-budget` is an option of slicefs (clap field `dirty_budget`) | `crates/slicefs-cli/src/cli.rs:235` | `dirty_budget:` |
| G262 | `docs/user/README.md` | `--dirty-limit` is an option of slicefs (clap field `dirty_limit`) | `crates/slicefs-cli/src/cli.rs:243` | `dirty_limit:` |
| G263 | `docs/user/README.md` | `--meta-cache-size` is an option of slicefs (clap field `meta_cache_size`) | `crates/slicefs-cli/src/cli.rs:259` | `meta_cache_size:` |
| G264 | `docs/user/README.md` | `--gc-interval` is an option of slicefs (clap field `gc_interval`) | `crates/slicefs-cli/src/cli.rs:207` | `gc_interval:` |
| G265 | `docs/user/README.md` | `--allow-other` is an option of slicefs (clap field `allow_other`) | `crates/slicefs-cli/src/cli.rs:170` | `allow_other:` |
| G266 | `docs/user/README.md` | `--root` is an option of slicefs (clap field `root`) | `crates/slicefs-cli/src/cli.rs:272` | `root:` |
| G267 | `docs/user/README.md` | `--commit` is an option of slicefs (clap field `commit`) | `crates/slicefs-cli/src/cli.rs:276` | `commit:` |
| G268 | `docs/user/README.md` | `--temp` is an option of slicefs (clap field `temp`) | `crates/slicefs-cli/src/cli.rs:281` | `temp:` |
| G269 | `docs/user/README.md` | `--read-only` is an option of slicefs (clap field `read_only`) | `crates/slicefs-cli/src/cli.rs:297` | `read_only:` |
| G270 | `docs/user/README.md` | `--force-takeover` is an option of slicefs (clap field `force_takeover`) | `crates/slicefs-cli/src/cli.rs:289` | `force_takeover:` |
| G271 | `docs/user/README.md` | `--backend` is an option of slicefs (clap field `backend`) | `crates/slicefs-cli/src/cli.rs:190` | `backend:` |
| G272 | `docs/user/README.md` | `--cache-size` is an option of slicefs (clap field `cache_size`) | `crates/slicefs-cli/src/cli.rs:167` | `cache_size:` |
| G273 | `docs/user/README.md` | `--force` is an option of slicefs (clap field `force`) | `crates/slicefs-cli/src/cli.rs:193` | `force:` |
| G274 | `docs/user/README.md` | `--noatime` is an option of slicefs (clap field `noatime`) | `crates/slicefs-cli/src/cli.rs:164` | `noatime:` |
| G275 | `docs/user/README.md` | `--store` is an option of slicefs (clap field `store`) | `crates/slicefs-cli/src/cli.rs:161` | `store:` |
| G276 | `docs/user/README.md` | `--json` is an option of slicefs (clap field `json`) | `crates/slicefs-cli/src/cli.rs:85` | `json:` |
| G277 | `docs/user/README.md` | `--to` is an option of slicefs (clap field `to`) | `crates/slicefs-cli/src/cli.rs:474` | `to:` |
| G278 | `docs/user/README.md` | `--dry-run` is an option of slicefs (clap field `dry_run`) | `crates/slicefs-cli/src/cli.rs:482` | `dry_run:` |
| G279 | `docs/user/README.md` | `--features` is named in the slicefs sources | `crates/slicefs/src/store_spec.rs:31` | `--features` |
| G280 | `docs/user/README.md` | `--local-dir` is an option of slicefs (clap field `local_dir`) | `crates/slicefs-cli/src/cli.rs:102` | `local_dir:` |
| G281 | `docs/user/README.md` | `--s3-endpoint` is an option of slicefs (clap field `s3_endpoint`) | `crates/slicefs-cli/src/cli.rs:120` | `s3_endpoint:` |
| G282 | `docs/user/README.md` | `--s3-region` is an option of slicefs (clap field `s3_region`) | `crates/slicefs-cli/src/cli.rs:125` | `s3_region:` |
| G283 | `docs/user/README.md` | `--s3-path-style` is an option of slicefs (clap field `s3_path_style`) | `crates/slicefs-cli/src/cli.rs:130` | `s3_path_style:` |
| G284 | `docs/user/README.md` | `--s3-allow-http` is an option of slicefs (clap field `s3_allow_http`) | `crates/slicefs-cli/src/cli.rs:135` | `s3_allow_http:` |
| G285 | `docs/user/README.md` | `--s3-ca-file` is an option of slicefs (clap field `s3_ca_file`) | `crates/slicefs-cli/src/cli.rs:139` | `s3_ca_file:` |

## af:plain

The af:plain skill (writing-plainly, ASD-STE100) gives rules, not a rewrite tool. Each page was written to these rules, then a review pass checked the added text: a grep for "-ing" verb forms and perfect tenses, and a scan for sentences of more than 25 words. The pass split the long sentences of the new text and changed one "-ing" form. `same-facts` compares the draft saved before the review pass (`draft2`) with the final page: ok for all 10 pages.

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-format.md | changed | yes | ok |
| docs/design/storage-many-writers.md | changed | yes | ok |
| docs/design/refs.md | changed | yes | ok |
| docs/design/storage-backends.md | changed | yes | ok |
| docs/design/tar-view.md | new | yes | ok |
| docs/design/limits.md | changed | yes | ok |
| docs/user/roots.md | changed | yes | ok |
| docs/user/refs-overview.md | changed | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/user/README.md | changed | yes | ok |
| PR body | new | yes | n/a |
| #281 comment | new | yes | n/a |

`same-facts` of the develop text against the final text reports only the intended changes: store-format.md loses "3" (the zero bytes), "531", "540" and "74,032"; storage-many-writers.md loses "531" and "540"; refs.md loses the span `packs` (the field is gone).

## Checks

- `python3 -I scripts/docs-check.py pages` on the 10 pages: ok (after the merge of #576; before it, only `--tar` failed, as expected).
- `inbound` on the 10 pages: ok.
- `facts` of this SUMMARY on the 10 pages: ok (every page has 3 or more rows; 49 H rows and 285 G rows).
- `summary` of this SUMMARY with `origin/develop HEAD`: ok.
- `selftest`: ok.
- No Rust code changed, so no `cargo test`, clippy or inventory gate was needed.

## What is open on #281

The PR says "Part of #281", not "Fixes #281". The #281 body has the open question "Global dedup index" (a global index of immutable files "can come later"); no plan of Phase 49 builds it. Follow-up issues that the docs name: #555 (writable mounts and raw names), #557 and #569 (O(packs) holders), #566 (zstd context pool), #573 (page cache), #547 (header reads, plus one GET of the header commit's pack list per read), #558 (NVMe, not in v2.6), and the code-side texts in the #446 comment.

## Facts taken from SUMMARYs only (not verified in the code)

- The tracer numbers: a record of 153 bytes for 500,000 packs (the docs say "less than 1 KiB", which the test asserts).
- The view size "about N + 1 literal chunks" (49-17 measurement).
- The kernel cache with no expiry: tested on Linux FUSE only (49-09); the docs say so.
- The scratch folder costs on a multi-user host (49-11 analysis, not a test).
- GNU tar 1.34 warns on `hdrcharset` and extracts the raw bytes (49-02 cross-check).
- One snapshot GET at the open of a tag mount and of a `--tar` mount (49-09, 49-19 stub counts).

## Deviations from Plan

1. Branch name `docs/49-20-phase-49-docs` (coordinator), not `feature/49-20-docs`.
2. The `#531` text was already rewritten by fix-540 to the current rule; this plan removed only the issue numbers in it, so the plan check `grep -c '#531'` is 0 on both pages.
3. The decision lines: the #281 comment has the 8 owner lines (7 + D-10). The 3 coordinator lines are not owner decisions; two of them are in tar-view.md as the state of Q-49-1 and Q-49-2.
4. The fact table covers every flag, path and `a::b` span of the 10 pages (also old text), as the `facts` mode asks. Most rows were made by a script that finds each key in the code (the `G` rows); the `H` rows are the Phase 49 facts. 13 script rows that pointed to a wrong place were set by hand.
5. Help text that does not match the code is noted on #446, not changed (no Rust code changes).
6. STATE.md, ROADMAP.md and REQUIREMENTS.md not touched (owner rules); this SUMMARY is not committed.

## Known Stubs

None.

## Self-Check: PASSED
