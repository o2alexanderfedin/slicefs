---
phase: 72-pessimistic-step-fallback-655
plan: 10
subsystem: write-path
tags: [rebase, phase-71, stop, non-exhaustive, docs, gates]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "Plans 72-01 to 72-09 (the step fallback, the review fixes)"
  - phase: 71-busy-store-422
    provides: "MetaError::Busy, Tuning::slot_stall, the give-up state, OwnStall (merged into develop, #893)"
provides:
  - "Phase 72 on develop c4c6b90c (Phase 71 and #908 included), with the behavior and the tests of both phases"
  - "a busy metadata read of a write step sets the busy mark (MetaError::Busy)"
  - "a stop ends the slot wait of a locked fallback step at its next turn (storage_engine::StopEnds)"
  - "StepFallback and StepDecision are #[non_exhaustive]"
  - "an e2e test and the whats-new text of the unmount on a read error"
affects: [verify, ship]

tech-stack:
  added: []
  patterns:
    - "a thread scope (StopEnds, as HandBack and OwnStall) makes one caller's slot wait read the stop flag; the engine default (D-04) stays"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-10-PLAN.md
    - .planning/phases/72-pessimistic-step-fallback-655/72-10-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-10-mutations.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-10-gates.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-10-linux.log
  modified:
    - crates/storage-engine/src/stall.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs/src/step_policy.rs
    - crates/slicefs/src/config.rs
    - docs/releases/whats-new.md
    - docs/user/config.md

key-decisions:
  - "Rebase conflicts: both sides kept in every file; the four fns that are only in the old Phase 72 base were removed or renamed by Phase 71 on purpose"
  - "The stop rule is a thread scope that only Tries::fell_back enters: the unmount, the flusher and every other put keep D-04, and the stop exit marks no give-up and counts no slot_wait, so the unmount keeps its whole limit"
  - "A stopped locked step gives EIO (Error::Stopped maps to an I/O error in chunk-store, as the other stop exits of the write path)"

actuals:
  tokens: 12800    # chars/4 over the diff of crates and docs (51161 bytes)
  tasks: 6
  commits: 9       # MEASURED: git rev-list --count f459b339..HEAD after the commit of this file
plan_head_before: f459b3391101bbde73224af2368ef78ad645249f
plan_head_after: see the commit of this file (the head that was pushed)

duration: about 6 h (rebase and checks 1.5 h; code and tests 1.5 h; mutations 12 min; gates, Linux and coverage about 1.2 h at host load 45 to 110)
completed: 2026-12-31
status: complete
---

# Phase 72 Plan 10: Rebase onto Phase 71 and the three owner items Summary

**Phase 72 now sits on develop c4c6b90c (Phase 71 merged, #893, and #908). Both phases keep their behavior and tests. A busy metadata read now sets the busy mark (a gap of the rebase). A stop ends the slot wait of a locked fallback step at once, with no move of the clock, through the new `storage_engine::StopEnds` scope. `StepFallback` and `StepDecision` are `#[non_exhaustive]`. whats-new says that an unmount now fails on a read error of an open file's manifest, and an e2e test proves it. 9 of 9 mutations are red. The local gates pass 182 of 182. Linux `run.sh all` exits 0. Coverage is 95.71 (floor 95.00) on turn 2. Turn 1 failed one develop test under load; the facts are below.**

## Rebase

First onto develop cfd4533e (69 commits), then onto c4c6b90c (#908; 75 commits, no conflict). The pre-rebase head was c3a38bbf. The hashes in the 72-01 to 72-09 summaries are pre-rebase hashes.

| Commit | File | Conflict | Resolution |
|---|---|---|---|
| aab4bb3d (72-01) | `patient_wait_tests.rs` | Phase 71 made `rig()` call `rig_on(clock)`; Phase 72 added `rig_with(policy)` and tests at the end of the file | One chain: `rig` -> `rig_with(policy)` -> `rig_on_with(clock, policy)`; `rig_on(clock)` -> `rig_on_with(clock, None)`. Phase 71's tail kept, Phase 72's tests appended |
| 0fc724ee (72-07) | `patient_wait_tests.rs` | Phase 72 added `rig_tuned(policy, tuning)` | `rig_tuned` -> `rig_on_with(clock, policy, tuning)`; the store gets the clock of Phase 71 and the tuning of Phase 72 |
| a0730656 (72-02) | `app.rs` | `HostPlaces::recovery_hook` (71) and `step_policy` (72); the builder fields | Both trait methods, both impls, both builder fields (`recovery_hook`, `step_policy`) |
| a0730656 | `mount_target.rs` | `RecoverOpts::hook` (71) and `step_policy` (72) | Both fields, both set in `of_app` |
| a0730656 | `mount.rs` | Test literals of `RecoverOpts`; Phase 71 moved one test body into `rel02_run` | Phase 71's body kept; `step_policy` added to every `RecoverOpts` literal (also the two new ones of Phase 71) |
| c10fdd5a (72-05) | `stress_harness.rs` | `manual_app_of(m, &rig)` (71) and `let mut fs` (72) | `let mut fs = ... manual_app_of(m, &rig) ...`, then `set_step_policy` |
| 1ceb5222 (72-06), 1eece56b (72-09) | `whats-new.md` | Both added embedder lines | Both kept; the layout was fixed after the rebase (below) |
| 9c64f63d (72-09) | `app.rs` | Builder literal | `recovery_hook: None, step_policy: None, check_step_policy: true` |
| 1eece56b | `app.rs` | Doc of `step_policy` beside `recovery_hook` | Both; the 72-09 doc text |
| 7 commits | `.planning/STATE.md`, `ROADMAP.md`, `REQUIREMENTS.md` | Frontmatter and lists | Lists: a union; frontmatter: Phase 72. Then fixed by hand in 03da935b: STATE points at Phase 72 with the Phase 71 counts; doubled traceability and roadmap rows removed |

Checks after the rebase:
- No fn is lost. The union of the fn names of develop and of the pre-rebase head is in HEAD, except for 4 names that Phase 71 removed or renamed on develop on purpose (`release_request`, `release_write`, `eng01_a_flush_waits_past_the_stall_limit_for_its_uploads`, `e2e_eng03_a_release_on_a_mount_gets_no_hand_back_and_waits_while_uploads_end`).
- Git merged `filesystem.rs` silently. Review found one gap: `meta_read_err` of 72-09 marked only a busy `MetaError::Io`, not the `MetaError::Busy` of Phase 71. This is fixed with a red test (Task 1).
- The Phase 71 suites pass on the rebased code: upload_slots 56, store_shape 4, store_busy_tests 27, busy_exit_codes 7, crash_inproc 56.

## Results by item

| Item | Change | Red before | Mutation |
|---|---|---|---|
| Busy read mark | `meta_read_err` marks `MetaError::Busy` as `manifest_err` does | unit test red (no mark) | M54 red |
| Stop ends a locked step's slot wait | `storage_engine::StopEnds` (doc hidden thread scope); `slot_turn` gives `Stopped` in it when `store.stop` is set, before the stall check, with no `slot_wait` and no give-up mark; `Tries::fell_back` returns the scope and each of the 10 locked sites keeps it for its I/O. IN-06 doc updated | `review72_a_stop_ends_...`: the writer did not end in 10 s with the clock held (it waited for the stall limit) | M55, M55b, M56 (check without scope breaks D-04), M57 (scope dropped at once), M58 (stop exit counts and marks) red |
| `#[non_exhaustive]` | on `StepFallback` and `StepDecision`; doc tests: a match with `_` compiles, an exhaustive match is `compile_fail,E0004` | n/a (no behavior) | M59, M60 red (the compile_fail doc tests compile) |
| Unmount on a read error (e2e) | `review72_cr01_an_unmount_with_a_read_error_of_an_open_file_fails_and_keeps_the_file`. Facts: the final unit gives false; the report is not busy (exit code 1, not 75); the text names the inode and errno 5; no final commit; the write log and the lease stay; the next mount reads the old bytes | test of the 72-09 fix | M61 (72-09 `destroy_steps` fix reverted) red |
| Docs | whats-new: the step fallback item and the read-error fix item move into "changes since v2.9.2" (Phase 71 split the page). New: the stop rule, the unmount sentence, the embedder lines (`#[non_exhaustive]`, `StopEnds`). config.md: the exception to "the stop signal does not end the wait for a free upload slot", and the same rule in the `write.step_fallback` paragraph. Text through af:plain | n/a | n/a |

Tests by level: unit (`meta_read_err_tests`, `stop_ends_scopes_nest_...` in stall.rs, doc tests); integration (engine `eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule`, `eng01_the_stop_rule_ends_only_a_wait_and_ends_it_at_the_first_turn`; the D-04 control `eng01_the_slot_wait_does_not_end_at_the_stop_flag` stays green); regression and e2e on a mount (`review72_a_stop_ends_...`, `review72_cr01_an_unmount_...`, IN-06).

Not covered by a mount-level test: a store read that gives `MetaError::Busy` in a write step. A node read gives busy only when the store reports busy for a read. The unit test and M54 cover the mapping.

## Gate numbers

Code head: `2b24790a` (the later heads change only `.planning`). Base: develop `c4c6b90c`.

| Gate | Result | Log |
|---|---|---|
| Suite, one cargo per target under `timeout 590` (the 72-09 list plus `store_shape` and `busy_exit_codes`) | 166 test targets PASS; `slicefs --lib` 995, `slicefs --doc` 3 + 3 compile_fail, `step_fallback` 58, `lock_free_io` 33, `stress_harness` 14 (6 ignored by design), `upload_slots` 58, `storage-engine --lib` 166, `busy_exit_codes` 7, `crash_inproc` 56; no target over 400 s | 72-10-gates.log |
| `cargo check --workspace --all-targets` | ok | gates |
| clippy (`scripts/safety/clippy.sh`) | `CLIPPY os=Darwin toolchain=1.101.0 result=ok`, `UNSAFE files=38 tokens=184 result=ok` | gates |
| loom (`scripts/safety/model.sh`) | ok | gates |
| `time-inventory.sh --gate` | ok (`unclassified=0`, `fixed-wait=0`, `busy-wait=0`) | gates |
| `storage-inventory.sh --gate` | ok (`store-path=0 unclassified=0`) | gates |
| `fault-ledger.sh --strict` | `LEDGER ok rows=22 kept=20 retired=2 pending=0` | gates |
| docs-check `commands`, `selftest`, `pages`, `index`, `facts` x2; `make-notes.sh --self-test` | all ok | gates |
| Invariants | `Cargo.lock`, `Cargo.toml`s and the coverage floor are the same as on develop `c4c6b90c`; no crate outside `slicefs`, `slicefs-cli` and `storage-engine` changed | gates |
| Total | `PASS=182 FAIL=0` | gates |
| Linux `run.sh all`, under `/tmp/slicefs-linux-run.lock` (HEAD, PID, phase=72 in the lock, trap), `SLICEFS_TARGET_VOL=slicefs-target-4026934643`, after a touch of 436 files under `crates/` | exit 0; 224 cargo test results ok, 0 failed; `RESULT multi-mount: PASS`, `RESULT gc-cut: PASS`; quick-start 9 commands ok | 72-10-linux.log |
| Coverage (`scripts/safety/coverage.sh`) turn 1, under the lock | exit 100: 1 test failed (below), 1998 not run | 72-10-linux.log |
| Coverage turn 2, under the lock, after a new touch | 3854 tests passed; `COVERAGE tests workspace=95.71` (slicefs 95.02, slicefs-cli 94.89, storage-engine 96.57); `COVERAGE floor=95.00 result=ok` | 72-10-linux.log |
| Mutations | 9 of 9 red (M54 to M61 with M55b); phase total 65 red records | 72-10-mutations.log |

## Issues

Flake seen once (report it the same day):
- Test: `slicefs store_host::tests::the_gate_of_a_is_not_the_gate_of_b` (MULTI-02, a develop test; Phase 72 does not change it or the commit timer).
- Where: Linux coverage turn 1 (instrumented build, 32 tests in parallel), 2026-12-31T05:32Z. Host load averages were 45 to 92 at that time. The Linux `run.sh all` had just ended.
- Failure: `store_host.rs:2054:62: the timed commit of a is at its gate: Timeout`. The test waits 30 s of real time for `Pause::CommitGateWait` after `clock.advance(1200 ms)` starts on another thread. The commit log then shows `gate_wait_ms=0`. So the timed commit came to its gate only after the test dropped the gate on the panic. Before the gate, the commit runs `fs.content().sync()`, which waits for real upload I/O. The test took 92.5 s in all.
- Reruns: turn 2 of coverage passed all 3854 tests. On macOS, 14 of 14 passed (2.9 to 25.0 s each, at host load 50 to 110), and 3 of 3 passed with `--nocapture` (4.4 to 10.8 s). The 25 s run is close to the 30 s wait. The cause is the 30 s real-time wait in the test, not the code of this plan. This is the same class as #901.

## Deviations from Plan

1. **[Rule 1] `meta_read_err` and `MetaError::Busy`.** The rebase brought in Phase 71's typed busy error. 72-09's read-error mapping did not mark it as busy. Fixed with a red test (05f9b134).
2. **[Rule 3] A second rebase.** Develop moved to c4c6b90c (#908) during the work. The second rebase had no conflict, and all gates ran after it.
3. **[Rule 2] Home paths.** The 72-01 to 72-09 plans and logs held the worktree and home folders. They now hold `<worktree>` and `<home>` (6fc83891). Other phases on develop still hold such paths. This plan does not change them.

## Owner questions

- The public names of Phase 72 (unchanged; see 72-08-SUMMARY).
- The new doc-hidden engine item `storage_engine::StopEnds` (named in whats-new as not a stable API).

## Known Stubs

None.

## Threat Flags

None.

## Self-Check: PASSED

- Files: 72-10-PLAN.md, 72-10-SUMMARY.md, 72-10-tdd-red.log, 72-10-mutations.log, 72-10-gates.log, 72-10-linux.log exist.
- Commits 03da935b, 05f9b134, 91d598eb, 9cd31bc7, 16c5a740, 2b24790a, 32352ffe, 6fc83891 are ancestors of HEAD; develop c4c6b90c is an ancestor of HEAD.
- `git diff --quiet 2b24790a HEAD -- crates scripts docs Cargo.lock` exits 0: the gates, Linux and coverage ran on the code of `2b24790a`.
- 72-10-gates.log: `# end ... PASS=182 FAIL=0`; 72-10-mutations.log: 9 `RESULT ...: red`; 72-10-linux.log: `END run.sh all ... exit=0` and `COVERAGE floor=95.00 result=ok`.
