---
phase: 30-limits-page
plan: 01
subsystem: docs
tags: [docs, limits, crash-guarantees, known-issues]
status: complete
requires:
  - docs/design/limits.md
  - docs/design/write-log.md "Crash tests" (phase 28)
  - docs/user/scrub.md (phase 29)
provides:
  - docs/user/limits.md (DOCS-01, #158)
  - .planning/phases/30-limits-page/30-FACTS.md (DOCS-02)
  - README "Status and limits" section
affects: [README.md]
tech-stack:
  added: []
  patterns: [one FACTS row per page fact with a code, test or log source]
key-files:
  created:
    - docs/user/limits.md
    - .planning/phases/30-limits-page/30-FACTS.md
  modified:
    - README.md
decisions:
  - "One mount per store: the page says one mount at a time and names the flock caveat; the ro_compat shared-lock case is left out (an edge case)."
  - "'Thousands of snapshots' is worded as a design note with no test."
  - "#210 is not a known issue: open on GitHub but fixed in phase 29."
  - "Known issues a user can hit: #170 with #174, #166, #207, #141, #196, #90, #92, plus 4 gaps with no issue (11 items)."
metrics:
  duration: not measured
  completed: 2026-11-28
actuals:
  tokens: 6000
  tasks: 3
  commits: 5
plan_head_before: 24d16aa81801e7a3fc5a04cf784b8853e4610d99
plan_head_after: 1d07062bdc22efd28f7467f068c7a115e850ef7c
---

# Phase 30 Plan 01: the limits page Summary

The user page `docs/user/limits.md` gives the status, the crash guarantees (by event and by sync state, with the 50-round kill and stop results and the 20-minute soak), the limits, the platforms, scrub and 11 known issues. Each of its 76 facts has a checked source in `30-FACTS.md`. The README has a "Status and limits" section that links to the page.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | The user page | 32c9ad8 | docs/user/limits.md |
| 2 | The fact check (DOCS-02) | 59d49b9 | .planning/phases/30-limits-page/30-FACTS.md |
| 3 | README section | e7be317 | README.md |
| - | Summary | 11b21b1 | 30-01-SUMMARY.md |
| - | Known issues checked against the code (review fix) | 1d07062 | docs/user/limits.md, 30-FACTS.md |

## Page outline

1. Status: preview, #156, format 8 only, no migration (#155).
2. Crash guarantees: what fsync promises; what a crash can lose (table:
   daemon stop and power loss, against synced and not synced); replay at
   mount; what the crash tests check, the results, what they do not test.
3. Limits: files and names; memory options; mounts and snapshots.
4. Platforms: Linux libfuse; macOS FUSE-T 1.2.x FSKit only, 1 worker;
   no Windows.
5. Scrub: one line and a link.
6. Known issues: 7 items with 9 issue links, and 4 gaps.

## Checks

- All relative links and anchors of the page and the README resolve
  (a script on headings: `../design/write-log.md#crash-tests`,
  `scrub.md#what-to-do-after-damage`, `../../README.md#dirty-data-mount-options`).
- STE grep: no `-ing` verb forms (only the nouns "nothing", "something"
  and "operating system"); no perfect tenses; no license text; no user or
  home paths.
- No change under `crates/`, so no `cargo test`.

## Deviations from Plan

- **[Rule 1 - Bug] The `--json` error gap is wider than the plan says.**
  The plan says the scrub `--json` error line is not escaped. main.rs has
  the same unescaped line for all 8 commands. The page says "for each
  command".
- **[Rule 2] One more known gap:** an unknown `--wal-strategy` name is not
  refused; the mount uses `per-op` (mount.rs:311).
- The plan says "the node cache" as a memory option. The only option is
  `--meta-cache-size`, the node cache of the metadata trees; the page
  names it so. `--workers` is in the memory table because each worker
  adds memory.

- **Review fix (1d07062):** the issue rows had only the issue text as
  source. Checked against the code: #170 is fixed in part (commit d0c0bd0:
  a write retries for up to 60 s, then EIO), so the page gives that rule
  with #174. #141, #166, #196 and the `--wal-strategy` gap now have code
  sources. The soak results are apart from the GitHub runs (another host).
  README line numbers in FACTS are updated, the old lines pinned to
  `README.md@24d16aa`.

## Facts dropped or found wrong

See the last section of `30-FACTS.md`. In short: dropped "entries in one
directory", "F_FULLFSYNC is configurable" and the README memory sum. Doc
or code text that is wrong: the replay error names the record index, not
the LSN; the format 7 refusal points to upgrade steps that do not exist
yet; the `--commit-interval` help says a crash loses about one interval,
true only for a power loss; README "in progress (#22)" (fixed in the new
section), the README architecture paragraph ("in memory") and the old
README "Status" section are stale. The 20-minute soak has only the
28-04 summary as source; its log is not in the repo.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: docs/user/limits.md, .planning/phases/30-limits-page/30-FACTS.md, README.md section
- FOUND: 32c9ad8, 59d49b9, e7be317, 11b21b1, 1d07062
