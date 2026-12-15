---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
verified: 2026-12-15T03:16:10Z
status: passed
score: 4/4 must-haves verified (SC2 wording by owner override)
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .github/workflows/ci.yml
  - .github/workflows/storage-s3.yml
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-01-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-01-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-02-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-02-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-03-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-03-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-04-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-04-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-05-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-05-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-06-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-06-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-07-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-07-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-08-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-08-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-09-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-09-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-10-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-10-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-11-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-11-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-12-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-12-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-13-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-13-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-14-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-14-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-15-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-15-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-16-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-16-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-17-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-17-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-18-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-18-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-19-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-19-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-20-PLAN.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/49-20-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/fix-540-SUMMARY.md
  - .planning/phases/49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view/fix-542-SUMMARY.md
  - crates/chunk-store/src/engine.rs
  - crates/metadata/src/commit.rs
  - crates/metadata/src/names.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/tests/fixed_commit_mount_tests.rs
  - crates/slicefs-cli/tests/root_commit_tests.rs
  - crates/slicefs-cli/tests/seed_existing_tests.rs
  - crates/slicefs-cli/tests/seed_parallel_tests.rs
  - crates/slicefs-cli/tests/tar_import_tests.rs
  - crates/slicefs-cli/tests/tar_view_mount_tests.rs
  - crates/slicefs-cli/tests/tar_view_tests.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/import.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/roots.rs
  - crates/slicefs/src/seed.rs
  - crates/slicefs/src/tar/canon.rs
  - crates/slicefs/src/tar/mount.rs
  - crates/slicefs/src/tar/scan.rs
  - crates/slicefs/src/tar/tree.rs
  - crates/slicefs/src/tar/view.rs
  - crates/slicefs/tests/tar_golden_tests.rs
  - crates/storage-engine/src/pack_list.rs
  - crates/storage-engine/src/snap_file.rs
  - crates/storage-engine/tests/pack_list.rs
  - crates/storage-s3/tests/emulator.rs
  - crates/storage-s3/tests/fixed_commit_requests.rs
  - docs/user/roots.md
  - scripts/docker-linux-test/raw-names.sh
  - scripts/docker-linux-test/run.sh
  - scripts/docker-linux-test/tag-cache.sh
  - scripts/docker-linux-test/tar-view.sh
covered_digest: "v4:sha256:a53ae5b7530d774b9cfb4b0a4596286973f61e2fed5c2fee45dacac1583005d7"
behavior_unverified: 0
overrides_applied: 1
overrides:
  - must_have: "A read-only mount of one fixed commit from a remote store reads its metadata with one GET, takes no store lock, and uses kernel caching with no expiry (OBJ-05, SC2)"
    reason: "Owner answer of 2026-12-15: accept OBJ-05. The kernel cache time of a fixed-commit mount is 365 days (FIXED_TTL, crates/slicefs/src/filesystem.rs), which is in effect unlimited. The open and opendir replies set FOPEN_KEEP_CACHE and FOPEN_CACHE_DIR, which set no time."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:10:00Z"
re_verification:
  previous_status: human_needed
  previous_score: 3/4
  updated: "2026-12-15T04:10:00Z"
  change: "Record update. The owner accepted the OBJ-05 wording on 2026-12-15: the kernel cache time of 365 days (FIXED_TTL) is in effect unlimited. SC2 is passed by override. No code was read again and no code changed."
human_verification: []
resolved_human_verification:
  - test: "Owner decision on the wording 'kernel caching with no expiry' of OBJ-05 and SC2. The code gives the entries and attributes of a fixed-commit mount a time to live of 365 days (FIXED_TTL, filesystem.rs line 2598), not an unlimited time. The open and opendir replies set FOPEN_KEEP_CACHE and FOPEN_CACHE_DIR, which set no time. Accept this reading with an override, or ask for a code change."
    expected: "An override entry for SC2 in this frontmatter (suggested text in the section Human Verification Required), or a new issue that changes FIXED_TTL"
    why_human: "The requirement text says 'no expiry'. 365 days is a finite time. The planner chose it in research item R-7 because the effect of a much larger value on FUSE-T is not known (code comment at filesystem.rs lines 2594 to 2597). PR #550 and docs/user/roots.md line 230 state the 365 days openly. But no owner line in 49-OWNER-DECISIONS.md or in the comments of #281 ties 365 days to the requirement text. The other parts of SC2 (one GET, no store lock, kernel caching) are verified. Only the owner can accept the deviation."
---

# Phase 49: Remote store use: seed, fixed-commit mount, names and tar view Verification Report

**Phase Goal:** A user can add a tree to a remote store as a new root, mount one fixed commit read-only with one metadata read, give a name when a root is created or at commit, and get the same tar bytes each time.
**Verified:** 2026-12-15T03:16:10Z
**Status:** passed (SC2 wording by owner override)
**Re-verification:** Record update on 2026-12-15T04:10:00Z. The owner accepted the OBJ-05 wording on 2026-12-15 (365 days = `FIXED_TTL`, in effect unlimited). The code was not read again.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. The CI evidence is from run 49442488992 (`ci.yml` on `develop` at `9338c6b6`, all 3 jobs success) and run 49438803529 (`storage-s3.yml` on `main` at `2aaef965`, all 4 jobs success). `git diff --name-only 2aaef965 9338c6b6` gives only `.planning/REQUIREMENTS.md`, `.planning/ROADMAP.md`, `.planning/STATE.md` and `.planning/phases/51-distribution-and-the-real-release/51-11-SUMMARY.md`, so the code of the two runs is the same.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `seed` writes into an existing store as a new root and commits. The old roots stay readable. It chunks files in parallel. | VERIFIED | **New root:** `seed.rs` `has_refs` (line 599) selects the path. `seed_new_root` (line 391) opens a lean writer (`ChunkStore::open_lean`, `chunk-store/src/engine.rs:318`) and publishes one tag with a snapshot object (`publish_snapshot_tag`, `engine.rs:499`; call at `seed.rs:483`). Test `a_seed_into_a_store_with_data_makes_a_new_tag`: the second seed adds one tag with no parent and no new branch; the tag commit has a snapshot object; the tag reads back tree B, and the old branch still reads tree A. Also `a_store_with_only_tags_is_a_store_with_data` and `a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host`. **Parallel:** `std::thread::scope` with one walk thread, N worker threads and one apply thread (`seed.rs:762-771`, `apply_in_order` at line 870); `--jobs` in `cli.rs:386`. Test `the_root_id_does_not_depend_on_jobs`: the same root ID at 1 and 8 workers, at most 16 files in flight. Also `a_slow_file_holds_at_most_2n_in_flight`. All these tests passed in CI run 49442488992 (macOS `cargo test --workspace`; the Linux job runs the same workspace tests in Docker). **Speed:** a seed at 8 jobs is only about 1.25 times faster than at 1 job, because each put makes a new zstd context (#566, OPEN). The requirement text asks for parallel chunking, not a speed. So #566 is tech debt. **Backend:** the tests above use a directory store. The seed path does not depend on the backend: `seed.rs:271` sends a seed into a store with data, or a seed with `--name`, to `seed_new_root`. The S3 stub tests `s3::a_tar_mount_opens_with_one_snapshot_get` (in CI) and `s3::a_tag_view_reads_with_one_snapshot_get` (local run) run that path on an `s3://` store with `--name`. No test seeds a second root into an `s3://` store that already has a ref. |
| 2 | A read-only mount of one fixed commit from a remote store reads its metadata with one GET (the request count on the emulator shows it), takes no store lock, and uses kernel caching with no expiry. | PASSED (override) | **One GET:** owner decision D-7 (49-OWNER-DECISIONS.md line 12; decision line `one-get = snapshot-object` in the #281 comments) defines it: "Exactly one GET of the snapshot object and no pack-table read. The tag record read counts separately." The ROADMAP (line 243) calls the snapshot object the "metadata object". Plan 49-09 truth 2 adds that the header, tag record and hold-lease requests are counted and printed on their own. Test `s3::a_tag_mount_opens_with_one_snapshot_get` (S3 stub, real HTTP counts, real `mount::start` path) asserts: the open makes 1 snapshot GET and 0 pack-table GETs of the commit (the test puts the GETs of the header pack, which each header read makes, in the class `header`, and checks that these GETs are header reads only); the listing and the reads make 0 snapshot GETs, 0 pack-table GETs and 0 header reads. Passed in CI run 49442488992 (macOS step "slicefs-cli tests with --features s3"). Local run of the same test at `9338c6b6` printed: `requests of the open of the mount: header=25 lease=1 other=3 pack_data_get=0 pack_table_get=0 snap_get=1 value=4 (header reads: 5)`. The 5 reads of the store header (5 requests each: the tag `sys/format` twice, the header pack table and data, and the list object of the header commit) are not counted as the commit metadata (plan 49-09 truth 2) and are open issue #547. **Emulators:** `fixed_commit_one_get` (`storage-s3/tests/emulator.rs:363`) on rustfs and versitygw printed `snap_get=1 pack_table_get=0` in run 49438803529. This test counts backend calls through a counting `SharedPacks` wrapper at the engine reader, not HTTP requests and not the mount open. The HTTP count of the mount open is on the stub only. **No store lock:** test `a_fixed_mount_takes_no_store_lock`: the exclusive store lock is free, a reader takes the shared lock, the open writes one record only (the hold lease in `lease/`), `slicefs gc` runs beside the mount, and the collector keeps the held packs until the mount stops. Test `an_ro_compat_store_refuses_a_fixed_mount` keeps the CORR-02 case. Both passed in CI. **Kernel cache:** `ttl()` gives `FIXED_TTL` for a fixed mount (`filesystem.rs:1880-1885`); `open_flags()` gives `FOPEN_KEEP_CACHE` and `opendir_flags()` gives `FOPEN_KEEP_CACHE | FOPEN_CACHE_DIR` (lines 1893-1912); `fuse_callbacks.rs` uses them (lines 500 and 520). `mount.rs:1108` calls `set_fixed`. Test `a_fixed_mount_has_the_long_ttl` passed. Linux FUSE in Docker (`tag-cache.sh`, CI run 49442488992; the counts are FUSE requests that reach the daemon): round 1 `read=6 getattr=1 lookup=2 readdir=2`, round 2 (3 s later) `read=0 getattr=0 lookup=0 readdir=0`, then `gc-beside-mount: ok`, `after-gc-read: ok`. **Wording point:** `FIXED_TTL` is 365 days, not unlimited. **Owner override of 2026-12-15:** 365 days is in effect unlimited. |
| 3 | A name can be given when a root is created, or only at commit. | VERIFIED | Test `a_name_at_create_and_a_name_at_commit` (`root_commit_tests.rs:498`): `root create --name dev` makes a named branch; `root commit <root> --snapshot --name rel` makes the tag `rel` at the commit of an unnamed root, and the root keeps no name. D-6 (a name that exists is a success only for the same tree): `RefMap::same_tree_tag` (`metadata/src/names.rs:1081`), test `snapshot_name_again_is_a_success_only_for_the_same_tree`. Seed and import take `--name` with the same rule (`seed.rs:480-487`; test `seed_with_a_name_follows_the_name_rule`). All passed in CI run 49442488992. |
| 4 | A `.tar` view of a snapshot gives the same bytes on each read. An imported tar keeps its original headers, padding and end blocks. A tree from a directory uses a canonical tar writer, so two seeds of the same directory give the same tar. | VERIFIED | **Canonical writer:** `tar/canon.rs` (v1 rules of D-3), no outside crate. Golden tests `every_vector_equals_its_fixture`, `sha256sums_match_the_fixtures`, `one_empty_file_is_hand_derived`, `system_tar_reads_every_vector` against the checked-in files in `crates/slicefs/tests/fixtures/tar-v1/`. **Two seeds:** `two_seeds_give_the_same_view` (same view root ID and the same `root tar` bytes); `the_stored_view_equals_a_fresh_stream`. **Import:** `the_import_view_keeps_every_byte` (a system tar: the stored view equals the input and `root tar` gives the input bytes); `the_trailer_is_kept` (1,000 non-zero bytes after the end blocks, pax global records, GNU long records and the ustar prefix: `root tar` gives the input bytes). **Same bytes on each read:** `root tar` reads the stored view; the `--tar` mount serves it (`the_tar_file_reads_the_view_at_any_offset`, `a_tar_mount_serves_the_view_of_a_tag`). Linux FUSE (`tar-view.sh`, CI run 49442488992): `root-tar`, `sha256` (SHA-256 of the mounted file equals that of `root tar -o`), `tar-list`, `dd-middle` and `dd-tail` (byte ranges equal), `write-refused` all ok. The view survives a collector round (`a_round_keeps_the_seed_view`). All named tests passed in CI run 49442488992. |

**Score:** 4/4 truths verified (SC2 wording by owner override)

### Plan must-haves (merged in; none reduce the roadmap scope)

| Plan truth | Status | Evidence |
|------------|--------|----------|
| 49-01: #531 and #525 fixed; D-6 name rule; OBJ-06 tests | VERIFIED | #531, #525 CLOSED; `a_clone_tag_has_a_snapshot_object` passed in CI; truth 3 |
| 49-02: canonical tar writer v1 with golden vectors; system tar reads them | VERIFIED | truth 4 |
| 49-03: one GET of a snapshot object; no lock over a backend read (#524); stub and emulator counts | VERIFIED | `a_small_tag_reads_its_object_with_one_get` passed in CI; `fixed_commit_one_get` on both emulators; #524 CLOSED |
| 49-03: pool bench reads scale with workers | record evidence only | numbers in 49-03-SUMMARY.md; no test asserts them |
| 49-04: commit object version 2 with the view link; every walker follows it (collector, pin closure, scrub, rehash) | VERIFIED (collector); other walkers not checked one by one | `a_collector_round_keeps_the_view` passed in CI; artifacts and key link pass |
| 49-05: names as raw bytes in the metadata store | VERIFIED (named test); other truths not checked one by one | `a_non_utf8_name_round_trips` passed in CI |
| 49-06, 49-10, 49-13: no pack list in a commit record (#515); shared pages; collector on bounded RAM | VERIFIED (named tests); other truths not checked one by one | `a_commit_names_more_than_453000_packs`, `a_commit_with_one_new_pack_writes_at_most_three_list_objects`, `a_round_over_long_lists_keeps_its_named_set_on_disk` passed in CI; #515 CLOSED; the O(packs) holders left are #557 and #569 (OPEN) |
| 49-07: seed into a store with data; `--name`; `--dedup-from`; renew thread | VERIFIED | truth 1; `dedup_from_finds_the_small_objects_of_a_base`, `a_long_seed_into_a_store_with_data_keeps_its_packs`, `a_long_seed_with_no_renew_thread_loses_its_lease` in `seed_existing_tests.rs` (no `#[ignore]`) |
| 49-08: stored tree streams as canonical tar, bounded RAM | VERIFIED (named test); RAM bound not checked one by one | `a_stored_tree_streams_as_canonical_tar` passed in CI |
| 49-09: fixed-commit mount (TTL, flags, one GET, no store lock) | VERIFIED except the TTL wording | truth 2 |
| 49-11: seed keeps symlinks, hard links, directory mtimes, raw names, FIFOs | VERIFIED (named test); spill rules not checked one by one | `a_seed_keeps_symlinks_links_mtimes_and_raw_names` passed in CI |
| 49-12: tar import scanner | VERIFIED (named test); other truths not checked one by one | `the_scanner_lists_what_tar_lists` passed in CI |
| 49-14: parallel chunking, root ID independent of jobs | VERIFIED | truth 1 |
| 49-15: mount read path for raw names; writable mounts refuse new raw names | VERIFIED (named test and Docker lines); scrub and stats not checked one by one | `a_mount_reads_raw_names` passed in CI; Linux FUSE `raw-names.sh` lines `tag-ls`, `tag-readlink`, `branch-new-raw-name-refused` ok; the refusal is #555 (OPEN) |
| 49-16: seed dedup against base snapshots | VERIFIED (named test); S3 cost count not checked one by one | `a_seed_with_a_base_stores_only_new_chunks` passed in CI |
| 49-17: stored view at seed time; `root tar`; one GET on a tag with a view | VERIFIED | truth 4; `s3::a_tag_view_reads_with_one_snapshot_get` is not in the CI `--features s3` step (see Warnings). Local run at `9338c6b6`: passed, `snap_get=1 pack_table_get=0` |
| 49-18: `slicefs import` with D-5 rules | VERIFIED | `the_import_view_keeps_every_byte`, `the_last_member_wins`, `the_trailer_is_kept` passed in CI |
| 49-19: `.tar` file mount of a tag | VERIFIED | `the_tar_file_reads_the_view_at_any_offset`, `s3::a_tar_mount_opens_with_one_snapshot_get` passed in CI; `tar-view.sh` in Docker ok |
| 49-20: docs for Phase 49 through af:plain; docs-check passes | record evidence only | PR #577 MERGED 2026-12-13T11:06:26Z; the af:plain pass is stated in 49-20-SUMMARY.md only |

### Required Artifacts

`gsd-tools query verify.artifacts`, run from the worktree on each plan: 49-01 4/4, 49-02 3/3, 49-03 3/3, 49-04 4/4, 49-05 3/3, 49-06 3/3, 49-07 3/3, 49-08 3/3, 49-09 3/3, 49-10 2/2, 49-11 2/2, 49-12 3/3, 49-13 2/2, 49-14 2/2, 49-15 3/3, 49-16 2/2, 49-17 2/2, 49-18 2/2, 49-19 3/3, 49-20 2/2. All passed.

| Artifact | Status | Details |
|----------|--------|---------|
| `crates/slicefs/src/seed.rs` | VERIFIED | `seed_new_root`, `apply_in_order`, `RenewThread` |
| `crates/storage-engine/src/snap_file.rs` | VERIFIED | `SnapFile`; used by `reader.rs` |
| `crates/slicefs/src/filesystem.rs` | VERIFIED | `FIXED_TTL`, `set_fixed`, `open_flags`, `opendir_flags` |
| `crates/slicefs/src/tar/` | VERIFIED | `canon.rs`, `tree.rs`, `view.rs`, `scan.rs`, `mount.rs` |
| `crates/slicefs/tests/fixtures/tar-v1/` | VERIFIED | 7 fixtures and `SHA256SUMS` |

### Key Link Verification

`gsd-tools query verify.key-links` on each plan: all links verified (49-01 2/2, 49-02 1/1, 49-03 1/1, 49-04 1/1, 49-05 1/1, 49-06 2/2, 49-07 2/2, 49-08 2/2, 49-09 2/2, 49-10 1/1, 49-11 2/2, 49-12 1/1, 49-13 1/1, 49-14 1/1, 49-15 1/1, 49-16 1/1, 49-17 2/2, 49-18 2/2, 49-19 1/1, 49-20 1/1).

| From | To | Via | Status |
|------|----|-----|--------|
| `slicefs/src/seed.rs` | `chunk-store/src/engine.rs` | `open_lean`, then `publish_snapshot_tag` | WIRED |
| `slicefs/src/mount.rs` | `slicefs/src/filesystem.rs` | `Target::Held`, then `fs.set_fixed()` (line 1108) | WIRED |
| `slicefs/src/fuse_callbacks.rs` | `slicefs/src/filesystem.rs` | `reply.opened(.., fs.open_flags())`, `fs.opendir_flags()` | WIRED |
| `storage-engine/src/reader.rs` | `storage-engine/src/snap_file.rs` | `Snap` holds a `SnapFile` | WIRED |

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Mount open makes one snapshot GET on S3 | `cargo test -p slicefs-cli --features s3 --test fixed_commit_mount_tests -- --exact s3::a_tag_mount_opens_with_one_snapshot_get --nocapture` | 1 passed; `snap_get=1 pack_table_get=0` for the open; 5 header reads | PASS |
| Tag view reads with one snapshot GET on S3 | `cargo test -p slicefs-cli --features s3 --test tar_view_tests -- --exact s3::a_tag_view_reads_with_one_snapshot_get --nocapture` | 1 passed; `snap_get=1 pack_table_get=0` | PASS |
| Kernel cache on a tag mount (Linux FUSE) | CI run 49442488992, `tag-cache.sh` | round 2: `read=0 getattr=0 lookup=0 readdir=0` | PASS |
| Emulator one GET | CI run 49438803529, `fixed_commit_one_get` | rustfs and versitygw: `snap_get=1 pack_table_get=0 pack_data_get=4` | PASS |

### Probe Execution

No probes. The plans declare no `probe-*.sh` script.

### Requirements Coverage

Phase 49 has no VALIDATION.md, and the 49 SUMMARY files have no `requirements` key in their frontmatter. These are record gaps only. The plans declare their requirements, and the code evidence is in the rows below.

| Requirement | Source Plan | Description (short) | Status | Evidence |
|-------------|-------------|---------------------|--------|----------|
| OBJ-04 | 49-05, 49-06, 49-07, 49-10, 49-11, 49-13, 49-14, 49-15, 49-16, 49-18, 49-20 | `seed` writes into an existing store as a new root and commits; parallel chunking | SATISFIED | Truth 1; speed limit #566 is tech debt |
| OBJ-05 | 49-01, 49-03, 49-06, 49-09, 49-13, 49-15, 49-19, 49-20 | Fixed-commit read-only mount: metadata in one GET, no store lock, kernel caching with no expiry | SATISFIED (override) | Truth 2: one GET (as D-7 defines it), no store lock and kernel caching are verified. The time to live is 365 days. The owner accepted "365 days" as "no expiry" by override on 2026-12-15. #547 (5 header reads at mount open) is tech debt: D-7 names the snapshot object as the one GET, and plan 49-09 truth 2 counts the header on its own |
| OBJ-06 | 49-01, 49-07, 49-18, 49-20 | A name at root create or only at commit | SATISFIED | Truth 3 |
| OBJ-07 | 49-02, 49-04, 49-05, 49-08, 49-11, 49-12, 49-17, 49-18, 49-19, 49-20 | `.tar` view with the same bytes; import keeps headers, padding, end blocks; canonical writer for directories | SATISFIED | Truth 4 |

No orphaned requirements: REQUIREMENTS.md maps OBJ-04 to OBJ-07 to Phase 49, and each is claimed by at least one plan.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (135 files changed by the commits of the 49 plans, under `crates`, `scripts` and `docs`) | - | `TBD` / `FIXME` / `XXX` / `TODO` / `HACK` / `todo!` / `unimplemented!` | none | No hit in the files that still exist |

Warnings (not blockers):

- CI coverage gap: of the five slicefs-cli test files with an `s3` module (`fixed_commit_mount_tests`, `s3_front_tests`, `store_spec_tests`, `tar_view_mount_tests`, `tar_view_tests`), only `tar_view_tests` is not run with the feature. The macOS CI step "slicefs-cli tests with --features s3" (`ci.yml` line 150) runs `store_spec_tests`, `s3_front_tests`, `fixed_commit_mount_tests` and `tar_view_mount_tests`, but not `tar_view_tests`. Thus `s3::a_tag_view_reads_with_one_snapshot_get` (49-17) runs in no CI job. It passed in a local run at `9338c6b6`. The mount form of the same check (`s3::a_tar_mount_opens_with_one_snapshot_get`) runs in CI.
- The mount-open request count is on the S3 stub only. On rustfs and versitygw the count is at the engine reader (backend calls), not at the mount open.

Info items (tech debt, checked with `gh issue view`):

- #547 (OPEN): a mount open on S3 reads the store header 5 times (25 requests at `9338c6b6`). D-7 names the snapshot object as the one GET, and plan 49-09 truth 2 counts the header on its own, so OBJ-05 does not fail on this point. It adds latency to each mount.
- #555 (OPEN): a writable mount refuses a new non-UTF-8 name with EINVAL. D-4 is about seeds; a seed keeps raw names and a mount reads them. Not part of OBJ-04 to OBJ-07.
- #566 (OPEN): each put makes a new zstd context, so `seed --jobs 8` is only about 1.25 times faster than `--jobs 1`.
- #557 and #569 (OPEN): O(packs) RAM in the snapshot build, the collector pack listing and the reader slot table. #573 (OPEN): the snapshot page cache is FIFO, not LRU. #558 (OPEN): NVMe 2.0 KV backend (postponed).
- Issues fixed during the phase: #515, #524, #525, #531, #540, #542 are CLOSED. #281 is CLOSED (2026-12-14).

### Human Verification Required

#### 1. Wording "kernel caching with no expiry" (OBJ-05, SC2): accepted

The owner accepted the override on 2026-12-15. It is in the frontmatter. The text below is the record of the item.

**Test:** Read `crates/slicefs/src/filesystem.rs` lines 1875 to 1912 and 2594 to 2598. A fixed-commit mount gives entries and attributes a time to live of 365 days (`FIXED_TTL`). The reply to an open sets `FOPEN_KEEP_CACHE`, and the reply to an opendir sets `FOPEN_KEEP_CACHE` and `FOPEN_CACHE_DIR`; these flags set no time. Decide if 365 days meets "no expiry".
**Expected:** The owner accepts the reading with an override, or files an issue to change `FIXED_TTL`.
**Why human:** The text says "no expiry", and 365 days is a finite time. The planner chose 365 days in research item R-7, because the effect of a much larger value on FUSE-T is not known. PR #550 and `docs/user/roots.md` line 230 state the 365 days. No owner line in 49-OWNER-DECISIONS.md or in the comments of #281 ties 365 days to the requirement text. Only the owner can accept the deviation.

To accept the deviation, add this to the frontmatter of this file:

```yaml
overrides:
  - must_have: "A read-only mount of one fixed commit from a remote store reads its metadata with one GET, takes no store lock, and uses kernel caching with no expiry"
    reason: "Entries and attributes have a time to live of 365 days (FIXED_TTL); the open and opendir replies set FOPEN_KEEP_CACHE and FOPEN_CACHE_DIR, which set no time. For a mount, 365 days is no expiry. A larger value is not used because its effect on FUSE-T is not known. 'One GET' is the snapshot object (D-7); the store header reads are #547."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

### Gaps Summary

No gap blocks the phase goal. A user can seed a tree into a store that has data as a new tag, and the old roots stay readable. The seed chunks files on N threads and gives the same root ID at any N. A tag or pin mounts read-only. On S3 its open makes one GET of the snapshot object and no pack-table GET. It takes no store lock, and the kernel keeps its entries, attributes, pages and listings. A name can be given at root create or at commit. The tar view gives the same bytes each time: an import keeps every input byte, and two seeds of one directory give the same canonical tar.

One point needed the owner: the requirement says "no expiry", and the code uses a time to live of 365 days. The owner accepted this by override on 2026-12-15 (365 days = `FIXED_TTL`, in effect unlimited). The other open items (#547, #555, #566, #557, #569, #573) are tracked tech debt and do not make a requirement text fail.

---

_Verified: 2026-12-15T03:16:10Z_
_Verifier: Claude (gsd-verifier)_
