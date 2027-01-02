---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 04
subsystem: metadata
tags: [meta-error, busy-store, non-exhaustive, errno, rehash, replay]

requires:
  - phase: 71-03
    provides: the flush wait of the engine ends with Busy(slot_stall); ChunkStore::sync gives the busy error
provides:
  - MetaError::Busy { stall, source } (non_exhaustive), MetaError::busy, MetaError::busy_unknown; MetaError is non_exhaustive
  - chunk_store::store_busy_limit (the limit of a stall exit only), chunk_store::test_busy_error (doc hidden)
  - metadata::store_io::busy_or, the one mapping of a store error to MetaError, at every busy site of a commit
  - the cut gives Busy by its own busy mark; the errno of Busy is EIO; rehash keeps Busy inside RehashError::Io
  - DictMetadataStore::test_busy_inode_reads and test_busy_lookups (doc hidden test seams)
affects: [71-07, 71-08, 71-09, 71-11, 71-12, 71-13]

tech-stack:
  added: []
  patterns:
    - "A stalled-store rig with no hand-back (`on_a_stalled_store`): `slow_disk` holds both slots, the test thread runs in `drive` and meets the engine stall"
    - "`on_a_full_stalled_store`: the same rig with the ordinary open pack at its object cap, so a put of the body waits in the slot wait of the put"
    - "A commit whose only new object is the root record: frozen file times, an entry made and removed again, so the tree puts are hits"

key-files:
  created:
    - crates/metadata/src/busy_map_tests.rs
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-04-red-busy.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-04-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-04-suites.log
  modified:
    - crates/slicefs-traits/src/metadata.rs
    - crates/chunk-store/src/lib.rs
    - crates/metadata/src/lib.rs
    - crates/metadata/src/store_io.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/pmap.rs
    - crates/metadata/src/closure.rs
    - crates/metadata/src/xattr.rs
    - crates/metadata/src/rehash/mod.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/oplog.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/coverage_boost_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs

key-decisions:
  - "A1 (reversible): Busy maps to EIO in both errno functions"
  - "A2 (reversible): Busy { stall: Option<Duration>, source: Option<io::Error> }, the variant non_exhaustive, built only by MetaError::busy and MetaError::busy_unknown"
  - "A3 (reversible): busy_or lives in metadata::store_io"
  - "A busy hot-path tree flush keeps its store error for the next commit (kept_flush_error), not only its text"
  - "Only a gone inode is ENOENT also at the open on a follower view and at the size change of a closed file (both gave ENOENT for any read error)"

requirements-completed: []

actuals:
  tokens: 18200  # chars/4 of the crate diff against the plan start
  tasks: 3
  commits: 6  # measured from the ledger at summary time; the summary commit comes after
plan_head_before: adc7ea3909d2ce01cf27ca8c761e8c99b896f7d9
plan_head_after: e7792babab2fd4996b5d85ddf4d264ea54154e55

duration: 110min
completed: 2026-12-28
status: complete
---

# Phase 71 Plan 04: MetaError::Busy Summary

**A busy store has one typed error, `MetaError::Busy`, on every metadata path. `MetaError` is `#[non_exhaustive]`. One function, `metadata::store_io::busy_or`, maps a busy store error to `Busy` at each commit site, also where it was `Corrupted` before. The cut gives `Busy` by the busy mark of its own flush. Each match on `MetaError` in the workspace handles `Busy` on purpose, and no wildcard arm hides it.**

## What changed

- `slicefs-traits` `MetaError`:
  - `#[non_exhaustive]` on the enum.
  - New variant `Busy { stall: Option<Duration>, source: Option<std::io::Error> }`, also `#[non_exhaustive]`, with `#[source]` on `source`.
  - Text with a stall limit: "the store is busy: it made no progress for 10 s (no pack upload ended); try the call again". Text with no stall limit: "the store is busy; try the call again".
  - The only constructors: `MetaError::busy(stall, source)` and `MetaError::busy_unknown()`.
- `chunk-store`:
  - The private `StoreWaitTimeout` keeps its text, the limit and the exit kind (stall or hand-back). The text did not change.
  - `pub fn store_busy_limit(&dyn Error) -> Option<Duration>`: the limit of a stall exit; `None` for a hand-back exit and for any other error. It looks through `io::Error::get_ref` as `is_store_busy` does.
  - `#[doc(hidden)] pub fn test_busy_error(limit, stall) -> Error`: the value of a real busy exit, with no busy mark. `slot_busy` and `test_busy_error` build the error through one private builder, `busy_error`.
- `metadata`:
  - `store_io::busy_or<E>(e: E, other: impl FnOnce(E) -> MetaError) -> MetaError`. A busy error becomes `MetaError::busy(store_busy_limit(&e), Some(io::Error::other(e)))`. Any other error gets `other(e)`, the old mapping of the site.
  - The sites: see the table below.
  - `kept_flush_error` (store.rs): a busy hot-path tree flush keeps its store error for `begin_put_sync`. Before, it kept only the text.
  - The put error of the empty manifest tree (`DictMetadataStore::new`) keeps the store error, not the whole `prolly::Error`.
  - `prepare_manifest` gives `Busy` for a busy page put.
  - Rehash: `walk_err` maps a busy walk to `RehashError::Io(io::Error::other(MetaError::Busy))`, not `RehashError::Corrupt`. No new variant of `RehashError`.
  - Test seams (doc hidden): `DictMetadataStore::test_busy_inode_reads(ino, n)`, the next `n` reads of the inode give `MetaError::busy_unknown()`; `DictMetadataStore::test_busy_lookups(dir, n)`, the next `n` lookups of a name in the directory give it.
- `slicefs`:
  - `meta_error_to_fuse_errno` and `meta_error_to_errno`: `MetaError::Busy { .. } => EIO` (A1). Then a wildcard arm, last, that runs `debug_assert!(false, "a MetaError variant with no arm: {e:?}")` and gives EIO.
  - `manifest_err`: `Busy` sets the busy mark of the thread.
  - `commit_cut_begin_with`: clears the busy mark before each `flush_cell`. After an error it gives `MetaError::busy_unknown()` when the mark is set, and sets the mark again (a retry loop, `retry_busy`, tells busy by the mark). Else it gives the old `Corrupted` text.
  - Replay pre-check of a change (`oplog.rs`): an own arm for `Busy` above `Err(e)`. The record stops with a text that says the store is busy, and the arm sets the busy mark of the thread (it never clears it), so the record retry of Plan 71-07 sees busy.
  - `open_on_view` and the size change of a closed file: the errno of the read error (`meta_error_to_errno`), so only a gone inode is ENOENT. Before, both gave ENOENT for any read error.
  - The lookup of the rename target: `Busy` joins the `NameTooLong` arm and stops the rename with EIO. Before, any lookup error but `NameTooLong` meant "no target".

## The value that each site gives to `busy_or`

| Site | Value |
|------|-------|
| `store.rs` node write (`w.result()`) | `io::Error` (`io::Error::other(chunk_store::Error)` from `NodeWriter::put_with`) |
| `store.rs` `begin_put_sync` | `io::Error`: from `kept` (as above), from `kept_flush_error` (the source of `Busy`: `io::Error::other(chunk_store::Error)`), or the empty-tree error (`io::Error::other(chunk_store::Error)`) |
| `store.rs` `begin_commit_sync` | `io::Error` (`StoreIo::failed`: `io::Error::other(chunk_store::Error)`) |
| `store.rs` store sync `cs.sync()` | `chunk_store::Error` |
| `store.rs` content sync `pre_root_sync` | `io::Error` (`filesystem.rs` maps `cs.sync()` with `io::Error::other`) |
| `store.rs` `prepare_manifest` | `io::Error` (`NodeWriter::result`) |
| `store_io.rs` `node_err` | `chunk_store::Error`, before the old match takes the inner `io::Error` out |
| `pmap.rs` `tree_err` | `chunk_store::Error` from `prolly::Error::Store(e)` |
| `closure.rs` `view_of`, `check_object`, `check_value` | `chunk_store::Error`, before the old match |
| `xattr.rs` `spill` | `chunk_store::Error`; another error is now `MetaError::Io(io::Error::other(e))` (typed, same text) |

`wal.commit_head` and `sync_for_replay` did not change: they are journal errors, never busy.

## P17: no ZERO key reaches a root

`NodeWriter::put_with` gives `ObjectKey::ZERO` for a failed put and keeps the first error. `finish_inner` checks `w.result()` (now through `busy_or`) before the install block (`install_and_settle`) and before any sync. So a busy root-record or commit-object put returns `Busy`, the trees get no new roots, and no ZERO key reaches a root. `a_commit_whose_node_write_meets_a_stalled_store_gives_meta_error_busy` checks that the head does not move and that the next commit succeeds. A failed tree apply returns before the `NodeWriter` puts, and a failed hot-path flush requeues its edits, as before.

## MetaError audit

The compiler (`cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets`) named two matches. The grep of the plan (`MetaError::NotFound(_)`, `get_inode(..).is_err()`, `test_getattr(..).is_err()`) and a grep of every pattern arm on a `MetaError` variant and of `.ok()` on a metadata read found the rest. Lines are at commit `4c5c7d6a`.

| File:line | Match | Result for `Busy` | Found by |
|-----------|-------|-------------------|----------|
| `slicefs/src/filesystem.rs:2971` `meta_error_to_fuse_errno` | exhaustive | explicit arm: EIO; wildcard last with `debug_assert` | compiler |
| `slicefs/src/filesystem.rs:2996` `meta_error_to_errno` | exhaustive | explicit arm: EIO; wildcard last with `debug_assert` | compiler |
| `slicefs/src/filesystem.rs:335` `manifest_err` | `match &e` | explicit arm: sets the busy mark; EIO | grep |
| `slicefs/src/filesystem.rs:3018` `getxattr_errno` | `NotFound` arm, then `e =>` | EIO through `xattr_errno` and `meta_error_to_errno`; no change | grep |
| `slicefs/src/filesystem.rs:3029` `xattr_errno` | `NameTooLong` arm, then `e =>` | EIO through `meta_error_to_errno`; no change | grep |
| `slicefs/src/filesystem.rs:3145` reclaim, `delete_inode` | `Ok(()) \| Err(NotFound)` | logged as an error, as any error; not a skip of data; no change | grep |
| `slicefs/src/filesystem.rs:3261` overlay, `get_manifest(..).ok()` | `.ok()` | `None`; with content the step gives EIO (`old.ok_or(EIO)`); no change | grep |
| `slicefs/src/filesystem.rs:4862` `open_on_view`, `get_inode(..).is_err()` | was: any error is ENOENT | changed: `meta_error_to_errno`, EIO | grep (plan) |
| `slicefs/src/filesystem.rs:5003` cut relog, `get_inode(..).ok()` | `.ok()` | the relog record gets no later ctime; see "Deferred" | grep |
| `slicefs/src/filesystem.rs:5268` size change of a closed file, `get_inode(..).is_err()` | was: any error is ENOENT | changed: `meta_error_to_errno`, EIO | grep (plan) |
| `slicefs/src/filesystem.rs:5304` `setattr_size_closed`, `get_manifest` | `NotFound` arm, then `Err(_)` | EIO; no change | grep |
| `slicefs/src/filesystem.rs:5867` rename target lookup | was: `Err(_) => None` | changed: joins the `NameTooLong` arm, EIO; test `a_noreplace_rename_whose_target_lookup_is_busy_stops_with_eio` | grep |
| `slicefs/src/filesystem.rs:6388` xattr create/replace, `xattr_len` | `NotFound` arm, then `Err(e)` | EIO through `xattr_errno`; no change | grep |
| `slicefs/src/filesystem.rs:6234` `open_logged` (`if let Err(e) = get_inode`) | binding arm | `meta_error_to_errno`: EIO, not ENOENT; no change (#850) | context |
| `slicefs/src/filesystem.rs` `commit_cut_begin_with` | flush errno | changed: `busy_unknown()` by the own mark (cleared before each flush) | plan |
| `slicefs/src/oplog.rs:354` replay pre-check of a change | `NotFound` arm, then `Err(e)` | changed: own arm, stops the record, busy mark set | grep (plan) |
| `slicefs/src/oplog.rs:466` replay `Truncate` | `matches!(.., NotFound)` | not a skip: `Err(bad("truncate"))`; no change | grep (plan) |
| `slicefs/src/import.rs:401` lookup | `NotFound` arm, then `Err(e)` | an error text; no change | grep |
| `slicefs/src/tar/tree.rs:471` `content_key` | `NotFound` arm, then `Err(e)` | an error; no change | grep |
| `slicefs/src/mount.rs:514` `load_error` | `Corrupted(FLAT..)` arm, then `_` | the error text; no change | grep |
| `slicefs/src/stats.rs:89` `get_manifest(..).unwrap_or_default()` | stats only | an empty manifest in a count; no data path; no change | grep |
| `metadata/src/rehash/mod.rs:166` `walk_err` | `Io` arm, then `e =>` | changed: explicit arm, `RehashError::Io(io::Error::other(e))` | plan |
| `metadata/src/store.rs:287` `kept_flush_error` | new | the store error is kept. A `Busy` with no source goes to the text arm; it cannot come here: a tree flush gets `Busy` only from `tree_err`, and `busy_or` always sets the source | new |
| `metadata/src/closure.rs:63` view check | `Corrupted` arm, then `e => e` | passed on; no change | grep |
| `metadata/src/inode.rs:85` `decode` | `Corrupted` arm, then `e =>` | text; the decoder gives no `Busy`; no change | grep |

From the result side (each production ENOENT and ENODATA of `crates/slicefs/src`, each `skipped += 1` of `oplog.rs`, each `Err(_) =>` and `map_err(|_| ..)` after a metadata call):

| File:line | Site | Result for `Busy` |
|-----------|------|-------------------|
| `slicefs/src/oplog.rs:347` | pre-check skip | only `NotFound` (see above) |
| `slicefs/src/oplog.rs:431` | replay `Write` skip | only an open that gives ENOENT; `open_logged` gives EIO for `Busy` |
| `slicefs/src/oplog.rs:467` | replay `Truncate` skip | only `NotFound` |
| `slicefs/src/filesystem.rs:5751` `link_logged` | ENOENT for an orphan (`nlinks == 0`) | the read error gives its errno (EIO) first |
| `slicefs/src/handlers.rs:483` removexattr | ENOENT becomes ENODATA | `Busy` is EIO through `xattr_errno`, never ENOENT |
| `slicefs/src/filesystem.rs:6265` `test_getxattr` | `map_err(|_| ENODATA)` | a test helper only (no production caller) |
| `slicefs/src/filesystem.rs:6015` `readlink_bytes` | `get_manifest(..).map_err(|_| EINVAL)` | EINVAL for any read error, as before; an error, not a skip; see "Deferred" |
| `slicefs/src/filesystem.rs:6138` readdir kind | `get_inode` error gives `RegularFile` | a kind hint of an old entry with no type, as for any read error; see "Deferred" |
| `slicefs/src/filesystem.rs` (about 20 sites) | `map_err(|_| libc::EIO)` after a metadata or content call | EIO, as A1 |
| `slicefs/src/tar/mount.rs` | ENOENT of the fixed tar view | no `MetaError` |

The crates `slicefs-cli`, `storage*`, `prolly` and the benchmarks have no match on `MetaError` in production code. The rest are asserts and `matches!` in tests.

**A1: Busy maps to EIO (reversible).** No errno means "busy" (REQUIREMENTS DOC-02), and EAGAIN is wrong for a blocking `write(2)`.

## Tests

| Test | Level | Red at |
|------|-------|--------|
| `store_busy_tests::a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy` | integration, real engine stall | the stub state of task 1 (`Corrupted("commit: object sync failed: ..")`, 10 s, 1 slot wait) |
| `chunk_store::store_busy_tests::a_hand_back_busy_error_has_no_stall_limit` | unit | the stub state of task 1 (`None` for the stall exit) |
| `slicefs_traits` `busy_tests::the_busy_text_names_the_stall_limit_only_when_it_is_known`, `the_busy_error_gives_its_store_error_as_the_source` | unit | new variant |
| `metadata busy_map_tests::busy_or_keeps_other_errors` | unit | new function |
| `store_busy_tests::a_commit_whose_node_write_meets_a_stalled_store_gives_meta_error_busy` | integration | task 1 commit (`Corrupted("commit: node write failed: ..")`) |
| `store_busy_tests::an_object_sync_that_is_busy_gives_meta_error_busy` (three cases: hot-path put, hot-path tree flush, kept node-store error) | integration | task 1 commit (all three `Corrupted("commit: object sync failed: ..")`) |
| `store_busy_tests::a_commit_whose_content_sync_is_busy_gives_meta_error_busy` | integration, second store | task 1 commit (`Corrupted("commit: content sync failed: ..")`) |
| `store_busy_tests::an_xattr_put_on_a_busy_store_keeps_the_busy_type` | integration | task 1 commit (`Io` with only the text) |
| `metadata busy_map_tests::node_err_of_a_busy_store_error_is_busy`, `tree_err_of_a_busy_store_error_is_busy` | unit | task 1 commit (`Io`) |
| `store_busy_tests::a_cut_whose_flush_of_an_open_file_is_busy_gives_meta_error_busy` (busy cut, and a stale mark with a real flush error) | integration | task 2 commit (`Corrupted("cut: flush of open file 2 failed: errno 5")`) |
| `metadata rehash::tests::a_busy_rehash_error_keeps_meta_error_busy_in_its_chain` | unit | task 2 commit (`Corrupt(..)`) |
| `slicefs oplog::tests::a_change_whose_inode_read_is_busy_stops_the_replay_and_keeps_the_busy_mark` | unit | task 2 commit (no busy mark) |
| `slicefs oplog::tests::a_size_change_of_a_closed_file_whose_inode_read_is_busy_is_eio_not_enoent` | unit | task 2 commit (ENOENT) |
| `follow_tests::an_open_on_a_view_whose_inode_read_is_busy_is_eio_not_enoent` | e2e (writer and follower mounts) | task 2 commit (ENOENT) |
| `slicefs filesystem::tests::a_noreplace_rename_whose_target_lookup_is_busy_stops_with_eio` | unit | the old rename arm (EEXIST, not EIO); written after the fix, run on the old arm |
| the busy-mark asserts of `a_cut_whose_flush_of_an_open_file_is_busy_gives_meta_error_busy` | integration | the cut with no second mark ("a busy cut cleared the busy mark") |
| `coverage_boost_tests::every_meta_error_variant_has_its_own_errno_arm`, the two `..._all_variants` tests (with `Busy` and `NameTooLong`) | unit | green at the task 2 commit (task 1 added the arms); red by M24 |

All red results are in `71-04-red-busy.log`. Each red is an assert, not a compile error, a rig panic or a watchdog. One first run of `an_object_sync_that_is_busy_gives_meta_error_busy` had a rig fault (the raw page was a small object, so its put did not wait); the log keeps it and the fixed run.

## Mutations (`71-04-mutations.log`)

| Mutation | Change | Killing tests | Result |
|----------|--------|---------------|--------|
| M12 | the `busy_or` call at the store sync (`cs.sync()`) removed | `a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy` | red |
| M32 | `busy_or` always returns `other(e)` | the five `store_busy_tests` of this plan (store sync, content sync, node write, object sync, xattr) and `busy_or_keeps_other_errors`, `node_err_of_a_busy_store_error_is_busy`, `tree_err_of_a_busy_store_error_is_busy` | red |
| M24 | the explicit `Busy` arm of `meta_error_to_errno` removed | `every_meta_error_variant_has_its_own_errno_arm`, `test_meta_error_to_errno_all_variants` ("a MetaError variant with no arm") | red |
| extra (P6) | the cut does not clear the busy mark before `flush_cell` | `a_cut_whose_flush_of_an_open_file_is_busy_gives_meta_error_busy` (stale mark gave `Busy`) | red |
| extra | the replay pre-check `Busy` arm does not set the busy mark | `a_change_whose_inode_read_is_busy_stops_the_replay_and_keeps_the_busy_mark` | red |
| extra | the busy cut does not set the mark again | `a_cut_whose_flush_of_an_open_file_is_busy_gives_meta_error_busy` | red |
| extra | the rename target arm without `Busy` | `a_noreplace_rename_whose_target_lookup_is_busy_stops_with_eio` | red |

After each revert, `git diff --quiet -- <file>` exits 0. No mutation survived. The tree is clean.

## Suites (`71-04-suites.log`)

One background job of `71-suites.sh` with a cap of 90 min, on HEAD `e7792bab`. The last line is `SUITES runs=5 failed=0`, and the suite check of rule 6 exits 0.

| Suite | Test binaries | Passed | Failed | Ignored |
|-------|---------------|--------|--------|---------|
| `-p slicefs-traits` | 2 | 5 | 0 | 0 |
| `-p chunk-store` | 15 | 225 | 0 | 3 |
| `-p metadata` | 24 | 328 | 0 | 4 |
| `-p slicefs --lib` | 1 | 857 | 0 | 6 |
| `-p slicefs-cli --test store_busy_tests --test coverage_boost_tests --test follow_tests` | 3 | 153 | 0 | 0 |

The counts include the doc tests. The six ignored tests of `slicefs --lib` are the red tests of Plan 71-01. The first job, on `ea857a7d`, also ended with `SUITES runs=5 failed=0` (1567 passed, 0 failed, 13 ignored); see deviation 7. No flake was seen in either job or in the foreground runs.

## Gates

- `scripts/time-inventory.sh --gate`: exit 0 (`unclassified=0`, `fixed-wait=0`, `unmarked=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- `scripts/fault-ledger.sh --strict`: exit 0, `LEDGER ok rows=22`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok`.
- `scripts/safety/model.sh` was not run: `retry.rs`, the gate wake and the park did not change.
- No package added: `git diff --quiet "$(cat 71-base.txt)" -- Cargo.lock crates/*/Cargo.toml` exits 0.
- Also run by name (binaries outside the suite set that touch the changed errno paths): `dir_link_tests` 30, `fixed_commit_mount_tests` 3, `pool_panic_tests` 4 (1 ignored), `race_closed_size_tests` 3, `raw_names_mount_tests` 4, `rename_ancestor_tests` 7, `tar_view_mount_tests` 8 passed, 0 failed; the three D-28 tests of `temp_branch_tests` passed.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `a9b6ec23` | feat(71-04): MetaError::Busy and busy_or at the store sync of a commit |
| 2 | `1aa819ea` | feat(71-04): busy_or at every busy site of the metadata crate |
| 3 | `2af4629a` | feat(71-04): every MetaError match handles Busy; the cut and rehash keep it |
| 3 | `ea857a7d` | test(71-04): mutation log of M12, M24, M32 and two extra checks |
| 3 | `4c5c7d6a` | fix(71-04): a busy cut keeps the busy mark; test the rename target arm |
| 3 | `e7792bab` | test(71-04): mutation log: the busy mark of the cut and the rename target arm |
| 3 | (this commit) | docs(71-04): suite log and summary |

## Deviations from Plan

**1. [Rule 2] More busy sites than the plan lists.**
- A hot-path tree flush kept its error as text (`io::Error::other(e.to_string())`), so a busy flush came back as `Corrupted("commit: object sync failed")`. Now `kept_flush_error` keeps the store error. Case "a hot-path flush of a tree" of `an_object_sync_that_is_busy_gives_meta_error_busy` covers it.
- The put error of the empty manifest tree kept the whole `prolly::Error`, which `is_store_busy` does not know. Now it keeps the store error.
- `prepare_manifest` gives `Busy` through `busy_or`. So `manifest_err` got its `Busy` arm in the task 2 commit (with the producer), not in task 3.

**2. [Rule 2] The audit changed three arms that the plan expected to need no change.** The grep of the plan found `get_inode(..).is_err()` in `open_on_view` and in the size change of a closed file. Both gave ENOENT, the errno of a gone inode, for any read error. Now both give `meta_error_to_errno`. The rename target lookup took any error as "no target"; now `Busy` stops it. This also changes the errno of a plain read error at the two opens from ENOENT to EIO (reversible). The two opens have tests through the new seam `test_busy_inode_reads`. The rename arm has a test through the new seam `test_busy_lookups`; that test was written after the fix, and its red is the run on the old arm (red log) and the extra mutation.

**2b. [Rule 1] The busy cut cleared the busy mark.** The first version of the cut took the mark (`take_store_busy`, which clears it) and returned `Busy`. `retry_busy` tells busy by the mark, so a busy cut in a retry loop would look like a real failure. A review found it before the plan end. The cut now sets the mark again, the cut test asserts the mark, and an extra mutation turns it red. Commit `4c5c7d6a`.

**3. Test places and levels.**
- `busy_or_keeps_other_errors`, `node_err_..` and `tree_err_..` are in the new file `crates/metadata/src/busy_map_tests.rs`. In `store_io.rs` the test name would make `grep -c "fn busy_or"` 2, and in `store.rs` its texts would make `grep -c "commit: object sync failed"` 5. Both acceptance counts are as the plan says (1 and 3).
- `an_xattr_put_on_a_busy_store_keeps_the_busy_type` is an integration test on a real stall, not a unit test.
- `store_busy_tests.rs` got `rig_and_node_store` (the rig and its `StoreIo`). The `Rig` struct did not change, so the #850 lease test keeps its code.
- `follow_tests.rs` is outside the files of the plan (the e2e test of the view open).

**4. Rigs.**
- The tracer uses `on_a_stalled_store` (`slow_disk`, no fill, no hand-back), as the plan says. The first wait of the commit is the store sync: the red text is "object sync failed" with 1 slot wait in 10 s, and M12 alone turns the test red.
- The node write, object sync, xattr and cut tests use `on_a_full_stalled_store` (also `fill_to_the_cap`, `pack_objects` 64), so a put of the body waits in the slot wait of the put.
- The node write test freezes the file times (`oplog::Clock::freeze_at`) and makes and removes an entry after a commit. So the tree puts are hits, and the root record is the first new object. The red text is "commit: node write failed".
- The stale-mark case of the cut test makes a real flush error with `MemShared::fail_writes` (the put of the flush seals a full pack and uploads it on the test thread with a free slot).

**5. Stubs before red runs.** Task 3 moved the old rehash mapping into `walk_err` (no change of behaviour) and added the seam `test_busy_inode_reads` before its red run, as task 1 did with its stubs. The `coverage_boost_tests` asserts pass at the task 2 commit, because task 1 step 1 added the arms; their red is M24.

**6. Four extra mutations** (no plan number): the mark clear of the cut (P6), the busy mark of the replay pre-check, the second mark of the busy cut, and the rename target arm. All red.

**7. Suite set.** The job also ran `-p slicefs-traits` and `--test follow_tests` (files that this plan changed). The first job (on `ea857a7d`) ended with `SUITES runs=5 failed=0`; the fix `4c5c7d6a` changed crate files, so the job ran again, and its log replaces the first one.

**8. Branch.** The commits are on `gsd/phase-71-busy-store`, as the owner rules say. That is not an `agent-*` branch, and it is not a protected branch.

ROADMAP, STATE and REQUIREMENTS were not changed. REL-03 needs Plans 71-08 and 71-09 too.

## Deferred

No store read gives `Busy` today (a read never waits for an upload slot). These sites take a read error, busy or not, as before; they lose no data and are not changed here:

- The cut relog (`commit_cut_begin_with`) reads the ctime with `get_inode(ino).ok()`. A read error gives no later ctime in the relog record.
- `readlink_bytes` gives EINVAL for any read error of the manifest.
- readdir gives the kind `RegularFile` for an old entry with no type when the read of its inode fails.

## Note for the release note (Plan 71-13)

- `MetaError` is `#[non_exhaustive]` and has the new variant `Busy`. A program that embeds SliceFS gets a compile error on an exhaustive `match` of `MetaError` once: add a `MetaError::Busy { .. }` arm and a wildcard arm.
- New public items: `MetaError::busy`, `MetaError::busy_unknown`, `chunk_store::store_busy_limit`, `metadata::store_io::busy_or`. Hidden test helpers: `chunk_store::test_busy_error`, `DictMetadataStore::test_busy_inode_reads`, `DictMetadataStore::test_busy_lookups`.
- An open on a follower view and a size change of a closed file now give EIO for a read error of the inode; before they gave ENOENT.

## Known Stubs

None.

## Threat Flags

None. T-71-07 (P17) and T-71-08 (P6) are mitigated and tested (see above).

## Owner questions

None. Every choice here is reversible (A1, A2, A3, the EIO of a read error at the two opens).

## Self-Check: PASSED

- Files: `crates/metadata/src/busy_map_tests.rs`, `71-04-red-busy.log`, `71-04-mutations.log`, `71-04-suites.log`, `71-04-SUMMARY.md` exist.
- Commits `a9b6ec23`, `1aa819ea`, `2af4629a`, `ea857a7d`, `4c5c7d6a`, `e7792bab` are ancestors of HEAD.
- Acceptance counts: `non_exhaustive` in `metadata.rs` 4 (at least 2); `fn busy_or` in `store_io.rs` 1; `fn store_busy_limit` in `lib.rs` 1; `doc(hidden)` above `test_busy_error` 1; `commit: object sync failed` in `store.rs` 3; `busy_or(` in `store.rs` 6 (at least 5); `e.to_string()` in `xattr.rs` 0; `MetaError::Busy` in `filesystem.rs` at least 3; "a MetaError variant with no arm" 2; `Busy` asserts in `coverage_boost_tests.rs` at least 2.
- The red log has the FAILED line of the tracer; `RESULT M12/M24/M32: red` are in the mutation log; the suite check exits 0.
- No home, temp or e-mail text in the logs or in this summary.
