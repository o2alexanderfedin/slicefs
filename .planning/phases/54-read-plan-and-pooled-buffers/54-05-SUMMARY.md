---
phase: 54-read-plan-and-pooled-buffers
plan: 05
subsystem: slicefs
tags: [READ-01, READ-02, per-inode-reader, seed-fork, poison, fixture-v11]
status: complete
requires:
  - phase: 54-04
    provides: FileReader::read_into, FileReader::fork, ReadOut
  - phase: 52
    provides: store-v11 fixture, test_set_read_bytes_hook, fixture-v11.sh
provides:
  - content::Reader::read_into (size cut to content::READ_INTO_MAX = 16 MiB)
  - content::Reader::fork
  - InodeReader (per-inode reader + seed) in filesystem.rs
  - SliceFsFilesystem::read_root_with (private), test_cold_reader_opens (doc hidden)
  - crates/slicefs-cli/tests/read_buffers_tests.rs
affects: [54-06, 54-07]
actuals:
  tokens: 5600
  tasks: 2
  commits: 5
plan_head_before: 2753289be23814ea81c83085edabba198361c16f
plan_head_after: 7e83a3ab
tech-stack:
  added: []
  patterns: [seed fork for a busy per-inode reader, two locks never held at once]
key-files:
  created:
    - crates/slicefs-cli/tests/read_buffers_tests.rs
  modified:
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/multi_handle_posix.rs
    - scripts/storage-inventory.sh
key-decisions:
  - "The seed is a fork taken after each READ of the per-inode reader (and at insert), stored after the reader guard is dropped; the busy path locks the seed only to check the key and fork"
  - "content::Reader::read_into cuts size to READ_INTO_MAX = 16 MiB (the largest FUSE message of the vendored fuser, as tar::mount::READ_MAX): a real kernel READ is never cut, a bogus size cannot make an O(file) batch"
  - "read_root stays the Vec path with the Phase 52 read bytes hook; read_root_with carries no bytes hook, so the ReadOut path of 54-06 must apply it (to_vec, hook, from_vec when the hook is set)"
requirements-completed: []
metrics:
  duration: 12 min
  completed: 2026-12-15
---

# Phase 54 Plan 05: A second READ forks a warm reader Summary

A READ that finds the per-inode reader busy now reads through a fork of the seed of that reader (root, cursor path and node cache of the last READ), so it loads no node again and opens no cold reader. Poison buffers under the file system show no stale bytes, and the format-11 fixture check passes in process and on a Linux FUSE mount in Docker.

## What was built

- `crates/slicefs/src/content.rs`:
  - `Reader::read_into(cs, offset, size) -> io::Result<ReadOut>`. It cuts `size` to `READ_INTO_MAX` (16 MiB).
  - `Reader::fork() -> Reader`.
  - Unit test `read_into_and_fork_give_the_bytes_of_read`: read_into and a fork give the bytes of `read` (start, middle, across the random-to-zero edge, at the end and past it), and a size above `READ_INTO_MAX` is cut.
- `crates/slicefs/src/filesystem.rs`:
  - `readers: Mutex<HashMap<u64, Arc<InodeReader>>>`. `InodeReader { reader: Mutex<Reader>, seed: Mutex<Option<Reader>> }`, both `Rank::Short`.
  - `read_root_with<T>(ino, root, f)` replaces `read_root_cached`. It has three paths:
    - No entry: open, read, then insert with a fork of the reader as the seed.
    - Entry free: reopen if the key differs, run the read hook (same place as before), read, fork, drop the reader guard, store the fork as the seed.
    - Entry busy: fork the seed if its key is `root`, else open a reader. It never waits.
  - The two locks are never held at once. This is enforced by scope, because the rank checker lets `Short` locks nest.
  - `read_root` = `read_root_with(.., |r| r.read(..))`, plus the Phase 52 bytes hook (unchanged).
  - `open_reader` counts each open in `cold_reader_opens`. `test_cold_reader_opens()` reads the count.
- `multi_handle_posix.rs` `two_readers_of_one_file_do_not_share_a_reader_wait`: it also asserts that B opened no cold reader. The 5 s and 10 s bounds did not change. With the seed disabled by hand, the assert fails (`left: 2, right: 1`), so it tests the fork.
- `multi_handle_posix.rs` `a_busy_reader_never_forks_a_seed_of_old_content` (follow-up 7e83a3ab): the file changes after a warm read, so the seed holds the old content. A reopens the reader on the new root and parks. B must get the new bytes, and A and B each open one cold reader. With the key check of the seed forced to true, B gets the old bytes and the test fails. This test also covers the `None => open_reader` line of the busy path.
- `crates/slicefs-cli/tests/read_buffers_tests.rs` (Poison pool set on the engine `Store` before `ChunkStore::prepare`, then built like `common::new_fs_with_options`):
  - `poison_buffers_give_no_stale_bytes_in_replies`: A (1 MiB + 17 noise) and B (300 KiB + 5 text), committed. 200 interleaved READs through `handle_read`, with unaligned offsets, sizes up to 128 KiB, and every third READ of a file at or past its end. Each reply equals its source. Pool hits go up.
  - `poison_buffers_give_no_stale_bytes_with_open_writes`: C is written in order and stays open (the test asserts `test_is_streaming`). D is a committed text file, opened again with a 40 KiB patch in its middle (overlay branch). A committed file is also read. 240 interleaved READs while the handles are open, then 60 more after their release.

## Step 0: the Phase 52 read hook

The hook is `SliceFsFilesystem::test_set_read_bytes_hook` (`filesystem.rs`, `read_bytes_hook` with the `read_bytes_hook_on` AtomicBool fast path). It stays in `read_root`, on the `Vec` bytes, because this plan adds no `ReadOut` daemon path: every READ still goes through `content::Reader::read`, which is `FileReader::read_into` in 1 MiB windows. `read_root_with` carries no bytes hook. Plan 54-06 must apply it on its `ReadOut` reply path: when the hook is set, use `to_vec`, run the hook, then `ReadOut::from_vec`. The negative fixture test still passes: `store_v11_fixture`, 4 passed.

## Memory bound

The daemon READ paths in this plan all go through `content::Reader::read`, so each batch holds at most 1 MiB plus one chunk, whatever the request size. `content::Reader::read_into` has no daemon caller yet. It cuts `size` to 16 MiB, so a call can never make a batch of O(file size).

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) | 343b3555 | feat(54-05): a second READ in flight forks the seed of the per-inode reader |
| 1 fix | 0699bb3d | fix(54-05): the storage inventory knows the try_lock of the per-inode reader |
| 2 | 540dab1c | test(54-05): Poison read buffers under the file system give no stale bytes |
| - | 81301a26 | docs(54-05): complete the warm second READ and Poison file system plan |
| follow-up | 7e83a3ab | test(54-05): a busy reader never forks a seed of old content |

## Verification

- `cargo test -p slicefs-cli --test multi_handle_posix`: 13 passed, and 14 after the follow-up.
- `cargo test -p slicefs --lib -- test_read`: passed. `content::tests::read_into_and_fork_give_the_bytes_of_read`: passed. Whole `cargo test -p slicefs --lib`: 562 passed.
- `cargo test -p slicefs-cli --test read_buffers_tests`: 2 passed.
- Fixture check in process: `cargo test -p slicefs --test store_v11_fixture`, 4 passed, after Task 1 and again at the end.
- `cargo test -p slicefs-cli --test follow_tests --test store_busy_tests`: 17 and 7 passed. `cargo test -p slicefs --test tar_golden_tests --test tar_tree_tests`: 8 and 9 passed.
- Linux FUSE smoke in Docker: `SLICEFS_TARGET_VOL=slicefs-target-54 timeout 2400 scripts/docker-linux-test/run.sh smoke`, run on 343b3555 (Task 2 adds only a test file). Result: `smoke exit=0`. mt-linux, dedup-probe, roots-smoke, tag-cache, raw-names and tar-view all ran, then `== fixture-v11: /src/crates/slicefs/tests/fixtures/store-v11` with `fixture sha256sum: ok`, `fixture listing: ok`, `fixture read-only: ok`, the v1 and fixture-clone lines all `ok`, and no failed line.
- Tracer gate: the Task 1 verify commands passed on the committed tree before Task 2.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate` (after 0699bb3d), `scripts/fault-ledger.sh --strict`: exit 0.
- `cargo clippy -p slicefs -p slicefs-cli --all-targets` on 7e83a3ab: no new warning. The `let chain` warning at `multi_handle_posix.rs:58` was there before.
- Acceptance greps: cold busy-path read 0, `fn read_root_with` 1, `pub fn test_cold_reader_opens` 1, `pub fn read_into` in content.rs 1, `test_cold_reader_opens` in multi_handle_posix.rs 2, `fn poison_buffers_give_no_stale_bytes_in_replies` 1, `POISON` 3.
- Not run: coverage measurement and the full workspace suite.

## Deviations from Plan

1. **[Rule 3 - Blocking] storage-inventory classification.** `scripts/storage-inventory.sh --gate` flagged `shared.reader.try_lock()` in `read_root_with` as an unclassified prod hit. The rule for the old `shared.try_lock()` now also matches `shared.reader.try_lock()` (`shared[.](reader[.])?try_lock`, not-storage, a std::sync mutex). Commit 0699bb3d. This file is not in the plan's `files_modified`.
2. **[Rule 2] Defensive cut in `content::Reader::read_into`.** The size is cut to `READ_INTO_MAX` = 16 MiB, so no caller can make an O(file size) batch. The limit is the largest FUSE message of the vendored fuser, so a real kernel READ is never cut.
3. **The Poison test has a second test for open write handles.** The plan's behavior block lists the open-write-handle check as a second item. It is a separate test, so the file has "2 passed", as the verify line expects.
4. **No RED commit for Task 2.** Task 2 adds tests only, and the code under test already existed, so both tests passed at their first run. The Task 1 assert was checked against a disabled seed and failed as expected (`left: 2, right: 1`).
5. **The Docker smoke used its own target volume** (`SLICEFS_TARGET_VOL=slicefs-target-54`), so a run from another tree at the same time cannot replace the binary under test. It is a documented option of `run.sh`, not a new mode.
6. **Branch check of the executor.** The worktree is on `feature/54-read-plan-r1`, not an `agent-*` branch. The orchestrator named this branch and forbids a branch switch, so only the protected-branch check was applied (as in 54-01 to 54-04).
7. **No STATE.md / ROADMAP.md / REQUIREMENTS.md update.** The orchestrator does these updates.

## Threat model

- T-54-11 (disclosure): mitigated. The busy path uses the seed only when its key equals the root of the READ. A fork has an empty slot, and nodes are immutable `Arc`s keyed by content id. The Poison tests show no stale bytes on the committed, streaming and overlay branches.
- T-54-12 (deadlock): mitigated by scope. The rank checker allows `Short` nesting, so it is not the guard here. The reader guard is dropped before the seed lock is taken, and the busy path holds only the seed lock, and only for the key check and the fork. The concurrency test shows that the busy path does not wait.
- T-54-SC: no new dependency.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/read_buffers_tests.rs, crates/slicefs/src/content.rs, crates/slicefs/src/filesystem.rs
- FOUND commits: 343b3555, 0699bb3d, 540dab1c, 81301a26, 7e83a3ab (all ancestors of HEAD)

## Notes for later plans

- 54-06: `read_root_with` has no read bytes hook. Its `ReadOut` path must apply the hook.
- 54-07: the free path now forks the reader after each READ. That is one clone of a node map of at most 16 `Arc`s and of the cursor path, plus one short lock of the seed.
- `docs/research/io-performance.md:402` still describes the old cold private reader. It is a research record of the state at that time, so it was not changed.
