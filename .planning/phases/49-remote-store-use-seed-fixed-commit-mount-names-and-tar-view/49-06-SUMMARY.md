---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 06
subsystem: storage-engine
status: complete
tags: [D-10, D-8, "#515", "#281", pack-list, OBJ-04, OBJ-05]
requires: ["49-01", "49-03", "fix-540"]
provides:
  - "storage_engine::pack_list::{ListBuilder, ListReader, PackListCfg, commit_packs, commit_pack_vec, commit_objects, list_of}"
  - "Commit.list: Option<SnapName>; Commit.packs removed"
  - "snapshot::{ROLE_SNAP, ROLE_LIST_INDEX, ROLE_LIST_PAGE}, SnapshotReader::role, next_node/NodeCursor, next_dict_page/DictCursor, write_sorted"
  - "Tuning::pack_list; Collected::lists_damaged"
  - "conformance::publish_listed (test seam)"
affects: [49-10, 49-13, 49-20]
tech-stack:
  added: []
  patterns: ["list object = snapshot-object container with a role byte in the head; role found from the tail hash"]
key-files:
  created:
    - crates/storage-engine/src/pack_list.rs
    - crates/storage-engine/tests/pack_list.rs
  modified:
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/src/record.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/metadata/src/names.rs
    - crates/slicefs/src/scrub.rs
decisions:
  - "List objects use the snapshot-object container (snap/ key space); head byte 13 is a role byte (0 snapshot, 1 list index, 2 list page); the tail is unchanged, the open finds the role as the one whose head gives the tail hash"
  - "A page object holds its packs in the dictionary part; an index object holds one node entry per page (id = first pack key, bytes = page key 33, page len u64, count u64)"
  - "Cut rule: last 4 bytes of the pack key (u32 LE) & (cut_one_in-1) == 0, or max_entries; defaults 4,096 / 65,536"
  - "First origin number of a list in the in-flight set (InFlight guard); later numbers taken from `next` without the set (they are above it)"
  - "adopted (publish_from, open_branch_from) sets list = source.snap or source.list; no copy"
  - "A list that does not read in the collector is counted (lists_damaged), its objects stay, its commit is walked"
metrics:
  completed: 2026-12-13
actuals:
  tokens: 29900   # 119,526 chars / 4 of git diff bcd309df..ec9b76b9 -- crates
  tasks: 3
  commits: 25     # git rev-list --count bcd309df..HEAD; 7 first-parent (6 own + 1 merge of develop), 18 come from the merge
plan_head_before: bcd309dfb8f68d4dfc24ac07374cdab57d3a4bd7
plan_head_after: 18c1e4f29d625b80588772e218b7a9497d6d3c31
---

# Phase 49 Plan 06: pack-list objects, no commit record holds a pack list Summary

Every plain commit names a paged pack-list object (`Commit.list`), a snapshot commit names only its snapshot object, `Commit.packs` is gone, and the collector reads lists page by page and keeps the list objects of live commits; a tag with 500,000 packs has a 153-byte record.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/553 (head 18c1e4f29d625b80588772e218b7a9497d6d3c31, base develop, contains origin/develop cb088da0; not merged). "Part of #515, Part of #281"; no closing word (GitHub shows no closing reference).
- Crash run (optional, mode both, rounds 50, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49065494052

## Commits (first parent)

| Hash | Message |
|------|---------|
| ce25d818 | test(49-06): a commit names 500,000 packs (RED) |
| 74e1b4ee | feat(49-06): pack-list objects (D-10) |
| 27514148 | feat(49-06): every commit names a list object or its snapshot object; the collector reads lists (D-8, D-10) |
| b88eba41 | feat(49-06): no commit record holds a pack list (D-10) |
| ec2d5370 | fix(49-06): model adopter reads the list before the log lock; tests count role-0 objects |
| ec9b76b9 | fix(49-06): type names for the entry sources of a sorted object (clippy) |
| 18c1e4f2 | Merge remote-tracking branch 'origin/develop' into feature/49-06-pack-lists (49-07, 49-09) |

## Byte layout (for plan 49-20)

Commit record (format 11): mark u128, number u64, root id 33, kind u8, note (len u64 + bytes), cover (journal u128, upto u64), snap (0, or 1 + key 33 + short len), list (0, or 1 + key 33 + short len). No pack list.

Pack-list object: the snapshot-object form (`snapshot.rs`): head 64 B (magic `slfssnap`, format u32 11, hash tag u8, **role u8** at byte 13, 2 zero bytes, page size u32, 44 zero bytes), parts (nodes, locs, dict), roots, tail 164 B (unchanged). Key = store hash of all bytes; the origin in the tail makes each object unique.

- Role 2 (page): dict part = pack key 33 + pack length u64 (41 B) per pack, sorted by key; node and loc parts empty; pages stored raw (no zstd).
- Role 1 (index): node part = one entry per page in pack order: id = first pack key of the page, kind 0, bytes = page key 33 + page length u64 + pack count u64 (49 B); loc and dict parts empty.
- One page: the list is the page. No pack: no object.
- Page end: after a pack key whose last 4 bytes (u32 LE) & (`cut_one_in` - 1) == 0, or at `max_entries` (`Tuning::pack_list`, defaults 4,096 / 65,536).

## Tracer high-water counts

`a_commit_names_more_than_453000_packs` (`cut_one_in` 64, `max_entries` 256, 500,000 synthetic names): record 153 bytes, 7,872 pages, builder peak 512 entries (one page + the in-RAM buffer of the index sort), reader peak 256 entries; all names back in order, also through `commit_packs`.

## Holders of a whole list that remain

- Writer (plan 49-10): `State::base` (filled with `commit_pack_vec` at open and after each commit), the `Vec` of `prepare`, and the source packs of `publish_from_with_snapshot` (`commit_pack_vec(from.commit())` before `hold_packs`).
- Collector (plan 49-13): `named` and `Kept.packs` of a round (filled page by page now).
- Plain reader: `Known.packs` slot table (O(objects) already; Q-49-3 says outside #515).

## Tests run

- `cargo test -p storage-engine --test pack_list`: 6 passed. Mutation (no list objects in `kept.snaps`): `a_round_keeps_the_lists_of_live_commits` and `a_round_frees_a_list_that_no_commit_names` fail.
- `cargo test -p storage-engine` (full, after Task 1, Task 2, Task 3 and the final fixes): all pass.
- `MODEL_RUNS=200 cargo test -p storage-engine --test model`: pass (326.9 s) on the Task 3 state with the adopter fix.
- `cargo test --workspace --no-fail-fast --exclude storage-engine` (Task 3 state): 2,282 passed, 9 failed (snapshot_tags_tests 5, rehash_tests 3, seed_snapshot_tests 1); all 9 fixed in ec2d5370 and rerun green (7, 48, 1 passed).
- After the develop merge: slicefs-cli boundary_salt, chunk_profile, commit_object, fixed_commit_mount, seed_existing, store_header, seed_snapshot, root_commit, root_commands tests; `cargo test -p slicefs --lib` (530); `cargo test -p storage-s3` (incl. `fixed_commit_requests`: one snap GET): all pass.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok. `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.

## Deviations from Plan

1. **[Rule 1 - Bug] Model run hang (found in Task 2 verify).** The model adopter read the tag's list (`commit_pack_vec`) inside `note()`, which holds the log mutex; the sim runs one actor at a time, so another actor blocked on the log and the run stopped (0 CPU for 19 min). Fix: read before the lock (ec2d5370).
2. **[Rule 1] Tests that count `snap/` objects** (snapshot_publish, snapshot_tags_tests, seed_snapshot_tests) now filter role 0; plain commits write list objects into `snap/` too.
3. **[Rule 1] Open of a commit whose list is of another hash or gone gives `Corrupt` at the open**, not at the first read: `hashes.rs`, `tombstones.rs` (known-risk test) accept both; the slicefs-cli test helper `seeded_head` sets the store hash before it opens the head (rehash tests of a SHA-256 copy).
4. `a_record_does_not_grow_with_the_pack_count`: the two records differ by 1 byte (the short length of the list object: 2 vs 3 bytes), not "the same length" as the plan says; the test asserts 33 + 2 and 33 + 3 bytes over a record with no list, and < 1 KiB.
5. `cut_points_depend_only_on_keys` uses "each pack twice" (dedup in the builder) as the second input, since the builder takes one pack per call (no batches).
6. A ranged open cannot read the role from the head (the head is not read), so the open tries the head of each role against the tail hash (`SnapshotReader::open_with`). `Collected::lists_damaged` is new.
7. `adopted` sets `list = source.snap.or(source.list)` (advisor): a plain commit made from a snapshot commit names the snapshot object as its list; `commit_packs` reads its dictionary.
8. Files outside `files_modified`: `crates/slicefs/src/scrub.rs` (test literal), `crates/storage-engine/tests/{hashes,tombstones}.rs`, `crates/slicefs-cli/tests/{common/mod.rs,seed_snapshot_tests.rs}`. `snap_make.rs`, `dedup.rs`, `conformance/sim.rs` needed no change.
9. Commit message of 74e1b4ee was staged from a reconstructed Task-1 tree (`git update-index --cacheinfo`) because Task 2 edits were already in the work tree; that tree is the one tested before Task 2.
10. Crash run with 50 rounds (exec rules), plan said 10. STATE.md, ROADMAP.md and REQUIREMENTS.md not touched; this SUMMARY is not committed.
11. Design docs (`docs/design/store-format.md`, `storage-many-writers.md`) still describe the inline pack list; plan 49-20 updates them (byte layout above).

## Threat model

T-49-11: list objects of live commits join `kept.snaps` at steps 4 and 8; in-flight lists kept by the origin floor (test with a renewing writer); model end check names list objects. T-49-12: every page of a list object is checked by its index hash and the roots by the tail hash; page role, count and first key are checked against the index entry; pages must come in rising key order. T-49-13: builder and reader high-water counts in the tracer.

## Issues filed

None. No flake seen (the model hang was a bug of this plan, fixed).

## Known Stubs

None.

## Self-Check: PASSED

- crates/storage-engine/src/pack_list.rs and crates/storage-engine/tests/pack_list.rs exist at 18c1e4f2; all 7 first-parent commits are ancestors of origin/feature/49-06-pack-lists.

## Addendum: macOS CI failure of `a_tag_mount_opens_with_one_snapshot_get` (open decision)

- CI run 49065486256 (macOS, `cargo test -p slicefs-cli --features s3 --test fixed_commit_mount_tests`): open `snap_get` 6, expected 1. The run on this host shows the same: 1 GET of the `v1` snapshot object + 5 GETs of one list object (`snap/51/1e51...`), the pack list of the `sys/format` commit, one for each of the 5 header reads of the open.
- A header read reads the header object from a pack (`header.rs` `r.get(&commit.root)`), so under D-10 it needs the list. A lazy load of the list at the first lookup (8088f7cb) did not change the count and broke `snapshot_publish::two_reads_of_a_pack_that_moved_three_times_find_it_with_no_snapshot` (hang at its gate), `snapshot_publish::adopted_snapshot_tag_keeps_its_packs` (LeaseLost) and `writer_get::a_reader_tells_the_length_of_an_object_without_a_read`; reverted in 33339c87.
- Choice for the owner or coordinator: A) the test classes the GET of the header commit's list object as a header request (as it classes the header pack now), with the strict per-read count and `snap_get == 1` kept; B) a format change of how the header is stored or read. The PR body has this section.
- Head after the merges of develop (49-12, 49-11): cd6f6ab0ac5708ddb076d8316ec0d48cbdd0725f.
- Decision (coordinator): option A. 51f69ef9 classes the GET of the header commit's list object as a header request (name from the standalone header read); the strict `header_reads * per_read` check covers it (5 × 3); `snap_get == 1` for the mount's snapshot object stays. Comment added to #547. Head: 51f69ef99b21ff6056c4ec703cc1dbdf88ebd18e.
