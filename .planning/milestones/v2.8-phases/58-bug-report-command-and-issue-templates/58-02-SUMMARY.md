---
phase: 58-bug-report-command-and-issue-templates
plan: 02
subsystem: github
tags: [issue-forms, bug-report, feature-request, rpt-03]

requires:
  - phase: 58-01
    provides: "the `slicefs report <store>` command that the bug form asks for"
provides:
  - ".github/ISSUE_TEMPLATE/bug_report.yml: report output, steps, expected and actual result (required), optional logs, a required privacy checkbox"
  - ".github/ISSUE_TEMPLATE/feature_request.yml: problem and proposal (required), other ways and context (optional)"
affects: [59]

actuals:
  tokens: 800
  tasks: 2
  commits: 2

plan_head_before: 9648d9bc75bc34ef047753bbd712dcea4e625fe4
plan_head_after: 586e6eca415ea79edc704adab3e4c36d3cb7c9c8

tech-stack:
  added: []
  patterns: ["GitHub issue forms (YAML) with required fields and `render: text` for pasted output"]

key-files:
  created:
    - .github/ISSUE_TEMPLATE/bug_report.yml
    - .github/ISSUE_TEMPLATE/feature_request.yml
  modified: []

key-decisions:
  - "No config.yml: blank issues stay allowed (for questions), and there is no contact link."
  - "The forms link no page: docs/user/reporting-bugs.md comes in Phase 59."
  - "Field labels are plain text (GitHub shows no Markdown in a label), so the label says `Output of slicefs report` with no backticks; the descriptions keep the commands in backticks."

requirements-completed: [RPT-03]

coverage:
  - id: D1
    description: "The bug form asks for the report output, the steps, the expected and the actual result, each required"
    requirement: RPT-03
    verification:
      - kind: other
        ref: "ruby YAML structural check of 58-02 Task 1 (prints ok)"
        status: pass
    human_judgment: false
  - id: D2
    description: "The feature form asks for the problem and the proposal, each required"
    requirement: RPT-03
    verification:
      - kind: other
        ref: "ruby YAML structural check of 58-02 Task 2 (prints ok)"
        status: pass
    human_judgment: false
  - id: D3
    description: "The forms render on GitHub as forms"
    verification: []
    human_judgment: true
    rationale: "GitHub shows issue forms only from the default branch (main); before the release merge only the structure can be checked"

duration: 5min
completed: 2026-12-20
status: complete
---

# Phase 58 Plan 02: GitHub issue forms Summary

**A bug report form that asks for the output of `slicefs report <store>`, the steps, the expected result and the actual result (all required), with a privacy warning and a required privacy checkbox; and a feature request form that asks for the problem and the proposal.**

## Performance

- **Duration:** about 5 min
- **Tasks:** 2 of 2
- **Commits:** 2

## Accomplishments

- `.github/ISSUE_TEMPLATE/bug_report.yml` (label `bug`): an intro that asks the user to look for an open issue first and not to paste private data; the fields `report` (`render: text`), `steps`, `expected`, `actual` (required), `logs` (optional, warns that the FUSE trace can show file names), and the checkbox `privacy` (required). For SliceFS 2.7 and older (no `report` command), the form asks for `slicefs --version`, the OS and the FUSE-T or libfuse version.
- `.github/ISSUE_TEMPLATE/feature_request.yml` (label `enhancement`): `problem` and `proposal` (required), `alternatives` and `context` (optional, `render: text`).

## af:plain

The af:plain skill rewrote the human text of both forms. Keys, ids and commands did not change. Only the changed sentences are in the table.

| Form | Before | After |
|------|--------|-------|
| bug_report.yml | description: "Something in SliceFS does not work as it should." | "SliceFS does not work correctly." |
| bug_report.yml | intro: "Please look for an open issue about the same problem first. Do not paste file names, paths, file data, passwords or keys. This page is public." | "Before you start, look for an open issue about the same problem. This page is public. Do not paste file names, paths, file data, passwords or keys." |
| bug_report.yml | report: "Run `slicefs report <store>` on the store that has the problem, and paste all of the output." | "Run `slicefs report <store>` on the store that has the problem. Paste all of the output." |
| bug_report.yml | report: "If your SliceFS has no `report` command (2.7 and older), give the output of ..." | "If your SliceFS has no `report` command (version 2.7 and older), give this data: the output of ..." |
| bug_report.yml | steps: "The commands, one on each line." | "Write the commands, one command on each line." |
| bug_report.yml | logs: "With `SLICEFS_FUSE_TRACE=1`, the mount also prints each FUSE request. This trace can have file names, so read it before you paste it." | "If you set `SLICEFS_FUSE_TRACE=1`, the mount also prints each FUSE request. This trace can show file names. Read the trace before you paste it." |
| feature_request.yml | description: "An idea for SliceFS." | "An idea to make SliceFS better." |
| feature_request.yml | problem: "What you want to do, and what stops you." | "What you want to do, and what prevents it." |
| feature_request.yml | proposal: "What SliceFS should do." | "What you want SliceFS to do." |
| feature_request.yml | alternatives: "What you tried, or other ways that you thought of." | "What you tried, and other solutions that you thought of." |

After the rewrite, the text was checked again against the af:writing-plainly rules (ASD-STE100: no "-ing" verb forms, no perfect tenses, no more than three nouns in a row). No sentence changed.

## Check outputs

| Check | Output |
|-------|--------|
| Ruby structural check of the bug form (Task 1 verify) | `ok` |
| `grep -c "slicefs report" .github/ISSUE_TEMPLATE/bug_report.yml` | `2` |
| Ruby structural check of the feature form, and the bug form parses (Task 2 verify) | `ok` |
| Text check (home paths, e-mail, license words) on both files | `clean` |

The forms name no other project, no person and no user of SliceFS.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing] `description` on the expected-result field**
- **Found during:** Task 1
- **Issue:** The plan gives no description for `expected`; every other required field has one.
- **Fix:** "What you expected SliceFS to do."
- **Commit:** cffe6c37

**2. [Rule 2 - Missing] Label of the privacy checkbox group**
- **Found during:** Task 1
- **Issue:** A `checkboxes` element needs `attributes.label`, and the plan gives only the option text.
- **Fix:** The label `Private data`.
- **Commit:** cffe6c37

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: .github/ISSUE_TEMPLATE/bug_report.yml, .github/ISSUE_TEMPLATE/feature_request.yml
- FOUND commits: cffe6c37, 586e6eca
