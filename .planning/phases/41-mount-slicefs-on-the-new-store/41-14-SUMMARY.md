---
phase: 41-mount-slicefs-on-the-new-store
plan: 14
subsystem: metadata, chunk-store, prolly
tags: [kinds, refs, slice-refs, put-kind, typed-nodes, int-02]
requires:
  - phase: 41-13
    provides: the old chunk store is gone; ChunkStore is the engine front
provides:
  - "metadata::kinds: K_CHUNK=0 K_SFM=1 K_COMMIT=2 K_ROOT=3 K_MAP_MANIFEST=4 K_MAP_REFCOUNT=5 K_MAP_XATTR=6 K_MAP_INODE=7 K_MAP_DIR=8 K_MANIFEST_PAGE=9 K_FORMAT=10 K_HEAD=11 (fixed by a test)"
  - "metadata::refs::SliceRefs (impl storage_engine::Refs) and metadata::refs::options()"
  - "chunk_store::file::{sfm_refs, SfmRefs, K_SFM, K_CHUNK}"
  - "ChunkStore::put_kind, ChunkStore::publish_tag, Options::refs"
  - "prolly::{Ctx::with_kind, Builder::with_kind, parse, Parsed}"
  - "every SFM1 node and every prolly node of the five maps is written with its kind, and the engine records its links"
affects: [41-15, 41-17, 41-21, 41-27]
tech-stack:
  added: []
  patterns:
    - "the writer of a node and the collector use one Refs object, so they cannot disagree about links"
key-files:
  created:
    - crates/metadata/src/kinds.rs
    - crates/metadata/src/refs.rs
    - crates/metadata/tests/slice_refs_tests.rs
    - crates/chunk-store/tests/put_kind_tests.rs
  modified:
    - crates/chunk-store/src/{engine,file}.rs
    - crates/prolly/src/{apply,cache,node,tree,lib,tests}.rs
    - crates/prolly/Cargo.toml
    - crates/metadata/src/{lib,pmap,store_io,testkit,commit,registry,xattr,store}.rs
    - crates/metadata/src/{gc/mod,rehash/mod}.rs
    - crates/metadata/Cargo.toml
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/tests/{common/mod,stress_harness,replay_memory_tests,store_busy_tests,boundary_salt_tests}.rs
    - crates/metadata/tests/{commit_crash_tests,node_crash_tests}.rs
    - Cargo.lock
key-decisions:
  - "The default Refs of chunk_store::Options is SfmRefs (kinds 0 and 1), not None. A front that writes the map kinds is given SliceRefs (metadata::refs::options()). refs: None still makes put_kind of a kind other than 0 an error."
  - "The empty prolly leaf is written with kind 0 (a plain put) by prolly::empty_root: it has no links under any kind, so it is the same object under all five."
  - "A manifest-map leaf value of ObjectKey::ZERO (the placeholder of a failed put, whose error the next commit returns) gives no link. Without this rule a commit after a failed put fails with a pin error before it reaches the kept put error."
  - "The kind of a map comes from the Site that MapTree already takes (the five root sites are distinct)."
status: complete
duration: one session
completed: 2026-12-05
commits: 5
plan_head_before: 33cb073
plan_head_after: a47ce1563b630c538c38216a1cee95e7ee02126e
actuals:
  tokens: 22000
  tasks: 3
  commits: 5
---

# Phase 41 Plan 14: Kinds and SliceRefs Summary

Every SFM1 node and every prolly node of the five maps is now a typed engine node: the front computes its links with `SliceRefs` (the same object that the collector will use) and the engine records them. An engine collect that follows `SliceRefs` keeps a 20 MiB file and the five maps of a 2,000-file store with xattrs (some spilled).

`commits: 5` counts the five code commits (`7345d33`, `8ad4b47`, `9e8a7c9`, `88f9082`, `a47ce15`); the commits of this summary follow.

## What was done

1. **Task 1 (tracer): files.** `metadata::kinds` and `metadata::refs::SliceRefs` (K_CHUNK, K_SFM, K_FORMAT, unknown). `chunk_store::file::sfm_refs` (level 0 gives chunks, higher levels give SFM1 nodes). `ChunkStore::put_kind` (kind 0 is a plain put; else links from the `Refs` of the front, then `Writer::put_node`) and `publish_tag`. `FileWriter` writes its nodes with `put_kind(K_SFM, ..)`. Test `a_file_keeps_every_chunk_through_collect` (20 MiB file, 100 unrelated chunks that the collect removes). A mutation check (sfm_refs returning no links) makes it fail.
2. **Task 2: maps.** `prolly::Ctx` and `prolly::Builder` get a kind; `LevelWriter` takes a `Ctx`; the node writes call `put_kind(ctx.kind, ..)`. `MapTree` takes its kind from its site; the five `Builder`s of `rehash` and the five of `testkit` set it. `prolly::parse` is a new total public parse of a node (`Config::READ` limits). `SliceRefs` gives internal nodes the children of the same kind, the manifest leaf the value key as K_SFM, the xattr leaf the spilled key as K_SFM, and the refcount, inode and dir leaves none. `StoreIo::open` and `slicefs-cli` `front_options` give the front `SliceRefs`.
3. **Task 3: totality and kind confusion.** `refs_never_panics_on_random_bytes` (1,000 byte strings, each under every kind 0 to 12 and 255, so 1,000 cases for each kind; the strings are noise, mutated real nodes and noise behind a node header), `a_real_node_under_a_wrong_kind_is_ok_or_corrupt` (14 real nodes, every kind 0 to 255), `an_unknown_kind_is_corrupt`, `the_kind_numbers_are_fixed`. The table of kinds and the reason each number is fixed are in `kinds.rs` and `refs.rs`.

## Results

| Check | Result |
|---|---|
| `cargo test --workspace` (macOS host, debug) | 2283 passed, 0 failed, 29 ignored (plan 41-13: 2263 passed, 28 ignored; +20 tests, +1 ignored). One more test was added after that run (`the_writers_of_the_five_maps_and_of_files_write_their_kinds`); the `-p metadata` run after it is 380 passed, 0 failed, 6 ignored |
| new tests | `slice_refs_tests` 10, `put_kind_tests` 7 (+1 ignored by-hand measurement), prolly 4 |
| `run.sh all` (Docker, Linux, workspace tests, mt-linux, dedup-probe, roots-smoke), before the last test | exit 0; 2399 passed, 0 failed, 29 ignored; `roots-smoke` `pack-lines: ok` |
| `rehash_tests`, `hash_change_tests`, `chunk_profile_tests`, chunk-store `profile_tests` | 37, 5, 10 and 9 passed (the same as before) |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=137 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| coverage (`scripts/safety/coverage.sh`, floor 95.00) | `COVERAGE tests workspace=95.42 ... chunk-store=96.10 metadata=96.71 prolly=97.69 ... storage-engine=95.38`, `COVERAGE floor=95.00 result=ok` |
| 8-writer 16 MiB test (`file_writers_with_16mib_chunks_stay_below_512mib`, Docker) | `FILEWRITERS peak_rss_mib=463 grew_mib=459` (before: 462 MiB). No per-writer buffer was added: a node write holds one parse of at most 4,096 entries (about 170 KB) for the time of the call. |

## Cost of a typed node write (for plan 41-27)

`put_kind(K_SFM, node)` over `put(node)` of the same bytes: one parse of the node and one `Writer::pin` (an index lookup) for each link. Measured by hand in Docker, release, zstd level 0, in-memory backend, 2,000 rounds (`the_cost_of_a_node_write_over_a_plain_put`, `--ignored --nocapture`):

| Entries in the node | `put` | `put_kind` | extra per node | extra per entry |
|---|---|---|---|---|
| 64 | 38.6 us | 43.8 us | 5.2 us | 81 ns |
| 512 | 221 us | 338 us | 117 us | 227 ns |
| 4,096 | 1.53 ms | 2.10 ms | 0.57 ms | 138 ns |

A node of 4,096 entries stands for 4,096 chunk puts, so the extra is about 140 ns on top of a chunk put of several us: it does not widen the small-file flush gap that plan 41-27 works on. The pin takes the writer state lock for each link, as `put` does for one object, and `get_many` and the `open` lock are not touched.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The default `Refs` of `Options` is `SfmRefs`, not `None`.** With `None` every chunk-store, prolly and metadata test that writes a file failed at its first SFM1 node (12 in chunk-store alone). `SfmRefs` (kinds 0 and 1) is the default; any other kind is `Corrupt` ("unknown to the Refs of chunk-store"), so a front that writes a map kind without `SliceRefs` fails loudly. `refs: None` still makes `put_kind` of a kind other than 0 an error (test `a_kind_other_than_0_needs_the_refs_of_the_front`). Files: `crates/chunk-store/src/{engine,file}.rs`.

**2. [Rule 3 - Blocking] Production and test opens give the front `SliceRefs`.** Not in the plan list: `crates/slicefs-cli/src/content.rs` (`front_options`: every mount, seed, scrub and rehash open) and `metadata::refs::options()` as the one helper. The tests that open a front on SliceFS maps now use it: `crates/metadata/src/{commit,registry,xattr,store,pmap,gc/mod,rehash/mod}.rs`, `crates/metadata/tests/{commit_crash,node_crash}_tests.rs`, `crates/slicefs-cli/tests/{common/mod,stress_harness,replay_memory_tests,store_busy_tests,boundary_salt_tests}.rs`. Without it 74 tests of slicefs-cli and 43 of metadata failed.

**3. [Rule 1 - Bug] A failed put leaves ZERO in a manifest leaf.** `NodeWriter::put_node` gives `ObjectKey::ZERO` and keeps the error for the next commit. With typed leaves the commit failed earlier, with a pin error ("a reference has the hash of another store"), and the kept error stayed for one more commit (`hot_path_put_error_fails_the_next_commit_and_puts_are_synced`). `SliceRefs` gives no link for a ZERO value (test `a_failed_put_leaves_no_link_to_pin`). ZERO names no object (no hash has tag 0), so there is no link to follow or to pin; the commit that meets it returns the kept put error. File: `crates/metadata/src/refs.rs`.

**4. [Rule 3 - Blocking] The prolly writers had no `Ctx`.** `LevelWriter::{push_leaf, push_child, flush}` take a `&Ctx`; `Builder` has a `kind` and `Builder::with_kind`; `empty_root_in(ctx)` is new. `prolly::empty_root(store)` stays and writes kind 0. `prolly::parse`/`Parsed` are new (the plan said `SliceRefs` decodes with the prolly decoder, which was `pub(crate)`). `prolly` gets `storage-engine` as a dev-dependency for the tests of the kind.

**5. [Rule 1 - fixtures] Fixtures that name objects no store has.** `put_node` pins each link, so a node that names a made-up chunk or key is an error. Three chunk-store tests (`a_shift_at_the_start_changes_few_nodes`, `nodes_stay_within_the_size_limits`, `a_small_splice_reuses_old_nodes`) use a `fake_store()` whose `Refs` give no links; the five `pmap` unit tests with `ObjectKey::example` values use a refcount-site map (its leaves have no links). Nothing was deleted or weakened.

**6. Manifest-map links reach file content only through the value roots.** The plan test keeps the file data through the manifest leaf because `set_manifest_digest` stores the content root (K_SFM). A manifest written with `set_manifest` is a list of keys inside kind-0 chunks, and nothing reaches the content from it until plan 41-15 (manifest pages). The test says so in a comment.

### Tests deleted

None. No hash, profile or rehash test was changed. `41-DELETED-TESTS.md` has no new row.

## Findings for later plans

- Plan 41-15: the root record and the commit are still K_SFM values (`put_value`); `publish_tag("root", .., K_SFM)` in the test stands for them. K_COMMIT, K_ROOT, K_MANIFEST_PAGE and K_HEAD are `Corrupt("kind N is not written yet")` in `SliceRefs`.
- The collector is still off. A collect with `SliceRefs` over a store that has a K_ROOT or K_COMMIT object would stop with `Corrupt` (not delete), by design.
- `put_node` pins with `Writer::pin`, which calls `refresh()` (a read of the pack tables) once for a link that is not known. A node that links an object this writer never put and no pack has is `Missing`, not a dangling node.

## Known Stubs

None.

## Threat Flags

None. T-41-22: `SliceRefs` is total (proptest, 1,000 cases for each of 14 kinds, and real nodes under every kind). T-41-23: collect tests keep every node and chunk of a file and of the five maps, and a mutation of the xattr link or of the SFM1 link makes them fail, and `the_writers_of_the_five_maps_and_of_files_write_their_kinds` fails when `MapTree` writes with kind 0 (checked by mutation; the collect tests alone did not catch it); the collector stays off until plan 41-21.

## Self-Check: PASSED

- `grep -c 'impl storage_engine::Refs for SliceRefs' crates/metadata/src/refs.rs`: 1. `grep -c 'pub fn put_kind' crates/chunk-store/src/engine.rs`: 1. `grep -c 'pub fn sfm_refs' crates/chunk-store/src/file.rs`: 1. `grep -c 'put_kind(ctx.kind' crates/prolly/src/tree.rs`: 2. `grep -c 'fn the_kind_numbers_are_fixed' crates/metadata/tests/slice_refs_tests.rs`: 1.
- `pub const K_MANIFEST_PAGE: u8 = 9` is in `crates/metadata/src/kinds.rs`.
- Commits 7345d33, 8ad4b47, 9e8a7c9, 88f9082 and a47ce15 are ancestors of HEAD.
