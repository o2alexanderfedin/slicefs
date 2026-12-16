---
phase: 52-format-11-fixture-and-stability-promise
plan: 04
subsystem: docs
status: complete
tags: [store-format, stability, docs, v2.6.0]
requires:
  - 52-01 (fixture store-v11 with MANIFEST, SHA256SUMS, MAKE.md)
provides:
  - crates/slicefs/tests/fixtures/store-v11/README.md (what the fixture is, the rule)
  - "## Stability" in docs/design/store-format.md (anchor #stability)
  - the format-11 promise in README.md, docs/user/limits.md, docs/user/upgrade.md
affects: [README.md, docs/design/store-format.md, docs/design/tar-view.md, docs/user/limits.md, docs/user/upgrade.md, .planning/PROJECT.md]
tech-stack:
  added: []
  patterns: [draft copy + af:plain + docs-check same-facts per page]
key-files:
  created:
    - crates/slicefs/tests/fixtures/store-v11/README.md
  modified:
    - docs/design/store-format.md
    - docs/design/tar-view.md
    - README.md
    - docs/user/limits.md
    - docs/user/upgrade.md
    - .planning/PROJECT.md
decisions:
  - "Store format 11 frozen and the promise published (Phase 52, 2026-12-15): each later release reads a format-11 store made by v2.6.0 or converts it with a documented command"
  - "The Format policy bullet keeps the refusal of a newer format number (the old text said 'another format number')"
metrics:
  duration: 25m
  completed: 2026-12-15
actuals:
  tokens: 3100
  tasks: 2
  commits: 5
plan_head_before: 6692df53bb20dfe69b093e156e1a6e8f94426822
plan_head_after: 5cd8285bfd22de2b627f123d82881ff2bf7132e0
---

# Phase 52 Plan 04: The format-11 stability promise in the docs Summary

The fixture directory has a README with the rule, `docs/design/store-format.md` has a `## Stability` section (format 11 frozen, release `v2.6.0`, the promise, the rule, no promise to keep writing 11, link to the fixture README, the two checks), and the README, `limits.md`, `upgrade.md` and `tar-view.md` state the promise in place of the preview, can-change and wait-for-freeze text.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | `c15424d0` | docs(52-04): the fixture README and the Stability section of store format 11 |
| 2 | `c7a1d8e9` | docs(52-04): the format-11 promise in the README and the user pages |
| 2 | `cda4c4ef` | docs(52-04): decision row for the format-11 promise |
| docs | `f3434c7b` | docs(52-04): complete the format-11 stability promise plan |
| 1, 2 (review) | `5cd8285b` | docs(52-04): af:plain pass and the last not-released line |

`commits: 5` is `git rev-list --count 6692df53..5cd8285b`; it counts the first SUMMARY commit `f3434c7b` too, not the commit of this updated SUMMARY.

## Drafts and same-facts

The drafts are in `/private/tmp/claude-501/s/369519666953/scratchpad/52-04/`. Each draft is a copy after the content edit and before the af:plain pass. The new text was written in STE with the af:plain skill loaded; the pass then changed what the table says. `*.draft.md` is the first round (Tasks 1 and 2); `*.draft2.md` is the second round after the review fixes (commit `5cd8285b`). `same-facts` was run for each page against both drafts.

| page | draft | af:plain pass changed | same-facts |
|------|-------|-----------------------|------------|
| crates/slicefs/tests/fixtures/store-v11/README.md | fixture-README.draft.md | yes: 3 sentences (no -ing form, CI explained, one topic per sentence) | ok |
| docs/design/store-format.md | store-format.draft.md, store-format.draft2.md | yes: "PR" explained, fixture defined at first use, "in process" explained, "Do not make it again" | ok, ok |
| docs/design/tar-view.md | tar-view.draft.md, tar-view.draft2.md | round 2 only: one topic per sentence, "golden vectors" explained | ok, ok |
| README.md | README.draft.md, README.draft2.md | no: the hunk was already STE (draft equals final) | ok, ok |
| docs/user/limits.md | limits.draft.md, limits.draft2.md | no: the hunk was already STE (draft equals final) | ok, ok |
| docs/user/upgrade.md | upgrade.draft.md, upgrade.draft2.md | no: the hunk was already STE (draft equals final) | ok, ok |

## Checks

```
$ python3 -I scripts/docs-check.py pages README.md docs/design/store-format.md docs/design/tar-view.md docs/user/limits.md docs/user/upgrade.md crates/slicefs/tests/fixtures/store-v11/README.md
pages: ok
$ python3 -I scripts/docs-check.py inbound docs/design/store-format.md docs/user/limits.md docs/user/upgrade.md
inbound: ok
$ cargo test -p slicefs --test store_v11_fixture sha256sums_match_the_fixture
test sha256sums_match_the_fixture ... ok
```

Acceptance greps: `## Stability` at line 1689, `## Format policy` at 1709; `not frozen yet` 0, `After the format freeze` 0, `until the format freeze` (tar-view) 0; the history bullet `change is not the format freeze of #156` 1; `is a preview` and `store format can change` 0 in README.md and limits.md; `no backward compatibility` 0; `store-format.md#stability` README 1, limits 1, upgrade 1; `Pending (#156)` 0 and `Phase 52` 2 in PROJECT.md; no `/Users/` or `/home/` in the fixture README. `git status --porcelain crates/slicefs/tests/fixtures/store-v11` listed only `README.md` before the Task 1 commit. A wider grep of the five pages (`not released|unreleased|preview|freeze|frozen|backward|compat|still change|may change|can change|experimental`) found one more contradicting line: `docs/design/store-format.md:198` said "Format 11 is not released" (Phase 49 text); it is now history in the past tense. The other hits are the new frozen lines, the history bullet and the `compat` flag class. Outside the five pages, `README.md` and `docs/` hold no other preview, not-frozen or format-freeze text.

## af:plain

| file | kind | af:plain | same-facts |
|------|------|----------|------------|
| crates/slicefs/tests/fixtures/store-v11/README.md | new | yes | ok |
| README.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |
| docs/design/tar-view.md | changed | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/user/upgrade.md | changed | yes | ok |

## Deviations from Plan

**1. [Rule 1 - Bug] Format policy bullet keeps the newer-format refusal**
- **Found during:** Task 1 (d)
- **Issue:** the plan text for (d) names only the older format; the old bullet ("a store of another format number is refused") also covered a newer format, which the code still refuses (message M3).
- **Fix:** the bullet says an older format (10 or before) is refused with no migration tool, a newer format is also refused, and a later release reads format 11 or converts it (see Stability).

**2. Date of the decision row**
- The row uses 2026-12-15, the local date of the commit (`git log --format=%ad --date=short`); the UTC date at that time was already 2026-12-16 (52-01 uses UTC dates).

**3. [Rule 1 - Bug] "Format 11 is not released" in store-format.md**
- **Found during:** review after Task 2 (wider grep)
- **Issue:** line 198 (the Phase 49 lines) said in the present tense that format 11 is not released; this contradicts the Stability section. The plan did not list this line.
- **Fix:** "Format 11 was not released at that time, so the format number did not change."
- **Commit:** `5cd8285b`

**4. README and limits.md wording of the promise**
- The first wording "Release `v2.6.0` froze store format 11" made the release the actor of the freeze; the freeze is the Phase 52 decision. Both pages now say "Store format 11 is frozen", as the Stability section does. **Commit:** `5cd8285b`

**5. The fixture README links the Stability section**
- Not asked by the plan; the README states the same rule and points back to `docs/design/store-format.md#stability` with a relative link (`docs-check pages` resolves it).

STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (orchestrator instruction); FMT-02 and FMT-03 are not marked complete here.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/tests/fixtures/store-v11/README.md, docs/design/store-format.md (`## Stability`)
- FOUND commits (ancestors of HEAD): c15424d0, c7a1d8e9, cda4c4ef, f3434c7b, 5cd8285b
