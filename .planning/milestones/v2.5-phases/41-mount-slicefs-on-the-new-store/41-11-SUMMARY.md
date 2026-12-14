---
phase: 41-mount-slicefs-on-the-new-store
plan: 11
subsystem: storage-engine
tags: [fork, adopt, lease, collector]
requires: ["41-08"]
provides:
  - "Writer::open_branch_from: a branch whose first head is a commit of another writer"
  - "Writer::publish_from: a create-once tag that names a commit of another writer"
affects: [41-19, 41-20]
tech-stack:
  added: []
  patterns: ["a held Reader is the proof that the packs of a commit stay"]
key-files:
  created:
    - crates/storage-engine/tests/fork.rs
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/reader.rs
    - docs/design/storage-many-writers.md
decisions:
  - "open_branch_from has its own create-only path: a name that has any record (also a free branch or a tombstone) gives NameTaken; it never takes over a branch"
  - "publish and publish_from share the pending step (settle) and the lease steps (make_tag); publish_from skips prepare and the generation cut, because it covers nothing that this writer put"
  - "the take argument of open_branch_from is not used (a new name has no lease); it stays for the signature that plans 41-19 and 41-20 call"
  - "collect.rs is not changed: the gap below is reported, not fixed"
metrics:
  completed: 2026-12-04
  tasks: 3
status: complete
plan_head_before: d37bb8a812e3687148234e20d680d104a6e1ccad
plan_head_after: ef917dee4a5f79273f06f6f6cb6660cd7d589050
actuals:
  tokens: 30000
  tasks: 3
  commits: 3
---

# Phase 41 Plan 11: Fork and adopt Summary

The engine can start a branch at a commit of another writer (`open_branch_from`) and name such a commit with a tag (`publish_from`). Both copy `packs` from a `Reader` that has a live hold, so a fresh reader of the new ref reads every object, also after the source branch is deleted and the collector has run.

## What was built

- **Task 1 (tracer), 715a980.** `Reader::holds` (a hold exists and its lease is alive; false with no hold, unlike `hold_alive`) and `Reader::has` (the id is in the index of the commit). `Writer::open_branch_from(store, name, from, root, kind, note, before, take)` checks both, then makes the branch with its first head (new mark, number 1, `packs = from.commit().packs`) and its lease in one swap with expected value `None`. `open_branch_with` and the fork now share `open_marked` (the marker lease, the clean-up on error, the writer set-up). Test `a_branch_forked_from_another_writers_commit_reads_back_whole`.
- **Task 2, b28bced.** `Writer::publish_from(tag, from, root, kind, note)`. The old `publish` is split into `settle` (finish an earlier tag with an unknown result) and `make_tag` (Committing in the lease, `create_tag`, `end_tag`); both calls use them. Tests: adopt reads back whole; no live hold gives `BadInput` for both; a root that is in no pack gives `Missing(root)` for both; a fork onto an existing branch gives `NameTaken` and the branch is as it was; a second adopt gives `NameTaken`.
- **Task 3, ef917de.** Test `collect_keeps_a_fork_and_an_adopted_tag_after_the_source_is_deleted`: the source packs hold 30 dead objects, so the collector copies and deletes them (`Collected.packs > 0` is asserted); the fork and the tag read back whole through the records of moved packs. Test `a_collect_between_hold_and_fork_keeps_the_packs`: two actors on the simulated store; the collector stalls before the swap that dooms the packs; the other actor holds the commit, deletes the source branch, renews until the stall, forks, closes. The doc has `Fork:` under "Branches", `Adopt:` under "Tags", and attack row B17.

## Deviations from Plan

None in scope. Two notes:

- `rustfmt` is not installed for the pinned 1.100.0 toolchain; the changed files were formatted with the 1.100.1 `rustfmt` binary (no other file changed).
- `open_branch_from` has 8 arguments (the plan fixes the signature), so it carries `#[allow(clippy::too_many_arguments, reason = ...)]`.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: collector-window | crates/storage-engine/src/writer.rs | A fork or an adopt makes a new name from a held commit. The collector keeps the packs if one of these holds: the commit was a root at its step 4 read; the hold is seen in either lease read of step 8; the new name exists when step 8 lists the names. One gap is left. It needs all of these in one round: the source commit is newer than the step 4 read; the source is deleted before step 8 lists the names; the hold is made after the first lease read of step 8; the new name is made after the list passed its key; the reader is closed before the second lease read of step 8. Then the packs can be doomed. The guarantee holds while the reader keeps its hold (the caller closes the reader after the call). Not fixed here: `collect.rs` is outside this plan, and a refusal while source packs are condemned would make clone and pin fail in each grace time. This is an owner decision. |

Mitigations of the plan: T-41-17 by `a_fork_or_adopt_needs_a_live_hold`, `a_root_outside_the_source_packs_is_missing`, `a_collect_between_hold_and_fork_keeps_the_packs`; T-41-18 by `a_fork_onto_an_existing_name_is_name_taken`, `an_adopted_tag_is_create_once`.

## Known Stubs

None.

## Verification

- `cargo +1.100.0 test -p storage-engine`: all test binaries pass; `fork` runs 8 tests.
- clippy with `-D warnings -D clippy::allow_attributes_without_reason`: clean. `scripts/fault-ledger.sh`: `LEDGER ok rows=22 kept=20 retired=2 pending=20`. `scripts/storage-s3/check-daemon.sh`: `DAEMON ok`.
- Coverage (Docker, own target volume): see the PR body for the `COVERAGE` lines.
