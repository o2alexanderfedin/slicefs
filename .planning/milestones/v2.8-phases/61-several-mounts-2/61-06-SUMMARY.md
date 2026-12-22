---
phase: 61-several-mounts-2
plan: 06
subsystem: signals, store process stop, Linux check, help, docs
tags: [several-mounts, MULTI-06, E3, R6, signals, af:plain]
status: complete
requires:
  - phase: 61-05
    provides: unmount of the first mount point with no --store (used by signal-after-first-ended)
provides:
  - signals::install takes a stop function that returns the busy mount points; signals::stop_text
  - store_host::signal_stop (the per-mount stop of a store process at a signal)
  - multi-mount.sh step 8 (TERM, INT, HUP; after the first mount point ended; a busy mount point; a second signal; a signal to a joined client)
  - the mount help, commands.md, troubleshooting.md (row F52) and README.md on signals with several mounts
affects: [61-10, 61-13]
actuals:
  tokens: 7067
  tasks: 3
  commits: 6
plan_head_before: 35378f68bf04c82f80269c8d496fbfe927552214
plan_head_after: 35f86c8ee310418a0777fbcab0d041a95d1e1b84
tech-stack:
  added: []
  patterns:
    - "A stop of several sessions takes the unmount call as a function value, so a test drives it with no FUSE session"
key-files:
  created: []
  modified:
    - crates/slicefs/src/signals.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/signal_tests.rs
    - scripts/docker-linux-test/multi-mount.sh
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/user/README.md
decisions:
  - "The own mount point of the store process counts as done when serve_root has returned (a flag) or when the mount table no longer has it; a joined session counts as done when its unmount works or the mount table no longer has it"
  - "The busy text is one function (signals::stop_text) with one literal; with no busy mount point the line is the old one"
metrics:
  duration: 40 min (wall time, the Docker runs included)
  completed: 2026-12-21
---

# Phase 61 Plan 06: The signal of the store process with several mounts Summary

A signal to the store process now gets a result for each mount point: every mount that is not busy unmounts with its final commit, each busy mount point is named in one line, and a signal after the first mount point already ended names nothing busy (before: "the unmount failed (busy?)" while the joined roots unmounted). On Linux FUSE, TERM, INT and HUP each ended both clients and the store process with status 0 and left no writer.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | A per-mount stop result for the signal of the store process | 84864b1a | signals.rs, store_host.rs, mount.rs |
| fix | signal_tests uses the new stop function | 54a9bdb2 | slicefs-cli/tests/signal_tests.rs |
| 2 | Signals to the store process with several mounts on Linux | 27dac94c | multi-mount.sh |
| 3 | The help and the docs of the signal; the verify run | 35f86c8e | cli.rs, commands.md, troubleshooting.md, troubleshooting.facts, README.md |

The measured range 35378f68..35f86c8e has 6 commits: the four of this plan, and the docs commits of 61-04 (5edff0eb) and 61-05 (60ac1fda), made between them.

## What changed

- signals.rs: `install<F: FnMut(c_int) -> Vec<PathBuf>>`; the thread prints `stop_text(sig, &busy)`. No busy mount point: `Signal {sig}: unmount, then a final commit.` (unchanged). Busy: `Signal {sig}: these mount points are busy: {list}. The other mounts unmount with a final commit. Close the open files in the busy mount points, or send the signal again to exit at once with no final commit for the mounts that still run.` (printable paths, joined with ", "). The second signal is unchanged (`exit(128 + sig)`).
- store_host.rs: `signal_stop(host, own, unmount)`: `begin_stop`, then `unmount` of each joined session and of `own`; a working unmount gives the session its stop, a failed one is busy.
- mount.rs: `run_mount` passes `own` only while its session runs (a flag set when `serve_root` returns); the unmount is `unmount_or_gone` (a soft unmount, or a mount point that the mount table no longer has). The joined client's handler gives its one mount point when it is busy.

## Tests

| Test | Result |
|---|---|
| store_host `a_signal_after_the_first_root_ended_stops_the_others` (R6) | pass: no busy mount point, the session of b is stopped, only `/m/b` is unmounted |
| store_host `a_busy_mount_point_is_named` | pass: busy `["/m/b"]`, b's session goes on, c and a are stopped |
| signals `the_first_signal_names_each_busy_mount_point` | pass: the old line with none; each busy mount point in printable form |
| slicefs-cli `signal_tests` | pass (macOS) |
| `cargo test -p slicefs --lib -- signals:: store_host:: mount::` | 113 passed |
| `run.sh cli-test sigterm_mount_tests` (Linux) | 1 passed, unchanged |

`cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings`, `cargo check --workspace --all-targets`: ok. Inventory gates and `unsafe-count.sh`: ok.

## Linux FUSE (`run.sh multi-mount`)

`RESULT multi-mount: PASS`. Step 8 (the log lines that the steps check: `Signal 15: unmount, then a final commit.`, `Signal 2: ...`, `Signal 1: ...` as whole lines in the log of the store process; the busy line with `these mount points are busy: /tmp/multi-mount/b.`):

```text
  signal-TERM-b-exit: ok
  signal-TERM-a-exit: ok
  signal-TERM-line: ok
  signal-TERM-no-writer: ok
  signal-TERM-final-commits: ok
  signal-TERM-final-commits-b: ok
  (the same steps for INT and HUP: ok)
  signal-after-first-ended: ok
  first-ended-b-final: ok
  signal-busy-named: ok
  second-signal-exits-at-once: ok
  busy-b-client-ends: ok
  Replayed 589 request(s) from the write log of the branch b2 (0 skipped).
  second-signal-no-final-commit: ok
  signal-to-joined-client: ok
  a-lives-after-b-signal: ok
```

`SLICEFS_WORKERS=4 run.sh verify`: rc 0, `Workers: 4 (set)`, `RESULT verify-phases: PASS`; its FUSET-05 part (`SIGTERM-exits`, `SIGINT-exits`, `SIGHUP-exits`, `-no-writer`, `-write-kept`): ok.

Docs: `docs-check.py selftest` (SELFTEST ok), `stale` on the changed pages of 61-04..06 (0 terms, but commands.md: 4, the same 4 as before this phase), `commands` (after `--write`), both facts checks (troubleshooting 49 rows, F52 included), `pages` on troubleshooting.md, README.md and commands.md, `inbound`, `index`: ok. `grep -c '^| F52 ' docs/user/troubleshooting.facts`: 1.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the signal paragraph of the mount help in cli.rs) | yes | ok |
| docs/user/troubleshooting.md | changed (new part: a busy mount point at a signal) | yes | ok |
| docs/user/README.md | changed (the signal sentence) | yes | ok |

troubleshooting.facts is a fact table (row F52), not prose.

## Deviations from Plan

**1. [Rule 3] `signals::install` is public, and `crates/slicefs-cli/tests/signal_tests.rs` called it with a `bool` stop function.** The Task 1 commit did not build that test target; fix commit 54a9bdb2 gives an empty list. A program that embeds SliceFS and calls `signals::install` must change its stop function the same way.

**2. A joined session whose mount point the mount table no longer has counts as unmounted** (the same rule as the own mount point), so a signal never names a mount point that is gone.

**3. Step 8 runs both roots with `--commit-interval 0`** (as FUSET-05 in verify-phases.sh): only a final commit keeps a write, so "no Replayed line at the next mount" proves the final commit. The busy case writes with `dd conv=fsync`, so the write log of B surely has the data that the replay must show.

## Known Stubs

None.

## Threat Flags

None. T-61-13 (a busy mount point not named) is mitigated by the busy line and its tests; T-61-12 (a second signal ends roots with no final commit) is accepted as planned, and the Linux step shows the replay.

## Self-Check: PASSED

- Files: the ten modified files exist.
- Commits: 84864b1a, 54a9bdb2, 27dac94c, 35f86c8e are ancestors of HEAD.
