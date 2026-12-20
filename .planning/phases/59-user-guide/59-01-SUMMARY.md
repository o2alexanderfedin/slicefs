---
phase: 59-user-guide
plan: 01
subsystem: docs
tags: [user-guide, commands, docs-check, ci, guide-02]
status: complete

requires:
  - phase: 58
    provides: "the `slicefs report` command, which commands.md lists"
provides:
  - "scripts/docs-check.py mode `commands [--write] BIN`: discovery of all command paths, rendering of `--help` (scrubbed env, 100-column wrap), compare with a diff and the regenerate line, or write"
  - "docs/user/commands.md: af:plain intro and the generated help of all 27 command paths between two marker lines"
  - "ci.yml macos job: step `Docs check (GUIDE-02, GUIDE-05)` with selftest, pages and commands"
affects: [59-02, 59-03, 59-04, 60, 61]

actuals:
  tokens: 38000
  tasks: 2
  commits: 2

plan_head_before: 7b3edbc47941cd82f6ae28f0cc9515ce5ed12453
plan_head_after: f9f4dfd23644ae401727bf4f4a2a67114de9a6dd

tech-stack:
  added: []
  patterns: ["a generated block between marker lines, made and checked by one render function"]

key-files:
  created:
    - docs/user/commands.md
  modified:
    - scripts/docs-check.py
    - .github/workflows/ci.yml

key-decisions:
  - "commands.md is an af:plain intro plus a block generated from `--help` of every command path; one render function serves `--write` and the check (PD-01)"
  - "The generator runs the binary with only PATH, LC_ALL=C and a temporary HOME, stdin /dev/null, 30 s per call (PD-02)"
  - "The docs check runs in the macos CI job after `cargo test --workspace` (PD-03)"
  - "The stale-term rule of `pages` skips the generated block; flags, links and home paths stay checked there (PD-04)"

requirements-completed: [GUIDE-02]

duration: ~15min
completed: 2026-12-19
---

# Phase 59 Plan 01: commands.md checked against --help Summary

**`docs/user/commands.md` holds the `--help` text of all 27 `slicefs` command paths under an af:plain intro, and the new `docs-check.py commands` mode, run in the macos CI job, fails with a diff and a regenerate line when the page and the program differ.**

## Performance

- Tasks: 2 (Task 1 tracer, Task 2 auto)
- Commits: 2
- Files: 3 (1 new, 2 changed)

## Accomplishments

- `python3 -I scripts/docs-check.py commands [--write] BIN`: `run_help` (scrubbed env, temporary HOME, 30 s limit, an error on a non-zero exit, a timeout or stderr text), `command_paths` (discovery from the raw `Commands:` sections, pre-order, `help` left out, guards: 4 words and 200 paths), `wrap_help_line` (trailing whitespace off; lines over 100 characters wrapped with the hanging indent of PD-01), `render_block`, `check_commands` (exactly one begin and one end marker; unified diff of at most 80 lines and `regenerate: python3 -I scripts/docs-check.py commands --write BIN`). A help line that starts with three backticks is an error. The file name of BIN must be `slicefs`.
- Selftest cases: write then check, a changed block line, no end marker, a binary that exits 1, a BIN not named `slicefs`, the wrap of an option row, a `Commands:` row, a plain line and a `- ` line, no block line over 100 characters, the generated-block stale-term exemption (inside passes, outside fails), and `commands` / `commands --write` with too few arguments exit 2.
- docs/user/commands.md: 27 `## slicefs ...` sections (2478 lines), no block line over 100 characters.
- ci.yml: the step `Docs check (GUIDE-02, GUIDE-05)` right after `cargo test --workspace` in the macos job; it runs `cargo build -q -p slicefs-cli`, `selftest`, `pages docs/user/*.md README.md` and `commands target/debug/slicefs`.

## Path count

27 paths, as expected at planning time: `slicefs`; mount, unmount, store, store create, seed, import, gc, rehash, stats, scrub, report; root and its 10 commands (create, list, set, unset, clone, keep, delete, log, commit, tar); pin and its 3 commands (add, list, rm).

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | new | yes | ok |

The intro (the part above the begin marker) went through af:plain. The generated block is program output (the `--help` text of `slicefs`); it was not rewritten, and the CI check keeps it equal to the program.

## Check outputs

Task 1 verify (selftest, commands, commands with `CLICOLOR_FORCE=1 COLUMNS=20 SLICEFS_WORKERS=3`, YAML parse):

```text
SELFTEST ok
commands: ok
commands: ok
yaml ok
```

Manual negative run (one changed line in the block, then the check; the page was restored and the check passed again):

```text
--- docs/user/commands.md
+++ target/debug/slicefs --help
@@ -77,7 +77,7 @@
 ## slicefs report
 
 ```text
-Print facts for a bug report, with no private data!
+Print facts for a bug report, with no private data.
 
 The report shows the SliceFS version and git commit, the OS and the kernel, and the FUSE library and
 its version. It also shows the store format and flags, the numbers of `slicefs stats`, and the
regenerate: python3 -I scripts/docs-check.py commands --write target/debug/slicefs
FAIL docs/user/commands.md is not equal to the --help text of target/debug/slicefs
commands: FAILED (1)
exit=1
```

Task 2 verify:

```text
SELFTEST ok
commands: ok
pages: ok        (docs/user/*.md README.md)
yaml ok
```

Same-facts of the intro (draft against the af:plain result, and draft against the intro extracted from the final page):

```text
same-facts: ok
same-facts: ok
```

Acceptance greps: `def check_commands` 1; `commands:begin` 1; `^## slicefs report$` 1; `^## slicefs` 27; `^## slicefs root tar$` 1; `^## slicefs pin rm$` 1; `docs-check.py commands target/debug/slicefs` in ci.yml 1; the pages line in ci.yml 1; block lines over 100 characters 0; `pages docs/user/commands.md` exit 0.

Summary check over `origin/develop HEAD`: `summary: ok`.

## Deviations from Plan

None in behavior. One detail: the first stale-term selftest case put `root set is refused` inside the block, and the allow rule (`refus`) passes that line anyway, so the case proved nothing. It was changed to `slicefs root set NAME KEY`, which fails outside the block and passes inside it.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: docs/user/commands.md, scripts/docs-check.py, .github/workflows/ci.yml
- FOUND: ff72067f, f9f4dfd2 (ancestors of HEAD)
