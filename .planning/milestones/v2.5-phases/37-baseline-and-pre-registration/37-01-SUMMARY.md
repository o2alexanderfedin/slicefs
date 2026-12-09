---
phase: 37-baseline-and-pre-registration
plan: 01
subsystem: testing
tags: [pre-registration, tolerance, noise-floor, bash, python-stdlib]

requires: []
provides:
  - "scripts/baseline/tolerance.py: the D11 no-bench-loss rule as code (spread, limits, host state, census) with a self-test"
  - "scripts/baseline/check-phase37.sh: eight phase checks with negative fixtures in --self-test"
  - "runs/c0.txt: start commit C0 and the product-code hash"
affects: [37-02, 37-03, 37-06, 37-07, 37-08, 37-09, 37-10, 38, 40, 44]

actuals:
  tokens: 14950
  tasks: 2
  commits: 2

plan_head_before: c1ff782376ef0b596046e8dba1b646fcd182a129
plan_head_after: 87843b82f55cf6a2f448f2157e44234aee3c561c

tech-stack:
  added: []
  patterns:
    - "rule as code, committed before the data (v2.3 Phase 25 precedent)"
    - "check script with a self-test that builds small git repos with good and bad fixtures"

key-files:
  created:
    - scripts/baseline/tolerance.py
    - scripts/baseline/check-phase37.sh
    - .planning/phases/37-baseline-and-pre-registration/runs/c0.txt
  modified: []

key-decisions:
  - "The limit is the base tolerance, or NOISE_FACTOR x N when N is larger than the base (literal D11); the research variant max(base, 2N) is left to the owner at the freeze (plan 37-09)"
  - "A cell is named <job>-<place> from the CSV columns, not from the file name"
  - "census first_start uses every row of the cell CSVs (warm-ups and failed attempts too), so no run of any kind can start before the rule is committed without being seen"
  - "compare needs both cache classes (10 warm and 5 cold final rows) on both sides, and a judged metric of the baseline in the candidate; otherwise exit 2"
  - "d_tail uses the denominator of the baseline median, and the same N as the median limit"

requirements-completed: [BASE-01, BASE-03]

coverage:
  - id: D1
    description: "tolerance.py holds the D11 constants, the spread and limit formulas, the host-state rule and the run census, and its self-test passes"
    requirement: "BASE-01"
    verification:
      - kind: unit
        ref: "python3 scripts/baseline/tolerance.py --self-test"
        status: pass
    human_judgment: false
  - id: D2
    description: "check-phase37.sh has the eight checks and its self-test proves that freeze, order, prereg, inventory, baseline, product, trailer and scripts each fail on a bad fixture"
    requirement: "BASE-03"
    verification:
      - kind: unit
        ref: "bash scripts/baseline/check-phase37.sh --self-test"
        status: pass
    human_judgment: false
  - id: D3
    description: "C0 and the product-code hash are recorded and the product and trailer checks pass"
    requirement: "BASE-03"
    verification:
      - kind: integration
        ref: "bash scripts/baseline/check-phase37.sh product trailer"
        status: pass
    human_judgment: false
  - id: D4
    description: "The owner must still read the rule at the freeze (plan 37-09), including the limit formula variant"
    verification: []
    human_judgment: true
    rationale: "The limit formula is a one-way rule that the owner approves at the freeze checkpoint"

duration: 55min
completed: 2026-12-02
status: complete
---

# Phase 37 Plan 01: Tolerance rule and phase checks Summary

**The D11 no-bench-loss rule is now code (median 2%, tail 5%, 2 x spread when larger, 10 warm and 5 cold runs, counts before CPU before wall) with a self-test, and a check script proves the order, freeze, product and trailer rules on good and bad fixtures; both are committed before any baseline run.**

## Performance

- **Duration:** 55 min
- **Tasks:** 2 (1 tracer, 1 auto)
- **Files created:** 3 (no product code changed)

## Accomplishments

- `scripts/baseline/tolerance.py` (Python 3.9, standard library only) with the constants of D11 and the host-state rule, the spread N = (max - min) / median, the one-sided tail, the limit rule, `read_rows`, `final_rows` (last attempt of a seq, rc 0 only, warm-up never used), `compare`, `census` and the `spread` report (plain lines and one markdown table). Its `--self-test` covers the 13 cases of the plan and more (loaded rows from raw columns, group order, info metrics, a missing candidate metric).
- `scripts/baseline/check-phase37.sh` with the checks `scripts`, `baseline`, `inventory`, `prereg`, `order`, `freeze`, `product`, `trailer`; modes `--quick`, named checks, and no argument (all, strict). A document with the line `<!-- p37:draft -->` is PENDING under `--quick` and FAIL when named.
- `--self-test` builds seven small git repos and runs about 70 cases. It proves that each check can fail: a frozen byte changed, a bad amendment heading (no date, no reason, wrong number, plain text), tolerance.py changed with no amendment, PREREG committed after or in the same commit as `labs/storage-lab`, a first run before the rule, a bad weights line, a missing constant or heading, a Tests cell with prose or an unknown test name, an unclassified prod file, a changed A/A block, an incomplete census, a wrong product code, a product change, a commit with no trailer, a broken shell script.
- `runs/c0.txt` records C0 (`c1ff782...`) and the product-code hash of `crates vendor Cargo.toml Cargo.lock`.

## Task Commits

1. **Task 1: C0 record, tolerance rule with self-test, first check run (tracer)** - `f381aa9` (feat)
2. **Task 2: document, order, freeze, product and trailer checks with negative fixtures** - `87843b8` (feat)

**Plan metadata:** the commit that holds this SUMMARY (docs: complete plan)

## Files Created/Modified

- `scripts/baseline/tolerance.py` - the rule, the reports, the census, the self-test
- `scripts/baseline/check-phase37.sh` - the phase checks and their self-test
- `.planning/phases/37-baseline-and-pre-registration/runs/c0.txt` - C0 and product_code

## Decisions Made

Reversible choices (decided here, recorded for the freeze review in plan 37-09):

- The limit is the literal D11 rule. The research variant max(base, 2N) differs only when base/2 < N <= base. It stays an owner item at the freeze.
- Cell names come from the `job` and `place` columns. The file name must still be `<cell>.csv` for the census and the `--dir` mode.
- `census first_start` takes the smallest `started_utc` of all rows, not only the final rows.
- `compare` is strict: both cache classes must be complete on both sides.
- `d_tail` is divided by the baseline median (the same denominator as `d_median`).
- Numbers in reports have four significant digits (`%.4g`), the same text on macOS and Linux.
- The self-test of `check-phase37.sh` is skipped inside its own fixtures (`P37_IN_SELFTEST`), so the `scripts` check cannot recurse.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing critical] first_start uses all rows**
- **Found during:** Task 1 (census)
- **Issue:** The plan says `first_start` is the smallest `started_utc` of the final rows. A warm-up or a failed attempt could then start before the rule is committed and the order check would not see it (threat T-37-01).
- **Fix:** `census` takes the smallest `started_utc` of every row of the cell CSVs.
- **Files modified:** scripts/baseline/tolerance.py
- **Verification:** self-test case 13 (`first_start` equals the warm-up start)
- **Committed in:** f381aa9

**2. [Rule 3 - Blocking] cmp -n replaced by head -c**
- **Found during:** Task 2 (freeze)
- **Issue:** Research suggests `cmp -n`; the option is not in every BSD `cmp`.
- **Fix:** The check cuts the current PREREG.md to the frozen size with `head -c` and compares the two files with `cmp -s`.
- **Files modified:** scripts/baseline/check-phase37.sh
- **Verification:** freeze fixtures (one changed byte, a text cut short)
- **Committed in:** 87843b8

**3. [Rule 3 - Blocking] Acceptance grep needs the literal text**
- **Found during:** Task 2 (acceptance criteria)
- **Issue:** `grep -c 'Amendment \[0-9\]'` finds no line, because the regex in the script is written as `Amendment ([0-9]+)`.
- **Fix:** A comment line that states the heading format as `## Amendment [0-9]+ - YYYY-MM-DD - reason`.
- **Files modified:** scripts/baseline/check-phase37.sh
- **Committed in:** 87843b8

**4. [Rule 2 - Missing critical] More negative fixtures than the plan lists**
- **Found during:** Task 2
- **Issue:** The plan lists fixtures for freeze, order, prereg and inventory. The truth "each check fails on a bad fixture" also needs baseline, product, trailer and scripts.
- **Fix:** Added fixtures for those checks. Six mutations of the script (prefix compare, ancestor test, weights test, amendment regex, A/A block compare, trailer test) were applied to copies; the self-test failed for each.
- **Files modified:** scripts/baseline/check-phase37.sh
- **Committed in:** 87843b8

**5. [Rule 3 - Process] No plan-head ledger file**
- **Found during:** Summary
- **Issue:** The ledger file of protocol 0c was not created before the first commit.
- **Fix:** `plan_head_before` is C0 (`c1ff782...`), which was HEAD before the first task commit; the count is measured with `git rev-list --count`.

---

**Total deviations:** 5 (2 Rule 2, 3 Rule 3/process). **Impact:** none on scope; the checks are stricter than the plan text.

## Issues Encountered

- The host load was 25 to 38 during the run. `check-phase37.sh --self-test` takes about 30 s and `--quick` about 32 s (it runs the script self-test). The VALIDATION estimate of 10 s for `--quick` is too low on a loaded host. A faster `--quick` is possible by skipping the script self-test there; this is left to the owner because the plan says the `scripts` check runs it.

## Known Stubs

None.

## Next Phase Readiness

Plans 37-02 (inventory script) and 37-03 (run drivers) can start. `check-phase37.sh inventory` expects the `file` and `switch` records and the Tests column in the format that plan 37-02 and 37-04 define. The freeze (plan 37-09) must pin the blob of `tolerance.py` and ask the owner about the limit formula variant.

## Self-Check: PASSED

- `scripts/baseline/tolerance.py`, `scripts/baseline/check-phase37.sh`, `runs/c0.txt` exist.
- Commits `f381aa9` and `87843b8` are in the history of HEAD.
- `python3 scripts/baseline/tolerance.py --self-test` prints `self-test ok`; `bash scripts/baseline/check-phase37.sh --self-test` prints `self-test ok`; `check-phase37.sh --quick` exits 0; `check-phase37.sh product trailer` exits 0.
- `git diff --name-only c1ff782..HEAD` lists only the three planned files.
