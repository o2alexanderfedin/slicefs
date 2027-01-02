---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 05
subsystem: slicefs (release, commit gate)
tags: [rel-01, sc5, release-split, gate-wait, releasedir, mutation]
status: complete

requires:
  - phase: 71-04
    provides: MetaError::Busy and the busy mark at each commit site
  - phase: 71-02
    provides: the SC7 loop runner 71-sc7-loop.sh; rig() on the RAM store (PR #860)
provides:
  - "SliceFsFilesystem::release_detach(fh) -> Option<Detached> (pub(crate)): step 1 of a release, runs once"
  - "SliceFsFilesystem::finalize_released(ino, time) -> (Result<(), i32>, Option<Lsn>) (pub(crate)): step 2, can run again; only the call that retires the cell appends the Release record"
  - "Detached { ino, write } (pub(crate))"
  - "gate_shared_bounded with no deadline: the GateWake turn with a Patience of the stall limit and the stop flag (SC5)"
  - "release_request and releasedir_request are pub(crate); a releasedir whose gate wait ends frees its handle with no gate"
  - "cfg(test) seams: test_cell_of (CellView), test_open_count, test_has_dir_cursor"
affects: [71-06, 71-07, 71-13]

tech-stack:
  added: []
  patterns:
    - "A red on the base whose wait is not on the clock: probe the clock deadline with rt::seen (it does not fail), move the clock to the limit, then assert on the result (`no result at the stall limit`)"
    - "A thread-armed BumpClock on the rig store (rig_on) and a pool Progress record: a snapshot test that also checks that progress before the start gives no pool tick"
    - "hold_first_push: hold the first step of a finalize in its I/O (cell unlocked) to make a race with a second finalize or an unlink"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-05-red-release.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-05-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-05-suites.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/patient_wait_tests.rs

key-decisions:
  - "A8 (reversible): releasedir keeps its gate wait (now with the stall limit and the stop flag); when the wait ends it frees its handle with no gate and gives Ok"
  - "release_write is removed; leave stays (the error path of open_write uses it)"
  - "The open count goes down at the detach, before the finalize: the last handle of an unlinked file reclaims the inode and drops its dirty cell with no store work (P8)"
  - "finalize reports whether this call retired the cell; only that call appends the Release record (Rule 1 fix after review)"
  - "M2 runs in two forms: the guard alone is an equivalent mutant (finalize checks the count too); the count check gone from the whole finalize path of finalize_released is red"

requirements-completed: []

duration: 300min
completed: 2026-12-28

actuals:
  tokens: 11700  # chars/4 of the crate diff against the plan start
  tasks: 3
  commits: 10  # measured from the ledger before the summary commit
plan_head_before: 53712a87bd6ac18f5e582ba272f81da6cbb99fc0
plan_head_after: 88377fc38206f84355ae8befe47dc0ffa6285452
---

# Phase 71 Plan 05: The release in two steps and the SC5 gate wait Summary

**A release is now two steps: `release_detach` (once) and `finalize_released` (can run again). The gate wait of `release` and `releasedir` ends at the stall limit with no progress (one `gate_deadline`) and at the stop flag (no count). A release whose gate wait ends gives EIO and detaches nothing. A releasedir whose gate wait ends frees its handle with no gate.**

## What changed

- `filesystem.rs`:
  - `Detached { ino, write }` (`pub(crate)`).
  - `release_detach(fh)`: `take_handle`. For a write handle it locks the cell (no cell or a retired cell: no change), takes 1 off `write_handles`, and releases the cell lock. Then `uncount`. No store work. A second call for the same `fh` gives `None` and changes nothing: only one caller gets the handle from the table.
  - `finalize_released(ino, time)`: no cell, a retired cell, or `write_handles > 0` gives `(Ok, None)`. Else `finalize`. Only when this call retired the cell does it append the `Release` record with `time`, in that hold. After an error the dirty cell stays in the map (WR-04), and the next call stores it.
  - `finalize` returns `(Result, bool)`: the flag is true when this call retired the cell. `leave` uses only the result.
  - `release_logged` (used by `handle_release` and `test_release`) is `release_detach` and then, for a write handle, `finalize_released`. The `follow` early return did not change. `release_write` is gone. `leave` stays: the error path of `open_write` uses it.
  - `gate_shared_bounded`: the early return of a plain hold for no deadline is gone. `Patience::start(content, stall_limit, deadline)` takes the deadline as an `Option`. The turn, the `GateWake` wait, the track and the tail (`gate_deadline` +1 unless `Verdict::Stopped`) did not change. The stall decision is still `p.check(NO_PART)`. The turn reads no count and no clock of its own (#853).
  - cfg(test) seams: `test_cell_of(ino) -> Option<CellView>` (write handles, dirty), `test_open_count(ino)`, `test_has_dir_cursor(fh)`.
- `fuse_callbacks.rs`: `release_request` and `releasedir_request` are `pub(crate)`. `releasedir_request` runs `serve` as before. When `serve` gives `Err` (only the gate wait can fail), it runs `release_dir_handle(fh)` with no gate and gives `Ok(())`. No new gate taker: `reply_after_locks` (`GATE_FNS = ["serve", "init"]`) and `no_take_out` pass.
- Docs in code: `serve`, `release_request`, `releasedir_request`, `handle_release`, `Fails`, `test_release`, `release_logged`, `finalize`, the module text of `request.rs`, `gate_shared_bounded`, and the text of `s04_a_stop_ends_a_gate_wait_at_once` (it said that a gate wait with no scope is a plain hold).
- Not changed here: `docs/design/request-handling.md` (lines 159-161: "release and releasedir have no deadline"). Plan 71-13 (D-25) owns that page.
- `patient_wait_tests.rs`: `rig()` now calls `rig_on(|manual, _| manual)`. The store is still `MemShared` in RAM, as the orchestrator asked. `rig_a_commit_writes_its_packs_to_ram_not_to_the_disk` passes. New helpers: `rig_on`, `hold_gate_on`, `rt::seen`, `ReleaseGateWaiter`, `BumpClock`, `release_times`, `hold_first_push`, `finalize_on_a_thread`, `dir_handle_with_a_cursor`, `releasedir_waiter`, the `Timed` alias.

## The order change at a release (P8)

Before, the release finalized the cell and then ran `uncount`. Now `uncount` runs at the detach, before the finalize.
- The last handle of an unlinked file now reclaims the inode at the detach and drops its dirty cell (`reclaim_inode`), with no store work: `rel01_an_orphan_release_on_a_busy_store_is_reclaimed_at_detach`.
- A new window: an unlink of the last link while a finalize step runs with the cell unlocked now reclaims the inode in the middle of the finalize. Before, the open handle kept the inode as an orphan. `rel01_an_unlink_during_the_finalize_reclaims_the_inode_and_logs_no_release` holds the flush step of the finalize in its I/O and runs `handle_unlink`. The unlink reclaims the inode at once (no orphan, no live cell). The finalize then gives `Ok` and installs nothing, and the inode is gone. One defect showed: the finalize appended a `Release` record for the inode that it did not retire. The fix is below.
- The cell lock of the detach is released before `uncount` takes the stripe (stripe rank before cell rank, Phase 19).

## The Release record rule (Rule 1 fix after review)

The first form of `finalize_released` appended the `Release` record when the cell was retired after its `finalize`, as `release_write` did. With the split, two cases append a record for a retire that another thread did:
- Two releases of one inode detach before either one finalizes, so both run the second step. One retires the cell; the other finds it retired after the step that it waited for. Before the split, `leave` let only the last write handle finalize.
- An unlink reclaims the inode while a finalize step runs (the window above).

Phase 19 (19-08 summary) knew a rarer case of a second record. In replay, a second record is a no-op (no replay handle) or ends the replay handle of a later writer early. Now `finalize` reports whether it retired the cell, and only that call appends the record. Tests: `rel01_two_finalizes_of_one_cell_append_one_release_record` (two records before the fix) and the unlink test above (one record before the fix, none now). Mutation X1 (the old rule) makes both red.

## A8: releasedir (Claude's discretion of D-08)

Finding (a read of `release_dir_handle`, `follow.rs` and `mount.rs`):
- A normal mount: `release_dir_handle` removes `dir_cursors[fh]`, a `Rank::Short` mutex. No commit cut reads it.
- A `follow` mount: it removes `handles.dir_views[fh]` and can drop the last user of an old view. The drop of a `View` runs `content().close()`. That is a store write, but on the read-only front of that view (its hold on its commit), not on the front of the mount. A `follow` mount must be read-only (`mount.rs`: `--follow-interval` needs `read_only`), and the commit timer runs only on a writable mount.
- The production holders of the exclusive gate in the workspace (`git grep "gate_exclusive("`): the commit (`commit_timer`: `timed_commit`, `commit_now`) and the file fence of fsync (`file_fence`). The other hits are tests. I did not prove that no path holds the gate of a `follow` mount exclusive. The decision does not need it: it rests on "no state that a commit cut reads".

Choice: releasedir keeps its gate wait, now with the stall limit and the stop flag. When the wait ends, it frees its handle with no gate and gives `Ok`. It does not take the park rule of Plan 71-06.

## No clock read before the start of the gate wait

`request::deadline()` is a thread-local read. `hold_shared_until` reads only the gate (`try_shared`) and the count of ended holds (`GateWake::ends`). `pool::with_current_progress` and `request::without_deadline` read no clock. So the first clock read of the waiter thread is the `progress_at` snapshot of `Patience::start`. The snapshot test arms the bump clock for that read.

## Red results (71-05-red-release.log)

| Part | State | Test | Red text |
|------|-------|------|----------|
| Task 1 | stubs (`release_detach` gives `None`, `finalize_released` gives `(Ok, None)`) | the four `rel01_` tests of the plan | "the detach gives the write handle": `None` |
| Task 1 | same | `handle_release_on_a_busy_store_gives_eio_and_keeps_the_cell_dirty` (guard) | passes, as planned |
| Task 2 | Task 1 commit + `pub(crate)` + helpers | stall, snapshot, release that keeps its handle | "no result at the stall limit ... (it waited on the clock: false)": `Err(Timeout)` |
| Task 2 | same | stop | "the wait did not end at the stop" |
| Task 2 | same | progress | "the release gate wait waits on the clock with its stall limit" (not required to be red) |
| Task 3 | Task 2 commit + seam | both `sc5_releasedir_` | `Err(5)` where `Ok(())` is expected (the cursor stays) |
| Review fix | Task 3 head | the two new `rel01_` tests | two records / one record where one / none is expected |

## Mutations (71-05-mutations.log)

| Mutation | Break | Killing test | Result |
|----------|-------|--------------|--------|
| M1 | `release_detach` reads the handle (`handle(fh)`) and does not take it | `rel01_a_second_detach_is_a_no_op` ("a second detach of the same handle gives nothing") | red |
| M2, literal | `finalize_released` drops only its `write_handles > 0` guard | none | survived: equivalent (see below) |
| M2 | `finalize_released` ignores `write_handles > 0` in its whole finalize path (no guard; the steps, then a retire that does not look at the count) | `rel01_finalize_released_leaves_a_cell_that_a_new_writer_owns` (cell `None`) | red |
| M6 | the early return of a plain hold for no deadline is back | `sc5_a_release_gate_wait_ends_at_the_stall_limit_with_no_progress` (and the other 6 `sc5_` tests) | red |
| M7 | `releasedir_request` does not free the handle after its gate wait ended | both `sc5_releasedir_` ("the releasedir frees the cursor ...") | red |
| M44 | the gate wait starts its `Patience` through `start_plain` (two plain reads) | `sc5_a_release_gate_wait_sees_progress_...` (pool ticks 1, want 0) | red |
| X1 (extra) | `finalize_released` appends the record whenever the cell is retired (the old rule) | `rel01_two_finalizes_...` and `rel01_an_unlink_during_the_finalize_...` | red |

Each revert was checked with `git diff --quiet -- <file>`. The tree was clean after the last one.

- M2 literal is an equivalent mutant. `finalize` calls `finalize_steps`, which returns at once when `write_handles > 0`, and `finalize` retires only when `write_handles` is 0. So the rule has two layers. The log names both runs; `RESULT M2: red` is for the full form.
- M44: the red comes from the pool-tick assert, not from the time. The gate wait runs `p.check` in the same turn, at once after the start and at the same clock time, and that check is a snapshot. So a change between the two plain reads of the start is seen at once, and the stall still ends at exactly the limit. The text in this plan and in `71-VALIDATION.md` ("the wait ends one stall limit late") does not hold for this wait. What the mutation changes: the change before the start counts as progress of the wait (one pool tick, one more epoch). The test asserts 0 ticks. The `request::tests::patience_*` tests (#857) stayed green under M44.
- M1-M44 ran on head `44071855` (Task 3 code). X1 ran on `776dae7d` (the review fix). The commits after them changed a test helper type and logs only, or (the fix) the line that X1 breaks.

## Suites, gates and SC7

- `71-05-suites.log`: `-p slicefs --lib` at `033b6f72`: 873 passed, 0 failed, 6 ignored (267 s), `SUITES runs=1 failed=0`. The suite check passes. (An earlier run at `783225e8`, before the review fix: 871 passed.)
- `cargo test -p slicefs-cli --test reply_after_locks --test no_take_out`: 2 + 4 passed.
- `cargo test -p slicefs --lib -- handlers:: release orphan` (after Task 1): 104 passed.
- Gates at `033b6f72`: `scripts/time-inventory.sh --gate` 0, `bash scripts/storage-inventory.sh --gate` 0, `scripts/fault-ledger.sh --strict` 0 (`LEDGER ok rows=22`), `scripts/safety/clippy.sh` ok. `scripts/safety/model.sh` ok at `44647804` (`MODEL crate=slicefs passed=12`). The review fix did not change the gate wake.
- T-71-SC: `git diff --quiet "$(cat PD/71-base.txt)" -- Cargo.lock crates/*/Cargo.toml` exits 0 (also against the merge base `8513ab7f` and against the plan start).
- SC7 loop (`PD/71-sc7-loop.sh 120 6`, the whole `patient_wait_tests` module), in `71-05-red-release.log` under `# loop`:
  - at `384060d1` (before the review fix): `SC7 runs=120 failed_runs=0 g839_failures=0 other_failures=0 load=218.57/216.54`.
  - at `ff6002f4` (after the review fix): `SC7 runs=120 failed_runs=0 g839_failures=0 other_failures=0 load=94.04/26.28`.

## Task commits

1. Task 1 (tracer): `3072430a` feat: the release in two steps.
2. Task 2: `fc45cb6a` feat: the gate wait of release and releasedir ends at the stall and at a stop.
3. Task 3: `44071855` feat: a releasedir whose gate wait ends frees its handle; `44647804` test: mutation log; `783225e8` test: a type alias (clippy); `384060d1` test: suite log.
4. Review fix: `776dae7d` fix: only the finalize that retires the cell appends the Release record; `033b6f72` test: mutation X1; `ff6002f4` test: suite log after the fix; `88377fc3` test: the SC7 loop logs.

## Deviations from Plan

### Auto-fixed issues

**1. [Rule 1 - Bug] A second `Release` record for one retire**
- Found during: the review after Task 3.
- Issue: `finalize_released` appended the record when the cell was retired after its `finalize`, also when another finalize or an unlink retired it. The split makes this more frequent (two detaches before a finalize; the unlink window).
- Fix: `finalize` reports whether this call retired the cell; only that call appends the record.
- Files: `filesystem.rs`, `patient_wait_tests.rs`. Commit: `776dae7d`. Red first: both new tests. Mutation X1.

**2. [Rule 3 - Blocking] clippy `type_complexity` in a new test helper**
- Fix: the `Timed<R>` alias. Commit `783225e8`.

### Other deviations

- `crates/slicefs/src/request.rs` changed (its module text: a wait for the gate with no deadline ends at the stall limit). It is not in `files_modified` of the plan. M44 also edited it for the mutation run only.
- The plan asked for the SC7 loop and `model.sh` after Task 2. They ran after Task 3 (and the loop again after the review fix), because a cargo build during the loop replaces the binary that the loop runs, and Task 3 and the mutations needed builds. The later runs cover the Task 2 code.
- Six tests in the plan's list became eight `rel01_` tests (the two review-fix tests) plus the guard; seven `sc5_` tests as planned.
- `sc5_a_release_gate_wait_goes_on_while_the_store_makes_progress` is red on the base too (no stall limit on the clock); the plan did not need it red.
- The red runs on the base wait 10 s of real time in `rt::seen` and then move the clock to the limit, so each red is "no result at the stall limit", not a failure at a real-time bound.
- The release-keeps-its-handle test uses the `slow_mount` rig: `rig()` cannot open its store again.
- `71-base.txt` says `fe9f9a66`; the merge base of the branch is `8513ab7f` (PR #860). The logs use `71-base.txt`, as 71-04 did, so the "changed vs base" lines also list the #860 files.
- The load of the machine was 140 to 380 during this plan. One build passed 590 s; later builds and test runs ran in the background with a cap of 3000 s (`timeout 3000`). No test failed at a real-time bound, and no flake was seen.
- Until Plan 71-06, a release whose gate wait ended keeps its handle and its open count until destroy (the plan design; 71-06 parks it).

## Flakes and issues

No flake. No issue opened.

## Owner and planner notes

- M44 as written in the plan ("the wait ends one stall limit late") is wrong for the gate wait (see Mutations). The test kills M44 through the pool tick. Planner note for `71-VALIDATION.md` and Plan 71-14 (the tally of M1-M47).
- M2 as written (the guard only) is an equivalent mutant. Plan 71-06 uses `finalize_released` directly; the second layer (`finalize` checks the count) protects a new writer also there.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path or file access. The release split and the gate wait are in the plan's threat register (T-71-09, T-71-10).

## Self-Check: PASSED

- The 5 crate files and the 3 logs exist. The 10 plan commits (3072430a to 88377fc3) are ancestors of HEAD.
- The verify greps of the plan pass: the four `rel01_` reds, the four `sc5_a_release_` reds, the five `RESULT M(1|2|6|7|44): red` lines, the suite check of `71-05-suites.log`, and the SC7 check of the `# loop` parts.
- Acceptance greps: `fn release_detach` 1, `fn finalize_released` 1, the `handle_release` and `test_release` signatures 1 each, `A plain wait: with no turn the hold never gives up` 0, `fn sc5_a_release_` 5, `fn sc5_releasedir_` 2, `GATE_FNS` 1.
