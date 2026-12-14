---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 17
subsystem: tar view, seed, metadata (commit), slicefs-cli (root tar)
status: complete
tags: [tar-view, seed, root-tar, D-1, D-3, D-7, OBJ-07]
requires:
  - "49-04: Commit.view, View, VIEW_TAR_V1, FileWriter::push_chunk, for_each_entry"
  - "49-08: TarSink, StreamSink, walk_tree_with, WalkOptions"
  - "49-14: SeedOptions, SeedStats, both seed paths"
provides:
  - "slicefs::tar::view: ViewSink, ViewStats, build_view(meta, cs, &WalkOptions) -> (root, WalkStats, ViewStats), read_view(cs, root, out) -> u64"
  - "DictMetadataStore::set_next_view(Option<View>)"
  - "seed::SeedOptions::tar_view, SeedStats::view; slicefs seed --tar-view"
  - "slicefs::roots::{tar, write_tar, TarFrom}; slicefs root tar STORE REF [-o FILE]"
affects: [49-18, 49-20]
tech-stack:
  added: []
  patterns: ["a TarSink that stores literal bytes through a FileWriter and file data as push_chunk of each level-0 entry", "pending commit attribute kept in RefState and taken by the next commit in both arms (changed or unchanged tree)", "output writer that keeps the kind of the first write error, so BrokenPipe survives the wrapping of tar errors"]
key-files:
  created:
    - crates/slicefs/src/tar/view.rs
    - crates/slicefs-cli/tests/tar_view_tests.rs
  modified:
    - crates/metadata/src/store.rs
    - crates/slicefs/src/tar/mod.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/refs.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - scripts/storage-inventory.sh
decisions:
  - "The pending view lives in RefState (under the refs lock) and the next commit takes it before it decides whether to write a commit object: an unchanged tree drops it, as the message"
  - "Scratch of the view walk (seed) and of the stream walk (root tar): a new folder per run (tempfile::Builder tempdir), removed at the end, in --scratch when the caller gives one, else in temp_dir() itself; no fixed shared folder is made for it"
  - "root tar opens the ref with store_io_read_ref(hold = true) and RenewThread::start_hold, then gives the hold back (cs.close) at the end; Branch and Temp open as branches, Tag and Pin as tags"
  - "root tar -o FILE makes the file at the first byte (LazyFile): a bad ref leaves an existing file as it was; an error after the first byte removes the file; a closed stdout exits 0 (OutWriter keeps the first write error kind)"
  - "A view kind other than VIEW_TAR_V1 is not written by root tar; the commit decoder refuses unknown kinds already (49-04)"
metrics:
  duration: "about 2 h"
  completed: 2026-12-12
estimate:
  tokens: 130000
  tasks: 3
actuals:
  tokens: 14800   # chars/4 of the plan diff (crates and scripts, without the develop merge: 59,263 bytes)
  tasks: 3
  commits: 18     # MEASURED: git rev-list --count 881899c4..3acac02d; 12 first-parent (11 own + 1 merge), 6 came with the merge of develop (49-13, PR #570)
plan_head_before: 881899c45194291e60c066a094033dd308975a59
plan_head_after: 3acac02dfbffad61b12ad00ed0e887643a76dbd7
pr: 571
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49083912260
---

# Phase 49 Plan 17: stored tar view and root tar Summary

`slicefs seed --tar-view` stores the canonical tar of the seeded tree as an SFM1 manifest (header, padding and end-block bytes as new chunks; file data as the files' own level-0 chunks by ID) that the version 2 commit object links; `slicefs root tar STORE REF [-o FILE]` writes that view, or streams the canonical tar of a commit with no view, with the same bytes either way.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/571 (base develop, head `3acac02d`, contains origin/develop `3b900a41` (49-13, PR #570) through a merge). Part of #281. Not merged. CI snapshot at the last push: Linux, macOS and Release scripts pending (not waited for).
- Branch: `feature/49-17-seed-tar-view` (coordinator name; the plan named `feature/49-17-stored-tar-view`).
- Crash run (optional, dispatched once after the first push, `mode=both rounds=50`, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49083912260. It ran on head `35ffca9a`, not on the final head; no second run was dispatched.

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 RED | 5d8712f7 | test(49-17): stored tar view equals a fresh stream (RED) |
| 1 GREEN | de676976 | feat(49-17): seed --tar-view stores the canonical tar view (D-1) |
| 2 RED | e50b4f48 | test(49-17): root tar and stable view bytes (RED) |
| 2 GREEN | 4acf9487 | feat(49-17): slicefs root tar (OBJ-07) |
| 3 | 1524c4f2 | test(49-17): tag view request count and collector |
| docs | ed6a01a5 | docs(49-17): the seed module text names --tar-view |
| fix | 35ffca9a | test(49-17): list names as bytes in the collector test (raw names on Linux) |
| review | af84e7a3 | fix(49-17): the seed view scratch makes no fixed shared folder |
| review | fff95ab2 | fix(49-17): root tar -o makes the file at the first byte |
| merge | 3d0091fc | Merge remote-tracking branch 'origin/develop' (49-13, #570) |
| coord RED | 8b49ef69 | test(49-17): a --tar-view seed refuses a same-tree tag with no view (RED) |
| coord GREEN | 3acac02d | feat(49-17): a --tar-view seed refuses a same-tree tag with no view |

## View size (planner risk on view size)

Literal chunks are one run per file with data, plus one run at the end: `push_chunk` cuts the buffered literal bytes before each file, so each run is at least one new chunk (small runs, about 512 bytes to a few KiB: the padding of the last file and the headers of the entries up to the next file with data; directories, symlinks, hard links, empty files and FIFOs add only header bytes to the run).

| Tree | Files with data | Level-0 entries | Literal chunks | View bytes |
|---|---|---|---|---|
| test tree, macOS (no raw name) | 5 | 29 | 6 | 223,232 |
| test tree, Linux (with raw name) | 6 | 31 | 7 | 224,256 |

So a view of N files with data has about N + 1 literal chunks (more only when a run passes the profile max of 32 KiB, for example a long run of empty files or directories). For a tree of many small files the view roughly doubles the count of level-0 objects (one literal chunk next to each file chunk); the bytes stay small (headers). `SeedStats::view` (`ViewStats { bytes, literal_bytes, literal_runs, shared_chunks }`) reports these counts for each seed.

## Tests

- `cargo test -p slicefs-cli --test tar_view_tests` (macOS, bsdtar): `test result: ok. 5 passed` after Task 2; with `--features s3` after Task 3: `test result: ok. 7 passed; 0 failed`.
- `cargo test -p metadata --test commit_view_tests`: `test result: ok. 5 passed` (the version 1 golden bytes unchanged).
- `cargo test -p slicefs-cli --lib cli`: `test result: ok. 44 passed` (new `test_seed_tar_view`, `test_root_tar_parse`).
- Full crates at `1524c4f2`+docs (before the test-only fix commit): `cargo test -p metadata --no-fail-fast` 24 results, 315 passed, 0 failed, 4 ignored; `-p slicefs` 11 results, 582 passed, 0 failed; `-p slicefs-cli` 78 results, 1137 passed, 0 failed, 14 ignored.
- macOS CI set plus this test, `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests --test tar_view_tests`: 4 + 0 (5 ignored) + 5 + 7 passed.
- After the fix commit 35ffca9a: `cargo test -p slicefs-cli --features s3 --test tar_view_tests`: `ok. 7 passed`.
- After the two review fixes (seed scratch, lazy `-o` file, new test `a_view_into_a_store_with_data`): `mount_roots_tests` 11, `root_commands_tests` 21, `root_commit_tests` 27, `seed_existing_tests` 8, `seed_facts_tests` 5 (1 ignored), `seed_parallel_tests` 3, `seed_snapshot_tests` 1, `tar_view_tests` 7 then 8 passed, 0 failed; `cargo test -p slicefs --no-fail-fast` 582 passed, 0 failed; `cargo test -p slicefs-cli --lib cli` 44 passed; clippy.sh ok.
- After the merge of develop 3b900a41 (head 3d0091fc): `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests --test tar_view_tests`: 4 + 0 (5 ignored) + 5 + 8 passed, 0 failed; inventory self-test, gate and time gate exit 0.
- Linux Docker (image slicefs-fusetest, GNU tar 1.34, root, volume `slicefs-target-49-17`): first run `5 passed; 1 failed` (`a_round_keeps_the_seed_view`: the test listed names with `list_directory`, which refuses the raw name; test bug, fixed in 35ffca9a); second run `test result: ok. 6 passed; 0 failed` (GNU tar extracts the view with the raw name).
- D-7 counts (S3 stub, root tar of a tag with a view): `header=10 lease=1 other=5 pack_data_get=29 pack_table_get=0 snap_get=1 value=3 (header reads: 2)`.
- Collector (dir store, ManualClock): rounds with the live tag `packs: 0` (frozen 2); after `root delete t`: `packs: 2, snaps: 1`, every literal chunk gone.
- Broken pipe by hand: `slicefs root tar STORE v | head -c 100` exit 0, no message.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0; `scripts/time-inventory.sh --gate`: exit 0.
- `cargo test --workspace` not run as one command (owner rules: the touched crates in full).

## TDD Gate Compliance

- Task 1: RED 5d8712f7 (stubs: `set_next_view` no-op, `ViewSink` stores nothing) failed on the assertion "None: the head commit links a view". GREEN de676976.
- Task 2: RED e50b4f48 (`roots::tar` and `write_tar` give an error) failed 3 tests on the exit-status and `expect` assertions. GREEN 4acf9487.
- Task 3: the tests passed at first run (the behavior came with Tasks 1 and 2: the snapshot object holds the view since 49-04), so the commit is `test(...)` only; no read path change was needed.

## Deviations from Plan

1. **[Rule 3] `crates/slicefs-cli/src/cmd/offline.rs`** (not in `files_modified`): it destructures `Cmd::Seed` and builds `SeedOptions`, so it takes the new field.
2. **[Rule 3] `scripts/storage-inventory.sh`**: three rules (seed `store_view` scratch folder: host-local; root tar scratch folder: host-local; root tar output file: not-storage), else the gate fails.
3. **`build_view` signature**: `build_view(meta, content, &WalkOptions) -> (root, WalkStats, ViewStats)` (the plan had `build_view(meta, content) -> ObjectKey`): the caller gives the scratch folder and link budget, and gets the counts for the SUMMARY numbers.
4. **Scratch**: a new folder per run, removed at the end (coordinator preference), in `--scratch` (`SeedOptions::scratch`) when given, else in `temp_dir()` itself; the view build does not make the fixed `slicefs-seed` folder (the first version did, on every `--tar-view` seed; fixed in af84e7a3 after review). The spill files in it are anonymous. The tmpfs cost stays: on a host with an in-memory `/tmp`, spilled hard-link runs stay in RAM. The 49-11 costs of the seed's own fixed folder are unchanged.
5. **SHA-256 comparison**: the tests compare the full bytes (equal bytes give equal SHA-256) and the view root IDs; slicefs-cli has no sha2 dev-dependency, and none was added.
6. **[Rule 1] root tar -o**: the first version made the file before the ref resolved, so a typo in REF truncated and removed a good file; fixed in fff95ab2 (the file is made at the first byte), with a test.
7. **Extra test** `a_view_into_a_store_with_data`: `--tar-view` into a store with data, with and without `--dedup-from` (the view build reads the manifests through the lean front).
8. **Collector test store**: a store with only the tag (seed `--name t`); deleting it frees every pack of the store, so the test checks the literal chunks are gone. File-chunk sharing with a live tree after a view dies is covered by `a_collector_round_keeps_the_view` (49-04).
9. **Crash run**: `rounds=50` (owner rules), not 10 (plan text).
10. **Workspace test**: per-crate full runs (owner rules), not `cargo test --workspace`.
11. **Process**: branch `feature/49-17-seed-tar-view` (owner rules, not the executor `agent-*` allow-list); STATE.md, ROADMAP.md and REQUIREMENTS.md not updated (plan rule 1); this SUMMARY is written in the main checkout and not committed.

## Coordinator decision (implemented)

- A tag never changes: `seed --tar-view --name X`, where X has the same tree and no view, fails with "the tag X exists with the same tree but has no tar view; use another name" (`tag_has_view` reads the commit object of X, no hold). X with a view stays a success (D-6); without `--tar-view` nothing changes. Test `a_named_view_seed_refuses_a_tag_with_no_view`: RED 8b49ef69 failed on "x has no view: a --tar-view seed of x is refused: ()"; GREEN 3acac02d.
- Last run at 3acac02d (`--features s3`): mount_roots 11, root_commands 21, root_commit 27, seed_existing 8, seed_facts 5 (1 ignored), seed_parallel 3, seed_snapshot 1, tar_view 9, fixed_commit_mount 4, store_spec 5, s3_front 0 (5 ignored), 0 failed; `--lib cli` 44 passed; clippy.sh ok; inventory gate ok. develop had not moved (3b900a41).

## Known limits (reported, not fixed)

- A commit whose tree equals the head tree writes no commit object, so a pending view is dropped (documented on `set_next_view`). A seed always makes a new tree in its own front, so this does not hit seeds.
- `root tar` of a branch writes its last commit, not uncommitted changes of a mount (documented in the command help).

## Leftovers for plan 49-20 (docs)

- `docs/user/README.md`: `seed --tar-view` and `slicefs root tar`.
- `docs/design/store-format.md` / `refs.md`: the view is now made by `seed --tar-view`.

## Known Stubs

None.

## Issues filed

None. One test failure was seen: the first Linux Docker run of `a_round_keeps_the_seed_view` failed with `called Result::unwrap() on an Err value: InvalidName("raw-\\xff: the name is not UTF-8: use the byte API")`. Cause: the test listed names with `list_directory` (text names). Fix: 35ffca9a lists names as bytes; the next Docker run passed. It is a test bug, not a flake. #538, #541 and #549 did not fail in these runs.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: file-write | crates/slicefs/src/roots.rs | `root tar -o FILE` creates (truncates) a user-named file at the first byte and removes it on a later error; user-side output only, classified not-storage in the inventory |

T-49-38 (view differs from tree) mitigated: `ViewSink::file_data` checks the content length before any data and the sum of entry lengths after; the equality tests compare view and stream. T-49-39 (RAM) mitigated: the 49-08 walk is bounded, the FileWriter streams, `for_each_entry` holds one path of nodes, `read_view` and root tar use 64 KiB buffers.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/tar/view.rs (`pub struct ViewSink`: 1); crates/slicefs-cli/tests/tar_view_tests.rs (`fn the_stored_view_equals_a_fresh_stream`: 1, `fn two_seeds_give_the_same_view`: 1, `fn a_tag_view_reads_with_one_snapshot_get`: 1).
- FOUND commits 8b49ef69, 3acac02d, 5d8712f7, de676976, e50b4f48, 4acf9487, 1524c4f2, ed6a01a5, 35ffca9a, af84e7a3, fff95ab2, 3d0091fc on the PR head.
