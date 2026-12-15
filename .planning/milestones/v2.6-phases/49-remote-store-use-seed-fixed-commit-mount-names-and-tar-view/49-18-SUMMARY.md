---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 18
subsystem: slicefs (import, seed), slicefs-cli (import command), tar scanner
status: complete
tags: [tar, import, tar-view, D-5, D-6, D-9, OBJ-04, OBJ-06, OBJ-07]
requires:
  - "49-07: lean new root, publish_snapshot_tag, D-6 rule"
  - "49-12: tar::scan (Scanner, ScanEvent, normalize_path)"
  - "49-16: ChunkStore::base_counts (PR #572)"
  - "49-17: tar::view::ViewSink, set_next_view, root tar"
provides:
  - "slicefs::import::{run_import, ImportOptions, ImportStats}"
  - "slicefs import STORE TARFILE|- [--name NAME] [--tar-view] [--dedup-from REF]..."
  - "seed::prepare_store and seed::new_root (pub(crate)), shared by seed and import"
  - "Scanner::get_mut"
  - "seed and import print the base lookup counts with --dedup-from (stderr)"
affects: [49-20]
tech-stack:
  added: []
  patterns: ["tee under the scanner that streams each read byte to the view while on; off while the data reader drains a file", "replace by explicit-stack subtree removal that resumes after the last removed name", "one new-root helper with a build closure for seed and import"]
key-files:
  created:
    - crates/slicefs/src/import.rs
    - crates/slicefs-cli/tests/tar_import_tests.rs
  modified:
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/tar/scan.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/src/cmd/mod.rs
    - scripts/storage-inventory.sh
decisions:
  - "Import is its own command and always makes a new root (a tag), also in a new store"
  - "Directory mtime is set when the member comes (the metadata store never changes a directory mtime on link or unlink); no spilled map, no scratch folder"
  - "A parent path part that is not a directory (file, symlink) is replaced by an implied directory; no symlink is followed"
  - "Device members are stored (Q-49-2 is answered), out-of-range numbers fail the import"
  - "With --tar-view a same-tree tag must have the same view root: no view or another view is refused (seed too)"
  - "A uid or gid above u32::MAX fails the import; a hard link to a directory fails"
  - "The base-count line: 'dedup-from: N objects found in the base snapshots (R reads, U bases not read)' on stderr"
metrics:
  duration: "about 2 h 30 min"
  completed: 2026-12-13
estimate:
  tokens: 140000
  tasks: 3
actuals:
  tokens: 19300   # chars/4 of the own diff in crates and scripts (77,265 chars, without the develop merge)
  tasks: 3
  commits: 19     # MEASURED: git rev-list --count 14fddf44..b0e2e586; 9 first-parent (8 own + 1 merge), 10 came with the merge of develop (49-16, PR #572)
plan_head_before: 14fddf4423753b80920b26f18738b73af31fa7d6
plan_head_after: b0e2e58601f4ee79828dfde7f6d34cd5ab6fa3ea
pr: 574
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49091942759
---

# Phase 49 Plan 18: slicefs import Summary

`slicefs import STORE TARFILE|-` reads a tar in one streaming pass (scanner over a tee, no seek) and publishes its tree as a new tag through the new-root helper that seed now shares; with `--tar-view` the commit view is the input byte for byte (trailer too), with file data as the file chunks by ID.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/574 (base develop, head `b0e2e586`, contains origin/develop `393e476b` = merge of #572). Part of #281. Not merged. CI at open: Linux, macOS, Release scripts pending (not waited for).
- Branch: `feature/49-18-tar-import`.
- Crash run (optional, mode both, rounds 50, dispatched once on head b0e2e586, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49091942759


## Commits (first parent)

| Hash | Message |
|------|---------|
| 5315e78d | test(49-18): import keeps the tar bytes (RED) |
| 819ef7e9 | feat(49-18): slicefs import (D-5) |
| 66f9bd32 | test(49-18): D-5 tree rules and refused archives |
| af486b06 | test(49-18): stdin, names and the canonical fixed point |
| b208e7d1 | Merge remote-tracking branch 'origin/develop' (49-16, #572) |
| e21402b8 | test(49-18): seed and import print the base lookup counts (RED) |
| e32ddd2c | feat(49-18): seed and import print the base lookup counts |
| 2b2d7f91 | test(49-18): the import command line parses |
| b0e2e586 | test(49-18): a directory keeps the mtime of its member |

## The import CLI (for plan 49-20 docs)

```
slicefs import STORE TARFILE|-  [--name NAME] [--tar-view] [--dedup-from REF]...
```

- stdout: the tag line `ID [NAME]` (as seed). stderr: the D-6 note when the name exists with the same tree; with `--dedup-from`, `dedup-from: N objects found in the base snapshots (R reads, U bases not read)` (seed prints it too).
- Exit 1 with `slicefs import error: import: the member at byte OFF (PATH): CAUSE` for unsafe members; the scanner errors give their byte offset.
- A new store gets the default header (blake3-256, 4/8/32 KiB); import has no `--hash`/`--chunk-profile`.

## Tests

- `cargo test -p slicefs-cli --test tar_import_tests` (macOS, bsdtar): `test result: ok. 12 passed; 0 failed`.
- Same in Docker (slicefs-fusetest, GNU tar 1.34, volume `slicefs-target-49-18`): 11 passed (before the mtime test), then `12 passed; 0 failed`.
- `cargo test -p slicefs-cli --test tar_import_tests --test seed_existing_tests --test tar_view_tests` after Task 1: 2 + 8 + 8 passed.
- `cargo test -p slicefs --no-fail-fast` (after the merge of develop): 11 results, 583 passed, 0 failed.
- `cargo test -p slicefs-cli --no-fail-fast` (after the merge, before the mtime test): 80 results, 1,152 passed, 0 failed, 14 ignored.
- `cargo test -p slicefs-cli --lib cli`: 45 passed (new `test_import_parse`).
- macOS CI set `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests`: 4 + 0 (5 ignored) + 5 passed.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok` (the script without `RUST_STABLE` stops: no `rustup` on this host).
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/time-inventory.sh --gate`: exit 0.
- Smoke check by hand (no `--name`): `slicefs import NEWSTORE in.tar --tar-view` printed one line (the tag ID); `root tar NEWSTORE ID` was the same bytes as `in.tar` (`cmp`).
- The full `slicefs` and `slicefs-cli` runs were at `2b2d7f91`; `b0e2e586` adds one test only (12/12 on macOS and in Docker).
- `cargo test --workspace` as one command was not run (exec rules: the touched crates in full).

## TDD Gate Compliance

- Task 1: RED 5315e78d failed with "unrecognized subcommand 'import'" (2 tests). GREEN 819ef7e9.
- Tasks 2 and 3: the rules came with the Task 1 feat commit, so their tests passed at first run (commits are `test(...)`). Mutation check: with the subtree removal off, `the_last_member_wins` fails (`m` keeps 2 links).
- Base counts: RED e21402b8 failed ("the counts line is on stderr"); GREEN e32ddd2c.
- Coordinator request: `a_directory_keeps_the_mtime_of_its_member` (directory member first, then 300 files, an implied subdirectory, a file over a file, a file over the subdirectory; the mtime stays 4242).

## Deviations from Plan

1. **Directory mtimes without a spilled map.** The metadata store never changes a directory mtime when a name is linked or unlinked (checked: `add_entry`, `make_directory`, `unlink_name`, `delete_inode`), so the member's mtime is set when the member comes and stays; a later member over the same directory sets it again (last wins). `SpillMap` keeps the first value of a key and has no iteration, so `SpillMap<8, 12>` could not do "last wins" nor "one pass at the end". No state per directory, no scratch folder (extra item 4 is moot). Test: `a_directory_keeps_the_mtime_of_its_member`, and `h` in `the_last_member_wins`.
2. **Devices stored, not skipped.** Q-49-2 is answered in 49-OWNER-DECISIONS (Linux `new_encode_dev` form) and seed stores devices; import stores char and block members in that form, and fails on numbers out of range.
3. **Parent that is not a directory** (file or symlink) is replaced by an implied directory (D-5 last wins); no symlink is followed (`a_parent_that_is_no_directory_is_replaced`).
4. **View rule widened (coordinator item 2 and advisor):** with `--tar-view`, an existing same-tree tag must have the same view root, not only a view: the same tree from other tar bytes has another view, and success would make `root tar X` differ from the input. Messages: "...has no tar view; use another name" and "...has another tar view; use another name". The rule lives in the shared `new_root`, so seed has it too (for seed, same tree means same canonical view unless the tag came from an import).
5. **[Rule 3] Files outside `files_modified`:** `crates/slicefs/src/tar/scan.rs` (`Scanner::get_mut`), `crates/slicefs-cli/src/cmd/mod.rs` (doc line), `scripts/storage-inventory.sh` (rule: the input file of import is a user file, not-storage).
6. **Extra refusals:** a hard link to a directory, a uid/gid above 32 bits (base256.tar fixture), a non-directory member at the root path.
7. **Extra tests:** the 49-12 fixtures gnu-long, pax-global and ustar-prefix keep their bytes too; CLI parse test.
8. **Crash run** with rounds=50 (exec rules), not 10.
9. **Process:** STATE.md, ROADMAP.md, REQUIREMENTS.md not updated (plan rule 1); this SUMMARY is in the main checkout and not committed.

## Known Stubs

None.

## Issues filed

None. No test failed on a first run, apart from the RED commits; no flake seen. #538, #541 and #549 did not fail in these runs.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: file-read | crates/slicefs-cli/src/cmd/offline.rs | `import` opens a user-named tar file (or stdin) before any store write; classified not-storage in the inventory |

T-49-40 (paths and hard links out of the tree): `normalize_path` on member paths and link targets, hard-link targets resolved in the tree only, no symlink followed; failures publish nothing (`unsafe_members_fail_the_import`). T-49-41 (RAM): one pass, the tee holds no bytes, files stream through `put_reader`, subtree removal holds one path of names, no per-directory state. T-49-42 (name spoofing): D-6 `same_tree_tag` plus the view-root check.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/import.rs (`pub fn run_import`: 1), crates/slicefs-cli/tests/tar_import_tests.rs (`fn the_import_view_keeps_every_byte`, `fn unsafe_members_fail_the_import`, `fn a_canonical_tar_is_a_fixed_point`: 1 each).
- FOUND commits 5315e78d, 819ef7e9, 66f9bd32, af486b06, b208e7d1, e21402b8, e32ddd2c, 2b2d7f91, b0e2e586 on the PR head.
