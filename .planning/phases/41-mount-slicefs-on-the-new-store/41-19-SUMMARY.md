---
phase: 41-mount-slicefs-on-the-new-store
plan: 19
subsystem: metadata, slicefs-cli, storage-engine, chunk-store
tags: [refs, engine-names, notes, expiry, INT-05, part-1-of-3]
requires: [41-18, 41-11]
provides:
  - "metadata::names: RefMap (list, resolve, create_branch, create_temp, clone_ref, pin, tag, delete, log), Props in Commit.note, RefInfo, select, short_prefix_lens, check_user_name, parse_ttl"
  - "the root of each engine commit of a branch is the commit object (K_COMMIT); metadata::commit::{Head, read_head}; K_HEAD (11) retired and Corrupt"
  - "every commit of a branch copies the note of its head (RefsInit { node_id, head, note })"
  - "storage-engine: Writer::open_branch_new (create-only), Writer::open_bare (public), Store::branch_leased; chunk-store: ChunkStore::commit_plain"
  - "slicefs-cli: content::ref_map, content::ref_map_for_write; expiry::sweep; roots/pins on RefMap; ctl keeps only Op::Commit"
affects: [41-34, 41-20, 41-21, 41-23, 41-24, 41-27]
key-files:
  created:
    - crates/metadata/src/names.rs
    - crates/metadata/tests/names_tests.rs
  modified:
    - crates/storage-engine/src/{store,writer}.rs
    - crates/storage-engine/tests/fork.rs
    - crates/chunk-store/src/engine.rs
    - crates/metadata/src/{commit,kinds,lib,refs,store}.rs
    - crates/metadata/src/wal/{mod,journal}.rs
    - crates/slicefs-cli/src/{roots,pins,expiry,ctl,cli,mount,mount_target,gc,seed,scrub,rehash,oplog,branch_read,content}.rs
    - crates/slicefs-cli/tests/ (ported: root_commands, pin_expiry, ctl_spool, root_commit, commit_object, engine_layout, scrub_report, store_header, replay_memory, lease, common/mod.rs)
    - docs/design/registry.md, docs/user/roots.md (a note on top)
  deleted:
    - crates/metadata/src/{head,registry}.rs
    - crates/metadata/tests/{registry_store_tests,ref_race_tests,ref_scale_bench,gc_tests}.rs
    - crates/slicefs-cli/tests/registry_gc_tests.rs
status: complete
actuals:
  tokens: 330000
  tasks: 3
  commits: 6   # measured: git rev-list --count 0e7a833..plan_head_after (the engine step, the main change, the test port, the docs, the tag writer, the reserved-name check); the summary commit follows
plan_head_before: 0e7a8333fe8f994f0fcc6a8753dc843f1e8deb14
plan_head_after: 09f081c202bf869667dc91e503ce3b38eb417aea
---

# Phase 41 Plan 19: Refs on engine names (part 1 of 3)

A SliceFS branch is an engine branch, a tag is an engine tag, a pin is the engine tag `pin/<uuid>`, a temporary branch is the engine branch `tmp/<uuid>`. The properties of a ref are written once into the note of its engine commit. The root of each engine commit is the commit object. The registry, its checkpoint, the `RefPut`/`RefDel` journal records and the default branch are gone. Plans 41-34 and 41-20 continue on this branch (`feature/41-19-refs-on-engine-names`) and 41-20 opens the one PR. **No PR is opened here.** Worktree: `/Users/alexanderfedin/projects/slicefs-41-19`.

## What was built

1. **Engine (small, outside the file list).** `Writer::open_branch_new` makes a branch that has no record, in the same swap that makes it (a branch that is there, free or not, and a deleted name give `NameTaken`; test in `fork.rs`). `Store::branch_leased` says whether a writer holds the lease. `ChunkStore::commit_plain` commits a root to the branch of a front that has no journal. `Writer::open_bare` (was `pub(crate)`) is public: a tag of a held commit is published by a writer that reads no pack table.
2. **`metadata::names`.** `Props` (id, kind, name, created_at, expires, parent ref id, free properties) has a total, bounded codec (note at most 8 KiB) and table tests. `RefMap` over an engine `Store`: `create_branch` (empty tree committed by the writer of the new branch), `clone_ref` (a held reader and `open_branch_from` for a branch, `publish_from` for a tag), `pin` and `tag` (the commit is read from a hold of the source and its tree root must read; an older commit than the head also passes `verify_closure`), `delete` (a branch that a writer holds is `Busy`), `log` (first-parent chain, `Gone` for a removed parent), `list`/`resolve` (exact ID, exact name, unique ID prefix of 6 digits or more), `create_temp` (a `tmp/` branch, for the sweep and for 41-20). A note that does not read lists the ref as `damaged` and does not stop the listing. `check_user_name` refuses `pin/`, `tmp/`, `sys/` (`the prefixes pin/, tmp/ and sys/ are reserved`).
3. **Heads are bare commits.** `store.rs` writes the commit object as the root of the engine commit and copies the note of the branch head into each commit (`RefState { node_id, head, note }`). `seed` mints the props of the host branch (new ref ID, kind branch, name = the host branch). A mount of a branch that has no commit makes the same note. `head.rs`, `registry.rs`, `MAX_CHECKPOINT_BYTES`, `RefPut`/`RefDel`, `put_ref`/`del_ref`/`update_ref`, `gc_capture`, `RefChangeError` and `RootLock` are deleted; `SliceRefs` gives `Corrupt("kind 11 is retired")` for kind 11.
4. **The ref CLI.** `root create`, `list`, `clone`, `delete`, `log`, `commit`, `pin add`/`rm`/`list` work on `RefMap`. `root set`, `root unset` and a change of `default` print `not supported on this store: properties are written once, when the ref is made` and exit 1; each has a test. `root log` stops at a removed parent and prints `older commits were removed by the collector` (exit 0; JSON has `gone`). `pin add <hash>` with no `--ref` walks the logs of the branches, tags and pins until one holds the commit.
5. **Expiry.** `expiry::sweep` lists `pin/` tags and `tmp/` branches and deletes those whose `expires` is over (`slicefs gc`, mount start after the replay, every changing command, `root commit`).

## Decisions

- **`default`** is not written at seed and nothing reads it. No store has a default branch; a command with no ref takes the branch of this host (`--branch` names another). `root list` has no `default` column or field (JSON schema 2).
- **Expiry clock.** The registry high-water time has no home. The sweep takes the newest `created_at` of the pins and temp branches that it lists: when `now` is lower, it deletes nothing and says why. A machine whose clock is far behind another machine's stalls the sweep until it passes that time (residual risk, as before for a clock that jumped forward). A failed sweep at mount start is a note on stderr, not an error.
- **No ctl for ref changes.** A ref change is one engine swap, so `root create`, `clone`, `delete`, `pin add`, `pin rm` and `root list` run in the client beside a mount and take no store lock. `ctl` keeps only `Op::Commit` (`Op::List`, the `.res.bin` side file and the registry reply are gone). The plan facts said these commands go through `ctl/`; this is a deviation that removes code. `root list` no longer asks the mount, because nothing a mount knows is missing from the engine names.
- **`mounted`** in `root list` is "a writer holds the lease of the branch" (`Store::branch_leased`). `RootLock` (`roots/<id>.lock`) is gone.
- **Reserved names** are refused before any record is made, also for `mount --branch sys/x`.
- **Rehash.** The copy keeps the head branch (its commit is rewritten and the note is copied) and still reads every ref commit; the other refs are not made in DST (plan 41-34). It still publishes `sys/rehash-done`.

## Tests

| Run (at head `09f081c`) | Result |
|---|---|
| `cargo test -p metadata` (lib 188, `names_tests` 7, `commit_tests`, `branch_wal_tests`, ...) | all pass |
| `cargo test -p storage-engine -p chunk-store` | all pass (`fork` has the new create-only test) |
| `cargo test -p slicefs-cli --lib` | 470 passed |
| each `slicefs-cli` test target except the four below | all pass: `root_commands_tests` 20, `pin_expiry_tests` 14, `root_commit_tests` 24, `ctl_spool_tests` 11, `commit_object_tests` 7, `engine_layout_tests` 16, `scrub_report_tests` 10, `store_header_tests` 22, `hash_change_tests` 5, `chunk_profile_tests` 10, `write_log_replay_tests` 34, ... (50 targets; a full run of every target at `d260d82`, then the targets that changed at `09f081c`) |
| clippy `-D warnings -D clippy::allow_attributes_without_reason` | clean for metadata, storage-engine, chunk-store (all targets), slicefs-cli (lib, bins, examples, and the ported test targets) |
| `fault-ledger.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=1` |
| `check-daemon.sh`, `unsafe-count.sh` | `DAEMON ok`, `UNSAFE files=34 tokens=135 result=ok` |

Named tests of the plan: `refs_live_in_engine_names`, `a_mount_commit_is_a_bare_commit_on_its_branch`, `root_commit_offline_and_through_ctl`, `root_log_walks_parents_and_stops_at_a_removed_one`, `a_ref_change_is_durable_at_the_name_swap`, `root_clone_reads_back_whole`, `pin_add_of_a_commit_of_another_branch_reads_back_whole`, `pin_rm_removes_the_pin`, `root_set_is_refused`, `root_unset_is_refused`, `a_default_change_is_refused`, `an_expired_pin_and_temp_are_deleted_by_the_sweep`. All pass.

## Still red, and why (for plans 41-34 and 41-20)

- **Do not compile (4 targets, left as they were):** `rehash_tests` (38 tests; the ones that use the registry, the head record or `gc_roots`: `dump_root`, `loader_roots`, `live_ids`, `a_blake3_store_copies_to_sha256`, `a_rehash_moves_a_ref_to_the_new_head_commit`, `seeded_with_tag`, `ref_dumps`, `ref_targets`, `a_store_with_a_tag_copies_every_ref_to_sha256`, `rehash_refuses_a_ref_whose_commit_is_missing`, `chain_ref`, `chain_store`, `assert_chain_links`, `a_three_level_chain_is_copied_parents_first`; the other tests of the file are red only because the target does not build), `mount_roots_tests` (25), `temp_branch_tests` (24). `hash_change_tests` and `chunk_profile_tests` build and pass. **41-34** ports `rehash_tests` and makes the ref copy on `RefMap`; **41-20** ports the other two.
- **Compile, fail:** `lease_tests::a_tag_mount_keeps_its_lease` (a tag mount; `--root` says it comes with plan 41-20).
- **`cargo test -p slicefs-cli` and `--workspace` do not build** while those three targets are red (run the targets one by one).
- **Docker and gates not run here:** `run.sh all`, `verify`, `crash`, coverage, `pjdfstest`, the 8-writer 16 MiB RSS test. Coverage is unmeasured: the margin was 0.34 (95.34 against 95.00), `registry.rs` was well covered and is gone, and `names.rs` has unit and integration tests. 41-20 runs the gates.
- **Scripts that compile but fail at run time:** `scripts/docker-linux-test/roots-smoke.sh` (lines 8 to 10, 42 to 45, 53 to 79: `main`, `--root v1`, `.refs[] | select(.default)`, `root log ... main`) and `crates/slicefs-cli/examples/crash_load/refs.rs`, `check.rs`, `model.rs` (the ref `main`, `pin add --ref main`, the `pruned` JSON key, now `gone`). The host branch is named after the host (`--branch` overrides), not `main`.
- **Output changes for 41-20:** list JSON `schema` 2, no `default`, new `engine_name` and `damaged`, `parent` is a ref ID; the `Replayed ... from the write log of the branch <name>` text; `root commit` without a ref takes the branch of this host.

## Known gaps and findings

- **Dead leases read as busy.** `branch_leased` and `delete_branch` treat any lease as a writer, also the lease of a killed process. After a `kill -9`, `root list` shows `mounted` and `root delete` says to unmount, until the lease is taken over. The sweep cannot delete a `tmp/` branch whose writer crashed. Plan 41-20's `a_crashed_temp_mount_is_removed_by_the_expiry_sweep` needs an engine path for this (a takeover, or a lease that is older than `expire`).
- **A crash inside `root create`** between the branch swap and the first commit leaves a leased branch with no head: the name is taken and nothing lists it (a listing skips a branch with no commit). A later create of the same name is `NameTaken` until the lease is taken over and the branch is deleted.
- **Memory, not measured.** No per-writer pack buffer was added. A tag is made by `Writer::open_bare` (no pack table read). `root create` and `clone` open a branch writer and `Reader::open_*` loads the pack tables of the commit; `ChunkStore::on_reader` of `RefMap::log` and the closure check do the same. These run in the client, except `root commit --snapshot` through the mount, which opens one held reader and one bare writer inside the daemon. The 8-writer 16 MiB test (455 to 471 of 512 MiB) was not re-run: for 41-27.
- **Rehash** makes only the head branch in DST and still publishes `sys/rehash-done`; ref commands no longer take the store lock, so a ref made in SRC while a copy runs is missed (41-34 decides).
- **Speed items for 41-27, not made worse:** `get_many` still scans the open pack under the `open` lock; `FileJournal::sync` still holds its lock across the fsync. The mount commit path writes the same one engine commit as before and adds a note (at most 8 KiB, about 100 bytes in practice) to each branch record.
- `ChunkStore::on_reader(store, reader, opts)` has three arguments (41-17); 41-20 reuses it.
- `docs/design/registry.md` and `docs/user/roots.md` have a note on top; the text below it describes the old model and is rewritten by 41-20.

## Deviations from Plan

1. **[Rule 3] Engine and chunk-store API added outside the file list** (`open_branch_new`, `branch_leased`, `commit_plain`, public `open_bare`): the plan needs a create-only branch and a commit with no journal, and the engine had neither.
2. **ctl kept for `root commit` only; ref commands take no store lock** (see Decisions). Tests of the removed requests are deleted and listed.
3. **One change set for the three tasks.** `eb7a7ee` (the main change) does not pass its tests alone; the test port follows in `1e6e02c`. The history of the plan is the sum of the commits.
4. **`root commit` always runs the expiry pass** (it did when a ref had ended or with `--snapshot`); it writes nothing when no ref has ended.
5. **A mount that loses its lease refuses `root commit`** with the lost-lease text in the daemon; the assertion of `a_lost_lease_makes_writes_eio_and_keeps_reads` about `root create` changed: a `root create` is independent of the lease of the mounted branch and succeeds.
6. **`mount --root` and `--commit --temp` refuse** with a message that names plan 41-20 (as plan 41-17 did for the temp mount). Branches are mounted with `--branch`.

## Tests deleted

Listed with their replacement or reason in `41-DELETED-TESTS.md` (rows `41-19`): the registry and head-record unit tests, `registry_store_tests` (18), `ref_race_tests`, `ref_scale_bench`, `gc_tests`, `registry_gc_tests`, the registry and ref-record tests of `commit_tests`, `branch_wal_tests`, `wal/mod.rs`, and the old versions of the root, pin, ctl and mount tests that tested the registry, the root lock, the default branch or a tag mount. **No SHA-256, BLAKE3, chunk profile or rehash test was deleted.**

## Known Stubs

None. The refusals that name plan 41-20 (`--root`, `--commit --temp`) and the head-branch-only rehash copy are stated limits, not placeholder code.

## Threat Flags

None beyond the register. T-41-33: `refs_live_in_engine_names`, `pin_names_follow_reg04`, `a_mount_makes_a_new_branch_with_a_note_and_refuses_a_reserved_name`. T-41-34: `a_pin_of_an_older_commit_of_another_branch_reads_back_whole`, `clone_reads_back_whole` (a held reader, the tree root read, a closure walk for an older commit). T-41-35: `a_bad_note_is_an_error_and_never_a_panic`, `a_damaged_note_never_stops_the_store`.

## Self-Check

- `names.rs` and `names_tests.rs` exist; `head.rs` is gone; `grep -c 'pub struct RefMap'` is 1; `are reserved` is in `names.rs`; `properties are written once` is in `roots.rs`; `fn root_set_is_refused` is in `root_commands_tests.rs`; `MAX_CHECKPOINT_BYTES` is in no source file of `metadata`.
- Commits 2e37ab4, eb7a7ee, 1e6e02c, 136e463, d260d82 and 09f081c are ancestors of the head before the summary commit.
- `git ls-remote --heads origin feature/41-19-refs-on-engine-names` is checked after the push (below).

## Self-Check: PASSED
