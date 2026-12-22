---
phase: 59-user-guide
plan: 04
subsystem: docs
tags: [user-guide, index, readme, docs-check, ci, guide-05]
status: complete

requires:
  - phase: 59-01
    provides: "docs-check.py commands mode, commands.md, the CI docs step"
  - phase: 59-02
    provides: "docs/user/quick-start.md"
  - phase: 59-03
    provides: "docs/user/troubleshooting.md, docs/user/reporting-bugs.md"
provides:
  - "scripts/docs-check.py mode `index` and its selftest cases"
  - "docs/user/README.md: the guide index with all 13 pages"
  - "README.md: guide and quick start link near the top, Quick start and Commands links, a Report a bug section, four new pages in Documentation"
  - ".github/ISSUE_TEMPLATE/bug_report.yml: link to reporting-bugs.md"
  - "the af:plain table of the whole phase"
affects: [60, 61]

actuals:
  tokens: 3200
  tasks: 2
  commits: 2

plan_head_before: ddfbaebe435fc7ebbdc6013c688499180240ce90
plan_head_after: a551af761d7a6f0e2f47b98bb709b7d4e8df9618

tech-stack:
  added: []
  patterns: ["a CI rule that keeps the guide index complete"]

key-files:
  created: []
  modified:
    - scripts/docs-check.py
    - .github/workflows/ci.yml
    - docs/user/README.md
    - README.md
    - docs/user/commands.md
    - .github/ISSUE_TEMPLATE/bug_report.yml

key-decisions:
  - "Index rule (PD-12): the `## The pages` section of docs/user/README.md links only existing pages, lists every docs/user/*.md other than README.md, and README.md links docs/user/README.md; CI runs it in the docs step"
  - "README keeps its overview and links to the guide (PD-13, #164)"
  - "The bug form links reporting-bugs.md with an absolute main-branch URL; it goes live with the release merge (PD-14)"

requirements-completed: [GUIDE-05]

duration: ~20min
completed: 2026-12-19
---

# Phase 59 Plan 04: Guide index and README links Summary

**`docs-check.py index` keeps the guide index complete (every docs/user page listed, every listed page present, README.md links the index) and runs in the macos CI docs step; the index lists all 13 pages, and README.md, the bug report form and commands.md link the new pages, including a "Report a bug" section.**

## Performance

- Tasks: 2 (Task 1 tracer, Task 2 auto)
- Commits: 2
- Files: 6 changed

## Accomplishments

- `check_index(root)` with the three rules of PD-12, built on the existing `links` and `resolve` helpers; selftest cases: a good index, a listed page that is not there, a page that is not listed (a link outside the table does not count), a README.md with no link to docs/user/README.md.
- docs/user/README.md: rows for Quick start (after Install), SliceFS commands (after This page), Troubleshooting and Report a bug (at the end). The index lists 13 pages (12 links and This page).
- ci.yml: `python3 -I scripts/docs-check.py index` after the pages line of the docs step. The step now runs: `cargo build -q -p slicefs-cli`, `selftest`, `pages docs/user/*.md README.md`, `index`, `facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`, `commands target/debug/slicefs`.
- README.md: a line after the first paragraph (user guide and quick start), a sentence in `## Quick start` (docs/user/quick-start.md) and in `## Commands` (docs/user/commands.md), four new entries in the user pages list of `## Documentation`, and a `## Report a bug` section before `## License`.
- bug_report.yml: one intro sentence with https://github.com/o2alexanderfedin/slicefs/blob/main/docs/user/reporting-bugs.md (YAML parses).
- commands.md: intro links to quick-start.md, troubleshooting.md and reporting-bugs.md; the generated block did not change (`commands: ok` after a fresh build).

## Check outputs

```text
SELFTEST ok
index: ok
pages: ok            (docs/user/*.md README.md)
yaml ok              (ci.yml and bug_report.yml)
commands: ok
facts: ok            (troubleshooting.facts)
```

Negative index runs in a scratch copy of README.md and docs/user:

```text
# the Troubleshooting row removed from the table
FAIL docs/user/troubleshooting.md is not in the pages table of docs/user/README.md
index: FAILED (1)
exit=1
# scrub.md renamed to scrub-check.md
FAIL docs/user/README.md: the pages table links scrub.md, which is not there
FAIL docs/user/scrub-check.md is not in the pages table of docs/user/README.md
index: FAILED (2)
exit=1
```

Acceptance greps: `def check_index` 1; `docs-check.py index` in ci.yml 1; `(quick-start.md)`, `(commands.md)`, `(troubleshooting.md)`, `(reporting-bugs.md)` in docs/user/README.md 1 each; in README.md `docs/user/reporting-bugs.md` 2, `Report a bug` 1, `docs/user/quick-start.md` 3, `docs/user/commands.md` 2, `docs/user/troubleshooting.md` 1; `reporting-bugs.md` in bug_report.yml 1.

Same-facts (draft against af:plain result): the four index rows (draft table against the final table and against the extract of the page) `same-facts: ok`, `same-facts: ok`; the new README.md lines (extracts) `same-facts: ok`; the bug form sentence `same-facts: ok`; the commands.md link lines `same-facts: ok`.

Branch-wide summary check: `python3 -I scripts/docs-check.py summary .planning/phases/59-user-guide/59-04-SUMMARY.md origin/develop HEAD` prints `summary: ok`.

## af:plain

The table of the whole phase (every page changed in origin/develop...HEAD).

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | new (59-01); intro links (59-04) | yes | ok |
| docs/user/quick-start.md | new (59-02) | yes | ok |
| docs/user/troubleshooting.md | new (59-03) | yes | ok |
| docs/user/reporting-bugs.md | new (59-03) | yes | ok |
| docs/user/config.md | changed bullet (59-03) | yes | ok |
| docs/user/README.md | four index rows (59-04) | yes | ok |
| README.md | links and Report a bug section (59-04) | yes | ok |

The generated block of commands.md is program output and was not rewritten. docs/user/troubleshooting.facts is a fact table (not a page; its name does not end in `.md`), so the summary rule does not list it.

## Issues

The phase PR closes #164 (the user guide) and #160 (its docs part: reporting-bugs.md and the README "Report a bug" link; the `slicefs report` command and the issue forms came in Phase 58).

## Deviations from Plan

- **Tokens:** the plan estimated 60000; the realized diff is about 12800 characters (about 3200 tokens).
- The README.md had to be restored once from HEAD with `git checkout -- README.md` during the edit: a scratch script opened README.md for write before it read the file, so the file was empty when the script read it and the first assertion stopped it. The final edit was made from the HEAD text; `git diff` showed only the planned 14 added lines.
- Release scripts: `bash scripts/release/selftest.sh` (it reads ci.yml and README.md) passed after the plan: `SELFTEST ok files=28`.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: scripts/docs-check.py, docs/user/README.md, README.md, docs/user/commands.md, .github/ISSUE_TEMPLATE/bug_report.yml, .github/workflows/ci.yml
- FOUND: a70087a2, a551af76 (ancestors of HEAD)
