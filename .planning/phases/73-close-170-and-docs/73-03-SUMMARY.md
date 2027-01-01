---
phase: 73-close-170-and-docs
plan: 03
subsystem: testing
tags: [mutation-check, busy-mark, store-busy, write-path, doc-03]

requires:
  - phase: 73-01
    provides: renamed test constants (RIG_HAND_BACK, HAND_BACK) and the code head the mutants ran on
provides:
  - 73-03-mutations.log, the records of 11 mutants of the consumers of the busy mark (M62 to M69, M68b and three wider reruns)
  - the test that guards each consumer, each proven red by a mutant
affects: [73-06 (summary of the phase, DOC-03), 73-04 (no code change, gates are unaffected)]

actuals:
  tokens: 6300
  tasks: 3
  commits: 2
plan_head_before: b8b2fa39c7f67a88a0e854415312fee25496ff2e
plan_head_after: 11b3838cb63fc827c4268d2d783318f487baad3a

tech-stack:
  added: []
  patterns: ["one mutant per consumer, applied to a committed file, one test target per run, restored with git checkout"]

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/73-03-mutations.log
  modified: []

key-decisions:
  - "No new test: every consumer of the busy mark has an existing test that turns red when that consumer maps busy to EIO (D-13)"
  - "M67 survived the two tests that the research named, and is red in existing tests that the research did not name; the log names them"

requirements-completed: [DOC-03]

duration: 75min
completed: 2027-01-01
status: complete
---

# Phase 73 Plan 03: Mutation proof of the busy-mark consumers Summary

**Eight mutants of the consumers of the busy mark are red (M62 to M68 and M68b), one is equivalent (M69), and one has no unit test (M66); no code or test changed, because an existing test is red for each consumer (D-13).**

## What was run

All 11 named tests pass on BASE (code head `b8b2fa39`, which is 73-01 plus the 73-02 docs). Each mutant was applied to a committed file, its tests ran, and the file was restored with `git checkout -- <file>`. `git status --short -- crates` is empty after each restore and now.

| Mutant | Consumer | Red in (the FAILED line is in the log) |
|---|---|---|
| M62 | `retry_busy_with`, blocking retry | unit `handlers::tests::a_busy_store_makes_a_flush_try_again_and_a_real_error_does_not`; integration `store_busy_tests::a_write_waits_for_a_busy_store_and_succeeds` (errno 5), `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end` |
| M63 | `Req::attempt`, parked retry | unit `retry::tests::a_parked_flush_completes_once`; e2e `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back`; integration `patient_waits::a_parked_write_waits_while_real_uploads_end` |
| M64 | `retry_or_park`, first attempt of a park | unit `retry::tests::a_busy_first_attempt_parks_with_the_deadline_of_the_request`; integration `patient_waits::a_parked_write_waits_while_real_uploads_end` |
| M65 | release attempt | unit `rel01_a_release_on_a_busy_store_frees_its_handle_once_and_finishes_later`; e2e `e2e_eng03_a_release_on_a_mount_hands_back_parks_and_reads_back` |
| M66 | `flush_step` busy arm | integration `store_busy_tests::a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again` |
| M67 | `is_store_busy` | see below |
| M68 | `slot_busy` mark | unit `chunk-store store_busy_tests::a_store_wait_timeout_sets_the_busy_mark_for_any_error_type` |
| M68b | both marks removed | integration `store_busy_tests::a_write_waits_for_a_busy_store_and_succeeds` (errno 5) |
| M69 | `note_store_busy` in `stream_step_in` | survived (equivalent, below) |

## Findings for the owner

- **M67 survived the two tests that the research named** (the chunk-store unit test and the write test), because `slot_busy` sets the mark itself and neither test reads `is_store_busy`. A wider run of existing tests is red: chunk-store `a_hand_back_busy_error_has_no_stall_limit` and `the_busy_text_tells_the_stall_from_the_hand_back`, four metadata `busy_map_tests`, 72 slicefs lib tests (`mount::tests`, `patient_wait_tests`, `rehash::tests`) and 16 `store_busy_tests` (among them the flusher test). So `is_store_busy` is guarded; the research table named the wrong tests for it. Recorded as `RESULT M67: red` with the list.
- **M69 is redundant, not a bug.** The stream step runs on the thread that made the busy error, and `slot_busy` already marked that thread. The whole slicefs lib (995 tests) and both integration targets stay green with the line removed (M69b). A test would need a busy error built with `chunk_store::test_busy_error` (it sets no mark) injected into `stream_step_in`. The plan says to record it as equivalent and add no test; I did not add one.
- **Level gap at M66:** no unit test reaches the busy arm of `flush_step`. The whole slicefs lib (995 tests) stays green with the arm removed (M66b). `FlushStep::Busy` is built once (`filesystem.rs`) and read once (`flusher.rs`). The integration test is the only guard.
- M68 did not survive as the research expected: the chunk-store unit test is red, so the source mark is pinned at unit level.
- `patient_waits::a_blocking_write_retry_waits_while_real_uploads_end` under M62 fails at its own guard ("no write met a busy store: the test did not run the case"), not at an errno. It is still a FAILED line of the named test.

## Task Commits

1. Task 1 (BASE and M62): `4bad2970`
2. Tasks 2 and 3 (M63 to M69, M68b, the wider reruns M67b, M69b, M66b, and the totals): `11b3838c`. One commit, because both tasks change only the log and no test was added.

## Deviations from Plan

- **[Rule 3 - Blocking]** Tasks 2 and 3 share one commit (see above); Task 3 only adds the totals and the `NO SURVIVOR` line.
- Three extra runs beyond the plan (M67b, M69b, M66b) on wider test sets, to settle whether a survivor of the named tests is a survivor of all tests. They are in the log and changed no code.

No code or test file changed. No new public name. No flake seen: every named test passed on BASE and again on the restored code (`store_busy_tests` 27 passed, the handlers unit test 1 passed). No possible bug.

## Known Stubs

None.

## Self-Check: PASSED

- `73-03-mutations.log` exists; `RESULT M62` to `M67` and `M68b` are `red`; the totals line is present.
- `git status --short -- crates` is empty.
- Commits `4bad2970` and `11b3838c` are in the history.
