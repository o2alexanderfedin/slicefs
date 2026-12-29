---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 15
subsystem: review-fixes
tags: [review, busy-store, exit-75, release-park, commit-retry, d-15]
status: complete
requires:
  - phase: 71-14
    provides: "the final gate method and the review and verification reports"
provides:
  - "fixes of CR-01, CR-02, WR-01, WR-02, WR-03 and IN-01, IN-02, IN-06 of 71-REVIEW.md"
  - "an end-to-end test of a busy replay at mount::start (the verification gap)"
  - "a guard test of the flush stall start (the 71-14 hypothesis)"
affects: [phase-71-pr]
tech-stack:
  added: []
  patterns:
    - "a DI test seam that gets the own chunk store of a recovery or a seed (App::recovery_hook, SeedHooks::on_store); default none"
    - "a command that spreads work over threads runs on its own thread, and the test moves the ManualClock only while a thread waits on it"
key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-15-PLAN.md
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-15-SUMMARY.md
  modified:
    - crates/metadata/src/wal/journal.rs
    - crates/metadata/src/store.rs
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/commit_timer.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/mount_target.rs
    - crates/slicefs/src/import.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs-cli/tests/busy_exit_codes.rs
    - crates/storage-engine/tests/upload_slots.rs
key-decisions:
  - "D-15 changed (reversible): the cut of root commit hands back at once only at its first try; after each busy try the hand-back doubles from PAUSE_MIN (50 ms) up to SLOT_YIELD (10 s)"
  - "An endless item behind an endless head of the park (a second release of one inode) does not expire and does not set the wake time"
  - "Busy errors keep their source through seed, import and the close of an offline replay; is_busy_error looks through TarError::Io"
  - "gc precedence (3 over 75) is decided in gc_with, not in gc_exit_code; M31 stays equivalent, and X11 (a swap in gc_with) is red"
metrics:
  duration: "about 9 h (two rebases; the suites took about 2 h on a loaded machine)"
  completed: 2026-12-29
actuals:
  tokens: 28842    # chars/4 of the crates and docs diff (187308 with the logs and the planning files)
  tasks: 9
  commits: 14      # git rev-list --count 9bac5b94..HEAD after the last rebase, with this summary fix; measured before the rebase: 12 up to the coverage head
plan_head_before: 9bac5b9444e1aae7494f08eca49ef1caf765c841
plan_head_after: bb06c08b41d9b256a9aa635675ee6796ce91822a    # the summary commit; one later commit fixes the hashes of this summary
---

# Phase 71 Plan 15: review fixes, verification gaps and the gate again

**The two critical findings and the three warnings of the review are fixed, each with a red test first and a mutation that turns it red again (X1-X13, 13 of 13 red). WR-01 found a real livelock: a `root commit` cut never got a slot while writers filled the slots again, so D-15 changes. WR-03 found that `seed` and `import` lost the busy type (exit 1, not 75). A DI hook closes the verification gap: a busy replay at `mount::start` fails with the typed busy error and keeps the log.**

## Commits (after the last rebase, onto develop `6bec6f9e`)

| Commit | What |
|--------|------|
| `405f6300` | the plan |
| `3e53d476` | CR-01: a busy head write gives `MetaError::Busy` |
| `3e3929da` | CR-02: a release behind a parked release stays parked |
| `445373d3` | `App::recovery_hook`; WR-02 close after an offline replay; the start test (gap) |
| `9f143f8d` | WR-02, WR-03: seed and import keep the busy type; command-level tests |
| `6a1b46eb` | item 7: guard of the flush stall start |
| `23656594` | WR-01: the cut hand-back doubles after each busy try; IN-06 and D-15 docs |
| `1992d0a5` | IN-01, IN-02 |
| `c4e4a4ca` | the mutation log |
| `6910732d` | a clippy lint in a test doc (found by the gate) |
| `e3794160` | the suite and gate logs |
| `d359d6c2` | the Linux log |
| `bb06c08b` | this summary |

The branch was rebased three times in this plan: develop moved from `593aacc9` to `806e0ad4`, to `dd8aba51` and to `6bec6f9e` (each time only `docs/research` and benchmark data). The gates ran on the heads of the second rebase: suites and fast gates on `eedd1722`, Linux on `86793ce4`, coverage on `219e77dc`. These heads have the same `crates`, `scripts`, `Cargo.*` and user and design docs as HEAD (`git diff` of these paths is empty after each rebase), so their results hold for HEAD. The hashes in the gate table are the tested heads, from before the last rebase.

## Fixes, red evidence and mutations

| # | Finding | Fix | Red (before the fix) | Mutation (red again) |
|---|---------|-----|----------------------|----------------------|
| 1 | CR-01 | `journal::head_write_err` keeps the `chunk_store::Error` inside the `io::Error`; `store::head_err` maps it with `busy_or` | `71-15-red-cr01.log`: unit `a_busy_head_write_of_a_commit_is_busy` gave `Corrupted("commit: head write failed: ...")`; the rig tests `cr01_*` gave "corrupted data" (no retry) and `Corrupted` with no progress | X1 (journal text, unit and rig), X2 (no `busy_or`) |
| 2 | CR-02 | `expire_behind_endless` skips an endless item behind an endless head; `next_due` does not wake for its wait | `71-15-red-cr02.log`: unit test, the item behind gave up (queue 1, not 2); rig test `cr02_*`: read handle still open, open count 1, orphan 1 | X3 (no skip), X4 (`next_due` wakes for it: the retry thread spins, the clock settle cap fails) |
| 3 | WR-01 | `commit_retrying` doubles the hand-back of the cut after each busy try (`next_cut_hand_back`: 0, then 50 ms up to 10 s) | `71-15-red-wr01.log`: slots full at every cut with progress: 12 busy cuts, no slot (the cap of the rig) | X13 (the hand-back stays zero) |
| 4 | WR-02 | `recover_pending_log` keeps the close error as the source (`roots::caused`); import: the tar view finish, the member data, the tree steps and the scan keep their source; `is_busy_error` looks through `TarError::Io` | `71-15-red-wr02-close.log` (close: not busy); `71-15-red-wr03.log` (tar view finish: exit 1) | X6 (close text), X8 (view finish text), X10 (no `TarError::Io` arm) |
| 5 | WR-03 | seed workers keep the file error as the source (`rehash::StepFailed`, `Send`); command-level tests for seed and import; the hand-built seed-close test is gone; the gc unit test is renamed | `71-15-red-wr03.log`: seed exit 1, import exit 1 (member data), import `--tar-view` exit 1 (view finish) | X7 (seed text), X9 (member data text), X11 (gc: busy checked before the index step in `gc_with`) |
| 6 | Gap: busy replay at `mount::start` | `App::recovery_hook` (DI, `doc(hidden)`, default none) at `RecoveryPoint::BeforeReplay` and `BeforeClose` | The start test passes on the code (the start keeps the type); it closes a test gap | X5 (the start turns the recovery error into text) |
| 7 | Flush stall start (71-14 hypothesis) | none (a guard) | Passes on the code, as 71-14 said | X12 (the stall counts from clock 0) |

Notes:

- CR-01 with no progress gives up after about 15 s on a 7 s limit (the test accepts 14 s to 16 s): the head write ends busy at its engine stall (7 s), and the retry then waits one more stall limit. The first try made progress of its own (the uploads of its object sync ended), so the retry starts its no-progress time again after that try. This is the rule of `Patience` (a change resets from the check time). The test says so.
- WR-01, no-progress reading: test `wr01_..._with_no_progress_gives_busy_at_the_stall_limit` passes on the code. The first try ends busy at its cut; the next tries end at the pre-gate sync. `root commit` gives "the store is busy: it made no progress for 7 s" (exit 75 by `root_commit_on_a_busy_mount_exits_75`), and then a timer commit works (the head lock is free).
- WR-01, progress reading: the bug is real. With the fix, the commit ends with success, the last try holds the gate at most `SLOT_YIELD` + one step, and a timer commit works after it. The first try still hands back at once, so `rel03_a_root_commit_whose_cut_hands_back_is_retried` (`holds[0] <= STEP`) and the reader/writer test pass.
- WR-03 gc: the order of the checks in `gc_exit_code` (M31) stays equivalent: no error is both kinds. The decision "3 wins over 75" is made in `gc_with`; X11 swaps that check, and the run-level test `gc_exit_code_of_a_busy_gc_round_is_75_and_3_after_a_failed_index_step` goes red.
- `store create`: no command-level busy test. On a held disk its thread waits inside the backend write of its own upload (sample of the stack), not in a slot wait. So a held disk cannot make it busy; it waits for the disk, as any write in flight does. The test was dropped.
- The seed rig cannot use `ManualClock::drive`: the seed waits on its workers (not a clock wait), and the workers wait on the clock. The rig runs the command on its own thread and moves the clock only while a thread waits on it.

## Info items

| Item | Done | Reason |
|------|------|--------|
| IN-01 | yes | the replay give-up uses `filesystem::limit_words` ("7 s"); four test asserts follow |
| IN-02 | yes | the doc comment of `node_err` is above `node_err` again |
| IN-03 | no | one shared formatter needs a new crate dependency: `slicefs-traits` has no dependencies, and `chunk-store` does not depend on `slicefs-traits`. IN-01 removed the fourth form; three stay |
| IN-04 | no | the fix changes the public error of the engine (`Error::Busy` with the exit kind). Not cheap; the text was chosen this way in Phase 70 |
| IN-05 | no | FUSE gives the inode of the handle, so the two are the same today. A fix touches the release state machine and the park key (the inode of the queue) |
| IN-06 | yes | `docs/user/config.md`: the cut of `root commit`, the commit of the timer, the commit after the replay and the final commit; the new D-15 rule |

## Gates

| Gate | Head | Result |
|------|------|--------|
| holds origin/develop | HEAD | develop `6bec6f9e` is an ancestor (checked after each rebase and before coverage) |
| D-28 merge `28afd524` and its 39 tests | `eedd1722` | ancestor; 39 passed, 0 failed |
| clippy (`scripts/safety/clippy.sh`, 1.100.0, `-D warnings`, reason rule) | `eedd1722` | `CLIPPY result=ok`, `UNSAFE files=38 tokens=184 result=ok`. The first run (on `05767bd5`) found one lint in a test doc; fixed in `6910732d` |
| `cargo check --workspace --all-targets` | `eedd1722` | exit 0 |
| loom (`scripts/safety/model.sh`) | `eedd1722` | `MODEL ok`: chunk-store 1, slicefs 15 (with the new `loom_close_runs_an_endless_item_behind_an_endless_head`) |
| time-inventory `--gate` | `eedd1722` | exit 0, `unclassified=0` |
| storage-inventory `--gate` | `eedd1722` | exit 0, `unclassified=0` |
| fault-ledger `--strict` | `eedd1722` | `LEDGER ok rows=22` |
| docs-check (selftest, pages, index, inbound, commands; make-notes self-test) | `eedd1722` | all ok |
| no `red until 71-`; no dependency change; limits; format 11 | `eedd1722` | 0 lines; unchanged; same; 11 |
| suites (`71-suites.sh`, 214 sets, one cargo per test target, each under `timeout 590`, cap 360 min) | `eedd1722` | `SUITES runs=214 failed=0`; 3658 passed, 0 failed, 33 ignored |
| Linux `run.sh all` (`SLICEFS_TARGET_VOL=slicefs-target-4026934643`) | `86793ce4` | 3852 passed, 0 failed, 33 ignored; mount scripts and quick-start ok; `exit=0` |
| coverage (`scripts/safety/coverage.sh`, floor 95.00) | `219e77dc` | 3716 tests passed; `COVERAGE tests workspace=95.59`; `COVERAGE floor=95.00 result=ok`; merged 95.60; `exit=0`; after it only `.planning` changed |

Logs: `71-15-gates.log`, `71-15-suites.log`, `71-15-linux.log`, `71-15-coverage.log`, `71-15-mutations.log`, `71-15-red-*.log`.

## Mutation tally

- This plan: X1-X13, each `RESULT X<n>: red` in `71-15-mutations.log` (13 of 13).
- M1-M47 of Plans 71-01 to 71-14: unchanged. 46 red, M31 equivalent (an `IndexStepFailed` has no source, so no error is both an index-step error and a busy error). M31 was run again on the final head: `RESULT M31-final-head: GREEN` (equivalent, as before). The decision "3 over 75" lives in `gc_with`; X11 swaps it there and is red.

## Deviations from Plan

1. **[Rule 1] The `root commit` cut livelock (WR-01) is a bug, not only a missing test.** Fixed by a reversible change of D-15 (see the decisions). Reported as an owner item below.
2. **[Rule 1] `seed` and `import` lost the busy type** (found by the WR-03 tests): the seed worker errors were text, and five import sites (scan, member data, tar view data, tar view finish, tree steps) were text. `TarError::Io` hid the store error from `is_busy_error`.
3. **[Rule 3] Two test seams (DI, default none):** `App::recovery_hook` (item 6 and the close of WR-02) and `SeedHooks::on_store` (seed and import). Both are `doc(hidden)` / test seams; `SeedHooks` is already the struct of the seed test seams.
4. **No command-level busy test for `store create`** (see the notes): a held disk blocks its own upload in the backend write; it has no slot wait to end busy.
5. **IN-03, IN-04, IN-05 not done** (see the table).
6. **Three rebases** during the plan (develop moved three times, docs and benchmark data only). The commit hashes of the earlier plans changed again.
7. **ROADMAP.md, REQUIREMENTS.md and STATE.md are not changed**, as the task says.

## Flakes and issues

- No flake in the suites, the Linux run or coverage. #864, #865, #866 and #867 did not show.
- No new GitHub issue: each defect that this plan found is fixed here.

## Owner questions

- **D-15 changed (reversible).** The cut of `root commit` still hands back at once at its first try. After each busy try, the next cut waits two times longer under the gate, from 50 ms up to 10 s. So a reader or a writer of the mount can wait up to 10 s behind a late try of a `root commit` on a store whose slots stay full. Keep this, or choose another bound?
- **Still open from earlier plans:** a typed busy field in `StopReport` (not built); the gc exit order 3 before 75; accept M31 as equivalent.

## Self-Check: PASSED

- The logs `71-15-gates.log`, `71-15-suites.log`, `71-15-linux.log`, `71-15-coverage.log`, `71-15-mutations.log` and `71-15-red-{cr01,cr02,wr01,wr02-close,wr03}.log` exist and have no home or tmp paths and no e-mail address (grep).
- Commits `3e53d476`, `3e3929da`, `445373d3`, `9f143f8d`, `6a1b46eb`, `23656594`, `1992d0a5`, `6910732d` are ancestors of HEAD.
- No mutation is left in the tree (`git status --porcelain -- crates` is empty).
