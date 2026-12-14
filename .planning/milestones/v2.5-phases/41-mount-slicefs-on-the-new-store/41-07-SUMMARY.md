---
phase: 41-mount-slicefs-on-the-new-store
plan: 07
subsystem: slicefs-cli, metadata
tags: [gc-off, expiry, scrub, deletion]
requires:
  - phase: 41-05
    provides: one hash and one chunk profile, so the old mark had one form
  - phase: 41-03
    provides: the Wave 0 harness and the scripts that this plan edits
provides:
  - slicefs gc with the expiry pass only and the line that object collection is off
  - no online GC thread, no gc.* spool files, no root delete --gc
  - metadata::gc reduced to scrub_objects, ScrubFind, ScrubCounts, GcRoots and the closure check
affects: [41-13, 41-21, 41-22]
tech-stack:
  added: []
  patterns: ["a feature that has no engine yet is off and says so, not half on"]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/gc.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/content.rs
    - crates/metadata/src/gc/mod.rs
    - crates/metadata/src/store.rs
    - scripts/docker-linux-test/boost.sh
    - .planning/phases/41-mount-slicefs-on-the-new-store/41-DELETED-TESTS.md
  deleted:
    - crates/slicefs-cli/src/online_gc.rs
    - crates/slicefs-cli/src/gc_pacing.rs
    - crates/slicefs-cli/tests/gc_online_tests.rs
    - crates/slicefs-cli/tests/gc_sweep_tests.rs
    - crates/metadata/tests/gc_prolly_tests.rs
    - crates/metadata/tests/gc_prolly_memory_tests.rs
key-decisions:
  - "--gc-interval default is 0 (was 60), so a plain mount prints no note; a value other than 0 prints one."
  - "--full of slicefs gc stays accepted and has no effect, so scripts that pass it keep working."
  - "fs_space (statvfs) moves from gc_pacing.rs to content.rs: the sorters of scrub still need the free-space check."
  - "The chunk-store GC methods stay (plan 41-13 deletes the old store). Tests that only call gc_begin_full to test the put_ref GcRunning refusal stay too."
patterns-established: []
requirements-completed: [INT-02, INT-01]
duration: about 2 h
completed: 2026-12-04
status: complete
commits: 3
plan_head_before: c0ed25abc34e9f8734d300eea5223a68ba60a85a
plan_head_after: f7d20ba6da50de321c274b22a2a826ac4b51e394
actuals:
  tokens: 90000
  tasks: 3
  commits: 3
---

# Phase 41 Plan 07: Turn the old GC off on the SliceFS side Summary

`slicefs gc` now runs only the ref expiry pass and says that object collection is off; the online GC, its pacing, its spool and the metadata mark are deleted, and scrub and expiry still work.

## What was done

1. **Task 1 (tracer), commit b86e67c.** `gc.rs` keeps the store and header checks, the store lock and the expiry pass. It prints `expiry: ...`, then `gc: object collection is off until the store engine collector is on; no object was deleted`, then the disk usage line. The new test `gc_deletes_no_object_and_says_so` runs the binary on a store with a deleted 300 KiB file and checks exit 0, the line, and that every pack file has the same name and size afterwards (also with `--full`). `root delete --gc` and the `gc` field of its JSON are gone.
2. **Task 2, commit 848e45c.** Deleted `online_gc.rs` and `gc_pacing.rs`; removed the GC thread and its stop flag from the mount, the GC start/mark/sweep code and the GC roots counter from the file system, the write counter that paced the GC, and the `gc` argument of `decide_delete`. In `metadata::gc` the exact mark, the partitioned mark, `OnlineGc`, `is_storage_full` and the temp-space estimate are deleted. The visited-set walk in `metadata/src/store.rs` (`Seen`, `for_each_referenced_skipping`, `referenced_estimate`) was used only by the mark, so it is deleted too. 95 tests are listed in `41-DELETED-TESTS.md`. New tests: `a_mount_starts_no_gc_and_writes_no_gc_file` and `fs_space_reads_a_folder_and_not_a_missing_path`.
3. **Task 3.** `boost.sh` lost the steps `gc-mounted`, `gc-offline-check` and `gc-freed` (`grep -c gc-freed scripts/docker-linux-test/boost.sh` gives 0). `crash.sh` needed no edit: `slicefs gc` exits 0 and its `[slicefs-gc]` count is now 0, which the script only prints. `verify-phases.sh` needed no edit: the read-only refusal comes from the header check and still has the same text.

## Results

| Gate | Result |
|---|---|
| `cargo test --workspace --no-fail-fast` (macOS) | 2299 passed, 0 failed, 23 ignored |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`; `UNSAFE files=37 tokens=169 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok` |
| `run.sh all` (Docker) | exit 0 |
| `run.sh verify` (Docker) | exit 0, `RESULT verify-phases: PASS` |
| `scripts/safety/coverage.sh` | `COVERAGE floor=95.00 result=ok`, workspace 95.23 |

Coverage went from 95.41 (baseline) to 95.23. The floor holds with a 0.23 margin. Margin for the next plans is smaller than the baseline note predicted, because the chunk-store files `mark.rs` and `phv.rs` are still in the tree (plan 41-13 removes them) and about 100 tests that covered kept code were deleted with the GC tests.

## Deviations from Plan

**1. [Rule 3 - Blocking] Task 1 and Task 2 commits do not build one by one.** The commit of Task 1 (b86e67c) rewrites `gc.rs`, while `online_gc.rs` and `roots.rs` still call the removed functions until Task 2 (848e45c). The head of the branch builds and passes all gates.

**2. [Rule 2 - Missing] Extra deletions that the plan did not list.** `Seen`, `for_each_referenced_skipping` and `referenced_estimate` in `metadata/src/store.rs` (dead after the mark went); `write_activity`, `note_write` and three calls in `handlers.rs`; `gc_roots_at`; `main.rs` (call site); `crash_recovery_tests.rs` and `write_log_replay_tests.rs` (a `GcDuringFinish` window); `memory_bound_tests.rs` (a `gc_start` call); `store_header_tests.rs` and `root_commands_tests.rs` (call sites); `docs/design/unsafe-review.md` (counts and entries, the unsafe-count gate needs them); `scripts/storage-inventory.sh`; `docs/user/roots.md`, `docs/user/scrub.md`, `docs/design/write-log.md` (`--gc` removal). Reason: the build, clippy `-D warnings` and the unsafe-count gate fail without them.

**3. [Rule 1 - Plan conflict] Tests that call `gc_begin_full` of the chunk store stay.** Plan step 4 says that `grep -rn 'gc_begin\|gc_finish' crates/metadata crates/slicefs-cli` finds nothing. The acceptance line checks `src` only (it prints 0). Six tests of `crates/metadata/tests/ref_race_tests.rs` call `cs.gc_begin_full()` to start a GC state, without a mark, to test the `GcRunning` refusal of `put_ref`. That refusal is still in the code until plan 41-13. Deleting the tests would lose that cover and lower coverage. They stay and go with the old store.

**4. [Rule 2] `--gc-interval` default changed from 60 to 0.** The plan says the note prints "when it is not 0". With a default of 60 every mount would print it.

**5. Tests kept in a changed form** (not listed as deleted, by the plan rule): `test_run_gc_locked_store_refuses` (now holds a real store lock instead of a stale `mount.lock` file), `test_gc_report_has_the_off_line_and_the_store_size_before_and_after`, `a_pin_at_a_ref_keeps_its_commit_after_the_owner_branch_moved_on`, `pin_rm_removes_the_pin_and_its_lock_file`, `offline_gc_runs_the_expiry_pass`, `offline_gc_goes_on_when_the_expiry_pass_fails`, `owner_delete_is_refused_with_a_pending_log`, `scrub_reports_a_ref_whose_commit_is_gone`.

**6. `commits:` is the first-parent count.** The branch has a merge of `origin/develop` (it brought the 41-06 commits). `git rev-list --count c0ed25a..HEAD` gives 9; with `--first-parent` it gives 3 (Task 1, Task 2, the merge).

## Known follow-ups (not done here)

- `scripts/gc-memory/measure.sh` still runs `slicefs gc` and `rehash` to measure GC memory. The measure has no meaning now (and `rehash` went in plan 41-05). It is not in the plan list; plan 41-13 or a docs plan can delete it.
- `docs/design/chunk-store.md` (GC pacing, `gc.request`) and the paragraphs of `docs/user/scrub.md` about GC removing a bad object describe the old GC. They go with the old store docs.
- `root log` pruned-parent behaviour (a parent that a GC freed in part) has no test any more: the tests needed a real GC to make that state (`a_parent_that_a_gc_freed_in_part_is_pruned`, `log_stops_at_a_pruned_parent`, `root_log_fails_on_a_parent_that_a_ref_names_and_that_is_gone`). The code stays. A later plan can build the state by editing a pack.

## Known Stubs

None.

## Threat Flags

None. T-41-10 (repudiation of `slicefs gc` output) is mitigated: the command says that no object was deleted, and `gc_deletes_no_object_and_says_so` checks the text and the pack files.

## Self-Check: PASSED

- `test ! -e crates/slicefs-cli/src/online_gc.rs && test ! -e crates/slicefs-cli/src/gc_pacing.rs`: ok.
- `grep -c 'pub fn scrub_objects' crates/metadata/src/gc/mod.rs`: 1.
- `grep -rc 'gc_begin' crates/metadata/src crates/slicefs-cli/src | grep -v ':0$' | wc -l`: 0.
- `grep -c '| 41-07 |' 41-DELETED-TESTS.md`: 97.
- `grep -c 'fn gc_deletes_no_object_and_says_so' crates/slicefs-cli/tests/gc_cli_tests.rs`: 1.
- `grep -c 'object collection is off' crates/slicefs-cli/src/gc.rs`: 1.
- Commits b86e67c and 848e45c are ancestors of HEAD.
