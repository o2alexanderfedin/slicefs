---
phase: 73-close-170-and-docs
plan: 06
subsystem: docs-and-evidence
tags: [doc-01, doc-02, doc-03, cond-01, issue-170, phase-close]

requires:
  - phase: 73-05
    provides: runs/s7-verdict.txt with COMMENT=allowed, 73-COND-01.md (not needed)
  - phase: 73-04
    provides: H = 02543a3bb278da39a2dbb8805be90eaee2e76dba, the final code head with all gates green
  - phase: 73-03
    provides: the mutation proof of the busy-mark consumers
  - phase: 73-02
    provides: 73-WAITS.md and the section "Waits under load" in docs/user/limits.md
provides:
  - "one af:plain comment on #170 with the S7 results on H; #170 stays open"
  - "73-170-comment.md, the exact body that was posted"
  - "REQUIREMENTS, ROADMAP, STATE and VALIDATION of Phase 73"
affects: [verify, ship]

actuals:
  tokens: 0
  tasks: 2
  commits: 1
plan_head_before: 530615484514873b135fd8376c9b60ddefcc3f28
plan_head_after: 9336ae73a011f660b6de8dfef9382f2e0f9574bb

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/73-170-comment.md
    - .planning/phases/73-close-170-and-docs/73-06-SUMMARY.md
  modified:
    - .planning/phases/73-close-170-and-docs/73-VALIDATION.md
    - .planning/REQUIREMENTS.md
    - .planning/ROADMAP.md
    - .planning/STATE.md

key-decisions:
  - "The #170 comment was posted once, after COMMENT=allowed; #170 was not closed"
  - "COND-01 is not needed (73-COND-01.md): no CreditGate code"

requirements-completed: [DOC-01, DOC-02, DOC-03]

completed: 2027-01-01
status: complete
---

# Phase 73 Plan 06: Close #170 and docs Summary

**The S7 results on H are on #170 in one comment (https://github.com/o2alexanderfedin/slicefs/issues/170#issuecomment-8283396556); #170 is still open for the owner. The branch `gsd/phase-73-close-170-docs` is pushed; no PR, no merge, no `safety.yml` run.**

`commits: 1` above is the comment commit (`9336ae73`, measured with `git rev-list --count` from `plan_head_before`). The commit that carries this summary and the planning records is on top of it, so `plan_head_after` names the comment commit.

## Requirements

- **DOC-01 (complete):** `FAST=PASS` (4 x 2048 MiB, exit 0, EIO 0, `flusher_errors` 0, `flusher_busy` 0, all busy counters 0, slowest write 11182 ms, slowest commit 18467 ms, peak RSS 239 of 320 MiB). `SLOW=PASS` (4 x 512 MiB on a 40 MiB/s device, exit 0, same zero counters, slowest write 8724 ms, slowest commit 13967 ms, peak RSS 247 of 320 MiB, probe limited 35.5 MB/s, control 148 and 250 MB/s). The comment on #170 holds H, the two commands and these lines. No REPRO line exists.
- **DOC-02 (complete):** `docs/user/limits.md`, section "Waits under load" (errno table, slow-link floor, seven ways out of a stuck store), through af:plain; the docs checks passed in 73-04.
- **DOC-03 (complete):** no `STORE_WAIT`, `S7_STORE_WAIT_MS` or `store_wait_ms` in crates, docs, scripts or .github (grep gate of 73-04). The property "an EIO with the busy mark never reaches a reply without a wait" is proven by mutation (73-03): 8 mutants red (M62 to M68, M68b), M69 equivalent, M66 guarded at integration level only (no unit test reaches the busy arm of `flush_step`). No new test was needed (D-13).
- **Criterion 4 (no finding):** `73-WAITS.md` lists 22 waits (W1 to W22) with 63 covering tests, none missing. No wait ends in EIO or `Busy` by a fixed time while the store makes progress, apart from two ruled exceptions, W12 `SLOT_YIELD` and W2 `THROTTLE_WAIT` (see the owner report).
- **COND-01 (not needed):** both runs are within the cap; `max_dirty_mib` is 66 and 66 against a ceiling of 152 (EVID-02 was 65). Decision in `73-COND-01.md`.

## Gate numbers (73-04, on H)

28 local gates PASS=28 FAIL=0; `run.sh all` exit 0 (217 `test result: ok` lines); coverage 3871 tests run and passed, `COVERAGE floor=95.00 result=ok`, tests-only workspace 95.61. No flake in 73-04. Crates, scripts and docs are unchanged after H.

## Owner report

- **STOP rule stricter than D-06.** The verdict rule of 73-05 adds the stall counters to D-01's `flusher_busy=0`: a stall counter above 0 holds the comment even with no EIO. It was not triggered; every counter is 0 in both runs.
- **73-05 probe method fault and fix.** The first two slow-disk holds failed the "control at least 2 x limited" rule (34.2 against 41.1 MB/s, then 35.3 against 39.1 MB/s at 40mb and 15.5 against 15.6 MB/s at 15mb). The probe wrote the control to the same file as the limited run, right after it, so the control followed the limit. A diagnostic hold proved it (control 151, limited 36.8, control 220 MB/s). The probe now writes a new file per step. The hold that counts used the plan limit of 40mb; the 15mb deviation from D-03 was never used in a run.
- **DOC-03 proof.** Proven as "EIO with the busy mark never reaches a reply without a wait" by mutation (73-03: 8 red, M69 equivalent because `slot_busy` already marks the thread, M66 guarded only at integration level, `store_busy_tests::a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again`). M67 survived the two tests that the research named and is red in wider existing tests.
- **SC4 owner question (W12 `SLOT_YIELD`).** SC4 says "no wait ends in EIO or `Busy` by a fixed time". Under a literal reading W12 (`SLOT_YIELD`, 10 s) and W2 (`THROTTLE_WAIT`, 200 ms) are fixed-time internal exits with no errno: `SLOT_YIELD` gives an internal `Busy` that the park tries again under `Stall`, `THROTTLE_WAIT` ends with the writer paying. Does the owner accept this wording of SC4, or must the criterion say "reaches the caller"?
- **New names of the by-hand script (test tooling, not product names):** `HARNESS_WRITE_BPS`, `HARNESS_THROTTLE_DEV`, `HARNESS_TMPDIR_VOL` of `scripts/docker-linux-test/run.sh harness`, and the container path `/s7tmp`. They are opt-in and not used in CI.
- **Owner options, not done in this phase:** a `slot_yields` key in `slicefs stats`; `WINDOW` as a process global.
- **Open state:** #170 stays open; the owner closes it after the merge. The fast run took 289.68 s against 122.42 s in EVID-02 at a host load of about 340; the cause of the slower commits (up to 18.5 s) is not known.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/limits.md | new section + changed Known issues | yes | ok |
| #170 comment | new | yes | n/a |

## Deviations from Plan

None. The comment passed the content gate (no home path, e-mail address or license word) and was posted once; no earlier #170 comment held H.

## Task Commits

1. Task 1, the comment: `9336ae73`
2. Task 2, this summary, REQUIREMENTS, ROADMAP, STATE, VALIDATION: the commit that carries this file

## Known Stubs

None.

## Self-Check: PASSED

- `73-170-comment.md` exists; the comment URL is recorded above; `gh issue view 170` shows state OPEN and exactly one comment with the first 12 characters of H.
- `git diff --quiet H HEAD -- crates scripts docs Cargo.lock` exits 0.
