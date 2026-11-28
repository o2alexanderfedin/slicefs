---
phase: 28-crash-and-soak-tests
plan: 01
subsystem: testing
tags: [crash-test, fuse, docker, oracle, write-log, kill-9]
status: complete

requires:
  - phase: 26
    provides: the prolly store of format 8 and the write log replay that the remount runs
provides:
  - "crash_load example of slicefs-cli: plan, init, run, check (crashed and clean), manifest; 42 unit tests that cargo test --workspace runs"
  - "crash.sh kill: one kill round in Docker (load, kill -9, remount, check, unmount, scrub, stats)"
  - "crash-host.sh: seed, code hash, one named --init container with the work volume and CRASH_OUT"
  - "run.sh crash and soak cases (they exec crash-host.sh)"
  - "runs/gate-28-01.log"
affects: [28-02, 28-03, 28-04, 28-05, 28-06]

actuals:
  tokens: 24583
  tasks: 3
  commits: 4
plan_head_before: a767d19a434e18b4830be56e70fa0b2b499ab305
plan_head_after: 2b9aaa9

tech-stack:
  added: []
  patterns:
    - "Content as a function of (tag, file offset): the model holds extents, never file bytes"
    - "Journal outside the mount: S synced before each operation, F synced after each fsync reply"
    - "Check against model(k) for lo <= k <= hi, with incremental digests per touched path"

key-files:
  created:
    - crates/slicefs-cli/examples/crash_load/main.rs
    - crates/slicefs-cli/examples/crash_load/content.rs
    - crates/slicefs-cli/examples/crash_load/model.rs
    - crates/slicefs-cli/examples/crash_load/journal.rs
    - crates/slicefs-cli/examples/crash_load/load.rs
    - crates/slicefs-cli/examples/crash_load/check.rs
    - scripts/docker-linux-test/crash.sh
    - scripts/docker-linux-test/crash-host.sh
    - .planning/phases/28-crash-and-soak-tests/runs/gate-28-01.log
  modified:
    - crates/slicefs-cli/Cargo.toml
    - scripts/docker-linux-test/run.sh

key-decisions:
  - "Check rule refinement: for the last started operation only, when it is a write or append, the tree may equal model(hi-1) plus the first m bytes of that write (the kernel sends one write as several FUSE requests)"
  - "fsync operations write both D and F records; the parser treats F as done too"
  - "Folders have at most 2 path parts, files at most 3; the model refuses deeper paths"
  - "A load process that exits before the kill is a FAIL (not VOID): it means an operation failed on a live mount"

requirements-completed: [CRSH-01]

duration: 50min
completed: 2026-11-28
---

# Phase 28 Plan 01: Load and oracle tool, one kill round Summary

**`crash_load` (seeded load, journal outside the mount, k-range oracle with the in-flight write rule) and a one-round `kill -9` driver in Docker: 4 processes on a live prolly mount of format 8, remount, every subtree checked, scrub clean.**

## Performance

- **Duration:** about 50 min
- **Started:** 2026-11-28T20:35:51Z
- **Completed:** 2026-11-28T21:25:00Z
- **Tasks:** 3 of 3
- **Files modified:** 11 (9 new, 2 changed)

## Accomplishments

- `crash_load` with all subcommands of the interfaces: `plan`, `init`, `run`, `check --mode crashed|clean`, `manifest`. Exit codes 0, 1, 2, 3 as fixed in the plan.
- The load draws every operation (create, write, append, truncate, rename across folders and over a file, unlink, mkdir, rmdir, fsync, fsyncdir) with the plan weights, the size mix (1 B to 4 MiB writes, files to 8 MiB), 30 % shared pool tags, the caps (40 files, 8 folders, 24 MiB) and the rate bucket (8 MiB start, `--rate-kib`).
- The check walks the real tree once (64 KiB blocks), steps model(k) from lo to hi with digests that change only for touched paths, tries the in-flight write prefix, and on a FAIL prints the nearest k and its first differences (path, types, sizes, first different offset).
- `crash.sh kill` and `crash-host.sh`: the whole round of the interfaces, with a time limit per step, `failed-r1/` on a failure, and the run log in CRASH_OUT.
- Docker results: 7 real rounds pass (1 tracer round with 1 process; 3 default rounds, the gate smoke and 2 high-rate rounds with 4 processes). 2 planted rounds fail with exit 1 and keep `failed-r1/`. A host `timeout 40` stops the run with rc=124 and leaves no `slicefs-crash-` container.

## Task Commits

1. **Task 1: Tracer (one kill round, one process, three operation kinds; planted round)** - `c27224b` (feat)
2. **Task 2: Full load and oracle, 42 unit tests (TDD)** - `87f33a6` (feat)
3. **Task 3: Four processes, round times, gate log** - `7d8738f` (feat: crash.sh), `2b9aaa9` (docs: gate log)

## Round times measured (for plans 28-02 to 28-06)

All runs: OrbStack, kernel 7.2.12, 32 CPUs, `Workers: 8 (default)`, release build (warm: about 10 s per cargo call). The 45 s FUSE wait and the build are not in `time=`.

| Run | Seed (base) | procs | kill_after_ms | time= | remount_s | store_mib | commits / gcs | ops per process | result |
|-----|-------------|-------|---------------|-------|-----------|-----------|---------------|-----------------|--------|
| T1 tracer | 56cc096b32f5cdbc | 1 | 6910 | 8 s | 0 | 3 | 0 / 0 | 1714 | PASS |
| T1 planted | cc827e10a5d9e643 | 1 | 5221 | 6 s | 0 | 2 | 0 / 0 | 1666 | FAIL (planted, exit 1) |
| T3 default | 1111111111111111 | 4 | 44352 | 46 s | 0 | 198 | 1 / 0 | 716, 852, 602, 555 | PASS |
| T3 default | 7777777777777777 | 4 | 22922 | 28 s | 1 | 117 | 0 / 0 | 321, 287, 369, 741 | PASS |
| T3 default | 3333333333333333 | 4 | 68942 | 72 s | 0 | 65 | 2 / 1 | 1096, 1179, 1066, 1064 | PASS |
| T3 planted | bc80e9d0a46b45af | 4 | 57421 | 59 s | 1 | 238 | 1 / 0 | 744, 830, 774, 757 | FAIL (planted, exit 1) |
| Gate smoke (`CRASH_KILL_MAX_MS=20000`) | e70473e7f0955240 | 4 | 4108 | 6 s | 0 | 44 | 0 / 0 | 165, 238, 125, 141 | PASS |
| High rate (`CRASH_RATE_KIB=65536 CRASH_KILL_MAX_MS=5000`) | aaaaaaaaaaaaaaaa | 4 | 4082 | 6 s | 1 | 188 | 0 / 0 | 568, 559, 582, 535 | PASS |
| High rate (same) | bbbbbbbbbbbbbbbb | 4 | 3678 | 6 s | 0 | 101 | 0 / 0 | 281, 288, 275, 265 | PASS |
| Host stop (`timeout 40` on the host) | 3333333333333333 | 4 | - | - | - | - | - | - | rc=124, container gone within 4 s |

- A round takes about `kill_after_ms` + 2 to 4 s (the remount takes 0 to 1 s; the four checks, the unmount, scrub and stats take about 1 to 2 s together).
- With the default kill range (3 to 75 s, mean 39 s), a 50-round run needs about 50 x 42 s = 35 min, plus the build and the 45 s wait.
- Seed 1111... (kill at 44 s) had a timed commit before the kill (`commits=1`); seed 3333... (69 s) had 2 commits and 1 online GC.
- The run log of seed 1111... has `matched=715851601554`: a bug of the round line (no commas). It was fixed in `7d8738f` before the other runs. The check lines of that run show 4 passes.

## Files Created/Modified

- `crates/slicefs-cli/Cargo.toml` - the `[[example]]` entry `crash_load`, `test = true`
- `crates/slicefs-cli/examples/crash_load/main.rs` - the CLI, the live-mount check, the model hash check, `plan`
- `crates/slicefs-cli/examples/crash_load/content.rs` - splitmix, the tag pool, the byte function, the seeded random source
- `crates/slicefs-cli/examples/crash_load/model.rs` - the model JSON, `Op` with its journal text, `apply`, digests
- `crates/slicefs-cli/examples/crash_load/journal.rs` - the journal writer and parser
- `crates/slicefs-cli/examples/crash_load/load.rs` - the generator, the syscall of each operation, the rate bucket, the run loop
- `crates/slicefs-cli/examples/crash_load/check.rs` - the walk, the check rule (both modes, in-flight write), `manifest`
- `scripts/docker-linux-test/crash.sh` - the in-container driver (`kill`, one round)
- `scripts/docker-linux-test/crash-host.sh` - the host side (bash 3.2)
- `scripts/docker-linux-test/run.sh` - the `crash` and `soak` cases and the usage text
- `.planning/phases/28-crash-and-soak-tests/runs/gate-28-01.log` - the gate log

## Decisions Made

Recorded under rule 15 (reversible):

- **Check rule refinement** (from the plan objective, "Load and oracle, [Check rule]"): the in-flight write prefix is accepted only for the last started operation, only for write and append, and only when hi > lo. m comes from the real file as the plan says (by the real size, else by the first byte that differs from the write). Unit tests cover m = 0, 4096, LEN - 1, a cut before the old end, a non-prefix part (FAIL) and a partial write of an earlier operation (FAIL).
- **Kill time:** `kill_after_ms = 3000 + splitmix(round_seed) % (N - 2999)`; round seed `splitmix(base ^ splitmix(R))`.
- **Pool tags:** `splitmix(0x5EED_0000_0000_0000 ^ i)`, i in 0..16.
- **H line seed:** the `--seed` value of `run` (the round seed), not the process seed. The parser checks that it is hex and does not keep it.
- **fsync records:** an fsync or fsyncdir writes `D k` and then `F k` (synced). The parser counts F as done too.
- **Forced sync:** after 20 operations with no sync, an `fsync` of a random file, or `fsyncdir .` when there is no file.
- **Caps:** each cap blocks only the kind that would pass it (create at 40 files, mkdir at 8 folders; writes, appends and extending truncates are cut so that a file stays at most 8 MiB and the total at most 24 MiB). A write in place that does not grow the file stays allowed at the byte cap.
- **Write offsets:** a write starts below the current size (no hole from a write); holes come only from extending truncates (up to 4 MiB at a time).
- **Rename:** 30 % of file renames go over another file; folders move only to new names, never into themselves, and keep at most 2 path parts.
- **Journal strictness:** a last line with no line end is refused (exit 2). An `E` must name the last started operation.
- **Early load exit:** a load process that is gone before the kill gives `result=FAIL` with its last journal record (it means an operation failed on a live mount); `VOID` is left for the stop mode.
- **Round line:** a field is printed only when its step ran; the header has `snap_every=-` until plan 28-02 builds snapshots. `workers=` is the Workers line with the space removed (`8(default)`).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The matched field of the round line had no commas**
- **Found during:** Task 3 (first default round, seed 1111...)
- **Issue:** the per-process items were joined with no separator (`matched=715851601554`).
- **Fix:** one `k[+m]` item per line, then `paste -sd,`.
- **Files modified:** scripts/docker-linux-test/crash.sh
- **Commit:** 7d8738f

**2. [Rule 1 - Bug] A unit test wrote bytes that were already there**
- **Found during:** Task 2 (GREEN run)
- **Issue:** the manifest test changed byte 10 of f1 with tag TA, which already held TA, so the hash did not change.
- **Fix:** the test writes tag TC there.
- **Commit:** 87f33a6

### Other notes

- **Tracer file scope:** Task 1 already used `content.rs`, `model.rs` and `load.rs` (the plan lists them in Task 2). The tracer limited what they do: `apply` refused every operation but create, write, append, fsync and fsyncdir, and the generator drew only create, writes of at most 4 KiB and fsync. Task 2 then filled them in.
- **TDD and rule 2:** the RED step of Task 2 is a compile failure (25 errors: the tests named items that did not exist yet: `manifest`, `check_inputs`, the caps `MAX_FILES`, `MAX_DIRS`, `MAX_BYTES`, `MAX_FILE`, and the imports `fill`, `Op` and `FileExt` in `check.rs`). It was not committed, because rule 2 allows only commits with a green workspace. One commit holds the tests and the code.
- **Tracer gate vs rule 5:** the two Task 1 Docker runs (pass and planted) on the final Task 1 tree are the tracer gate evidence; they were not run again.
- **Commit guard:** the generic executor guard allows only `agent-*` branches in a worktree. This plan ran on `exec/28-01`, the branch that the orchestrator and rule 1 assign, so the commits are there. The protected-branch and detached-HEAD checks passed.
- **Workspace gate:** `cargo test --workspace` ran on the tree of `87f33a6`. No file under `crates/`, `vendor/` or the cargo files changed after it, so the pass is valid for the later commits (rule 2). The gate log says so.
- **STATE.md and ROADMAP.md** were not changed: the orchestrator asked only for the SUMMARY, and the parallel worktrees would conflict on them.

## Issues Encountered

- `retry_tests` did not fail; no rerun was needed (rule 6).
- bash prints a job line `Killed $B mount ...` on stderr after `kill -9` of the daemon. It is harmless and shows in the run output (also in the gate log smoke section).

## Deferred Issues

- The unit test `load::tests::bucket_waits_when_empty` asserts that a take from a full bucket returns in under 50 ms of wall time. It passed in every run, but a slow or busy machine could break it. If `crates/` changes again, drop that upper bound.
- CRSH-01 is marked complete for one round only. The 50-round runs are plan 28-06.

## Known Stubs

None. `snap_every=-` and `rounds=1` in the header are the documented scope of this plan (snapshots and the round loop come in 28-02).

## For plan 28-02

- `crash.sh` runs `round 1` once with `N=1`. The `round` function sets `RES` (PASS, FAIL, HANG) and `WHY`, plus the field variables `OPS FSY MAT COM GCS REM SCRUB STA MIB`. The main code after it prints the round line and the RESULT line. For the loop, call `round $R` for R = 1..N (or only `CRASH_ONLY`), keep the store and the models between rounds, and stop at the first bad round (`keep $R` copies `failed-r$R/`).
- Per round: `p<I>.model-in` is the copy of the model at the start of the round; on a pass `p<I>.model.out` replaces `p<I>.model`. The journal is new each round (`rm -f`, and `run` truncates it). `mount.log` grows over the whole run; the commit and GC counts use the lines of the load mount only.
- `crash-host.sh` accepts only `crash kill` now. It already passes `CRASH_ROUNDS`, `CRASH_ONLY`, `CRASH_SNAP_EVERY`, `SOAK_*` and `CRASH_CAP_MIB` into the container.
- **In-flight coverage (decision needed before 28-06).** In every real round each `matched` item was hi-1, or lo when op hi was the fsync: the operation that the kill hit never reached the tree. The journal tails of the planted default round (4 processes) were all `E <k> 107` in a `write`: the rate bucket sleeps before `S` is written, so at the default 1024 KiB/s the kill nearly always comes while the process waits, and the next request fails at `open`. In the 2 high-rate rounds (`CRASH_RATE_KIB=65536`), the tails of the second one show `E <k> 103` (ECONNABORTED: a request was in flight and was aborted) for 3 of 4 processes (a 4794-byte write, two fsyncs) and `E 288 107` for a rmdir; still no `k+m` match. So the prefix part of the rule (m > 0) has no live evidence yet; only the unit tests cover it. Rule 11 allows only the defaults for the accepted runs, so a higher rate does not reach the 28-06 evidence unless the default changes. I did not change the default rate: this is for the orchestrator to decide.
- The store grew to 238 MiB in one 57 s round and fell to 65 MiB after the online GC in the 69 s round. Over 50 rounds the store carries over, so watch `store_mib` and the volume size.

## Threat Flags

None. The tool and the scripts add no network endpoint and no auth path. `rm -rf /work/run` acts only on the fixed path inside the container on the named work volume (T-28-03).

## Self-Check: PASSED

- Files: all 9 created files exist; `Cargo.toml` and `run.sh` have the new entries.
- Commits: c27224b, 87f33a6, 7d8738f, 2b9aaa9 are ancestors of HEAD.
- Gate log: no `rc=[1-9]` line, no host path.
