---
phase: 37-baseline-and-pre-registration
plan: 07
subsystem: testing
tags: [pre-registration, scoring, hard-gates, draft]
status: complete

requires:
  - phase: 37-01
    provides: "tolerance.py constants and check-phase37.sh prereg"
  - phase: 37-03
    provides: "run-all.sh cell list and run definitions"
  - phase: 37-05
    provides: "runs/boost-workload.txt"
provides:
  - "PREREG.md draft: criteria, weights, formulas, gates G1-G7, workloads, run counts, host-state, noise and tolerance rules, baseline of each gate, tie-break, amendment rule"
affects: [37-09, 37-10, 38, 40, 44]

actuals:
  tokens: 14000
  tasks: 2
  commits: 2

plan_head_before: be3d54ff67faa50ea2d0db12e0a793e2bd0680a5
plan_head_after: 82db49cb0ca0ea1e92e72653e61d40d251957bf5

key-files:
  created:
    - .planning/phases/37-baseline-and-pre-registration/PREREG.md
  modified: []

key-decisions:
  - "PREREG.md stays a DRAFT. No freeze and no PREREG.freeze (plan 37-09 needs the owner review)."
  - "The open items for the freeze review are in the Status section of the draft; plan 37-09 removes them when it freezes the text."
  - "BASE-03 is not marked complete: the requirement says frozen."

requirements-completed: []

coverage:
  - id: D1
    description: "PREREG.md has every heading, the weights line, the verbatim decisions, the nine constants of tolerance.py and the amendment rule; the prereg check passes"
    requirement: "BASE-03"
    verification:
      - kind: integration
        ref: "bash scripts/baseline/check-phase37.sh prereg"
        status: pass
    human_judgment: false
  - id: D2
    description: "Each criterion has a 0-100 formula over named outputs; gates G1-G7, the baseline of each gate and the tie-break are written"
    requirement: "BASE-03"
    verification: []
    human_judgment: true
    rationale: "The owner reads the formulas at the freeze (plan 37-09); the formulas are drafts"

duration: 30min
completed: 2026-12-03
---

# Phase 37 Plan 07: Pre-registration draft Summary

**PREREG.md is a complete draft. It has a 0-100 formula for each of the five criteria, the hard gates G1 to G7, the workloads, the run counts, the host-state, noise and tolerance rules, the baseline of each gate, and the tie-break. It is not frozen.**

## Accomplishments

- Task 1 (tracer): all 19 headings in the required order, the weights line, the quoted owner decisions (D1/D2, D4, D7, D12), the decisions D3, D5, D6, D8, D9, D10 and D11 quoted word for word from CONTEXT with their reversibility, the nine constants of tolerance.py as exact lines, and the amendment rule. The prereg check passed.
- Task 2: the formulas (R(v), Bench, Crash, NVMe N1 to N5, Backend, Code impact, Total), gates G1 to G7, product and lab workloads (the Boost workload from `runs/boost-workload.txt`: `skip_tree=0`, full pilot 242 s), run definitions, the host-state rule, the noise rule, the tolerance rule, the baseline of each gate (Phase 40 uses Candidate 0, Phase 44 uses BASELINE.md), the tie-break (1.0 point) and the decision inputs. The prereg check passes.
- The pilot facts of plan 37-06 are in the draft only as numbers for the open items (loaded rows, load values, the failed coverage test) and as the 8.9 hour estimate in the run counts.

## Task Commits

1. **Task 1 (tracer): skeleton** - `1da37e1`
2. **Task 2: full draft** - `82db49c`

## Open items for the freeze review

They are at the top of PREREG.md (Status section). Plan 37-09 shows them to the owner.

1. Host window: quiet window or loaded host. There is no answer, and `runs/window.txt` does not exist. The pilot had 32 of 36 rows loaded (median host load1 36.56 against 8.0; median VM load1 48.65 against 2.0).
2. Limit formula as worded in D11 (what tolerance.py does) against max(base, 2 x N). The two differ for N from 1% to 2% (median) and from 2.5% to 5% (tail).
3. The tail limit (5%) is smaller than the median limit (2 x N) when N is above 2.5% and up to 5%.
4. The census first_start uses all rows, with warm-ups and failed attempts.
5. The score formulas are drafts that this plan wrote.
6. Failed runs: `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` failed in 4 of 6 coverage-linux pilot runs on the loaded host. The draft does not say how the baseline treats a run that stays failed (the census is then incomplete).
7. Added by this plan: tolerance.py compare needs warm and cold classes in every row, so W1, W3 and W4 get a cold class (a run after a cache drop) in the draft.
8. Added by this plan: the item count of "verify a store" in N1 is the object count of the W1 store; the research does not name it.

## Decisions Made

- The open-item list is in the Status section, because the plan has no review-list heading and the document must end with `## Amendments`.
- The quoted decision texts are copied by script from CONTEXT and REQUIREMENTS, so they are word for word. Their own wording (including `-ing` forms) is not changed.
- The runs/window.txt rule is written as a rule only. The draft does not say that the owner accepted a loaded host.

## Deviations from Plan

### Auto-fixed Issues

None. The plan was executed as written.

### Process deviations

- **BASE-03 not marked complete.** The plan lists `requirements: [BASE-03]`, but the requirement says "frozen". The draft is not frozen, so `requirements.mark-complete` was not run. Plan 37-09 freezes the text.
- **Two items added to the open list** (items 7 and 8 above). Each is a place where the plan text is not enough to compute the score or to run `tolerance.py compare`. The formulas were written as the plan gives them and the gap is an open item.

## Issues Encountered

None.

## Known Stubs

None. The draft has no placeholder text; the prereg check passes.

## Threat Flags

None. The task wrote one text document. No home or user path is in the file.

## Next Phase Readiness

Plan 37-09 shows the draft and the open items to the owner and freezes the text after the owner answer. Plan 37-06 is paused at the owner checkpoint (quiet window or loaded host) and was not touched.

## Self-Check: PASSED

- `.planning/phases/37-baseline-and-pre-registration/PREREG.md` exists.
- Commits `1da37e1` and `82db49c` are in the history of HEAD.
- `check-phase37.sh prereg trailer` print PASS; no `/Users/` or `/home/` text and no word "placeholder" in PREREG.md; nothing under `runs/` changed.
