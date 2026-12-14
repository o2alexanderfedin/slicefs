---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 11
subsystem: storage-engine, chunk-store, metadata, slicefs
status: complete
tags: [OBJ-02, D-09, D-10, D-16, D-17, D-18, snapshot-object]
requires: [48-03, 48-04, 48-05, 48-09, 48-10, 48-18]
provides:
  - "Commit.snap: Option<SnapName> in the commit record"
  - "storage_engine::snap_make::{make, Built, GetMany}"
  - "Writer::{publish_with_snapshot, publish_from_with_snapshot, commit_with_snapshot}"
  - "BranchLog::commit_with_snapshot, ChunkStore::commit_branch_with_snapshot"
  - "Reader of a snapshot commit reads from the object; SnapshotReader::place"
  - "Tuning::snapshot (SnapshotCfg)"
affects: [48-12, 48-13, 48-15]
key-files:
  created:
    - crates/storage-engine/src/snap_make.rs
    - crates/storage-engine/tests/snapshot_publish.rs
    - crates/metadata/tests/snapshot_tags_tests.rs
    - crates/slicefs-cli/tests/seed_snapshot_tests.rs
  modified:
    - crates/storage-engine/src/record.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/branch_log.rs
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/collect.rs
    - crates/chunk-store/src/engine.rs
    - crates/metadata/src/names.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/scrub.rs
    - scripts/storage-inventory.sh
key-decisions:
  - "Commit.packs of a snapshot commit = the dictionary of the object, read back from the spool"
  - "One place per reached id (first pack in list order), so the dictionary has no unused pack"
  - "snap_write AlreadyExists is an error (an origin is used one time)"
  - "Reader opens the snapshot object lazily, at the first node or place lookup"
  - "Reader keeps the last 8 pages of the object (each at most 1 MiB); after Corrupt it opens the object again and tries once more"
  - "RefCopy (rehash) copies a tag in the plain form"
pr: 523
metrics:
  completed: 2026-12-12
actuals:
  tokens: 22506   # 90025 chars / 4 of git diff plan_head_before..plan_head_after -- crates scripts
  tasks: 3
  commits: 6
plan_head_before: 3fc5b8d487d92d1315acd8431095a8341380855f
plan_head_after: a8dea8d12154276dd0602684d007d0c4b324722e
---

# Phase 48 Plan 11: One snapshot object per tag, seed and explicit snapshot Summary

A tag (also `slicefs root commit --snapshot`) and the last commit of a seed now publish one snapshot metadata object, built by a level walk on the external sorter and a join with the pack tables, and a reader of such a commit reads nodes and places from it with no pack table read.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/523 (head a8dea8d1, base develop, open, not merged; head contains origin/develop 3fc5b8d4)
- PR CI (run 48956849860) on a8dea8d1: Linux (tests, FUSE smoke, live checks, pjdfstest in Docker), macOS and Release scripts pass; `gh pr checks 523` exit 0
- crash.yml (optional, not waited for): run 48956846728 on a8dea8d1 (run 48954669238 on 8dedbced is superseded)
- storage-s3.yml: not run. This PR is the first engine caller of `snap_write` and `snap_read`; no S3 emulator run covers that caller yet (48-10 ran the backend methods on both servers).
- Precondition: `decision snapshot-object = seed-tag-snapshot` on origin/develop store-format.md: 1 line.

## Commits

| Hash | Message |
|------|---------|
| 3df482d6 | test(48-11): failing tracer test of the snapshot publish (RED) |
| dff3ae7a | feat(48-11): publish a snapshot object at a tag; the reader reads from it (#281) |
| 9195d9e0 | feat(48-11): tags, root commit --snapshot and seed publish a snapshot object |
| 84fe92e8 | test(48-11): snapshot diff, branch from a snapshot tag, build RAM |
| 8dedbced | fix(48-11): a reader opens the snapshot object at its first lookup |
| a8dea8d1 | fix(48-11): one wrong read of a snapshot object is no damage |

## Final signatures

```rust
// record.rs
pub struct Commit { ..., pub packs: Vec<PackName>, pub snap: Option<SnapName> }
// writer.rs
pub fn publish_with_snapshot(&self, tag: &str, root: ObjectId, kind: u8, note: &[u8], refs: &dyn Refs) -> Result<Commit>;
pub fn publish_from_with_snapshot(&self, tag: &str, from: &Reader, root: ObjectId, kind: u8, note: &[u8], refs: &dyn Refs) -> Result<Commit>;
pub fn commit_with_snapshot(&self, root: ObjectId, kind: u8, note: &[u8], refs: &dyn Refs) -> Result<Commit>;
pub(crate) fn commit_with(&self, root, kind, note, cover, refs: Option<&dyn Refs>) -> Result<Commit>;
// branch_log.rs
pub fn commit_with_snapshot(&self, w: &Writer, root: ObjectId, kind: u8, note: &[u8], last: Option<Lsn>, refs: &dyn Refs) -> Result<Commit>;
// chunk-store engine.rs (uses Options::refs of the front; Io error when none)
pub fn commit_branch_with_snapshot(&self, log: &BranchLog, root: ObjectId, kind: u8, note: &[u8], last: Option<Lsn>) -> Result<Commit>;
// snap_make.rs
pub type GetMany<'a> = dyn Fn(&[ObjectId]) -> Result<Vec<Vec<u8>>> + 'a;
pub struct Built { pub name: SnapName, pub packs: Vec<PackName>, pub nodes: u64, pub locations: u64, pub peak_bytes: usize }
pub fn make(store: &Store, origin: Origin, root: ObjectId, kind: u8, refs: &dyn Refs, packs: &[PackName], get: &GetMany<'_>, beat: &mut dyn FnMut() -> Result<()>) -> Result<Built>;
// snapshot.rs
pub fn SnapshotReader::place(&self, id: &ObjectId) -> Result<Option<Loc>>;   // Loc::pack = dictionary index
// store.rs
pub struct Tuning { ..., pub snapshot: SnapshotCfg }
```

Metadata: `RefMap::tag` → `adopt_commit(.., snapshot = true)` → `adopt` (`publish_from_with_snapshot`) at the head of the source, `adopt_older` (`publish_with_snapshot`) at an older commit. `pin`, `fork_temp`, `clone_ref`, `RefCopy::copy` pass `false`. Seed: `cs.commit_branch_with_snapshot(..)`. `publish_tag` (sys/format) unchanged.

## Record field coding

After the pack list of a commit: one flag byte. 0 = no object. 1 = key (33 bytes) + length (short number, 7 bytes for 5 TiB). Any other flag is corrupt (`an_unknown_flag_of_the_snapshot_object_is_corrupt`). The flag is in every commit (tag, lease holds/committing, branch head).

## Location table scope

Every packed object the commit reaches: nodes and data, small and large (owner answer B). One place per id: the first pack in the order of the list (commit packs, then packs named by moved/ records). A reached id in no pack → `Missing`, nothing published. `Commit.packs` = the dictionary, read back from the spool.

## Origin and floor

`take_num()` gives the origin number; an `InFlight` drop guard keeps it in `State::writing` from the start of the build to the end of the publish/commit call (after the commit is in the lease and the tag/branch swap). The build calls a beat that renews the writer (and the hold of `from`) every `renew_every`.

## peak_bytes

`the_build_ram_does_not_grow_with_the_nodes` (sort_bytes 64 KiB, fan_in 8, pack_objects 512): 3,426,884 bytes at 2,000 nodes, 3,760,614 bytes at 20,000 nodes, ratio 1.097 (limit 1.25). The model adds the walk (sort buffers, level files that fit their buffer, one reader per level, one batch of nodes), the join (sort buffer, merge buffers, 2 × parallel tables) and `Spool::peak_bytes`.

## Tests run (output lines)

- RED 3df482d6: `cargo test -p storage-engine --test snapshot_publish` failed to compile (missing field `snap`).
- `cargo test -p storage-engine --test snapshot_publish`: `test result: ok. 7 passed; 0 failed` (tracer: `reads: 0 of pack tables, 4 of the snapshot object`; also on a8dea8d1)
- `cargo test -p storage-engine --lib record::`: `ok. 9 passed`; `--lib snap_make`: `ok. 1 passed`
- `cargo test -p metadata --test snapshot_tags_tests`: `ok. 2 passed`
- `cargo test -p slicefs-cli --test seed_snapshot_tests`: `ok. 1 passed`
- `cargo test -p storage-engine --no-fail-fast` (before Task 2): exit 0, 29 result lines ok
- `cargo test --workspace --no-fail-fast` on 84fe92e8: exit 101, 2491 passed, 3 failed (`hash_change_tests` ×2, `rehash_tests::round_trip_sha256_to_blake3_and_back`): the helper `common::seeded_head` opens a SHA-256 store with the default hasher, and the reader opened the snapshot object at open. Fixed in 8dedbced (lazy open). Then `hash_change_tests` ok 5 passed, `rehash_tests round_trip` ok 3 passed.
- `cargo test --workspace --no-fail-fast` on 8dedbced: exit 0, 165 result lines, 2498 passed, 0 failed, 29 ignored
- After a8dea8d1: `cargo test -p storage-engine -p metadata -p slicefs-cli -p slicefs --no-fail-fast`: exit 0, 131 result lines, 2192 passed, 0 failed, 19 ignored; clippy -p storage-engine clean; inventory gate 0
- `cargo clippy --workspace --all-targets`: only pre-existing warnings (vendored fuser, slicefs-cli multi_handle_posix.rs)
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`
- `scripts/storage-inventory.sh --self-test`: 0; `--gate`: 0
- Acceptance greps (run on a8dea8d1): `pub snap: Option<SnapName>` 1; `pub fn publish_with_snapshot` 1; `HashSet` in snap_make.rs 0; tracer fn 1; `with_snapshot` in names.rs 2; `commit_branch_with_snapshot` in seed.rs 1; pin/clone test 1; diff test 1; RAM test 1; `git merge-base --is-ancestor origin/develop HEAD` exit 0; PR count 1

## Deviations from Plan

1. **[Rule 3] Files outside `files_modified`:** `snapshot.rs` (new `SnapshotReader::place`, so a lookup does not read the dictionary; module text updated), `store.rs` (`Tuning::snapshot`, the plan's RAM test needs small sort buffers: with the default 4 MiB no buffer fills at 20,000 nodes), `collect.rs` / `slicefs/src/scrub.rs` / `metadata/src/names.rs` test literals (`snap: None`), `scripts/storage-inventory.sh` (one host-local rule for `snap_make.rs` fn `make`: the spool file).
2. **[Rule 1] Lazy open of the snapshot object (8dedbced).** Found by the workspace run; see Tests.
2b. **[Rule 1] One wrong read is no damage (a8dea8d1).** Pack reads retry after a bad read; the snapshot path had no retry and the page cache kept the bad bytes, so a reader gave `Corrupt` for its whole life. After `Corrupt` the object is opened again (cache dropped) and the lookup runs once more. The integration test `a_bad_node_in_the_object_is_damaged` now also checks that a byte changed in one read only gives the right bytes.
3. **[Rule 2] Page cache in the reader:** the last 8 pages of the object (each ≤ 1 MiB) stay in RAM; a tree walk reads one node page many times. Not in the 48-04 `peak_bytes` model.
4. **`a_bad_node_in_the_object_is_damaged` in two forms:** the precise case (a well-made object whose node bytes do not match the id) needs `Store::create_tag` (crate-private), so it is the unit test `snap_make::tests::a_bad_node_in_the_object_is_damaged`. The integration test of the same name flips a byte of a node page through a `SharedPacks` wrapper (page hash path). Both give `Corrupt`.
5. **`Tag` got `#[allow(clippy::large_enum_variant)]`** with a reason: `Commit` grew by `Option<SnapName>`.
6. **`snap_make::make` is public** (module `pub mod snap_make`): the RAM test reads `Built::peak_bytes` from it.
7. **Moved test:** uses a branch writer that publishes the tag with dead objects in its packs, then deletes the branch and runs `collect` with `dead_one_of: u64::MAX`; asserts copies > 0 and a gone pack of the table. Plan 48-12 changes its expectation.
8. **Pure unit tests (record, bad node) have no watchdog**: no thread, no wait.
8b. **`snapshot_tags_tests` and `seed_snapshot_tests` use a directory store and the system clock** (as `names_tests` and the CLI tests do), not the memory backend with a `ManualClock`. They have no waits and have a real-time watchdog.
9. GSD state steps (STATE, ROADMAP, REQUIREMENTS, WINDOWS) skipped per the owner exec rules; this SUMMARY is not committed.

## Open points for 48-12 / later

- A data lookup costs one node-page miss before the place lookup; the page cache softens it.
- The reader holds one mutex over the snapshot object per lookup (threads of one reader do not read the object in parallel).
- `RefCopy` (rehash) copies tags in the plain form (no new object).
- Owner question: `slicefs root clone --kind tag` goes through `clone_ref`, so that user tag has no object (plan rule: a clone stays plain). `slicefs root commit --snapshot` (offline `roots.rs:632` and through a mount `ctl.rs:403`) goes through `RefMap::tag` and gets one.
- Read cost: a read-only reader of a seeded store now reads through the object: one mutex per lookup with the backend read under it, and a node-page miss for each chunk.
- Garbage objects: an unclear publish leaves an unused object; 48-12 collects it. A commit that lands after `settle` keeps the object of its first build (it is in the lease `committing`).
- Directory backend note of 48-10 (`AlreadyExists` from the part name) does not arise: one build writes one key once.

## af:plain

| text | af:plain |
|---|---|
| PR #523 body | yes (lines added after, in the same style: lazy open, retry, clone question) |

## Known Stubs

None.

## Threat Flags

None new. T-48-17 mitigated (`a_bad_node_in_the_object_is_damaged` in both forms; every read hash-checked). T-48-18 mitigated (level walk on the sorter, no `HashSet` in `snap_make.rs`, RAM test ratio 1.097).

## Issues filed

None. No flake seen (the 3 failures of the first workspace run were caused by this change and fixed).

## TDD Gate Compliance

RED 3df482d6 (compile failure) → GREEN dff3ae7a (tracer 3 passed). Task 2 and 3 tests were written with or after the code.

## Self-Check: PASSED

- snap_make.rs, snapshot_publish.rs, snapshot_tags_tests.rs, seed_snapshot_tests.rs present at a8dea8d1.
- Commits 3df482d6, dff3ae7a, 9195d9e0, 84fe92e8, 8dedbced, a8dea8d1: FOUND as ancestors of HEAD (checked with `git merge-base --is-ancestor`); PR #523 open into develop.
