---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 10
subsystem: slicefs-cli (in-process crash suite)
tags: [rel-03, sc4, crash, commit, busy-store, retry, relog, mutation]
status: complete

requires:
  - phase: 71-08
    provides: commit_timer::commit_retrying, RetryOpts (allow_ranks), the typed busy commit
provides:
  - "HostFault::hold_packs, let_one, held, held_on, held_threads: a hold of the pack writes of host A on the shared ManualClock (a real engine stall, not a forged error)"
  - "HostFault::ended_writes, writes_settled: the pack writes that ended, and a check that no write runs off the clock and each end is counted (#851)"
  - "HostFault::disarm, arm: the visits of a StopAt::Visit stop count from a later point"
  - "crash_inproc module commit_retry: the SC4 round and its stop rounds"
  - "HostA::start_on gives its file system the stall limit of its App (as mount::start)"
affects: [71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "Each thread of a round that writes off the clock has a clock track (the commit thread, the helpers); the round moves the clock only after the commit thread has its track"
    - "A stop that counts its visits from a made cut (arm), so the count does not depend on the helper threads"

key-files:
  created:
    - crates/slicefs-cli/tests/crash_inproc/commit_retry.rs
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-red-sc4.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-10-linux.log
  modified:
    - crates/slicefs-cli/tests/crash_inproc/fault.rs
    - crates/slicefs-cli/tests/crash_inproc/main.rs
    - crates/slicefs-cli/tests/crash_inproc/hosts.rs

key-decisions:
  - "The stop of a round counts its visits from the second made cut (HostFault::arm), not from the start of the round"
  - "The load writes between the cuts (24 small files and one overlapping write) and after the second cut (one overlapping write): the second finish writes 3 packs, and the order of the two relog generations shows in the content"
  - "The flusher of host A does not run in the round (dirty idle and expire of one day), so the RAM-only bytes stay for both cuts"
  - "The load syncs the write log (fsyncdir) after its RAM-only writes, so each op is acknowledged and the check window is [hi, hi]"

requirements-completed: []

duration: 130min  # from the first red run to the last log, local clock
completed: 2026-12-28

actuals:
  tokens: 12100  # chars/4 of the crate diff against the plan start
  tasks: 2
  commits: 14  # measured before the docs commit of this summary and the logs (the first docs commit 1a2df999 is one of them)
plan_head_before: 9561f639c1b3b3ae1c3d76f6fce9d49363d95efc
plan_head_after: 29721035c132ea9d4e43274febe4cc0dfa9278fb
---

# Phase 71 Plan 10: SC4 crash round of the commit retry Summary

**The in-process crash suite now has a round that makes the finish of a commit busy after its cut by a real engine stall (held pack writes on the shared clock), lets the retry of `commit_retrying` run a second whole commit, and stops host A at each visit of the finish of that second try. Each op of the load is acknowledged (the last op is a sync of the write log), so host B must replay both relog generations and the newest records: the check accepts only the whole load. The tree reads back, and a third mount starts with no error. On the one-try path (`commit_now`) the round is red: no second try.**

## What the round does

`commit_retry.rs`, one seed for the tracer, one load seed for the stop rounds.

1. Host A (`App` with `mount.stall_limit` 7 s and `Tuning { seals_in_flight: 2, pack_objects: 4, slot_stall: 7 s }`) writes `d1/f1` and fsyncs it, creates `d1/f2` and keeps its handle open, writes 160 000 bytes, fsyncs, writes an overlay extent (40 000 bytes, only in RAM), and syncs the write log (`fsyncdir`).
2. The load runs `commit_retrying` (head lock, `allow_ranks: &[Rank::Head]`, hand-back zero as in `ctl.rs`) on a thread named `slicefs-commit` with a clock track. The commit timer of host A does not fire (`COMMIT_INTERVAL`, one day). The round asserts that the head did not move before the commit.
3. At the first `Pause::CommitGateReleased`, the hook holds the pack writes, starts two helpers (each with a clock track) that put 4 KiB objects until both upload slots hold a held write, waits until each ended write is counted, lets one write go (`let_one`, store progress inside the first try, P11), sleeps one poll on the clock, and returns when exactly that write ended, the engine counted it, and both helpers hold a write again.
4. The finish waits in a slot wait of the engine and ends busy at 7 s (`busy.slot_wait` +1). The retry sees the progress and pauses. The round (clock step 10 ms) stops the helpers and ends the hold in the pause, then moves the clock only while no write runs off the clock.
5. At the second gate wait the load makes 24 small files, a write that overlaps the overlay, and a log sync. At the second cut the load writes once more (overlapping) and syncs the log, and the fault is armed: the stop fires at the n-th pack write or branch swap of the finish of the second try (the round asserts that the stop is on `slicefs-commit`).
6. Host B takes over after `expire`, replays, and `oracle::check_tree` passes with `k = lo = hi` (62): each of the 62 ops is acknowledged, so a replay that loses records fails. Host B unmounts; a third mount on the same journal folder starts and passes the same check.

Relog bytes of the two cuts: 40 000 and 60 000. Both generations replay in order: a replay out of order puts the write between the cuts on top of the write after the second cut, and the check fails.

## Visits of the finish of the second try (no-stop run, seed `7110000000000002`)

| Class | Visits | Stop rounds |
|-------|--------|-------------|
| `PackWrite` (all on `slicefs-commit`, `packs.write_shared`) | 3 | n = 1, 2, 3 |
| `CommitSwap` (`slicefs-commit:values.swap:Branch`) | 1 | n = 1 |

4 visits (not more than 8): one round for each. The count was the same in each macOS and Linux run. The tracer (seed `7110000000000001`) stops at `PackWrite` n = 1. The no-stop round makes the commit (`Ok`) and then stops host A: host B replays the newest generation on top of the commit.

## Red result (`71-10-red-sc4.log`)

At HEAD `9561f639` + the Task 1 code, with the load on `commit_now` (one try): `commit_retry_after_a_made_cut_loses_no_acknowledged_data ... FAILED`, "no visit of a second try: the commit made 1 cut(s) and gave Err(the store is busy: it made no progress for 7 s (no pack upload ended); try the call again)" (busy type true). The red is the assert on the cause (one cut, a busy result), not a rig panic or a watchdog.

## Mutations (`71-10-mutations.log`)

| Mutation | Break | Red test |
|----------|-------|----------|
| M25 | the load calls `commit_now` in place of `commit_retrying` | both tests: "no visit of a second try" (run at `8a8cc4b1` and again at the final rig `0b6d43b7`) |
| X-relog-dropped | `filesystem.rs`: the cut counts the overlay bytes and logs no `Write` record | `commit_retry_seeds_stop_at_each_visit_of_the_second_try`: host B check FAIL, `d1/f2` differs at offset 40000 (the no-stop round: the made commit drops the old log). The stop rounds stay green: with no made commit the old generations are still there, so no byte is lost (run at `8a8cc4b1`) |
| X-replay-drops-last-record | `branch_log.rs`: `BranchLog::replay` never gives the last record (the write after the second cut) | both tests, in the stop rounds too: "the tree equals no model k in [62, 62]", `d1/f2` differs at offset 70000. With the test of `aaca053d` (window from op 7) the same break passed the tracer: the reason for the log syncs of `ce838cd4` |
| X-commit-start-race | the round does not wait for the track of the commit thread, and the commit thread starts 300 ms late | tracer: rig fault "the first try did not end in 21s" |
| X-helper-untracked | the helpers have no clock track (with a 300 ms late helper at the exit of the hold) | tracer: rig fault "the held writes did not end after the hold"; the control (same late helper, track in place) passes |

After each revert `git diff --quiet` exited 0. The tree is clean.

## Suites and gates

- Suite job (`71-10-suites.log`, cap 60 min, HEAD `29721035`): `-p slicefs-cli --test crash_inproc` 56 passed, 0 failed, 1 ignored (70.80 s); `SUITES runs=1 failed=0`. The suite check passes.
- Linux (`71-10-linux.log`, HEAD `29721035`, `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh crash-inproc`): 56 passed, 0 failed, 1 ignored; last line `exit=0`; no `test result: FAILED`.
- Linux loops of the whole crash binary: 30 of 30 passed at `29721035` (before the logged run); 12 of 12 at `0b6d43b7`.
- Gates at `29721035`: `scripts/time-inventory.sh --gate` exit 0 (the two real-time waits of the round are `test-event-poll` and `test-event-wait`); `bash scripts/storage-inventory.sh --gate` exit 0; `scripts/fault-ledger.sh --strict` `LEDGER ok rows=22 kept=20 retired=2 pending=0`; `RUST_STABLE=stable scripts/safety/clippy.sh` `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok` (after the fix `aaca053d`: the first run failed on the deprecated `AtomicUsize::fetch_update`). No `model.sh`: no change to `retry.rs`, the gate wake or the park.
- No package added.

## Flakes found and fixed (all in the new round, the same day)

The first Linux run of the whole crash binary (at `174044d2`) failed the tracer once; loops found two more shapes. Each was a race of the rig with the clock (the race class of the owner rules), not a product fault. Each has a fix commit and a mutation or a control that shows it:

1. **The commit thread started late** (`0c01bf9a`; 1 failure in the first run, 2 in a loop of 6 at `58f10dfc`). The round moved the clock through the whole first try (21 s) before the commit thread had its track; the hook then made the store busy after the hold had ended. Once the finish wrote after a late hold-off and the commit was made on the first try (`finish_ms=4000`); once the hold stayed on, the retry gave up, and the helpers stayed in the hold until the sleep cap (240 s). Now the commit thread signals after it takes its track, and the round waits for it. Proof: X-commit-start-race.
2. **The clock passed the stall limit while held writes ended off the clock** (`3b1667fe`, `21c02f58`; 1 failure in a loop of 8 at `483b7f73`: the second try ended busy at its pre-gate sync, and the retry gave up with no second cut). This is the #851 class. Now the helpers have clock tracks, and after the hold the round moves the clock in 10 ms steps and waits (clock still) until each write is in the hold or ended and counted. Proof: X-helper-untracked and its control.
3. `58f10dfc` was a first, wrong diagnosis (the hook returned before the let-go write was counted). Its check stays as the #851 rule of the hook; the commit message of `0c01bf9a` says that it did not cure the failure.

Loops after the fixes: Linux 30 of 30 whole-binary runs at `29721035`, 12 of 12 at `0b6d43b7` (and 7 of 8 at `483b7f73`, the failure was shape 2). macOS: each of the four suite jobs green.

The open flake issues #864, #865, #866, #867 did not show in any of these runs. No new issue: each failure seen was in the new round and is fixed with its cause.

## Deviations from Plan

1. **[Rule 1 - rig] The stop counts from the second cut** (`HostFault::disarm` / `arm`), not as an absolute `n` of the round: the helper pack writes go through the same count, and their number depends on thread timing. The plan assert "the stop label is in the second try, after the recorded count" is: the fault was armed at the second cut, and the fired label is of the class of the stop.
2. **[Rule 1 - rig] The hook waits for counted ends, not only for `progress` moved**; the commit thread and the helpers have clock tracks; after the hold the round moves the clock in 10 ms steps (see "Flakes"). The plan said "ends the hold at `slot_stall + 1 s`"; the round ends it when the retry counted its busy try (the retry then sleeps its pause), as the busy-store rig rule asks.
3. **[Rule 2 - test reach] The load has writes between the cuts and after the second cut**, so that the order of the two relog generations is in the content, and the finish of the second try has 3 pack writes, not 1. The flusher of host A is off for the round (`DirtyConfig` idle and expire one day): with it, the flusher rebased the overlay during the first try, and the second cut logged 0 bytes again.
4. **[Rule 3] `hosts.rs`**: `HostA::start_on` builds the file system with `SliceFsFilesystem::with_stall_limit(.., app.stall_limit())`, as `mount::start` does. Every other round has the default config, so the same 60 s as before.
5. **Extra mutations** with no plan number: X-relog-dropped and X-replay-drops-last-record (product mutations: the oracle catches a lost relog and a lost newest record), X-commit-start-race, X-helper-untracked.
6. **The red log** is of the load at `5e249bd9` (before the writes between the cuts were moved there and before the log syncs). The red reason (one cut, no second try) does not depend on these ops: M25 at the final test (`29721035`) gives the same text.
11. **[Rule 2] Log syncs in the load** (`ce838cd4`, after a review): before them the window of the check began at op 7, and a replay that lost the newest records or a relog generation matched an earlier op in a stop round.
7. **The commit thread** is not inside `ManualClock::drive`: a `drive` limit would mark the shared clock failed while host B works. It has a clock track, and the main thread moves the clock.
8. **Branch**: commits are on `gsd/phase-71-busy-store` (owner rule), not an `agent-*` branch.
9. **Phase base**: `71-base.txt` names `fe9f9a66`; the branch is on `c2ad796d`, so "changed vs base" in the logs also lists the files of #868 and #861.
10. **Suite and Linux logs were run five times** (each failure or crate change is a stop: fix, commit, run again). The saved logs are of the final HEAD `29721035`.

## Known gaps

- No product mutation flips the order of the two generations at replay (no one-line form). The order is covered by the content: the write between the cuts and the write after the second cut overlap, each op is acknowledged, and the check accepts only the model after the last op.
- The tests count 4 visits of the finish of the second try with this load. A larger tree would give more pack writes; the plan sample of 8 does not apply.

## Owner questions

None. Every choice here is test code and reversible.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `5e249bd9` | test(71-10): SC4 crash round: a commit retry after a made cut loses no acknowledged data |
| 2 | `8a8cc4b1` | test(71-10): SC4 rounds stop at each visit of the finish of the second try |
| 2 | `174044d2` | test(71-10): mutations M25 (the one-try commit path) and X-relog-dropped, both red |
| 2 | `58f10dfc` | fix(71-10): the busy hook of the SC4 round returns only after the let-go write ended and was counted |
| 2 | `0c01bf9a` | fix(71-10): the SC4 round moves the clock only after the commit thread has its clock track |
| 2 | `483b7f73` | test(71-10): mutation X-commit-start-race (the round moves the clock before the commit thread has its track), red |
| 2 | `3b1667fe` | fix(71-10): after the hold the SC4 round moves the clock only while no held write runs off the clock |
| 2 | `21c02f58` | fix(71-10): the helpers of the SC4 round have a clock track |
| 2 | `0b6d43b7` | test(71-10): mutation X-helper-untracked (red) with its control, and M25 again at the final rig (red) |
| 2 | `aaca053d` | style(71-10): take a let_one with a compare_exchange loop (fetch_update is deprecated on the pinned stable: clippy -D warnings) |
| 2 | `1a2df999` | docs(71-10): the suite log, the Linux log and the summary |
| 2 | `ce838cd4` | test(71-10): each op of the SC4 load is acknowledged, and the stop is on the commit thread |
| 2 | `7ce3c316` | test(71-10): mutation X-replay-drops-last-record: red in the stop rounds since the load acknowledges each op (green with the test before) |
| 2 | `29721035` | test(71-10): M25 at the final test, red |
| 2 | (next) | docs(71-10): the final suite log, Linux log and summary |

ROADMAP, STATE and REQUIREMENTS were not changed (orchestrator instruction).

## Self-Check: PASSED

- Files: `commit_retry.rs`, `71-10-red-sc4.log`, `71-10-mutations.log`, `71-10-suites.log`, `71-10-linux.log`, this summary exist.
- Commits above are ancestors of HEAD.
- Verify commands: the red check (1 `FAILED` line of the tracer); `cargo test -p slicefs-cli --test crash_inproc commit_retry::` 2 passed; the suite check passes; `RESULT M25: red` (3 lines); the Linux log ends with `exit=0` and has no `test result: FAILED`; the gates pass.
- Acceptance: `fn hold_packs` in `fault.rs` 1; `mod commit_retry;` in `main.rs` 1; `commit_retrying` in `commit_retry.rs` 2; `fn commit_retry_seeds_stop_at_each_visit_of_the_second_try` 1.
- No home, temp or e-mail text in the phase files of this plan.
