---
phase: 72-pessimistic-step-fallback-655
plan: 08
subsystem: final-gate
tags: [final-gate, suite, clippy, loom, inventories, docs-check, linux, coverage, mutation-tally]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "the step fallback at the four write sites, the key and flag, the counters, the real-contender tests, the stress runs (Plans 72-01 to 72-07)"
provides:
  - "the gate logs of the phase: 72-08-gates.log, 72-08-linux.log, 72-08-coverage.log"
  - "the mutation tally: 45 red records"
  - "the owner questions and the notes for the PR body"
affects: [verify, ship]

actuals:
  tokens: 0      # chars/4 over the diff of crates: this plan changed no code; the gate head has the same crates, scripts, docs and Cargo.lock as the head of Plan 72-07
  tasks: 3
  commits: 3     # MEASURED with git rev-list --count at the write of this file; the commit of this SUMMARY and the state commit come after
plan_head_before: a8ec2b4fd84286e75f395d689b8c9b182dcef51a
plan_head_after: 1af7cbfd

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-08-gates.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-08-linux.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-08-coverage.log
  modified: []

key-decisions:
  - "No code change was needed: every gate passed on the first full run, except one test-environment flake of multi-mount.sh under VM load (issue #895)."
  - "The bounded docker ps wait looks for containers of the image slicefs-fusetest or containers that mount the target volume, not for the name slicefs: the CI runner container alexs-mac-pro-slicefs is a long-lived runner with its own volumes and would burn the 90 min cap. Its exclusion is logged with the docker ps output."
  - "The coverage run does not print test names (nextest, --status-level fail). The proof that it used this tree is the lcov file of the run: step_policy.rs (only in this tree) is there with 48 of 48 lines, and the counted calls of stream_step_fallback, to_overlay_fallback and locked_step_done."

requirements-completed: [STEP-01, STEP-02, STEP-03]

duration: about 7 h (the suite, the loom build, three Docker runs and the waits for Phase 71 runs on the same volume)
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 08: Final gate Summary

**Every gate of Phase 72 passed on head `80c9ab9a744526e13485c1ea013b29b7cfd54245` (the code is the same at `1af7cbfd`): 158 plus 5 test targets, clippy 1.100.0, loom, the three inventories, the docs checks, the Linux suite, the step_fallback file on Linux, coverage 95.59 against the floor 95.00, and 45 red mutation records.**

## Gate numbers

Head of the gates: `80c9ab9a744526e13485c1ea013b29b7cfd54245`. No file under `crates`, `scripts`, `docs` or `Cargo.lock` changed after it (`git diff --quiet 80c9ab9a HEAD -- crates scripts docs Cargo.lock` exits 0). Changes against the base `6bec6f9e` in `crates`: 19 files, 3332 insertions, 124 deletions.

| Gate | Result | Log |
|---|---|---|
| Build `cargo test -p slicefs -p slicefs-cli -p storage-engine -p chunk-store --no-run` | ok | gates |
| Own targets: `step_fallback` 57, `lock_free_io` 33, `stress_harness` 10 (6 long runs ignored by design), `config_file_tests` 6, `slicefs --lib` 879, `slicefs-cli --lib` 90, `storage-engine --lib` 162 | all pass | gates |
| Whole suite, one cargo per target under `timeout 590`, debug build (rank checker on) | **158 of 158 PASS**, 0 FAIL (43 + 12 + 10 + 85 test files, plus `--lib` and `--doc` of four crates) | gates |
| Targets that the `tests/*.rs` glob does not list: `crash_inproc` (54 passed, 1 ignored child test), the `slicefs-cli` bin (0 tests), examples `embed` (1), `crash_load` (79), `gen_assets` (1) | all pass | gates |
| `cargo check --workspace --all-targets` | ok | gates |
| clippy `RUST_STABLE=stable scripts/safety/clippy.sh`: clippy 0.1.100, rustc 1.100.0, `-D warnings` | `CLIPPY ... result=ok`, `UNSAFE ... result=ok` | gates |
| loom `scripts/safety/model.sh` | `MODEL ok`: chunk-store 1 model, slicefs 12 models | gates |
| `time-inventory.sh --gate` | exit 0 (`unclassified=0`, `unmarked=0`) | gates |
| `storage-inventory.sh --gate` | exit 0 (`unclassified=0`, `store-path=0`) | gates |
| `fault-ledger.sh --strict` | `LEDGER ok rows=22 pending=0` | gates |
| docs-check `selftest`, `pages`, `index`, `facts` (two files), `commands`; `make-notes.sh --self-test` | all ok (108 cases) | gates |
| Invariants: no `red until 72-` in `crates`; `Cargo.lock`, `crates/*/Cargo.toml`, `coverage-floor.txt` unchanged against `6bec6f9e`; no crate outside `slicefs`, `slicefs-cli` and `storage-engine/src/busy.rs` changed (format 11 untouched); the seven constants equal the base (`STEP_TRIES` 16 now in `step_policy.rs`) | all hold | gates |
| Linux `run.sh all` (Docker, Linux FUSE) | exit 0; `RESULT multi-mount: PASS`, `RESULT gc-cut: PASS` | linux |
| Linux `run.sh cli-test step_fallback --format pretty` | exit 0, 57 passed; `sites_a_in_order_drop_1000 ... ok` is in the log (this tree only) | linux |
| Coverage `scripts/safety/coverage.sh` | `COVERAGE tests workspace=95.59` (slicefs 94.84, slicefs-cli 94.47, chunk-store 95.21, storage-engine 96.47); **`COVERAGE floor=95.00 result=ok`**; merged 95.60; `step_policy.rs` 48 of 48 lines | coverage |
| Mutation tally | **45 red records**: M1 to M42 (42), M13b, M6b, MS1 | gates (`# mutations`) |

### Mutation tally

The plan said 41 (M1 to M41) and the plan command `grep -o "^RESULT M[0-9]*: red" | sort -u | wc -l` gives 42 (M42 was added in Plan 72-07). It misses M13b, M6b and MS1, because their names do not match `M[0-9]*:`. The true count is 45 (`grep -oE "^RESULT [A-Za-z]+[0-9]+[a-z]*: red"`). The table in `72-08-gates.log` (under `# mutations`) lists each with plan, break and test.

Records that are not red and are not counted (none blocks): the first run of M40 (the test name had no module path, 0 tests ran; the rerun is red), and the four information probes B5, B5m, D7, D7m of Plan 72-05 (the stress cases do not see sites B and D; the sites are proved red by M5 and M7 in `step_fallback`).

### Wrong-tree guard

- Every Docker log starts with `# HEAD` and `# TREE`, is made after the bounded wait, and after the `touch` of all `.rs` and `Cargo.toml` under `crates/` (393 files; `git status` stayed clean).
- A monitor writes the count of `slicefs-fusetest` containers every 30 s; both valid Linux runs show a maximum of 1 (mine).
- Marker: the `step_fallback` file (it exists only in this tree) with its 57 tests runs on Linux and the test names are in the log. `run.sh all` and the coverage run print no names; for the coverage run the lcov proof above is the marker. `slicefs --version` was not recorded (no commit in the container build).

## Deviations from Plan

### 1. [Rule 3 - Blocking] Two Linux runs are not used

- **A first `run.sh all` and a `multi-mount` rerun failed** (`mount ... FAIL (not mounted after 20 s)`, at a different step each time) while CI smoke containers used about 250 to 300 percent CPU each in the Docker VM and another work tree ran tests on the same volume. A scratch copy of the script with a wait of 120 s passed; the slowest mount was 26 s (the join of a new branch). A third run of the unchanged `run.sh all` passed with no other test load. The failing mounts write no data and the mount path changed only by setting the step policy, so no code cause was found. Issue **#895** is open (plain English). I did not change the wait.
- **A `cli-test` run raced a Phase 71 run on the same volume** (both builds wrote one `/target`). The coordinator ruled that run invalid and stopped both containers. It is not used. The valid rerun was made under the lock `/tmp/slicefs-linux-run.lock` that the coordinator asked for. `run.sh all` was made before the lock existed, with the monitor line showing no other container (max 1), and it is kept.

### 2. Plan text differences (no behavior risk)

- The tally is 45 and not 41 (see above).
- `grep -c "^exit=0$"` of the Linux log is 2 as the plan wants, but the second run is the `--format pretty` form: `run.sh cli-test` runs `cargo test -q`, which prints dots and no names, so the plan check for `sites_a_in_order_drop_1000 ... ok` could not pass with the plain form. A quiet run of the same file also passed (57 passed); it is not in the log file.
- The coverage log does not hold `sites_a_in_order_drop_1000` (nextest prints failures only); the lcov proof is in the log instead.
- `crash_inproc` is a test target in a directory, so the glob of the plan missed it; it and the bin and example executables were run as extra targets.
- The suite log has 170 `PASS` lines: 158 of the suite, 7 of Task 1 and 5 extra targets.

## Owner questions (built as named; rated costly; no checkpoint)

These are names and public items that are costly to change after a release.

- (a) The key `write.step_fallback`, the variable `SLICEFS_WRITE_STEP_FALLBACK`, the flag `--step-fallback` (also a whole-store option of `slicefs mount`), the default 3 and no upper bound. `off` and a whole number of 1 or more are valid; 0 is refused.
- (b) The JSON keys `live.steps_dropped` and `live.step_fallbacks`, the text rows `Steps dropped` and `Step fallbacks`, and the fields `steps_dropped=` and `step_fallbacks=` at the end of the `steps:` line (and `busy_steps_dropped=`, `busy_step_fallbacks=` in the S7 report).
- (c) New public Rust items: `step_policy::{StepPolicy, StepDecision, Off, After, policy_of, STEP_TRIES, STEP_FALLBACK_AFTER_DEFAULT}`, `SliceFsFilesystem::set_step_policy`, `AppBuilder::step_policy`, `HostPlaces::step_policy`, `config::{WriteConfig, StepFallback, STEP_FALLBACK_DEFAULT, check_step_fallback}`, and the two new fields of `BusySnapshot` and `BusyCounters` (a program that builds `BusySnapshot { .. }` by name must add them).
- (d) Finding of planning decision 1: a real contender (fsync) drops at most one step per file state. In production the fallback is mostly a safety net; the 16-drop EIO was reachable only through test hooks and the replay of a write log.
- (e) No EIO path outside the four sites was found by Plans 72-04 and 72-05.

## Notes for the PR body

- **D-02 verdict.** Part (a): a locked step with no store progress ends at the stall limit and gives the cell back (Plan 72-02, M25). Part (b): a parked locked step blocks only its own file; a read of another file ends at once (Plan 72-01, M19). Option A stands; no lock cycle (the parking_lot detector and the deadlock gate of Plan 72-07 are clean).
- **The four sites and their locked twins.** A: the main loop of `write_in_cell` (stream step, switch to an overlay, cap step with its accounting, gap fill, size read, content check). B: `drain_lined_up`. C: the post-apply hard-cap loop (through `cap_step`). D: `setattr_size_open` (content check, empty manifest of a truncate to 0, pending stream step, switch).
- **`off` keeps the old results**: EIO after 16 dropped steps and `step_tries` counted; only `off` counts `step_tries`. With K above 16 no EIO is left.
- **The counters**: `steps_dropped` and `step_fallbacks` in `BusyCounters`, `slicefs stats` (JSON and text), the unmount `steps:` line and the S7 report.
- **Test seams**: the push hook runs at the end of `overlay_base` and after the empty manifest of a truncate to 0 (no separate hook was needed; all users of the push hook were rerun).
- **Tests at each level.** Unit: the policy table, `Tries`, `locked_step_done`, the config key and its parse. Integration: the site tests on a real `ChunkStore` (`step_fallback.rs`, 57 tests), real fsync inside a switch and a truncate, errno through the locked twins. Regression: the rewritten EVID-01 test (`sixteen_dropped`), the `AlwaysLocked` write-shape test. End to end: the mount tests of Plan 72-02, the binary tests of Plan 72-03, the store-host stats test of Plan 72-06. Stress and deadlock: the one-file, many-files and multi-handle cases and the long runs of Plan 72-07 (clean, `step_tries` 0). Mutation check: 45 red records.
- **Merge note for Phase 71.** Both phases touch `filesystem.rs`, `stats.rs`, `config.rs`, `app.rs` and `busy.rs`. The new fields of this phase are at the end of each struct, record and line, so a merge conflict should be small.
- **No change** to the store format 11, to any dependency, to the coverage floor, or to any limit or timeout (`SUBMIT_WAIT` 200 s, `STALL_LIMIT_DEFAULT` 60 s, `THROTTLE_WAIT` 200 ms, `REBASE_TRIES` 2, `FINAL_TRIES` 8, `SLOT_YIELD` 10 s, `STEP_TRIES` 16 all equal the base).
- **Release note**: `docs/releases/whats-new.md` has the entry (Plan 72-06); the user pages `config.md`, `commands.md` and the README are updated (Plans 72-03, 72-06).

## Issues

- #895: `multi-mount.sh` mount wait of 20 s is not enough when the Docker VM is busy (test environment; no code cause found).
- #892 (from Plan 72-01): a non-reproducible exit of `time-inventory.sh --gate`; it passed in this plan.

## Known Stubs

None.

## Threat Flags

None. T-72-22 (wrong tree on the shared volume): the touch, the marker test, the lcov proof, the monitor and the lock; one invalid run was found and thrown away. T-72-23: every command and its output is in the logs. T-72-24 and T-72-SC: the invariants above (floor, constants, `Cargo.lock`, `Cargo.toml` unchanged).

## Self-Check

PASSED: the three logs exist; the commits f277aa3d, 80c9ab9a and 1af7cbfd are ancestors of HEAD; the log has 0 `FAIL` lines, 170 `PASS` lines, one `# mutations` table with 45 rows; `grep -c "^exit=0$"` of the Linux log is 2; `COVERAGE floor=95.00 result=ok` is in the coverage log.
