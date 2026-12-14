---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 06
subsystem: storage, storage-s3, docs
tags: [419, obj-01, d-17, delete, old-layer]
status: complete
requires: [48-02, 48-03, 48-05]
provides:
  - "storage without Packs, Roots, PackId, PackLimits, PartWriter, check_write, RootKey, Backend, open_writer, LocalPacks, LocalRoots, RetireList"
  - "S3Store with SharedPacks and Values only; no PREFIX/pack/<id> or PREFIX/root/<key> key"
  - "docs/design/storage-backends.md without the one-writer traits"
affects: [48-08, 48-10]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - crates/storage/src/lib.rs
    - crates/storage/src/local.rs
    - crates/storage/src/mem.rs
    - crates/storage/src/conformance.rs
    - crates/storage/tests/backends.rs
    - crates/storage-s3/src/lib.rs
    - crates/storage-s3/tests/common/mod.rs
    - crates/storage-s3/tests/stub.rs
    - crates/storage-s3/tests/emulator.rs
    - crates/chunk-store/tests/front_bounded_memory.rs
    - scripts/storage-s3/emulator.sh
    - docs/design/storage-backends.md
    - docs/design/store-format.md
  deleted:
    - crates/storage/src/retire.rs
    - crates/storage/tests/bounded_memory.rs
    - crates/storage-s3/tests/emulator_memory.rs
key-decisions:
  - "Stub tests that reached kept S3 code (settle, swap_value, get_root, read_object, delete) only through the old API were ported to Values/SharedPacks, not deleted"
  - "MemStore::crash keeps its torn parameter (no effect now) so callers in storage-engine and metadata tests stay unchanged"
  - "storage-s3 LIMITS stays as a private one-field type so storage-s3/src/shared.rs is unchanged (D-02 proof: empty diff)"
pr: 511
completed: 2026-12-11
plan_head_before: 1bf23c9f2c6750ba7b248d979912b1107a25078f
plan_head_after: e69e6db65833cd5acb72752f8c1740f35d32fd78
actuals:
  tokens: 28700
  tasks: 2
  commits: 8
---

# Phase 48 Plan 06: Delete the old one-writer layer Summary

The old one-writer layer (`Packs`, `Roots`, `open_writer`, the directory, memory and S3 implementations, `RetireList` and the `store()` conformance group) is deleted after a grep proved that no crate outside `storage` and `storage-s3` used it. No S3 key `PREFIX/pack/<id>` or `PREFIX/root/<key>` is written any more, so plan 48-08 can use `pack/<h2>/<hex>` with no clash.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/511 (head e69e6db65833cd5acb72752f8c1740f35d32fd78, base develop, not merged; head contains current develop)
- storage-s3.yml (workflow_dispatch on the branch, head e5f02538): run 48926453913, **success** (S3 backend rustfs + versitygw, two machines rustfs + versitygw). https://github.com/o2alexanderfedin/slicefs/actions/runs/48926453913
- After that run, origin/develop moved (#509, metadata only, no storage/storage-s3 file). Merged at e69e6db6; `cargo build --workspace --all-targets` ok on the merged head. The emulator run was not repeated.
- crash.yml (optional, not waited for): run 48928702849, https://github.com/o2alexanderfedin/slicefs/actions/runs/48928702849
- Multipart model for plan 48-10: `git show 1bf23c9f:crates/storage-s3/src/lib.rs` (old `begin`/`part`/`finish`/`abort` with `complete_multipart_upload ... if_none_match("*")`).

## Commits

- 34b0e1c2 refactor(48-06): delete the old one-writer layer (Packs, Roots) (#419)
- e5f02538 docs(48-06): the backend page without the old layer
- e69e6db6 merge of origin/develop (trailer added)

`commits: 8` is `git rev-list --count 1bf23c9f..HEAD`; it counts the 5 commits of #509 that came in with the develop merge. First-parent count: 3.

## Grep proof (base 1bf23c9f)

```
$ grep -rn 'open_writer\|LocalPacks\|LocalRoots\|dyn Packs\|dyn Roots\|impl Packs for\|impl Roots for\|PackId' crates --include='*.rs' | cut -d: -f1 | sort | uniq -c
  11 crates/storage-s3/src/lib.rs
   4 crates/storage-s3/tests/stub.rs
  18 crates/storage/src/conformance.rs
  20 crates/storage/src/lib.rs
  27 crates/storage/src/local.rs
  14 crates/storage/src/mem.rs
  12 crates/storage/src/retire.rs
   3 crates/storage/tests/backends.rs
   2 crates/storage/tests/bounded_memory.rs
$ grep -rlE '<name>' crates --include='*.rs' | grep -v '^crates/storage/\|^crates/storage-s3/'
PackLimits: none   PartWriter: none   RetireList: none   RootKey: none
Backend, check_write: hits in slicefs, slicefs-cli, metadata, chunk-store are other items
  (slicefs::Backend, chunk-store/slicefs check_write fns); one hit in a use-list window is a comment
  (metadata/tests/scrub_walk_tests.rs:17)
qualified storage::{Backend,check_write,PackLimits,PartWriter,RetireList,RootKey,PackId} outside the two crates: 0 each
```

All `storage::` paths used outside the two crates at the base: `conformance` (shared/journal/scratch), `encode`, `ErrorKind`, `FileSync`, `Listed`, `Lsn`, `MAX_KEY`, `mem::MemStore`, `mem::Op`, `mem_shared::*`, `PackName`, `Result`, `SharedDir`, `SharedPacks`, `Space`, `TempScratch`, `try_lock_brief`, `Values`, `Version`, `WriterId`. All kept.

## Deleted

- `storage/src/lib.rs`: `PackId`, `PackLimits`, `PartWriter`, `check_write`, `Packs`, `RootKey`, `Roots`, `Backend`, `open_writer`, the `pack_names` test; re-exports `LocalPacks`, `LocalRoots`, `RetireList`.
- `storage/src/local.rs`: `LocalPacks`, `LocalRoots`, `LIMITS`, `hex`, `make_dir`, `Sticky` and their tests (the relative-directory test now calls `make_dir_with`).
- `storage/src/retire.rs` (whole file).
- `storage/src/mem.rs`: packs, uploads, roots, the payload file and the pack/root `Op` values; tests cut to the journal assertions.
- `storage/src/conformance.rs`: `Handle`, `store`, `pages`, `race`, `pack_race`, `one_winner_takes_parts`, `root_values`, `root_race`, `root_create_race`, `retire_then_purge`, `stream`, `resident`, `bounded_memory` and their helpers.
- `storage/tests/bounded_memory.rs`; `storage/tests/backends.rs`: `local_store`, `local_root_create_race`, `mem_store`, `mem_root_create_race`.
- `storage-s3/src/lib.rs`: `impl Packs`, `impl Roots`, `packs`, `pack`, `parse`, `root`, `upload`, the multipart imports.
- `storage-s3/tests/emulator_memory.rs`; `emulator.rs`: `store`, `root_create_race`; `stub.rs`: `conformance` (old part), `another_writer_of_a_pack_is_found_by_its_mark`, `parts_that_are_gone` (multipart part), `parts_that_the_bucket_removed`, `a_purge_with_a_lost_answer`, the `Both` trait; `common/mod.rs`: `handle`, `paused_handle`.

## Kept

`Journal`, `Scratch`, `FileJournal`, `TempScratch`, `Lsn`, `Version`, `MAX_ROOT`, `FileSync`, `try_lock_brief`, `SharedDir`, `MemShared`, `MemStore` (journal), `mem::Op` (`Append`, `JournalSync`, `JournalRead`, `DropBefore`), all of `shared.rs`, the `shared`/`journal`/`scratch` conformance groups, the S3 helpers (`settle` with its multipart cases, `swap_value`, `get_root`, `get_value`, `read_object`, `read_it`, `look_pack`, `again`, `pause`, `body`, `Found`, `span`, `MARK`, `MARK_KEY`, `LIMITS`), and the multipart support of `tests/common/stub.rs`.

D-02: `git diff --stat origin/develop -- crates/storage/src/shared.rs crates/storage/src/shared_dir.rs crates/storage/src/mem_shared.rs crates/storage-s3/src/shared.rs` is empty.

## Acceptance greps

- `pub trait Packs` in storage/src/lib.rs: 0; `pub trait Roots`: 0; `pub trait Journal`: 1
- `/root/` in storage-s3/src/lib.rs: 0; `/pack/`: 0
- `pub fn shared` in storage/src/conformance.rs: 1
- `open_writer\|LocalPacks\|LocalRoots` in docs/design/storage-backends.md: 0; `^## NVMe 2.0`: 1 (section untouched)
- `gh pr list --head feature/48-06-old-layer-delete --base develop --json number --jq length`: 1
- `git merge-base --is-ancestor origin/develop HEAD`: 0 after the last push

## Tests run

- `cargo build --workspace --all-targets`: ok (before and after the develop merge)
- `cargo test -p storage -p storage-s3`: ok (storage lib 21, backends 4, mem_shared 16; storage-s3 lib 4, clock_adapter 2, stub 14, tls 1, emulator 3 ignored)
- `cargo test -p storage-engine --test branch_log_faults`: 3 ok
- `cargo test -p metadata --test branch_wal_tests`: 17 ok
- `cargo test -p slicefs --test backend_conformance`: 2 ok
- `cargo check -p slicefs-cli --features s3 --all-targets`: ok (storage-cli is in the workspace build)
- `scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0
- `docs-check.py pages`, `inbound`, `same-facts <draft> <final>` on storage-backends.md and store-format.md: ok
- storage-s3.yml run 48926453913: success

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/storage-backends.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |

## Deviations from Plan

1. **[Rule 2 - kept-code coverage] Stub tests ported, not deleted.** `a_write_with_a_lost_answer_is_found_by_its_mark`, `a_write_that_was_lost_on_its_way_is_made_again`, `a_swap_that_can_have_worked_is_never_a_plain_conflict`, `busy_server` (+ the paused-time test: least wait now 100 + 3 x 1700 ms), `strange_answers`, `the_keys_are_in_no_error`, `each_call_sends_what_it_should` were the only fault tests of `settle`, `swap_value`, `get_root`, `read_object` and the multi-key delete. Their kept-path assertions now call `Values::swap/get` (Space::Name) and `SharedPacks::write/read/each/remove`. New small test `a_removal_can_be_made_again` keeps the "removal with a lost answer is made again" case of `parts_that_are_gone`. Against plan rule 4 ("delete, do not rewrite").
2. **[Rule 2] `full_pages` on the emulator ported to `SharedPacks`** (1001 packs, page 1000) instead of deleted, so the server's page limits are still tested.
3. **Files outside `files_modified`:** `crates/storage-s3/tests/common/mod.rs` (`handle`, `paused_handle` used the deleted `Handle`), `crates/chunk-store/tests/front_bounded_memory.rs` (a doc comment named the deleted `Packs` test), `docs/design/store-format.md` (its "Format 10 names" paragraph said the old layer exists; now past tense, #419 removed it).
4. **`LIMITS` kept with a private one-field type** (`Limits { max_write }`) because `PackLimits` is deleted and `storage-s3/src/shared.rs` reads `LIMITS.max_write`; shared.rs stays unchanged.
5. **`MemStore::crash(_torn: bool)` keeps its parameter** with no effect (it was for packs). About 10 callers in storage-engine and metadata tests pass it. Follow-up: drop the parameter when those files are touched anyway. `MemStore::new()` still returns `Result` for the same reason.
6. **Doc: "Retire, then purge" removed whole**; its pointer to the engine collector moved to "Many writers" (one sentence with the link to storage-many-writers.md#collect). "The traits for one writer" became "The traits of this host" (Journal, Scratch). The Tests bullet on `bounded_memory.rs` now names `crates/chunk-store/tests/front_bounded_memory.rs`.
7. The develop merge after the emulator run moved the head (e5f02538 -> e69e6db6); the incoming change was metadata only. The emulator run was not repeated.
8. GSD state updates (STATE.md, ROADMAP, REQUIREMENTS, WINDOWS.md) not run: exec rules allow only this SUMMARY in the main checkout, uncommitted.

## Issues filed

None. No flake was seen.

## Known Stubs

None.

## Self-Check: PASSED

- PR #511 open into develop, head e69e6db6 on origin/feature/48-06-old-layer-delete (FOUND)
- commits 34b0e1c2, e5f02538 are ancestors of the head (FOUND)
- deleted files absent at the head: retire.rs, bounded_memory.rs, emulator_memory.rs (FOUND absent)
- storage-s3.yml run 48926453913 conclusion success, headSha e5f02538 (FOUND)
