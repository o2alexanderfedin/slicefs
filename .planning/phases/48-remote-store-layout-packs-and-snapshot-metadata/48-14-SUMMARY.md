---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 14
subsystem: storage-s3 tests, design docs
tags: [OBJ-01, 419, 281, D-02, D-04, D-07, D-08, D-13, D-19, layout, nvme]
status: complete
requires: [48-02, 48-03, 48-05, 48-08, 48-10, 48-11]
provides:
  - "crates/storage-s3/tests/layout.rs: parity, copy, OBJ-01 pack and conditional-write tests on the S3 stub"
  - "crates/storage-s3/tests/emulator.rs: pack_layout_on_a_server (ignored), big_snapshot_once helper"
  - "docs/design/storage-backends.md: ### Keys of format 11 on NVMe KV"
affects: [48-15]
tech-stack:
  added: []
  patterns: ["fixed Store::ids counter + one ManualClock gives the same names on two backends", "raw HTTP PUT to the stub for plain copy and 412 checks"]
key-files:
  created:
    - crates/storage-s3/tests/layout.rs
  modified:
    - crates/storage-s3/tests/emulator.rs
    - crates/storage-s3/tests/common/stub.rs
    - docs/design/storage-backends.md
key-decisions:
  - "Parity compares exact name sets (not only form and count): with one id counter and one ManualClock both backends give the same names"
  - "No backend fix: values copy as bytes because both backends put 24 bytes (dir version, S3 mark) before a value"
  - "NVMe KV key = class byte + digest bytes 1..15 (no tag byte); full 33-byte id in the value head; another id under one KV key = error 'key clash', no second key"
  - "Part of #419 (not Closes): store-format.md layout section still has the stale 'does not write them yet' text, deferred to 48-15"
pr: 529
metrics:
  duration: "about 41 min"
  completed: 2026-12-12
actuals:
  tokens: 7518   # chars/4 of git diff a8ef83ad..HEAD -- crates/storage-s3 docs
  tasks: 3
  commits: 6
plan_head_before: a8ef83ad950e4a7b830e047999d1477e43ab05ec
plan_head_after: ea6b270359efaa7299c369234c35b5c6d5451909
---

# Phase 48 Plan 14: One layout on all backends, OBJ-01 on S3, NVMe key mapping Summary

One engine workload gives exactly the same names on the directory backend and on the S3 stub, a directory store moves to S3 and back by a plain copy of its files, 5,000 files of 2 KiB land in 3 pack objects with every pack/snap PUT and multipart complete under `If-None-Match: *`, the real-server run is green on versitygw and rustfs, and the NVMe 2.0 design maps the 33-byte keys onto 16-byte KV keys.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/529 (head ea6b2703, base develop, not merged; head contains origin/develop c1838f31; PR CI (run 48962231025): Linux, macOS and Release scripts pass; `gh pr checks 529` exit 0)
- storage-s3.yml: run 48960093742 on c83a963b, **success** in all four jobs (S3 backend versitygw and rustfs, two machines versitygw and rustfs): https://github.com/o2alexanderfedin/slicefs/actions/runs/48960093742
- crash.yml: not dispatched (no product code change).

## Commits

| Hash | Message |
|------|---------|
| 64fdc605 | test(48-14): one layout on the directory backend and S3 (#419) |
| 46ec0aa7 | test(48-14): OBJ-01 pack layout and conditional writes on S3 (#281) |
| c83a963b | docs(48-14): NVMe 2.0 KV mapping of the format 11 keys |
| ea6b2703 | merge of origin/develop (#527, fix of #526; trailer added) |

`commits: 6` is `git rev-list --count a8ef83ad..HEAD`; it counts the 2 commits of #527 that came in with the develop merge. First-parent count: 4.

## Parity result

- Names per part, both backends: `branch 1, gc 1, name 2, pack 5, snap 1`. The name sets are equal name by name (fixed `Store::ids` counter, one `ManualClock`).
- Directory side: `temp/`, `lock-*`, `local/`, `ctl/` taken out; folders are not names. No `.new` or `.part` file after the workload. S3 side: nothing taken out; every key under the prefix parses as `pack/<h2>/<hex>`, `snap/<h2>/<hex>` or `<space dir>/<key>`.
- Copy: plain PUT of each file to the stub, engine store on S3 reads the branch and the snapshot tag (snapshot object present), writes a new tag and runs a collector round; copy back to a new folder reads both tags and the branch.
- The workload left no `lease/` and no `moved/` names (writers closed; the collector round copied nothing), so the parity of those two parts is not shown by this run. `pack`, `snap`, `name`, `branch` and `gc` are non-empty and asserted.
- Backend fix: none needed. Values copy as bytes because `SharedDir` (`VERSION` = 24 random bytes) and S3 (`MARK` = 24 bytes) both put 24 bytes before a value.

## Pack counts

- Stub, `small_files_go_into_a_few_packs`: 5,000 x 2 KiB files (default tiers) -> 3 pack objects (2 small packs + 1 ordinary pack with the node), equal to `tag.packs.len()`; one `snap/` PUT; one multipart complete (16 MiB + 1,000 bytes object) with `If-None-Match: *`.
- Real server, `pack_layout_on_a_server`: 1,000 x 2 KiB files -> keys `name/t`, 2 `pack/` keys, 1 `snap/` key (versitygw and rustfs, locally and in CI).

## Tests run (output lines)

- `cargo test -p storage-s3 --test layout`: `test result: ok. 4 passed` (Task 1 tests passed at the first correct run; one test bug, a tag name used twice by the copy test, was fixed before the commit). Run 4 more times after: 4 passed each.
- `cargo test -p storage-s3`: lib 5, clock_adapter 2, emulator 5 ignored, layout 4, stub 21, tls 1: all ok.
- Local emulator, own containers (removed after): `pack_layout_on_a_server`, `snapshot_objects` ok on versitygw and rustfs.
- `cargo clippy -p storage -p storage-s3 --all-targets` (default and 1.100.0): no warning.
- `scripts/safety/clippy.sh`: on a8ef83ad it failed in `storage-engine/tests/snapshot_publish.rs` (deprecated `fetch_update`, from #523) -> issue #526; after the develop merge (fix #527): `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `python3 -I scripts/docs-check.py pages docs/design/storage-backends.md`: `pages: ok`.
- Acceptance greps: `fn the_same_workload_gives_the_same_names` 1, `fn a_directory_store_moves_to_s3_and_back_by_copy` 1, `fn small_files_go_into_a_few_packs` 1, `fn pack_layout_on_a_server` 1, `^### Keys of format 11 on NVMe KV` 1; `git merge-base --is-ancestor origin/develop HEAD` 0; PR count 1.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/storage-backends.md | changed | yes | ok |

same-facts: `docs-check.py same-facts <draft page> <final page>` gave `same-facts: ok`. PR body and issue #526: af:plain rules applied.

## Deviations from Plan

1. **[Rule 3] `crates/storage-s3/tests/common/stub.rs`** (outside `files_modified`): new `Stub::keys()` accessor to list the stub. `layout.rs` includes the stub module with `#[allow(dead_code)]` (it uses a part of it).
2. **Parity is exact, not only form and count.** The plan allowed a form-and-count compare; the fixed id counter made the names equal, so the test asserts the equal sets and the per-part counts.
3. **`pack_layout_on_a_server` lists keys with the AWS SDK directly** (plain `list_objects_v2`), because the backend list skips names of another form. The 20 MiB multipart check moved into the helper `big_snapshot_once`, which `snapshot_objects` also uses.
4. **Emulator run on c83a963b, not on the final head ea6b2703.** The later develop merge brought only #527 (one storage-engine test file); the run was not repeated.
5. **`gh run watch` ran under `timeout 3600`**, not the 1800 of the plan: the two-machine jobs have a 60-minute job limit. The run took 22 minutes (created 09:52:59Z, updated 10:14:41Z), inside both bounds.
6. **Open point in `storage-backends.md`** ("A key of 16 bytes cannot hold an object id of 33 bytes") now points to the new subsection.
7. **No crash run**: tests and docs only.
8. GSD state steps (STATE, ROADMAP, REQUIREMENTS, WINDOWS) skipped per the owner exec rules; this SUMMARY is not committed.

## Finding for 48-15 (per-medium doc gap, not a shared-name mismatch)

`docs/design/store-format.md` "Per-medium parts" names the lock files `lock-pack` and `lock-<space>` and `temp/<space>` only. The directory backend also has `lock-snap` (48-10), and part files `temp/<hex>.part` (48-08) and `temp/snap-<hex>.part` (48-10). The parity test skips them by the `lock-*` and `temp/` filters. The section was not changed here (plan rule); 48-15 should add them with the stale "does not write them yet" text.

## Issues filed

- #526 (bug): `scripts/safety/clippy.sh` failed on develop (deprecated `fetch_update` in `snapshot_publish.rs`). Fixed on develop by #527 during this plan; now closed. No flake was seen.

## Known Stubs

None.

## Threat Flags

None new. T-48-23 (every pack/snap PUT and complete conditional; 412 on a second PUT; real-server run) and T-48-24 (name forms per part; copy both ways) mitigated and tested.

## Self-Check: PASSED

- crates/storage-s3/tests/layout.rs, crates/storage-s3/tests/emulator.rs, docs/design/storage-backends.md on the PR head (FOUND)
- commits 64fdc605, 46ec0aa7, c83a963b, ea6b2703 are ancestors of the PR head (FOUND)
