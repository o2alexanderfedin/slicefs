---
phase: 41-mount-slicefs-on-the-new-store
plan: 34
subsystem: slicefs-cli, metadata
tags: [rehash, refs, engine-names, INT-01, INT-05, part-2-of-3]
requires: [41-19, 41-33]
provides:
  - "metadata::names: RefMap::copier, RefCopy::{copy, close}, Copied {Made, Same, Differs}"
  - "slicefs-cli: content::copy_ref_map; rehash makes every kept ref (branch, tag, pin) of SRC in DST under its engine name and note, before sys/rehash-done"
  - "rehash_tests ported (42 tests, all green)"
affects: [41-20]
key-files:
  modified:
    - crates/metadata/src/names.rs
    - crates/metadata/tests/names_tests.rs
    - crates/slicefs-cli/src/content.rs
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
status: complete
actuals:
  tokens: 20114   # chars/4 over git diff 2044bc1..c4b35d8 (80,457 chars), docs and tests included
  tasks: 2
  commits: 4   # measured: git rev-list --count 2044bc1..c4b35d8 (the feature, test, first summary and fix commits); this summary update follows
plan_head_before: 2044bc1f7ba2235e54f4ad537b3d5bbbe3a26b75
plan_head_after: c4b35d8d6b204d89ddf14a1a951cc4eeac37351a
---

# Phase 41 Plan 34: Rehash copies refs as engine names (part 2 of 3)

`slicefs rehash` copies every branch, tag and pin of SRC to DST as an engine name with the same name and the same note (so the same ref ID, kind, expiry, parent ref and free properties), each on the copied commit. A temporary branch (`tmp/`) is not copied. `sys/rehash-done` is made after the last ref. Branch `feature/41-19-refs-on-engine-names`, worktree `/Users/alexanderfedin/projects/slicefs-41-19`. **No PR is opened here;** plan 41-20 opens the one PR.

## What was built

1. **`RefMap::copier(holder)`** (`names.rs`). A held reader of the last commit of the branch `holder` in DST. `RefCopy::copy(src_info, new_commit)` makes the ref under `src_info.engine_name` with the note of `src_info` as it is, from that reader: a branch by `Writer::open_branch_from` (one swap, the first commit is made with the name), a tag or a pin by `publish_from`. The new ref takes the packs of the holder, so no object is written. A name that is there gives `Copied::Same` (same commit and same note) or `Copied::Differs`, and nothing is changed. `adopt` now takes the note bytes (the clone, pin and tag paths encode `Props` first); no behaviour change there.
2. **`content::copy_ref_map(dst)`**. A `RefMap` over a copy that is not done (header check `check_copy_target`, so the not-done refusal does not stop it).
3. **`rehash`.** After the switch (the commit of the host branch, whose engine commit holds every copied object), a new step makes the other refs from the commit map of the run (old commit to new commit). New `Step::Refs`; new hidden hooks `stop_after_refs` and `on_step`. The host branch is made by the switch, with the note of the old branch, as before. The module doc, and the stale registry wording in the comments, are rewritten. `metadata::rehash` had no `remap_targets` left (41-19 removed it).
4. **Memory.** The listing of the refs that a run keeps drops the pack list of each engine commit (`list_kept`): a pack list grows with the store, and the run holds every ref for its whole time. The peak of `RefMap::list` itself (before the drop) is unchanged and is a 41-19 property; a streaming listing is not made here.

## How the copy stays correct when a ref changes in SRC during a copy

41-19 removed the store lock from ref commands, so a ref can be made, moved or deleted in SRC while a copy runs (SRC is locked only against writers of the mount lock). The plan lists the refs once, so the copy is a snapshot of the refs at the start; that is correct for those refs. Each commit is read by key with no hold per ref, and it stays readable because `slicefs gc` takes the exclusive store lock (`gc.rs`: `lock_offline`) and so cannot run while rehash holds the shared lock. **Dependency for 41-21:** when the collector runs beside a reader, rehash must take a hold per ref (or one hold of the listing), or it can lose a commit of a ref that was deleted during the copy. To not miss a change silently, the refs are listed again before the done tag and compared by engine name, commit and note (`changed_refs`). A difference (a new ref, a ref that moved, a ref that is gone) stops the run with `the refs of SRC changed while the copy ran (names)... not done... remove it and run the command again`. DST has no done tag and is refused at open. Test: `a_ref_made_in_the_source_during_the_copy_is_refused` (a hook makes a branch in SRC at `Step::Refs`; the same command again takes it). This is the cost of one more listing. The other direction is covered too: a ref that an unfinished copy made, and that is deleted in SRC before the rerun, would stay in DST, so the ref step refuses a kept ref of DST that SRC does not have (`a_ref_deleted_in_the_source_after_a_stop_is_refused_by_the_rerun`; it costs one more listing, of DST). Only removing DST helps after a moved or deleted ref; a rerun finishes after an added ref. A ref that changes after this check and before the done tag is a window of a few milliseconds that this plan does not close; the copy is then a snapshot of the refs a moment before.

## Decisions

- **Refs are made from the host's commit, not from a new writer per ref.** The plan says "a writer of the new branch commits the copied commit". The engine already has `open_branch_from` (the way `clone` works): the new branch takes the packs of a held commit and a given root. This needs no second pass over the data and no new engine code. The first commit of a copied branch is the copied commit with the old note; its writer is closed at once.
- **Damaged refs are copied as they are.** A ref whose note does not read is listed as `damaged`; its note is copied raw and the copy lists it as damaged too. (Its commit must still read: `rehash refused` otherwise.)
- **A name that differs is an error that names it** (`rehash refused: the branch feature is in DST with another commit or other properties...`), with the advice to remove DST. It is not `run again`: a rerun would meet the same name.
- **No `main`.** The plan text says "DST has `main`"; there is no default branch, and the host branch is made by the switch, which a rerun writes again. The conflict test uses a non-host branch (`feature`).

## Tests

| Run (code at the head of the last code commit, see the frontmatter) | Result |
|---|---|
| `cargo test -p slicefs-cli --test rehash_tests --test hash_change_tests` (the verify command of Task 2) | rehash_tests 43 passed (the 38 of the file ported, and 5 new; `a_copy_keeps_every_ref_as_an_engine_name ... ok`, `a_crash_in_the_ref_step_is_finished_by_a_rerun ... ok`), hash_change_tests 5 passed |
| `cargo test -p slicefs-cli --lib rehash` | 9 passed |
| `hash_change_tests` 5, `chunk_profile_tests` 10, `root_commands_tests` 20, `pin_expiry_tests` 14, `metadata names_tests` 8 | all pass |
| clippy `-D warnings -D clippy::allow_attributes_without_reason`: metadata (all targets), slicefs-cli (lib, bins, examples, `rehash_tests`, `hash_change_tests`) | clean |

New tests: `a_copy_keeps_every_ref_as_an_engine_name` (host branch, `feature`, `side` with a free property, tag `v1`, a pin of an older commit with an end time; a `tmp/` branch is not copied; each ref reads the same files **through its own engine commit**; scrub clean), `a_crash_in_the_ref_step_is_finished_by_a_rerun` (stops after 2 refs; refused at open; the rerun finishes; a third run is "done already"), `a_name_with_another_commit_is_an_error`, `a_ref_made_in_the_source_during_the_copy_is_refused`, `a_ref_deleted_in_the_source_after_a_stop_is_refused_by_the_rerun`, and `a_copier_makes_a_ref_once_and_reports_a_name_that_differs` (`names_tests`). The crash and chain tests run `Step::Refs` too (`ALL_STEPS`), and the chain test now checks every ref through its own engine commit after the rerun from each step (so the refs of a rerun that stopped before the switch take the packs that they need).

Still red on the shared branch (41-20): `mount_roots_tests` and `temp_branch_tests` do not compile; `lease_tests::a_tag_mount_keeps_its_lease` fails; `cargo test -p slicefs-cli` as a whole does not build until 41-20. Docker, `run.sh all`, the coverage gate and the 8-writer RSS test were not run (41-20 runs the gates).

## Deviations from Plan

1. **[Rule 3] Hidden hook `on_step` and a post-copy listing added** (not in the plan): needed to detect and test a ref change in SRC during the copy, which 41-19 left to this plan.
2. **[Rule 3] `RefMap::copier` and `copy_ref_map` added in `names.rs` and `content.rs`**: the plan names `create_branch`, `tag` and `pin`, but those make new props (a new ID, a new time); a copy must keep the note, so a copy path that takes the note as it is was needed.
3. **Two renamed tests** (listed in `41-DELETED-TESTS.md`, rows `41-34`): `rehash_refuses_a_ref_whose_commit_is_missing` (a ghost ref cannot be made; the test uses a damaged commit) and `root_list_shows_the_new_parent_of_a_clone_in_the_copy` (the parent is a ref ID now). **No SHA-256, BLAKE3, chunk profile or rehash test was deleted.**
4. **TDD order and the tracer gate.** Task 2 is `tdd="true"`, but the code commit (`519c33b`) came before the tests (`9d4325e`), and `rehash_tests` does not build at `519c33b` (it was red before this plan). The tracer gate of Task 1 was met by the combined run of both commits, not by a run between them. The state is the same at the end.
5. **STATE.md, ROADMAP.md and REQUIREMENTS.md were not updated**, by the order of the caller (plan 41-20 closes the triple).
6. **The 41-34 plan file lists `crates/slicefs-cli/tests/hash_change_tests.rs`**: it needed no change (it passes).

## Deferred

- The peak memory of `RefMap::list` (every ref with its pack list, until `list_kept` drops them) at very many refs. A streaming listing would fix it; it belongs to 41-27 or a later plan.
- A ref change in SRC in the window between the second listing and the done tag.
- `docs/user` text for rehash does not describe refs (it did not before).

## Known Stubs

None.

## Threat Flags

None beyond the register. T-41-60: `a_name_with_another_commit_is_an_error` (a name with another commit stops the run, no done tag), `a_crash_in_the_ref_step_is_finished_by_a_rerun` (`sys/rehash-done` is last; DST is refused at open until then).

## Self-Check

- `grep -c 'sys/rehash-done' crates/slicefs-cli/src/rehash.rs` is 3; `grep -c remap_targets crates/metadata/src/rehash/mod.rs` is 0.
- Commits 519c33b, 9d4325e and c4b35d8 are ancestors of the head; the branch is pushed (`git ls-remote --heads origin feature/41-19-refs-on-engine-names` prints one line).

## Self-Check: PASSED
