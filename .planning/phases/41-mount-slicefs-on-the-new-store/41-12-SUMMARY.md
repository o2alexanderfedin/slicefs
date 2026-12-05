---
phase: 41-mount-slicefs-on-the-new-store
plan: 12
subsystem: chunk-store, metadata, slicefs-cli
tags: [switch, format-10, engine-front, rank-apply]
requires:
  - phase: 41-09
    provides: the engine front (EngineStore, now ChunkStore)
  - phase: 41-32
    provides: hash and chunk profile in the front options
  - phase: 41-33
    provides: slicefs rehash as a copy between two stores
  - phase: 41-10
    provides: INT-06 check at every front entry, memory limits measured
provides:
  - "chunk_store::ChunkStore / Options are the engine front; LegacyStore / LegacyOptions are the old store (deleted in 41-13)"
  - "ChunkStore::open, read_only_dir, on_mem, open_tuned, put_counts, gc_state"
  - "chunk_store::sync::Rank::Apply (6) below Store (7); metadata apply_lock uses it"
  - "FORMAT 10 with the incompat flag engine; every older number is refused with its number and 'no migration tool exists'"
  - "every production open of the store (content::open, open_read_only, store_io, open_copy_target) builds Options { hasher, profile } from the FORMAT lines"
affects: [41-13, 41-16, 41-17, 41-18, 41-28]
tech-stack:
  added: []
  patterns: ["the header of a store decides the hash and the profile of its front; a store has one hash for all its life"]
key-files:
  created:
    - crates/slicefs-cli/tests/engine_layout_tests.rs
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/src/lib.rs
    - crates/chunk-store/src/sync.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/rehash/mod.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/design/store-format.md
key-decisions:
  - "A store has one hash for all its life: --hash with another hash than the recorded one is refused (message names slicefs rehash --to). The engine verifies every object with the hash of the store, so a mixed store cannot be read."
  - "--compression is given to Options::zstd_level at the open (not set after the open): a second Writer::open reads every pack table."
  - "The front adds 1 to the progress count of the thread at each put and read (chunk_store::with_progress), as the old store did."
  - "ChunkStore::gc_state() is a constant (no GC runs, none began) so put_ref protocol C keeps working while the engine collector is off."
  - "put_counts (puts and bytes, a repeated object counts again) replaces Stats for slicefs rehash and the benchmarks, because the engine does not tell a new object from a dedup hit."
requirements-completed: [INT-01, INT-02, INT-05, INT-06]
duration: one session
completed: 2026-12-04
status: complete
commits: 7
plan_head_before: 3eaa06212a3fc25ce1e029dd13a0a78951ef2cbb
plan_head_after: ea8bd164bf93311cdabd2f913639742bd3723555
actuals:
  tokens: 38000
  tasks: 2
  commits: 7
---

# Phase 41 Plan 12: The switch, part 1 Summary

Every production call site of SliceFS now writes and reads objects through the engine front on the local disk, FORMAT is 10 with the incompat flag `engine`, and `apply_lock` has the new rank `Apply` below `Store`.

Branch `feature/41-12-switch-to-engine` (pushed, no PR; plan 41-28 continues on it and opens the PR). The commits are in a linked worktree, on a `feature/*` branch, not on an `agent-*` branch (the owner order for this plan). Head: the commit that holds this summary (see `git log`); the code head before the summary is `ea8bd16`.

## What was done

1. **Rename (commit ebb6bf9).** Old `ChunkStore` / `Options` are `LegacyStore` / `LegacyOptions` in `lib.rs`, in the old-store test files, in `index-bench`. `EngineStore` / `FrontOptions` are `ChunkStore` / `Options` (`pub use engine::{ChunkStore, Options}`). `open_dir` is `open`. New: `read_only_dir(dir, opts)`, `on_mem(Arc<MemShared>, opts)`. `front_parity.rs` has `mod old` on `LegacyStore`.
2. **Rank::Apply (ebb6bf9).** `Apply = 6`, `Store = 7`; `Apply` nests like `Short`. Metadata `apply_lock` is `sync::Mutex::new(Rank::Apply, ())`. Three new unit tests in `sync.rs` (order, `apply` after `store` panics, the front check runs under `Apply` and panics under `Store`).
3. **Call sites (ebb6bf9).** `content.rs` opens the front with `Options { hasher, profile, read_only }` from the FORMAT lines: `open`, `open_read_only`, `store_io`, `open_copy_target` (rehash DST). The old `storage()` (FileIo + RetryingIo), `gc-tmp` and `idx-tmp` are gone. `slicefs rehash` counts `put_counts` of DST. `stats` reads `pack/`.
4. **FORMAT 10 (ebb6bf9 and f1870cc).** `FORMAT_NUMBER = 10`, `ENGINE_FLAG = "engine"`, `ENGINE_RELEASE = "v2.5"` (the milestone; same word as `REFS_RELEASE`). `marker_with_salt` writes `incompat refs v2.5` then `incompat engine v2.5`. `parse` refuses a header with no engine flag or with another class. Every number below 10 gives `<store>: store format N is not supported: this SliceFS reads format 10, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).` `has_data` looks for `pack/` and `segments/`.
5. **Options (ebb6bf9, 876e5d0).** `--compression` goes to `Options::zstd_level` at the open (`open_node_store(.., Some(level))`); `none` gives the default zstd level (the engine has no "none") and the mount says so. `--cache-size` other than 0 prints `--cache-size has no effect: the store keeps no object cache`.
6. **Tests.** `engine_layout_tests.rs` (8 tests, all in the plan): `a_new_store_has_engine_spaces_and_no_old_files`, `a_new_store_says_format_10_with_the_engine_flag`, `a_sha256_store_with_16mib_chunks_round_trips` (100 MiB, every id tag 0x12), `a_format_9_store_is_refused_by_number` (formats 4, 7, 9 against 8 commands: open, open read-only, mount start, scrub, stats, gc, seed, rehash; the header does not change; no engine space is made), `compression_sets_the_engine_level`, `cache_size_warns_it_has_no_effect`, plus `an_unknown_hash_and_a_profile_above_16mib_are_refused_with_their_name` (T-41-19) and `a_hash_option_that_differs_from_the_store_is_refused_and_names_rehash`. `front_parity.rs` has four new tests (progress count, `put_counts` and `gc_state`, `open_tuned` and `read_only_dir`, `on_mem` handle sharing). `header.rs` has a test for the engine flag.

## Results

| Check | Result |
|---|---|
| `cargo build --workspace` | pass |
| `cargo clippy --workspace --lib --bins -- -D warnings -D clippy::allow_attributes_without_reason` | clean (all-targets clippy is plan 41-28) |
| `cargo test -p chunk-store` (all targets that compile: old-store tests, `front_parity` 65, `store_tests`, `front_*`) | pass |
| `cargo test -p slicefs-cli` lib (482) and every integration target except `store_busy_tests` (`--no-fail-fast`) | pass, exit 0 |
| `cargo test -p metadata` lib excluded, every integration target except `node_crash_tests` and `commit_crash_tests` | pass, exit 0 |
| `memory_bound_tests` three more times | pass each time |
| `cargo test -p slicefs-cli --example crash_load`, `prolly-bench`, `index-bench`, `chunk-bench` tests, doc tests of `prolly`, `chunk-store`, `metadata`, `slicefs-cli` | pass (78 tests; the doc tests are empty) |
| `cargo clippy -p slicefs-cli -p metadata -p chunk-store` with `-D warnings -D clippy::allow_attributes_without_reason` on `--lib --bins` and on the test targets that this plan edited | clean |
| `cargo check --workspace --all-targets --keep-going` at the head | fails only in the nine targets of the next table |

Not run here (plan 41-28): `cargo test --workspace`, Docker suites (`run.sh all`, `verify`, `pjdfstest`), `check-daemon.sh`, coverage, the A/B bench.

## Red at the end of this plan (for plan 41-28)

`cargo check --workspace --all-targets` fails only in these targets. All use `MemIo`, `open_with`, `stats()` or an old-store option, and all are in the file list of 41-28 except the ones marked NEW:

| Target | Cause |
|---|---|
| `chunk-store` lib tests: `src/file.rs` tests | `ChunkStore::open_with(MemIo)`, `stats()` |
| `chunk-store` lib tests: `src/hash_tests.rs` (NEW, not in 41-28's list) | tests of a store with objects of several hashes through `FileWriter`; no longer possible (one hash per store); port the single-hash cases to `on_mem`, delete the rest and list them |
| `chunk-store` tests `file_tests`, `profile_tests` | `open_with(MemIo)`, `stats()`, old `Options` fields (`profile_tests` stays on `LegacyStore` but calls `FileWriter`, which takes the front) |
| `chunk-store` example `chunk_profile_bench` (41-28 task 3 builds examples) | old store with `FileWriter` |
| `metadata` lib tests (`store.rs`, `pmap.rs`, `xattr.rs`, `gc/mod.rs`, `rehash/mod.rs`) | `open_with(MemIo)`, `stats()`, old options |
| `metadata` tests `node_crash_tests`, `commit_crash_tests` | `open_with(MemIo)`, `stats()`, `gc_begin_full`, `gc_abort` |
| `prolly` lib tests (`cache.rs`, `tests.rs`) | `open_with(MemIo)`, `stats()` |
| `slicefs-cli` test `store_busy_tests` | `Options::store_wait`, `index_background_merge`, `open_with(MemIo)`; the front has no store wait |

Every target that compiles (lib, bins, tests, examples, doc tests, on macOS) passes, except none: no run fails. Not compiled here: the Linux-only targets (`fuse_mount_tests.rs`, `cfg(target_os = "linux")` code); `fuse_mount_tests.rs` has no store, option or format use that this plan changed. Docker and Linux were not run in this plan. Rules for the port: a front for a test is `ChunkStore::on_mem(Arc<MemShared>, Options)`; a small pack is `ChunkStore::open_tuned(dir, opts, |t| ..)`; "the number of objects" is `put_counts()` (puts, a repeated object counts again), or the pack files below `pack/` after a `sync` (see `tests/common/mod.rs` `pack_state`, `damage_object`, `small_pack_io`). A front that is dropped does not flush: a test that looks at `pack/` calls `sync()` first.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] --hash on a store with another hash is refused.** The old `check_write_with_salt` rewrote the header to change the write hash. The front sets one hasher from the header and the engine rejects ids with another tag (`a_front_of_one_hash_refuses_the_ids_of_another_in_its_reads`), so a store with a changed hash could not be read. `--hash X` on a store with hash Y is now an error that names `slicefs rehash --to X`. This follows the owner order (one hash per store, `rehash` makes the copy); no hasher, profile or rehash code was removed (`open_with_hasher`, `ensure_hash_flag`, `add_hash_flag` stay). Tests that changed the hash of an existing store are deleted or rewritten as the refusal (rows in `41-DELETED-TESTS.md`).

**2. [Rule 1 - Bug] The front did not count progress.** `filesystem.rs` uses `chunk_store::with_progress` to tell a slow rebase step from a stuck one; only the old store called `note_progress`. `lock_free_io::a_writer_waits_for_a_step_while_it_makes_progress` got EIO. `put` and `read` of the front now call `note_progress` (test in `front_parity.rs`).

**3. [Rule 2 - Missing] `--compression` at the open.** The plan says `Options::zstd_level`; the mount set the level after the open with `set_zstd_level`, which opens a second writer (a `Writer::open` reads every pack table). `open_node_store` now takes the level and the three callers pass it (commit 876e5d0).

**4. [Rule 3 - Blocking] Benchmarks.** `benchmarks/index-bench` (old index, now `LegacyStore`) and `benchmarks/prolly-bench` (own `Stats` from `put_counts`; `new_stored_bytes` there is now the raw length because the engine does not tell the stored length) had to compile for `cargo build --workspace`.

**5. [Rule 3 - Blocking] Items the plan did not name.**
- `ChunkStore::gc_state()` (constant) and `put_counts()`: metadata `put_ref` reads the GC state, and `rehash` and benchmarks read counts. `rehash` now says `objects put: N (M bytes before compression)` (a repeated object counts again).
- `ChunkStore::open_tuned`: three memory tests need a small pack (`pack_limit` of the old options).
- The six gc-start tests of `metadata/tests/ref_race_tests.rs` are deleted (the front has no GC that runs); listed in `41-DELETED-TESTS.md`.
- Tests that read `packs/` or count objects were ported (scrub, rehash, statfs, gc_cli, registry_gc, pin_expiry, temp_branch, root_commands, write_path, commit_tests, ref_scale_bench, replay_memory, stress_harness, dirty_budget, memory_bound, header unit tests). They are outside the 41-28 file list but fail in this plan's own code.
- `scripts/docker-linux-test/crash.sh` expected `slicefs-store 9`; `boost.sh` counted `packs/`. Both edited (not run here).
- `docs/design/store-format.md` has a "Store format 10" section and the flag row.

**6. Task 2 commit split.** The production half of Task 2 (FORMAT 10, the refusal, the cache-size note, `has_data`) is in commit ebb6bf9 with Task 1, because `content.rs` calls `header::msg_hash_differs` and the branch must compile at each commit. The tests of Task 2 are in f1870cc. History was not rewritten.

**7. TDD note.** The tracer test `a_new_store_has_engine_spaces_and_no_old_files` was written with the code, not before it; it fails on the base (no `pack/`).

### Findings, not changed here

- **Lease renew.** Nothing renews the lease of the front yet (41-18 owns the renew thread). Until then it is harmless: the engine checks the lease value only in `renew`, `commit` and `close`, and only a collector or another writer that removes it can make `close` fail with `LeaseLost`; none runs.
- **Open time.** A mount opens a writer several times (rescue, recovery, switch); each `Writer::open` reads every pack table. Plan 41-27 measures open time; the zstd level no longer adds one.
- **Read-only opens make directories** (`SharedDir::open` makes the engine spaces; the front makes `local/scratch`). A read-only open of a store on a read-only file system fails; a store made by this build has all of them. No test or command in the suite does this.
- **zstd default.** The front default is level 1 (plan 41-09); the old store default was 3, and `--compression` defaults to `zstd:3`. `content::DEFAULT_ZSTD_LEVEL = 3` is now the level of every open that gives none (seed, rehash copy, recovery), so sizes do not change with the switch (commit ea8bd16, test `an_open_with_no_level_writes_at_zstd_level_3`). The mount passes its own level.
- **Read-only opens make directories.** `scrub` on a directory with only `segments/` (no header) now leaves the eight engine directories (`pack/`, `name/`, `lease/`, ...); `stats` leaves none. The old read-only open wrote nothing. Not guarded here.
- **Memory tests use a small pack.** `dirty_budget_tests`, `memory_bound_tests` and `replay_memory_tests` open the front with a 512 KiB or 1 MiB pack (`common::small_pack_io`, `open_tuned`), so they measure the dirty bytes of open files and no longer include the default 32 MiB pack buffer (an allowed fixed cost, INT-07). The 41-10 tests measure the default pack.
- **`--compression none`** gives zstd level 3 (the engine has no "no compression"); the mount prints that.
- **The front does not flush on drop** (41-09 decision). Callers that need durable data call `sync()` or `close()`.
- **For plans 41-13 and later:** `dirty_budget_tests` still uses `chunk_store::retry::KEEP_CAP` (in `PEAK_BOUND`), which goes when 41-13 deletes the old store; the `gc-tmp` asserts in `mount.rs` tests and `gc_cli_tests` can no longer fail (nothing makes `gc-tmp`); the message table (M1 to M19) of `docs/design/store-format.md` still has the format 9 texts.
- **Docs and scripts that still name `packs/`:** `docs/design/chunk-store.md` (old store text), `docs/user/scrub.md`, `docs/research/gc-memory.md`, `scripts/pack-measure/*`, `scripts/macos-mount-test/boost-test.sh`, `scripts/storage-inventory.sh`, `scripts/power-loss/` and `scripts/gc-memory/` (old in-place rehash, see 41-33). `scripts/baseline/` is Phase 37 and was not touched.

## Known Stubs

None. `gc_state()` is a constant by design (the collector is off since plan 41-07; plan 41-21 replaces it).

## Threat Flags

None new. T-41-19 is mitigated and tested (`a_format_9_store_is_refused_by_number`, `an_unknown_hash_and_a_profile_above_16mib_are_refused_with_their_name`). T-41-20 (lock order): `Rank::Apply` is in place and unit-tested; the debug check over the whole workspace suite runs in plan 41-28 (`metadata` and `slicefs-cli` tests ran here in debug with the check on, and no `lock rank violation` appeared in the targets that compile).

## Self-Check: PASSED

- `grep -c 'pub struct LegacyStore' crates/chunk-store/src/lib.rs`: 1. `grep -c 'Apply' crates/chunk-store/src/sync.rs`: 8. `grep -c 'Rank::Apply' crates/metadata/src/store.rs`: 4. `grep -c 'pub const FORMAT_NUMBER: u32 = 10;' crates/slicefs-cli/src/header.rs`: 1. `grep -c 'no migration tool' crates/slicefs-cli/src/header.rs`: 1 or more.
- `git ls-remote --heads origin feature/41-12-switch-to-engine` prints one line (head 876e5d0).
- Commits ebb6bf9, d60c6fd, f1870cc, dcc3f5b, 1f8c538, 876e5d0 are ancestors of HEAD.
