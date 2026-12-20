---
phase: 59-user-guide
plan: 02
subsystem: docs
tags: [user-guide, quick-start, linux-fuse, docker, guide-01]
status: complete

requires:
  - phase: 59-01
    provides: "docs/user/commands.md (anchors slicefs-mount, slicefs-stats) and the pages step in CI"
provides:
  - "scripts/docs-quick-start.py: runs the console fences of a page (background mount, `...`, mask table, cleanup, --self-test)"
  - "run.sh mode quick-start, and the self-test plus the page check at the end of the all and smoke chains"
  - "docs/user/quick-start.md: store create, mount, copy, ls, unmount, stats with real Linux output"
affects: [59-04, 60, 61]

actuals:
  tokens: 6000
  tasks: 3
  commits: 3

plan_head_before: 497cfabc7e0967b191646a570880281c289b542d
plan_head_after: 37878bbac95a47c37a4576a31e54ab491228b161

tech-stack:
  added: []
  patterns: ["the page is the source: a runner reads its console fences, runs them in a scrubbed env and compares masked output"]

key-files:
  created:
    - scripts/docs-quick-start.py
    - docs/user/quick-start.md
  modified:
    - scripts/docker-linux-test/run.sh

key-decisions:
  - "Only `console` fences run; `$ ` lines are commands; `...` is zero or more lines; `slicefs mount ` runs in the background (PD-05)"
  - "Each command runs in one temporary directory with only PATH, HOME and LC_ALL=C, so SLICEFS_WORKERS of CI does not reach it (PD-06)"
  - "The check runs at the end of run.sh all and smoke; three masks only: the Workers count, the CAS bytes size and byte count, the Overall ratio (PD-07)"
  - "The page shows Linux output and names the macOS differences (PD-08)"

requirements-completed: [GUIDE-01]

duration: ~25min
completed: 2026-12-19
---

# Phase 59 Plan 02: Quick start with checked output Summary

**`docs/user/quick-start.md` walks from `store create` through a mount, two copied files, `ls`, the unmount and `slicefs stats` (File dedup ratio 2.00x). `scripts/docs-quick-start.py` runs every command of the page on Linux FUSE in Docker and compares the output, also at the end of `run.sh all` (CI) and `run.sh smoke`.**

## Performance

- Tasks: 3 (Task 1 tracer, Tasks 2 and 3 auto)
- Commits: 3
- Files: 3 (2 new, 1 changed)

## Accomplishments

- `scripts/docs-quick-start.py BIN PAGE` and `--self-test` (Python standard library only). `parse_page` (console fences only, `$ ` commands, a trailing backslash and output before a command are errors), `match_lines` (backtracking `...`), `mask` (the table below), `run_page` (scrubbed env, 120 s per command, the background mount with a 60 s ready limit and a 60 s exit limit after `slicefs unmount`, one mount at a time, a mount that still runs at the end is an error, cleanup in `finally`: `slicefs unmount --store ./store ./mnt` with 30 s, a kill of the process group, removal of the temporary directory). On success it prints one line and no mount output, so the `Workers: 4 (set)` grep of the CI linux job is not affected.
- run.sh: mode `quick-start` (build, self-test, the 45 s container-age wait, then the page under `timeout 300`), and the two calls after `fixture-v11.sh` in the `all` and `smoke` chains.
- docs/user/quick-start.md: 9 commands in 5 console fences, af:plain prose, links to install.md, README.md sections, commands.md and roots.md, and the Linux/macOS notes.

## Mask table (final)

| regex | replacement | reason |
|---|---|---|
| `^Workers: \d+ \((default\|set)\)$` | `Workers: N (\1)` | the default count is half the CPUs (pool::default_workers); the word default or set stays exact |
| `^(CAS bytes\s*: )\d+(?:\.\d+)? [KMGT]?i?B \(\d+ bytes\)` | `\1SIZE (N bytes)` | the packed size differs between runs (69867 and 69866 bytes in the planning probe; 69872 bytes in the run of this plan); the pack count stays exact |
| `^(Overall ratio\s*: )\d+\.\d+x` | `\1R.RRx` | the overall ratio is logical bytes / CAS bytes, so it follows the CAS bytes |

No row was added beyond the planned ones: the five runs of this plan changed no other value.

## Runs

| run | env | result |
|---|---|---|
| Task 1, page with store create | - | `quick-start: 1 commands run and compared, ok` |
| Task 1, negative (expected `blake3-257`) | - | exit 1, output below |
| Task 2, plain run 1 | - | `quick-start: 9 commands run and compared, ok` |
| Task 2, plain run 2 | - | `quick-start: 9 commands run and compared, ok` |
| Task 2, verify (with chains edited) | - | `SELFTEST ok`, `quick-start: 9 commands run and compared, ok` |
| Task 2, CI env | `SLICEFS_WORKERS=4` | `SELFTEST ok`, `quick-start: 9 commands run and compared, ok` |
| Task 2, `run.sh smoke` (background, `timeout 1200`) | - | exit 0 in 71 s (cached build) |
| Task 3, final page | - | `SELFTEST ok`, `quick-start: 9 commands run and compared, ok` |

Negative run of Task 1 (one character changed in the expected line, then restored):

```text
FAIL command: slicefs store create ./store
expected:
  | created  store  hash blake3-257  chunk-profile 4/8/32  boundary-salt none
actual (raw):
  | created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
actual (masked):
  | created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
```

Last lines of `run.sh smoke`:

```text
  fixture-clone sha256sum: ok
  fixture-clone listing: ok
  fixture-clone read-only: ok
  fixture-clone unmount: ok
SELFTEST ok
quick-start: 9 commands run and compared, ok
```

Acceptance greps: `docs-quick-start.py /target/debug/slicefs` in run.sh 3; `docs-quick-start.py --self-test` in run.sh 3; `^\$ slicefs` in the page 4; `File dedup ratio` 2; `install.md` 2; `commands.md` 1; `macos` (case-insensitive) 3. `pages` on all user pages and README.md: ok.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/quick-start.md | new | yes | ok |

Same-facts (draft against the af:plain result, then against the page):

```text
same-facts: ok
same-facts: ok
```

The console fences were not rewritten; same-facts checks that they are the same sequence.

## Fact check

Sources of the macOS and worker notes of the page.

| id | page | claim | source | token |
|---|---|---|---|---|
| Q1 | docs/user/quick-start.md | on macOS the mounted line also shows the backend and the FUSE-T version | crates/slicefs/src/mount.rs:1579 | backend: {}, fuse-t: |
| Q2 | docs/user/quick-start.md | on macOS the Allocator line is `Allocator: system default` (no mmap threshold off glibc Linux) | crates/slicefs/src/mount.rs:1506 | Allocator: system default |
| Q3 | docs/user/quick-start.md | the default worker count is half the CPUs | crates/slicefs/src/pool.rs:273 | (cpus / 2).clamp(1, max) |
| Q4 | docs/user/quick-start.md | at most 8 workers by default on Linux | crates/slicefs/src/pool.rs:27 | DEFAULT_WORKERS_MAX: usize = 8 |
| Q5 | docs/user/quick-start.md | at most 4 workers by default on macOS | crates/slicefs/src/pool.rs:33 | DEFAULT_WORKERS_MAX_MACOS: usize = 4 |
| Q6 | docs/user/quick-start.md | `--store`: the unmount waits until the mount does not use the store | crates/slicefs/src/unmount.rs:13 | with `--store`, until the lock of |

`python3 -I scripts/docs-check.py facts .planning/phases/59-user-guide/59-02-SUMMARY.md docs/user/quick-start.md`: `docs/user/quick-start.md: 6 fact rows`, `facts: ok`.

## Deviations from Plan

- **Tokens estimate:** the plan estimated 90000; the realized diff is about 24000 characters (about 6000 tokens).
- **macOS Allocator line:** PD-08 said only "the Allocator line is different"; the page gives its exact macOS text, `Allocator: system default` (mount.rs:1506, alloc_tune.rs returns None off glibc Linux).
- The full `run.sh all` was not run locally; it runs in the linux CI job on the PR (not pushed in this run). PD-07: if the first CI run fails on a value that the local runs did not change, add a mask row for exactly that value.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: scripts/docs-quick-start.py, docs/user/quick-start.md, scripts/docker-linux-test/run.sh
- FOUND: 4b4a6674, a8986a9f, 37878bba (ancestors of HEAD)
