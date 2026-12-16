---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 02
subsystem: test-scripts
tags: [docker, linux-fuse, run.sh, test-harness]
status: complete
requires: []
provides:
  - "scripts/docker-linux-test/run.sh cli-test <test-file> [test-args ...]"
affects: [53-06, 53-08]
tech-stack:
  added: []
  patterns: ["host-side argument check before docker run; positional parameters into bash -c"]
key-files:
  created: []
  modified:
    - scripts/docker-linux-test/run.sh
decisions:
  - "A bad or missing test-file name prints a cli-test usage line to stderr (not the whole *) usage text) and exits 2, as prolly-layout does"
metrics:
  duration: "about 10 min"
  completed: 2026-12-15
actuals:
  tokens: 1500
  tasks: 1
  commits: 1
plan_head_before: 6b998c53df53f31fc6bbbcbc4939599b3e2d977d
plan_head_after: 5570a0c5
---

# Phase 53 Plan 02: run.sh cli-test mode Summary

`scripts/docker-linux-test/run.sh cli-test <test-file> [test-args ...]` runs one slicefs-cli test file in the FUSE container (same image, volumes, device and private mount namespace as the other modes), after a `--no-run` build and the 45 s container-age wait; the name is checked on the host and a bad name exits 2.

## Tasks

| Task | Name | Commit | Files |
| ---- | ---- | ------ | ----- |
| 1 | `run.sh cli-test <file>` runs one slicefs-cli test file in the FUSE container | 5570a0c5 | scripts/docker-linux-test/run.sh |

## What changed

- New case arm `cli-test)` after `seed-root`: `shift`, take the name, refuse an empty name or a name with a character outside `[A-Za-z0-9_]` (usage line to stderr, exit 2) before `"${RUN[@]}"`; then `bash -c 'cargo test ... --test "$1" --no-run && <45 s wait> && cargo test ... --test "$1" -- "${@:2}"' _ "$name" ${@+"$@"}`.
- Header line after the `seed-root` line; `cli-test <test-file> [test-args ...] (by hand)` added to the `*)` usage line.

## Verification

- `bash -n scripts/docker-linux-test/run.sh`: pass.
- `run.sh cli-test` (no name): exit 2. `run.sh cli-test 'a;b'`: exit 2. `run.sh cli-test 'a b'`: exit 2.
- `grep -c 'cli-test)'` = 1; `grep -c 'cli-test'` = 4.
- `timeout 2400 env SLICEFS_TARGET_VOL=slicefs-target-53 run.sh cli-test sigterm_mount_tests`: exit 0, `running 1 test`, `test result: ok. 1 passed`. **Run time: 56 s** (new volume `slicefs-target-53`; the build was fast through sccache/registry volume).
- Warm rerun with `--nocapture`: exit 0 in 47 s (so the 45 s wait ran after a short build); no `SKIP` line in the output, so the test really mounted and was not skipped.
- `run.sh cli-test sigterm_mount_tests --list`: lists `sigterm_ends_a_mount_that_another_namespace_still_holds: test`, so the arguments after the name reach the test binary.

## Deviations from Plan

None - plan executed exactly as written. Small choice: the refusal prints a usage line for `cli-test` only (to stderr), not the full `*)` usage text, following `prolly-layout`.

Process note: the worktree branch is `feature/53-02` (assigned by the orchestrator), not an `agent-*` branch; the plan forbids a branch change, so the commit ran with the detached-HEAD and protected-branch checks only.

## Threat model

- T-53-26: mitigated (host-side name check, positional parameters; `a;b` gives exit 2).
- T-53-27: mitigated (45 s wait idiom; every verify run had a `timeout`).

## Self-Check: PASSED

- FOUND: scripts/docker-linux-test/run.sh (contains `cli-test)`)
- FOUND: commit 5570a0c5 in HEAD history
