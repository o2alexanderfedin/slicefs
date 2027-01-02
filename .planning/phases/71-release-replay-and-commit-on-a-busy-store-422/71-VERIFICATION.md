---
phase: 71-release-replay-and-commit-on-a-busy-store-422
verified: 2026-12-29T16:32:19Z
status: gaps_found
score: 6/7 roadmap success criteria verified (SC3 partial); plan must-haves: 1 FAILED (M31 tally), 1 UNCERTAIN (71-12 start-level exit 75)
covered_files:
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-01-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-01-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-03-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-03-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-04-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-04-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-05-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-05-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-06-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-06-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-07-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-08-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-08-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-09-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-09-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-SUMMARY.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-PLAN.md
  - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-SUMMARY.md
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/lib.rs
  - crates/chunk-store/tests/upload_slots.rs
  - crates/metadata/src/busy_map_tests.rs
  - crates/metadata/src/closure.rs
  - crates/metadata/src/lib.rs
  - crates/metadata/src/pmap.rs
  - crates/metadata/src/rehash/mod.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/store_io.rs
  - crates/metadata/src/xattr.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mod.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/src/cmd/refs.rs
  - crates/slicefs-cli/src/cmd/store.rs
  - crates/slicefs-cli/tests/busy_exit_codes.rs
  - crates/slicefs-cli/tests/collector_wiring_tests.rs
  - crates/slicefs-cli/tests/coverage_boost_tests.rs
  - crates/slicefs-cli/tests/crash_inproc/commit_retry.rs
  - crates/slicefs-cli/tests/crash_inproc/fault.rs
  - crates/slicefs-cli/tests/crash_inproc/hosts.rs
  - crates/slicefs-cli/tests/crash_inproc/main.rs
  - crates/slicefs-cli/tests/follow_tests.rs
  - crates/slicefs-cli/tests/reply_after_locks.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs-traits/src/metadata.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/open.rs
  - crates/slicefs/src/oplog.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/rehash.rs
  - crates/slicefs/src/request.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/roots.rs
  - crates/slicefs/src/store_host.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/tests/collect_index.rs
  - crates/storage-engine/tests/upload_slots.rs
  - docs/design/request-handling.md
  - docs/design/write-log.md
  - docs/releases/whats-new.md
  - docs/user/commands.md
  - docs/user/limits.md
covered_digest: "v4:sha256:e1d53c3286ac352cc414a0c937cbfdc7035f44a189f87aa5f498f551c4b93913"
behavior_unverified: 0
overrides_applied: 2
overrides:
  - must_have: "the 47 mutations M1-M47 each have a RESULT M<n>: red record"
    reason: "M31 is an equivalent mutant: gc::IndexStepFailed has no source, so no error is both index-step and busy. Killing forms M31k1 and M31k2 are red."
    accepted_by: "orchestrator (reversible test-record choice)"
    accepted_at: "2027-01-01T00:00:00Z"
  - must_have: "SC3: with no progress the caller of the final commit at unmount gets the typed busy error and not Corrupted"
    reason: "In no-wal mode a new try cannot give the lost changes back, so the give-up is exit 1 with a busy text, not exit 75; every other mode gives the typed busy result."
    accepted_by: "owner"
    accepted_at: "2027-01-01T00:00:00Z"
gaps:
  - truth: "71-14 must-have: the 47 mutations M1-M47 each have a RESULT M<n>: red record"
    status: failed
    reason: "Equivalent mutant. 46 of 47 are red. M31 (gc_exit_code asks exit_code before the index-step check) cannot be killed: gc::IndexStepFailed has no source (crates/slicefs/src/gc.rs:171), so no error is both index-step and busy (crates/slicefs-cli/src/cmd/offline.rs:84). Killing forms M31k1 and M31k2 are red (71-12-mutations.log:38,49)."
    artifacts:
      - path: ".planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-gates.log"
        issue: "RESULT M<n>: red distinct=46; M31 equivalent"
    missing:
      - "An owner override (snippet in the report) or a change of the 71-14 check. No code change."
  - truth: "SC3: with no progress the caller of the final commit at unmount gets the typed busy error and not Corrupted"
    status: partial
    reason: "Intentional narrowing in no-wal mode (not the default; parse_wal_config defaults to per-op, mount.rs:694). A no-wal final commit that gives up on a busy store is reported as not busy (exit 1). Its text says the store is busy and does not say Corrupted. Asserted by rel03_with_no_write_log_a_final_commit_that_gives_up_is_not_busy (patient_wait_tests.rs:5900): a new try cannot give the lost changes back. Every other mode, root commit and the commit after replay give the typed busy result."
    artifacts:
      - path: "crates/slicefs/src/filesystem.rs"
        issue: "final_gave_up sets the busy kind only for FinalEnd::LogKept"
    missing:
      - "An owner override that accepts the no-wal rule (snippet in the report), or a typed busy result for a no-wal give-up"
---

# Phase 71: Release, replay and commit on a busy store (#422) Verification Report

**Phase Goal:** A release, the write-log replay at mount and each commit (`root commit`, the commit after replay, the final commit at unmount) wait on a busy store and try again, as write, flush and fsync do, and no data is lost on the way.
**Verified:** 2026-12-29T16:32:19Z
**Status:** gaps_found
**Re-verification:** No. This is the first verification.
**Worktree / head:** `<repo>` (the phase worktree), branch `gsd/phase-71-busy-store`, HEAD `00f9fb5d`. `593aacc9` (develop) and `28afd524` (the D-28 merge) are ancestors. `crates/` has no change after the gated head `e9bb365a` (`git diff --stat e9bb365a HEAD -- crates scripts docs Cargo.*` is empty).

## Goal Achievement

All seven roadmap success criteria are in the code and have tests. Each test has a red record before its change or a mutation that turns it red. The verifier ran the key tests again on HEAD:

- `cargo test -p slicefs --lib -- rel01_ sc5_ rel03_ rel02_`: 40 passed, 0 failed.
- `cargo test -p slicefs-cli --test crash_inproc -- commit_retry`: 2 passed.
- `cargo test -p slicefs-cli --test stress_harness -- sc6_`: 3 passed.

The status is `gaps_found` by rule: one plan must-have (the 47-mutation tally) is FAILED as written, and SC3 is partial for the no-wal final commit. Both are intentional and need an owner override, not a code change. Three design choices are still owner questions (see Human Verification). No code gap blocks the goal.

### Observable Truths (roadmap success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| SC1 | A `release` on a busy store frees its handle once, keeps its dirty data, returns with no request deadline and finishes later through the retry queue. A store that is busy for several tries and then free gives the full file content. Releases of one inode finish in order. The test fails before the change (REL-01). | VERIFIED | Code: `release_detach` and `finalize_released` (filesystem.rs:4758, 4783); `release_request_parked`, `release_attempt` with `without_deadline` and `ReleaseItem` (weight 0, endless) (fuse_callbacks.rs:175-300). The FUSE `release` uses it (fuse_callbacks.rs:769). Tests: `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later` (patient_wait_tests.rs:4266: five progress rounds, the reply is `Ok` at the hand-back, the handle is gone, one `Release` record, read back after a new mount), `rel01_two_releases_of_one_inode_finish_in_order` (:4356), `rel01_a_release_then_a_new_open_and_write_of_the_same_file` (:4409), `rel01_a_second_detach_is_a_no_op` (:3592). Red: `71-06-red-park.log`, `71-05-red-release.log`. Mutations M1, M2, M3, M4, M5, M29, M33, M34 red. |
| SC2 | Replay at mount waits on a busy store and does not stop. A record whose inode could not be finished is not marked as replayed. After the store is free, or after a crash and a new mount, the content is complete. The EVID-03 test passes (REL-02). | VERIFIED | Code: replay arms on `retry_busy` (oplog.rs: Write open and `write_retried`, Flush, Symlink, Setattr, Setxattr and Removexattr through `change`, Truncate `O_TRUNC` open, `release()` = detach once + `retry_busy(finalize_released)`); `note_replayed` only after `finish` is `Ok` (oplog.rs:~297). `recover_pending` (mount.rs:315) is what `start` calls (mount.rs:1423), with `stall_limit` from `RecoverOpts::of_app` (mount_target.rs:82). Tests: `rel02_a_replay_waits_on_a_busy_store_through_five_rounds` (mount.rs:5989), `rel02_a_replay_with_no_progress_fails_at_the_stall_and_keeps_the_log` (:6067), `rel02_a_stop_ends_the_replay_at_once_and_keeps_the_log` (:6258), `rel02_recover_pending_waits_with_the_configured_stall_limit` (:6325), `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits`, `a_busy_setattr_size_in_a_replay_waits`, `a_busy_write_in_a_replay_is_tried_again`, EVID-03 `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (rewritten, passes; `71-14-suites.log`). Each test reads back after a new start. Red: `71-01-red-replay.log`, `71-01-red-truncate.log`, `71-07-red-replay.log`. Mutations M8, M9, M10, M11, M35, M40 red. Limit: the start-level link to exit 75 is not run end to end (see Human Verification item 1). |
| SC3 | `root commit`, the commit after replay and the final commit at unmount try again on a busy store, outside the exclusive gate. Readers and writers are not blocked while the retry waits. Busy for several stall-limit periods with progress gives success. With no progress the caller gets the typed busy error and not `Corrupted` (REL-03). | PARTIAL (no-wal final commit; intentional; see gap 2) | Code: `commit_retrying` and `retried_unit` (commit_timer.rs:107-160; each try is a whole commit; the pre-gate sync returns `MetaError::Busy` before the gate). `ctl` root commit uses it with `allow_ranks: [Rank::Head]` and a hand-back of zero (ctl.rs:672-684). `recover_pending` runs its commit on `retried_unit` (mount.rs:~350). `shutdown` runs `final_unit` on `retry_busy_with` (`heed_stop: false`, `heed_shutdown: false`) (filesystem.rs:4559-4600). `MetaError::Busy` and `#[non_exhaustive]` are in slicefs-traits/src/metadata.rs. Tests: `rel03_root_commit_waits_outside_the_gate_while_the_store_makes_progress_and_succeeds` (patient_wait_tests.rs:5211: five 55 s rounds against a 60 s limit, a read and a write in each pause), `rel03_a_reader_and_a_writer_are_not_blocked_while_a_root_commit_retry_waits` (:5164), `rel03_root_commit_with_no_progress_gives_meta_error_busy_at_the_stall_limit` (:5063), `rel03_the_commit_after_replay_waits_on_a_busy_store_and_succeeds` (mount.rs:6561), `rel03_the_commit_after_replay_with_no_progress_fails_the_start_with_meta_error_busy_and_keeps_the_log` (:6619), `rel03_the_final_commit_retries_after_the_stop_flag_while_the_store_makes_progress` (:5502), `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log` (:5588), `a_commit_whose_store_sync_meets_a_stalled_store_gives_meta_error_busy` (M12). Red: `71-08-red-commit.log`, `71-09-red-final.log`, `71-04-red-busy.log`. Mutations M12-M16, M28, M30, M32, M36-M38, M46, M47 red. In no-wal mode the final commit give-up is reported as not busy (exit 1). The text says the store is busy and does not say `Corrupted`. This choice is deliberate and tested. no-wal is not the default mode (`parse_wal_config` defaults to `per-op`, mount.rs:694). |
| SC4 | A test in the in-process crash suite (`crash_inproc/fault.rs`) shows that a whole-commit retry after a made cut loses no acknowledged data and leaves no damaged commit (REL-03). | VERIFIED | `crates/slicefs-cli/tests/crash_inproc/commit_retry.rs` (new, 807 lines). It uses the `fault.rs` hooks (`HostFault`, `StopAt`, `Class::PackWrite` and `Class::CommitSwap`, +153 lines in fault.rs). The busy is a real engine stall: held pack writes and a slot wait at `STALL`. `assert_sc4` (:507) requires at least 2 cuts, at least 1 busy try and a first try that ended in an engine slot wait. Host B and a third mount must pass the journal oracle with every op acknowledged. `commit_retry_seeds_stop_at_each_visit_of_the_second_try` (:782) stops at each visit (or a seeded sample) of the second try's finish. Red: `71-10-red-sc4.log` (the one-try path makes one cut). M25 red. Ran on HEAD: 2 passed. The test is in a sibling module of the crash suite and not in `fault.rs`, which is acceptable for the SC. |
| SC5 | The gate wait of `release` and `releasedir` has the stall limit and ends at the stop flag. | VERIFIED | `gate_shared_bounded` (filesystem.rs:2539) no longer does a plain hold with no deadline. `serve` and `releasedir_request` free the handle with no gate after the wait ends (fuse_callbacks.rs:327). Tests: `sc5_a_release_gate_wait_ends_at_the_stall_limit_with_no_progress` (:3798), `sc5_a_release_gate_wait_ends_at_a_stop_with_no_clock_move` (:3821), `sc5_a_release_gate_wait_goes_on_while_the_store_makes_progress` (:3944), `sc5_releasedir_frees_its_handle_when_the_gate_wait_ends_at_the_stall` (:4055), `sc5_releasedir_ends_at_a_stop_with_no_clock_move_and_frees_its_handle` (:4083), `sc5_a_release_whose_gate_wait_gave_up_keeps_its_handle_and_loses_no_byte` (:3980). Red: `71-05-red-release.log` (both stop arms). M6, M7, M44 red. |
| SC6 | A busy-retry pause on the manual clock cannot wait for a clock that nobody moves. The final commit of the stress harness on a busy store ends or moves the clock, and a test shows it. | VERIFIED | stress_harness.rs: the clock driver of the final stage stops at a `loop_done` flag that the commit loop sets under its track (71-09 deviation 10, fix `349c534c`). `commit_retry` busy by type. Tests: `sc6_a_busy_final_commit_of_the_harness_ends_when_the_store_is_free` (:3110), `sc6_a_final_commit_with_no_progress_ends_with_the_busy_error_at_the_stall` (:3125), `sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark` (:3148). Red: `71-09-red-final.log`. M21, M39 red. Ran on HEAD: 3 passed. `ManualClock` did not change. |
| SC7 | The `g839` gate-wait test does not fail under load. The cause is found and fixed, and a loop of at least 120 module runs at 6 in parallel is green (#842). | VERIFIED | Cause and fix: PR #860 (`b6539476` is an ancestor of HEAD). The rigs kept their store on the real disk, and a pack write took longer than `rt::EVENT` under load. The rigs now use `MemShared`. Guard test: `rig_a_commit_writes_its_packs_to_ram_not_to_the_disk` (patient_wait_tests.rs:1101). M22 (disk store back) gave 12 of 30 failed runs, all `g839` (`71-02-mutations.log`). Proof on the final crates tree: `71-14-sc7-final.log`, `SC7 runs=120 failed_runs=0 g839_failures=0 other_failures=0 load=51.17/76.13`, head `c52558d4`, which has the same `crates/` as HEAD. The loop runner counts a run as ok only for exit 0 with no `FAILED` line (71-sc7-loop.sh:101-107). |

**Score:** 6/7 roadmap success criteria verified (SC3 partial), 0 present-but-behavior-unverified. REL-01, REL-02, REL-03 satisfied (REL-03 with the SC3 no-wal note). Plan must-haves: 1 FAILED (M31 tally), 1 UNCERTAIN (71-12 start-level exit 75); both are owner decisions, not code gaps.

### Plan must-haves (14 plans, about 105 truths)

These truths are proven by the logs of each plan (red logs, mutation logs, suites) and by the final gate (`71-14-gates.log`). The verifier checked the items below one by one:

| Item | Status | Evidence |
|------|--------|----------|
| 71-14: holds origin/develop and the D-28 merge; the 39 D-28 tests pass | VERIFIED | `71-14-gates.log` step 0 and 0b (`D28 tests=39 failed=0`). The verifier checked the ancestry on HEAD again. |
| 71-14: final gate (suites, check, clippy, loom, inventories, docs, Linux) | VERIFIED | `SUITES runs=214 failed=0`. The verifier summed `71-14-suites.log`: passed=3644 failed=0 ignored=33. Linux `run.sh all` sum: passed=3838 failed=0, `exit=0` (a superset of `run.sh test`). clippy `result=ok`, `MODEL ok`, time and storage inventories `unclassified=0`, `LEDGER ok rows=22`, docs checks ok. |
| 71-14: no `red until 71-`, no raised limit, no dependency change, format 11 | VERIFIED | `lines=0`. Limits are the same. `FORMAT_NUMBER` and `FORMAT` are 11. No new `#[ignore]` and no TBD, FIXME or XXX in added lines (verifier grep of `git diff fe9f9a66 HEAD -- crates docs scripts`). |
| 71-14: each of M1-M47 has `RESULT M<n>: red` | FAILED as written (46 of 47); equivalence confirmed | M31 is an equivalent mutant (gap 1). Its killing forms M31k1 and M31k2 are red (`71-12-mutations.log:38,49`). Override suggested below. |
| 71-14: coverage on the final head | VERIFIED | `71-14-coverage.log`, head `348e7ac0` (same crates): `COVERAGE tests workspace=95.59`, `floor=95.00 result=ok`, `exit=0`. |
| 71-12: a mount start whose replay gives up busy exits 75 | UNCERTAIN (WARNING) | The named start-level test is replaced by a guard (deviation 4). See Human Verification item 1. |
| Artifact check: 71-01 `mount.rs` contains "red until 71-07" | Superseded (INFO) | The marker was meant to go away when 71-07 enabled the tests. 71-14 requires 0 such lines. |
| Artifact check: 71-02 `.planning/debug/resolved/842-g839-under-load.md` | Superseded (INFO) | The scope was cut because #860 found the cause. Its session is `.planning/debug/842-rig-disk-io.md`, which exists. |
| Artifact check: 71-09 `stress_harness.rs` contains `advance_until` | Superseded (INFO) | The plan form raced (71-09 deviation 10). It was replaced by the `loop_done` flag driver. M21 (no driver) is red. |
| Key links (all 14 plans) | WIRED | `verify.key-links`: every plan exits 0 with all links verified. |

**Override suggestions.** Both gaps look intentional. To accept them, add to the frontmatter:

```yaml
overrides:
  - must_have: "the 47 mutations M1-M47 each have a RESULT M<n>: red record"
    reason: "M31 is an equivalent mutant: gc::IndexStepFailed has no source, so no error is both index-step and busy. Killing forms M31k1 and M31k2 are red."
    accepted_by: "<owner>"
    accepted_at: "<ISO timestamp>"
  - must_have: "SC3: with no progress the caller of the final commit at unmount gets the typed busy error and not Corrupted"
    reason: "In no-wal mode a new try cannot give the lost changes back, so the give-up is exit 1 with a busy text, not exit 75; every other mode gives the typed busy result."
    accepted_by: "<owner>"
    accepted_at: "<ISO timestamp>"
```

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/filesystem.rs` | release split, final unit, gate wait | VERIFIED | `release_detach`, `finalize_released`, `final_unit`, `final_gave_up`, `gate_shared_bounded` are real code and are used |
| `crates/slicefs/src/fuse_callbacks.rs` | release park, releasedir | VERIFIED | used by the FUSE callbacks (:769, :794) and by the session loop (:1826) |
| `crates/slicefs/src/oplog.rs` | replay arms on the retry | VERIFIED | see SC2 |
| `crates/slicefs/src/commit_timer.rs` | `commit_retrying`, `retried_unit` | VERIFIED | called by ctl.rs:684, mount.rs (recover_pending) and crash_inproc |
| `crates/slicefs-traits/src/metadata.rs` | `MetaError::Busy`, `#[non_exhaustive]` | VERIFIED | M24 (errno arm) red |
| `crates/storage-engine/src/writer.rs` | upload waits bounded by `slot_stall` (Q3) | VERIFIED | M18, M19, M20, M43 red; `71-03-red-flush.log` |
| `crates/slicefs-cli/src/cmd/mod.rs` | exit 75 | VERIFIED | `exit_code` (:46); M17 red; `busy_exit_codes.rs::root_commit_on_a_busy_mount_exits_75` |
| `crates/slicefs-cli/tests/crash_inproc/commit_retry.rs` | SC4 | VERIFIED | see SC4 |
| docs (request-handling, write-log, whats-new, commands, limits) | D-25 | VERIFIED (presence) | the docs checks pass in `71-14-gates.log` step 3 |

`verify.artifacts`: 11 of 14 plans pass all artifacts. The 3 misses are the superseded patterns listed above.

### Key Link Verification

| From | To | Via | Status |
|------|----|-----|--------|
| FUSE `release` | `release_request_parked` -> park | fuse_callbacks.rs:769 | WIRED |
| `ctl` root commit | `commit_retrying` | ctl.rs:684, `allow_ranks: [Rank::Head]` | WIRED |
| `mount::start` | `recover_pending` -> `replay_log_typed` + `retried_unit` | mount.rs:1423, :338, :356 | WIRED |
| `shutdown` | `final_unit` -> `retry_busy_with(heed_stop: false)` | filesystem.rs:4563-4580 | WIRED |
| `retry_busy_with` / `Patience::check` | pool watchdog | `crate::pool::tick()` at each progress change (request.rs:329, 365) | WIRED |
| `slicefs mount` error | exit 75 | cmd/mount.rs:27 `exit_code` -> lib.rs:128 `is_busy_error` (walks the chain) | WIRED |

### Data-Flow Trace (Level 4)

Not applicable. The phase has no rendered dynamic data. It changes control paths, and the behavioral tests above trace those paths.

### Behavioral Spot-Checks (run by the verifier on HEAD 00f9fb5d)

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| SC1, SC2, SC3, SC5 tests | `cargo test -p slicefs --lib -- rel01_ sc5_ rel03_ rel02_` | 40 passed; 0 failed (8.17 s) | PASS |
| SC4 crash test | `cargo test -p slicefs-cli --test crash_inproc -- commit_retry` | 2 passed; 0 failed | PASS |
| SC6 harness | `cargo test -p slicefs-cli --test stress_harness -- sc6_` | 3 passed; 0 failed | PASS |

The long suites, the Linux run, the SC7 loop and coverage were not run again, as the task said. Their logs were read and cross-checked (sums of the `test result` lines match the stated counts).

### Probe Execution

Step 7c: SKIPPED. No `scripts/*/tests/probe-*.sh` is declared by the phase. The phase uses its own gate logs (`71-14-*.log`), which are read above.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| REL-01 | 71-05, 71-06, 71-13, 71-14 | A release on a busy store keeps its dirty data and finishes later through the retry queue; handle freed once; only finalize runs again, in order per inode, no request deadline | SATISFIED | SC1, SC5 |
| REL-02 | 71-01, 71-07, 71-11, 71-12, 71-13, 71-14 | Replay waits on a busy store and does not stop; an unfinished record is not marked replayed | SATISFIED | SC2 |
| REL-03 | 71-02..04, 71-08..14 | root commit, commit after replay, final commit retry outside the gate; crash test of a whole-commit retry | SATISFIED (REL-03 text names no typed error; the no-wal note is on SC3) | SC3, SC4 |
| WAIT-03 | none (ORPHANED in plan frontmatter; REQUIREMENTS.md maps it to "Phase 69, 71") | Replay, commit and harness use one blocking busy retry; the pool watchdog sees progress | SATISFIED for the Phase 71 part | The production commit (`retried_unit` / `retry_busy_with`) and the replay Write and Release (`write_retried`, `release()` on `retry_busy`) use the shared retry. `Patience` ticks the pool at each progress change (request.rs:329, 365; tests at patient_wait_tests.rs:1307, :609). No plan claims the ID. The orchestrator must mark it when it updates REQUIREMENTS.md. |

REQUIREMENTS.md and ROADMAP.md still show REL-01..03 as pending and the plans as unchecked. By design the executor does not update them (71-14 deviation 7). The orchestrator must do it.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (all added lines in crates, docs, scripts) | - | TBD / FIXME / XXX / `todo!` / `unimplemented!` / TODO / HACK / new `#[ignore]` | none found | - |
| `71-sc7-loop.sh` | 106 | A run counts as ok on exit 0 with no `FAILED` line; it does not check that more than 0 tests ran | Info | The filter `patient_wait_tests::` matches 50 tests, and the suites show them. This is a weak point of the runner, not a false result. |

### Notes (not blocking)

- **#864 (open).** `e2e_failed_log_a_busy_destroy_commits_what_is_stored_and_names_the_file` (PR #850, `patient_wait_tests`) failed once during this phase. That was 71-06 at `5a4c579e`, with load 110 to 390. It counted no slot wait, and the data was correct (`equal=true`). The issue was opened the same day (owner rule), and the cause is not known yet. The test is in the SC7 module. It did not fail in the 120-run SC7 loop, in the suites or on Linux, but those ran at a lower load (51 to 76).
- **#842 (open).** SC7 covers the `g839` rows (rows 2 and 3, explained by #860). Row 1 (`store_host` 30 s ctl limit) has no explanation. Use "Refs #842", not "Closes".
- **SC7 load.** The proof loop ran at load 51 to 76. #842 was seen at 130 to 600. SC7 says 6 in parallel, not a load, so this is a limit of the evidence and not a miss. M22 shows that the loop still sees the old failure at this load (12 of 30 runs).
- **Open owner questions from the executor:** a typed busy field in `StopReport` (not built); gc exit precedence 3 over 75 (kept, reversible); the M31 tally; a guard test for the start of the flush stall (71-14: it would pass today, so it can only be a guard).
- **71-02 scope cut.** The plan was reduced to the SC7 proof because PR #860 found and fixed the cause of #842. The debug session, base loop and falsification arms of the plan were not made here. The roadmap SC needs "the cause is found and fixed" and the loop. Both are true in HEAD.

### Human Verification Required

### 1. Start-level busy replay to exit 75

**Test:** Decide whether the guard `a_mount_start_keeps_the_typed_error_of_its_recovery` and the tested links are enough, or whether a production seam and an end-to-end test are needed.
**Expected:** A busy replay at `slicefs mount` exits 75 and keeps the log.
**Why human:** Each link is tested or read, but no test runs the whole chain.

### 2. Final commit busy type (StopReport, no-wal)

**Test:** Confirm the typed busy channel of the unmount (final-failure record, `MountEnd.busy`, exit 75) without a `StopReport` field, and confirm exit 1 for a no-wal give-up.
**Expected:** The owner accepts it, or asks for the field.
**Why human:** This is an open owner question. The no-wal part is gap 2.

### 3. gc exit precedence

**Test:** Confirm 3 over 75.
**Expected:** Keep (reversible).
**Why human:** This is an open owner question.

### Owner answers (2027-01-01)

- Exit 1 for a no-wal final commit that gives up: accepted by the owner (override 2).
- gc exit precedence 3 over 75: accepted by the owner (item 3 closed).
- M31: accepted as an equivalent mutant (override 1).
- No typed busy field in `StopReport`: kept as is. The unmount already has a typed busy channel (final-failure record, `MountEnd.busy`, exit 75). A field can be added later with no break.
- Item 1 (no end-to-end test of a busy replay at `slicefs mount` to exit 75): tracked as a follow-up issue, not a blocker. Each link is tested.

### Gaps Summary

No code gap blocks the phase goal. Release, replay and the three named commits wait on a busy store while it makes progress. At the stall limit they give the typed busy error (for the final commit: the busy record and exit 75), and they keep the write log when they give up. The tests read the data back after a new mount and after a crash.

The status is `gaps_found` because of two gaps. Both are intentional and need an owner decision, not a code change:

1. **Mutation tally 46 of 47.** M31 is an equivalent mutant. The verifier confirmed this from the code. Accept it with the override, or change the 71-14 check.
2. **SC3 partial for the no-wal final commit.** A give-up gives exit 1 with a busy text, not the typed busy result. This is deliberate, because no write log stays to try again. no-wal is not the default mode. Accept it with the override, or add a typed busy result for that mode.

If the owner accepts both overrides, a new verification run gives `human_needed` (the three owner questions above), or `passed` when those are answered too.

---

_Verified: 2026-12-29T16:32:19Z_
_Verifier: Claude (gsd-verifier)_
