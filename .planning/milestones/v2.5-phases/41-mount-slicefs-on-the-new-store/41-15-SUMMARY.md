---
phase: 41-mount-slicefs-on-the-new-store
plan: 15
subsystem: metadata, slicefs-cli
tags: [typed-objects, manifest-pages, root-record, commit, slice-refs, int-02, int-07]
requires:
  - phase: 41-14
    provides: kinds, SliceRefs, put_kind
provides:
  - "metadata::manifest_pages: page format [level u8][count u32 LE][count x 33-byte keys], at most 64 KiB (1,985 keys); PageWriter, write_pages, walk_pages, for_each_page_key, decode, encode_page"
  - "the root record is one K_ROOT object, the commit is one K_COMMIT object, the manifest list is a paged tree of K_MANIFEST_PAGE objects"
  - "SliceRefs for K_ROOT, K_COMMIT and K_MANIFEST_PAGE (only K_HEAD is not written yet)"
  - "store_io::put_object / get_object, NodeWrite::put_with / put_kind, NodeRead::get_object"
affects: [41-17, 41-19, 41-21, 41-27]
key-files:
  created:
    - crates/metadata/src/manifest_pages.rs
    - crates/metadata/tests/manifest_pages_memory_tests.rs
  modified:
    - crates/metadata/src/{commit,gc/mod,kinds,lib,manifest,refs,registry,rehash/mod,store,store_io,testkit}.rs
    - crates/slicefs-cli/src/{scrub,stats}.rs
    - crates/metadata/tests/{commit_tests,commit_counter_tests,commit_crash_tests,node_crash_tests,slice_refs_tests}.rs
    - crates/slicefs-cli/tests/{boundary_salt_tests,rehash_tests,store_header_tests}.rs
    - benchmarks/prolly-bench/src/main.rs
key-decisions:
  - "A list of keys is one root page when it fits. A full page that has no key after it has no parent page: the root is that page. The same keys always give the same root."
  - "ZERO (the key of a put that failed) is no link in a page, as in the manifest leaf. Only ZERO is skipped; a missing key or a key with another hash is a put error."
  - "The walk gives the root record and each page as Ref::Object (before it reads them). Scrub reads them again in its object pass, so a damaged page is a Bad find as a damaged manifest node was."
  - "Pages, the root record and the commit are read whole with one object read. Each is at most Tuning::max_object."
status: complete
completed: 2026-12-05
commits: 2
plan_head_before: d5f27a9a7df3d0c8b6dba7d2669bc78dcb62b432
plan_head_after: 62b556e35026c9b0a662221716e3ae749913ba54
actuals:
  tokens: 33800
  tasks: 3
  commits: 2
---

# Phase 41 Plan 15: Root record, commit and manifest pages as typed objects Summary

Every link of a SliceFS tree is now visible to the engine collector. The root record, the commit and each page of a manifest list are single engine objects of their own kind, so `SliceRefs` reads their links from their bytes. A collect that has only a commit tag keeps the tree, the five maps, every manifest list and every file, and drops the parents of the commit.

`commits: 2` counts the two code commits (`f15e64e`, `62b556e`); the commit of this summary follows.

## What was done

1. **Task 1 (tracer): manifest pages.** `manifest_pages.rs`: `PageWriter` keeps one open page for each level and writes a page when it is full; `walk_pages` / `for_each_page_key` read depth first with one page for each level and check that a child has the level of its parent minus 1. `set_manifest`, `get_manifest` and the scrub and GC walks use pages. `SliceRefs` maps the manifest leaf value to `K_MANIFEST_PAGE`. Test `a_long_manifest_keeps_every_content_key_through_collect`: 10,000 keys (6 pages of level 0 and one page of level 1), one tag on the manifest map root, a collect, and every block reads back.
2. **Task 2: root record and commit.** `put_kind(K_ROOT, ..)` and `put_kind(K_COMMIT, ..)` through a new `NodeWrite::put_kind`; plain object reads. `SliceRefs`: `K_ROOT` gives the five roots in record order (inode 7, dir 8, manifest 4, xattr 6, refcount 5), `K_COMMIT` gives the tree only.
3. **Task 3: memory and gates.** `a_manifest_of_a_million_keys_streams_in_bounded_memory` and `pages_never_split_a_key`; gates below.

## Results

| Check | Result |
|---|---|
| `run.sh all` (Docker, Linux: workspace tests, vendor/fuser, mt-linux, dedup-probe, roots-smoke) | exit 0; 2414 passed, 0 failed, 29 ignored (41-14: 2399 passed, 29 ignored); `roots-smoke` `pack-lines: ok` |
| `cargo test --workspace` (macOS host, debug) before the last lint edits | 2297 passed, 1 failed (`prolly-bench` smoke, fixed after: 5 and 3 passed), 29 ignored |
| `rehash_tests`, `hash_change_tests`, `boundary_salt_tests`, `store_header_tests` | 37, 5, 11 and 12 passed: the same counts as before |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=137 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| coverage (`scripts/safety/coverage.sh`, floor 95.00) | `COVERAGE tests workspace=95.41 ... chunk-store=96.10 metadata=96.67 prolly=97.69 ... storage-engine=95.38`, `COVERAGE floor=95.00 result=ok`, merged 95.42 |
| 1,000,000 keys (33 MB of keys), Docker Linux, 2 MiB packs | `MANIFESTPAGES keys=1000000 grew_bytes=4108288` (4.1 MiB, bound 8 MiB) |
| 8-writer 16 MiB test (`file_writers_with_16mib_chunks_stay_below_512mib`, Docker) | `FILEWRITERS peak_rss_mib=471 grew_mib=467` (41-14: 463). No file of `chunk-store` or `storage-engine` changed in this plan, and no per-writer buffer was added: the 8 MiB is run to run noise. |

Mutation checks (each fails the named tests, then the code was restored): swap the manifest and xattr kinds in `K_ROOT` (`the_root_record_links_the_five_map_roots`, `a_commit_keeps_its_tree_but_not_its_parents`); `K_COMMIT` also returns the parents (`a_commit_keeps_its_tree_but_not_its_parents`, `a_commit_of_the_largest_size_is_stored`); `K_MANIFEST_PAGE` returns no links (`a_long_manifest_keeps_every_content_key_through_collect`, `a_metadata_tree_keeps_every_node_through_collect`, `pages_never_split_a_key`).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Code outside the plan file list reads or writes these objects.** Each opened the root record, the commit or the manifest list as a file value, and fails on a typed object:
- `crates/metadata/src/gc/mod.rs`: `verify_closure` (the commit is checked as one object), `scrub_objects` (commit ids and the new `Ref::Object` ids go to the object pass, not to `for_each_file_object`).
- `crates/slicefs-cli/src/scrub.rs`: the root check uses `get_object`; the path pass walks the pages of a list.
- `crates/metadata/src/rehash/mod.rs`: `root` reads the old record with one read and writes the new one with `put_kind(K_ROOT)`; `manifest_list` reads the old pages and writes new pages with a `PageWriter`; the dry run counts pages of another tag.
- `crates/metadata/src/testkit.rs`: the bulk store writes its root record as `K_ROOT`.
- `crates/metadata/src/{registry,store_io,lib,kinds}.rs`, `crates/slicefs-cli/src/stats.rs`, `benchmarks/prolly-bench/src/main.rs` (it read the root record as a value).

**2. [Rule 3 - Blocking] The walk has a fourth kind, `Ref::Object`.** The root record and the manifest pages are single objects, not file values. `Ref::Node` stays for file values (spilled xattr values), so `referenced_roots` no longer holds the root record and the manifest nodes. `tree_nodes` (test list of single objects) now starts with the root record and holds each manifest page, so the helpers `live_ids`, `all_objects` and `assert_one_tag` still cover them (the order of the five trees is the same, the directory tree last).

**3. [Rule 3 - Blocking] Test seams for made-up keys.** The engine pins each link, so `set_manifest` with `ObjectKey::example(n)` is now a put error. `testkit::{raw_manifest, set_raw_manifest, raw_commit}` and `DictMetadataStore::test_prepare_raw_manifest` put one page or commit as a plain object (no check of the keys). About 30 fixtures use them. The must-keep rehash test `an_unknown_tag_stops_the_run` (tag 0x77 key) uses `set_raw_manifest`: it still stops the run with the same error. Tests with real content keys use `set_manifest`.

**4. [Rule 3 - Blocking] The 1,000,000-key test is in its own file.** `manifest_pages_memory_tests.rs`, not `slice_refs_tests.rs`: the Linux number is the peak of the process (`VmHWM`), and the other tests of `slice_refs_tests` (a 20 MiB file) would set the peak first, so the check could not fail. The front has packs of 2 MiB (`open_tuned`; a default pack of 32 MiB is as big as the list) and a `Refs` that gives no links for pages (the keys are made up, and a million real objects would test the index). On macOS the test checks the count and the order only.

**5. Tests that changed in form** (none deleted; each still tests what it did):
- `the_windowed_walk_gives_the_keys_of_the_whole_nodes` is now `the_walk_gives_the_pages_and_the_keys_of_the_lists`.
- `the_writers_of_the_five_maps_and_of_files_write_their_kinds` (41-14) is now `the_writers_of_the_maps_files_lists_roots_and_commits_write_their_kinds`: it also expects kinds 2, 3 and 9.
- `a_file_byte_equal_to_a_node_gets_both_translations` (rehash): X holds the bytes of the page of Y's list. The chunk of X and that page are the same object, but the keys differ now (a value key and a page key), so the old collision of one key under two translations cannot occur. The test checks the shared object, and that X and Y both copy right.
- `test_a_bad_or_missing_manifest_is_an_error` (manifest.rs): an object that is not a page, and a page with a wrong count, are errors.
- `read_commit_tells_a_missing_object_from_damage` and `read_commit_refuses_an_object_over_the_commit_size` (commit.rs): a commit is one object now, so the "node names a chunk that is missing or has a wrong length" cases do not exist; the tests check missing, unknown hash and not-a-commit.
- `internal_nodes_give_children_of_their_own_kind_and_leaves_the_kinds_of_the_table` and `a_metadata_tree_keeps_every_node_through_collect` (41-14): the manifest leaf links a page; the second test now has one tag on the root record, not five tags on the maps.

**6. Commit read limit.** `read_commit` read a size before the bytes and refused a large object without a read. A plain object read has no such size call, so an object over `MAX_COMMIT_BYTES` is read whole (at most `Tuning::max_object`, 1 MiB by default) and then refused. Pages do the same (`decode` refuses over 64 KiB).

**7. Branch name.** `feature/41-15-commit-root-refs`, not `feature/41-15-single-objects-and-pages`.

### Tests deleted

None. No hash, profile or rehash test was deleted or weakened. `41-DELETED-TESTS.md` has no new row.

## Findings for later plans

- Plan 41-17 (`K_HEAD`) is the only kind that `SliceRefs` still calls "not written yet".
- A collect with `SliceRefs` now follows a commit tag all the way: commit, root record, five maps, manifest pages, file nodes and chunks. The collector stays off until plan 41-21.
- The old `scripts/prolly-bench/pmap07/report_flat.rs` (not in the workspace; it reads the 230-byte root record of the interim build) was not changed.
- Plan 41-27 (speed): page, root and commit reads go through `Writer::get_many` like every read, so they scan the open pack under the `open` lock as before; this plan adds reads of single objects in the commit path (the root record and commit were one read of a manifest tree before, now one object read each), and no read in the write path of a file.

## Known Stubs

None.

## Threat Flags

None. T-41-24: the page decoder checks the length (at most 64 KiB), the count against the length, and a level over 8; the reader checks the level of each child and so bounds the depth; tests `pages_never_split_a_key` and `a_page_of_the_wrong_level_or_a_missing_page_is_an_error`. T-41-25: `SliceRefs` gives the tree of a commit and never the parents (`a_commit_keeps_its_tree_but_not_its_parents`, with a mutation check).

## Self-Check: PASSED

- `grep -c 'K_MANIFEST_PAGE' crates/metadata/src/manifest_pages.rs`: 7. `grep -c 'manifest_pages::' crates/metadata/src/store.rs`: 4.
- `grep -c 'put_kind(crate::kinds::K_COMMIT' crates/metadata/src/commit.rs`: 1 (`write_commit`). `grep -c 'fn a_commit_keeps_its_tree_but_not_its_parents' crates/metadata/tests/commit_tests.rs`: 1.
- Commits f15e64e and 62b556e are ancestors of HEAD.
