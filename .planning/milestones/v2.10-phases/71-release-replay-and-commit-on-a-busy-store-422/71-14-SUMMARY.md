---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 14
subsystem: final-gate
tags: [final-gate, sc7, coverage, linux, mutation-tally, rig-race, manual-clock]
status: complete
requires:
  - phase: 71-13
    provides: "the release note, the D-25 docs and the gc busy type"
provides:
  - "the final gate of Phase 71 on the rebased head (holds origin/develop 593aacc9)"
  - "a test fix for a rig race that 71-03 made possible (collect_index, Busy(60s) in the Linux run)"
affects: [phase-71-pr]
tech-stack:
  added: []
  patterns: ["a writer inside a ManualClock::drive closure uploads on its own thread (no clock wait for an untracked thread)"]
key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-red-collect.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-gates.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-linux.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-sc7-final.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-14-coverage.log
  modified:
    - crates/storage-engine/tests/collect_index.rs
key-decisions:
  - "The Busy(60s) of collect_index is a rig race of the test (71-03 made the flush wait a clock wait), not a product fault: fixed in the test (background_uploads = false for the hook writer), not in the engine"
  - "Upload threads stay off the ManualClock: the Turnstile tests hold uploads and move the clock to see Busy"
  - "M31 stays equivalent on the final head; the tally is 46 of M1-M47 red plus M31 equivalent with two red killing forms"
metrics:
  duration: "about 5 h (with the stop for the rebase)"
  completed: 2026-12-29
actuals:
  tokens: 167388    # chars/4 of git diff 45e0c03c..822ec192 (logs included; crates part 561)
  tasks: 4
  commits: 7
plan_head_before: 45e0c03c8abb4f12afc7195687293f4ce513037c
plan_head_after: 822ec192    # the summary commit; one later commit corrects this summary
---

# Phase 71 Plan 14: the final gate Summary

**The final gate of Phase 71 passes on the rebased head. It holds develop 593aacc9: 214 suite sets green, Linux `run.sh all` green, SC7 120/120, coverage 95.59 (floor 95.00). First, a test fix cures the Linux Busy(60s) of collect_index. Its cause is a ManualClock rig race that 71-03 made possible.**

## Task 0: the Busy(60s) of collect_index

- Failure (first Linux run, old head 4375b48b): `a_commit_between_the_key_list_and_the_pack_list_makes_no_build` gave `Err(Busy(60s))` at `w.publish(...)` in a 0.47 s run.
- The hypothesis (a flush wait counts its stall from an old progress time) is wrong. `Writer::flush_turn` makes its `Stall` at its own first turn, from its own `progress_at` snapshot. Each upload end adds 1 to `Store::progress`. The other Phase 71 waits also start at their own snapshot: the release gate wait (`gate_shared_bounded`, `Patience::start`), `Patience::restart` and `start_heedless`. `opener.rs` reads the count and the clock in two plain reads, but the phase did not change it.
- The cause: `round()` runs `collect` in `ManualClock::drive`. The hook writer puts 4 large blobs, and background upload threads write them. These threads are not threads of the clock. Since 71-03 the flush wait for sealed packs is a clock wait. So the pump of `drive` moves the clock (60 steps of 1 s) while the real upload runs. A slow upload (a loaded Linux container) gives Busy at `slot_stall`. On a real clock the result is correct.
- Proof: a 200 ms real sleep at the start of each background upload (an instrument, never committed). The test fails on the phase head and passes on develop 00e301e9 (scratch worktree, removed). With no instrument on macOS, 50 single runs and 30 whole-target runs show no failure.
- The sweep for the same class: a 30 ms instrument on every target that calls `drive`. That is all of storage-engine and chunk-store, then 24 more targets of slicefs, slicefs-cli and metadata. Only this test fails. The first list was cut by `head -40`; the second sweep corrected it (`ff5d219d` before the rebase, `e9bb365a` after).
- Fix (`13f6c5df`, test only): the hook writer uses `background_uploads = false`, so it uploads on the hook thread and the clock does not move during the hook. The hook also asserts that `ManualClock::stops()` did not change.
- Mutation X-hook-background: red only with the 200 ms instrument (Busy(60s)). With no instrument it passes 5 of 5, because the race needs a slow upload. Logs: `71-14-red-collect.log`, `71-14-mutations.log`.
- Phase 71 caused it (71-03). It is not on develop, so there is no issue.

## Gates (final head; logs in the phase dir)

| Gate | Head | Result |
|------|------|--------|
| Step 0: holds origin/develop | e9bb365a | 593aacc9 is an ancestor (also checked before coverage and at the end) |
| D-28 merge 28afd524 and its 39 tests | e9bb365a | ancestor; 39 passed, 0 failed |
| clippy (`scripts/safety/clippy.sh`, toolchain 1.100.0, `-D warnings`, reason rule) | e9bb365a | ok; UNSAFE files=38 tokens=184 ok |
| `cargo check --workspace --all-targets` | e9bb365a | exit 0 |
| loom models (`scripts/safety/model.sh`) | e9bb365a | MODEL ok |
| time / storage inventory, fault ledger | e9bb365a | all exit 0 (unclassified=0; LEDGER ok rows=22) |
| docs-check selftest, pages, index, facts (2), inbound, commands; make-notes self-test | e9bb365a | all ok (cases=108) |
| no `red until 71-` | e9bb365a | 0 lines |
| no dependency change, floor, limits, format 11 | e9bb365a | unchanged |
| Suites (`71-suites.sh`, one set per test target, wrapper `timeout 590 cargo`, cap 360 min) | e9bb365a | `SUITES runs=214 failed=0`; 3644 tests passed, 0 failed, 33 ignored; about 45 min |
| Linux `run.sh all` | e9bb365a | 3838 passed, 0 failed, 33 ignored; mount scripts and quick-start ok; `exit=0` |
| SC7 loop `71-sc7-loop.sh 120 6` | c52558d4 | `SC7 runs=120 failed_runs=0 g839_failures=0 other_failures=0 load=51.17/76.13` |
| Coverage `scripts/safety/coverage.sh` | 348e7ac0 (holds 593aacc9) | 3702 tests passed; `COVERAGE tests workspace=95.59`; `COVERAGE floor=95.00 result=ok`; merged 95.60; `exit=0`; after it only `.planning` changed |

Coverage per crate (tests): chunk-store 95.26, metadata 96.32, object-core 95.77, pools 99.21, prolly 97.69, slicefs 94.80, slicefs-cli 94.60, slicefs-traits 100.00, storage 97.88, storage-cli 90.27, storage-engine 96.52, storage-s3 91.77, fuse_callbacks 84.65.

## Mutation tally

46 of M1-M47 have a `RESULT M<n>: red` record (table under `# mutations` in `71-14-gates.log`). M31 is an equivalent mutant (71-12 deviation 9). I ran it again on the final head with the 71-13 test `gc_exit_code_of_a_busy_gc_round_is_75_and_3_after_a_failed_index_step`, and it is still not killed (3 passed). Its killing forms M31k1 and M31k2 are red in `71-12-mutations.log`. The plan check `-eq 47` gives 46.

## Deviations from Plan

1. **[Rule 1, Task 0] Rig race in collect_index (71-03 code, test fix).** See Task 0. Commits `13f6c5df`, `e9bb365a`.
2. **[Approved] Suites: one set per test target (214 sets: lib, doc, bin and each test target of all 15 packages, `crash_inproc` included), CARGO = `timeout 590 cargo`, cap 360 min (orchestrator answer).** The record is `SUITES runs=214 failed=0` and not `runs=6`.
3. **[Stop, answered] Develop moved during step 0** (5 commits, `docs/research` and `benchmarks` only). I stopped, and the orchestrator rebased to e9bb365a. Develop did not move again during the run (593aacc9 at the end).
4. **Linux ran `run.sh all`** (as the coordinator asked). It holds `run.sh test` and adds the mount scripts.
5. **The tally is 46, not 47** (M31 equivalent, see above). The plan verify (`-eq 47`) and its must-have fail; see Owner questions.
6. **Rule slips:** the bounded polls read the logs of background jobs (each poll ≤ 170 s), not only the exit notice. `cargo metadata` ran two times while the step 0 `cargo test` ran (read-only, no build). The loom models ran on toolchain 1.100.0, where the plan says `stable`.
7. **STATE.md, ROADMAP.md and REQUIREMENTS.md are not updated**, as for Plans 71-01 to 71-13 (the orchestrator does it).

## Limits of the Task 0 evidence

- The `stops()` assert of the hook has no red run: with the mutation and the instrument, the test fails at `publish().unwrap()` before the assert.
- The hypothesis is refuted by a read of `flush_turn` and `Core::upload`, not by a test. The unit test that the coordinator named (a ManualClock moved past `slot_stall` before the flush starts) was not written, because it cannot be red on this code.
- The sweep outside storage-engine and chunk-store covers the targets that call `drive`. Rigs that use only `advance` or `advance_until` in the other crates were not swept with the instrument.

## Flakes and issues

- The collect_index Busy(60s) was seen once (Linux). Cause found and fixed the same day (Task 0). No issue: develop does not have it.
- No other failure in the suites, Linux, SC7 or coverage. #864, #865, #866 and #867 did not show, so there are no new facts for them.

## Notes for the PR body

(a) **Requirements and tests.**
- REL-01 / SC1: a release on a busy store frees its handle once, replies at once and finishes in the park, in order per inode (`patient_wait_tests::rel01_*`, `retry::tests`).
- SC5: the gate wait of release and releasedir ends at the stall and at the stop (`patient_wait_tests::sc5_*`).
- REL-02 / SC2: replay waits while the store makes progress. With no progress it fails at the stall and keeps the log, and the next start reads full content (`mount::tests::rel02_*`, `replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits`).
- REL-03 / SC3: root commit, the commit after replay and the final commit retry outside the gate. With no progress they give `MetaError::Busy` (`patient_wait_tests::rel03_*`, `store_busy_tests ... gives_meta_error_busy`).
- SC4: a whole-commit retry after a made cut loses nothing (`crash_inproc commit_retry::`).
- SC6: the busy final commit of the stress harness ends (`stress_harness sc6_*`).
- SC7: the g839 loop is green, 120 runs at 6 in parallel, on the final head.

(b) **Owner answers as built.**
- Q1: `MetaError::Busy` and `#[non_exhaustive]`.
- Q2: exit code 75 (EX_TEMPFAIL) for a busy store.
- Q3: one engine-wide upload-wait bound. `Tuning::slot_stall` bounds every upload wait of the engine (put, the two flush waits). A wait gives `Busy` only when no upload of the store ends for the limit.

(c) **D-15:** zero (the cut of `root commit` hands back at once). Evidence (71-08): the sustained-writes test took 2 tries with 1 busy try in 3 of 3 runs, with a gate hold of 0 ms per try. With `SLOT_YIELD` (10 s) the first try held the gate for 5 s.

(d) **Other decisions.**
- A1: `MetaError::Busy` maps to errno `EIO`.
- Replay rules on top of PR #850: a busy truncate, write, size change and release wait. The `Write` open rule of `222152d3` stays (M35).
- A8: releasedir keeps its gate wait with the stall and the stop, then frees its handle with no gate.
- A9: `ctl::Outcome::Busy` ("busy") is an additive wire value, SCHEMA stays 1, rated costly.
- gc precedence: 1, 3, 75 (3 wins over 75, also across rounds).
- The final-failure record and the mount end carry the busy kind. `StopReport` keeps its v2.9.2 shape. A typed busy field there is an open owner question.

(e) **D-28 dependency:** PR #850, merge `28afd524` (an ancestor; 39 regression tests pass).

(f) **#842:** "Refs #842". PR #860 explains rows 2 and 3. Row 1 (`store_host` 30 s ctl limit) is not explained. Do not close it.

(g) **Mutations and coverage:** 46 of M1-M47 red, plus M31 equivalent with two red killing forms. Extra: X-hook-background. Local coverage 95.59 (tests) and 95.60 (merged); floor 95.00 ok.

(h) The Safety workflow on the PR did not run in this phase run. Its coverage job runs the same `scripts/safety/coverage.sh`. Its other jobs (kani, miri, tsan and others) are release gates.

End the PR body with: 🤖 Generated with [Claude Code](https://claude.com/claude-code)

This plan ran no `git push`, no `gh pr` and no `gh workflow run`. The orchestrator pushes once.

## Owner questions

- **The mutation gate gives 46, not 47.** M31 is equivalent (71-12), also on the final head. Accept M31 as equivalent with its two red killing forms, or change the plan check?
- **Guard test for the flush stall start?** A storage-engine unit test (ManualClock moved past `slot_stall` before the flush starts) would pass today. Add it as a guard? It changes `crates`, so every gate must run again.
- The open questions of earlier plans stay: a typed busy field in `StopReport` (71-09, 71-12), and gc exit order 3 before 75 (71-13).

## Self-Check: PASSED

The logs `71-14-gates.log`, `71-14-suites.log`, `71-14-linux.log`, `71-14-sc7-final.log`, `71-14-coverage.log`, `71-14-red-collect.log` and `71-14-mutations.log` exist and have no home or tmp paths and no e-mail address (grep of all 71-14 files; the only address is the trailer line in the PLAN). Commits `13f6c5df`, `e9bb365a`, `2323ffba`, `c52558d4`, `348e7ac0` and `c2a22e51` are ancestors of HEAD. No mutation and no instrument are left in the tree (`git status --porcelain -- crates` is empty).
