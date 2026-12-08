---
phase: 42-reference-s3-backend
plan: 02
subsystem: storage-s3
status: complete
tags: [s3, verification, ci, gc, collector]
requires: [42-01]
provides:
  - "42-VERIFICATION.md: the evidence of S3-01 to S3-04, INT-06 and INT-07 on S3, with run 47951775500 and two runs by hand at develop 1b8fb218"
  - "S3-04 with the new words of the owner (the engine collector protocol)"
affects: [S3-01, S3-02, S3-03, S3-04]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/42-reference-s3-backend/42-VERIFICATION.md
    - .planning/phases/42-reference-s3-backend/42-02-SUMMARY.md
  modified:
    - .planning/REQUIREMENTS.md
    - .planning/ROADMAP.md
    - .planning/STATE.md
    - .planning/state.json
    - .planning/phases/42-reference-s3-backend/42-CONTEXT.md
    - docs/design/storage-backends.md
key-decisions:
  - "S3-04 has new words (owner, 2026-12-07): GC on S3 uses the engine collector protocol (condemn, wait for each writer lease, wait grace, delete); RetireList is not part of S3-04."
  - "The 'on main' part of S3-02 is pending to the owner's release merge, not a blocker (owner, 2026-12-07); S3-01 to S3-04 are Complete."
requirements-completed: [S3-01, S3-02, S3-03, S3-04]
metrics:
  duration: "about 45 min"
  completed: 2026-12-08
actuals:
  tokens: 9000
  tasks: 3
  commits: 2
plan_head_before: 1b8fb21836a05bbf766b8014e39ef821174ab91a
plan_head_after: 9397b36598d9ccb27f04e7455c665528b25b85e4
---

# Phase 42 Plan 02: S3 runs of the current code and the Phase 42 evidence Summary

Run 47951775500 of `storage-s3.yml` on develop `1b8fb218` and two runs by hand on VersityGW 1.11.0 and RustFS 1.0.7 pass, with test counts that are not zero. `42-VERIFICATION.md` records each Phase 42 criterion with file:line, tests and run ids. S3-04 has the new words of the owner.

## Task 1: one S3 run of the current develop

- Precondition: `git grep -c "fn a_parked_writer_loses_nothing" origin/develop -- crates/storage-s3/tests/emulator.rs` printed 1.
- `gh workflow run storage-s3.yml --ref develop`: run 47951775500 at `1b8fb218`. All four jobs passed (S3 backend on each server, two machines on each server).
- Counts on each server: `emulator` 5 passed (with `a_parked_writer_loses_nothing`), `emulator_memory` 1, `processes` 1, `s3_front_tests` 4 (1 filtered: the 1 GiB test).
- `scripts/storage-s3/check-daemon.sh` at `1b8fb218`: `DAEMON ok`.

## Task 2: by hand on both servers

`scripts/storage-s3/emulator.sh test versitygw rustfs` at `1b8fb218`, in Docker: exit 0, `S3 versitygw: PASS`, `S3 rustfs: PASS`, the same counts as CI. `FRONTMEM s3 total_mib=64 ... grew_mib=3` (VersityGW) and `grew_mib=2` (RustFS). The script made and removed its own containers. After the run, no `slicefs-storage-s3-*` container was left.

## Task 3: 42-VERIFICATION.md, the owner answer, the run on main

- `42-VERIFICATION.md` has one row for each item of `42-GAPS.md`, with citations checked again at `1b8fb218`, and the runs 47951775500, 47898561866 and 47736929281.
- Owner answer (2026-12-07): change the text of S3-04. The new text is in `.planning/REQUIREMENTS.md`, and the decision is in `42-CONTEXT.md`. The ROADMAP (list line, criterion 4, research flag) and `docs/design/storage-backends.md` (a paragraph in "Retire, then purge": the product GC, also on S3, is the engine collector) use the same words.
- The "on main" part waits for the first push run of `storage-s3.yml` on `main` after the release merge of the owner. It is recorded as pending to that release, not as a blocker.

## Deviations from Plan

1. **[Orchestrator] The checkpoint of Task 3 was already answered.** The owner answer on S3-04 came with the task (reword). So the plan did not stop at the checkpoint.
2. **[Orchestrator] Planning files changed.** Plan rule 1 forbids changes to STATE.md, ROADMAP.md and REQUIREMENTS.md. The orchestrator asked for the reword, the requirement marks and the phase close. So these files changed.
3. **[Orchestrator] S3-02 is Complete before the run on main.** The plan said that S3-02 stays Pending until the run on `main` is green. The owner said to record that run as pending to the release, not as a blocker. So S3-01 to S3-04 are Complete, and `42-VERIFICATION.md` keeps the step for the run on `main`.
4. **[Orchestrator] Branch name and no merge.** The branch is `docs/42-02-verify` (the plan said `docs/42-02-verification`). The PR is not merged. The per-agent branch check of the commit protocol does not accept this name; only the check for a protected branch ran.
5. **[Rule 1] `phase complete 42` chose Phase 37 as the next phase.** The tool takes the first open phase in ROADMAP order (Phase 37 is still open). STATE.md (frontmatter, Current focus, Current Position, Session, Operator Next Steps) and the `next.reason` of `state.json` were set by hand to Phase 42.1. `state load` now reports `current_phase: "42.1"`. A later tool run can set Phase 37 again; check STATE.md after the next `phase complete` or `state` command.
6. **The two hand runs were one call.** `emulator.sh test versitygw rustfs` runs both servers one after the other, with a timeout of 3600 s, in the background. The plan named two calls.

## Deferred Issues

- Each two-machine job printed a warning at the save of the build cache (`/usr/bin/tar` exit code 2). The jobs are green. It does not change a test result.

## Known Stubs

None.

## Commits

- `ccbbaea9` docs(42-02): new words of S3-04: the engine collector protocol
- `9397b365` docs(42-02): Phase 42 evidence: S3 run 47951775500 and runs by hand
- The last commit of the branch closes the phase (REQUIREMENTS, ROADMAP, STATE). It is not in `commits: 2` above (measured before it, from `plan_head_before`).

## Self-Check: PASSED

- `42-VERIFICATION.md` and `42-02-SUMMARY.md` exist.
- Commits `ccbbaea9` and `9397b365` are on the branch.
- `grep -c 47736929281 42-VERIFICATION.md` prints 3; `grep -c "S3-0[1-4]" 42-VERIFICATION.md` prints 6.
