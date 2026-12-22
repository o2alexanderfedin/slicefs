---
phase: 56-virtual-time-leftovers
plan: 07
subsystem: ci-gate
tags: [virtual-time, time-inventory, VT-03, docs]
status: complete
requires:
  - phase: 56-01
  - phase: 56-02
  - phase: 56-03
  - phase: 56-04
  - phase: 56-05
  - phase: 56-06
  - phase: 56-08
provides:
  - "time-inventory.sh --gate fails on every fixed wait (class test-fixed-wait, any tag), and names file:line and fn"
  - "TEST_EXCEPTIONS and the exception records are removed"
  - "self-test F2, F3, F4 expect the gate to fail"
  - "clocks.md and ADR 0002 state the rule of real waits in tests"
affects: []
tech-stack:
  added: []
  patterns:
    - "a real sleep in a test passes the gate only as an event poll (loop with an exit) or as a SPIKES spike with #[ignore]"
key-files:
  created:
    - .planning/phases/56-virtual-time-leftovers/deferred-items.md
  modified:
    - scripts/time-inventory.sh
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/stop.rs
    - docs/design/clocks.md
    - docs/design/adr/0002-composition-root.md
decisions:
  - "A fixed-wait mark of any tag is test-fixed-wait and gets a fixed record; the gate checks fixed waits before unmarked sleeps"
  - "ctl_state is not added to 'The API for tests' of ADR 0002: it is not a clock API"
requirements: [VT-03]
metrics:
  duration: "about 30 min"
  completed: 2026-12-15
estimate:
  tokens: 70000
  tasks: 3
actuals:
  tokens: 4200
  tasks: 3
  commits: 5   # measured from the ledger at 7d4bf660; includes the SUMMARY commit 8cac5360
plan_head_before: 1cdc741248abd86a391d3656f9d1ef054641a78d
plan_head_after: 7d4bf660fd5d1a8e92c41da03cb6b4896e194a54
---

# Phase 56 Plan 07: the gate fails on every fixed wait Summary

`scripts/time-inventory.sh --gate` now fails on each test sleep with the fixed-wait comment form, for any tag. The `TEST_EXCEPTIONS` table and the `exception` records are gone. The last four watchdog comments of the old form in `crates/slicefs/src` use `// real time: watchdog:`. `docs/design/clocks.md` and ADR 0002 state the rule.

## Tasks

| Task | Name | Commit | Files |
|------|------|--------|-------|
| 1 (tracer) | The gate fails on every fixed wait | e05bade9 | scripts/time-inventory.sh |
| 2 | The slicefs watchdogs use the watchdog comment form | 2458a6f9 | crates/slicefs/src/fuset_watch.rs, mount.rs, stop.rs |
| 3 | The design docs state the rule of real waits in tests | 2c9d47e9, 7d4bf660 | docs/design/clocks.md, docs/design/adr/0002-composition-root.md |
| - | SUMMARY, disposition table, deferred-items.md | 8cac5360 | .planning/phases/56-virtual-time-leftovers/56-07-SUMMARY.md, deferred-items.md |

Tracer feedback gate: the Task 1 verify (`--self-test`, `--gate`, 0 `fixed` records) ran again before Task 2 and passed.

## What changed

- **Gate (`scripts/time-inventory.sh`).** In CLASSPROG, a test hit with the mark `fixed:<tag>` is `test-fixed-wait` for any tag and makes a `fixed` record. The exceptions input part, `EXC`, `EHITS` and the `exception` records are removed; the spikes part is now part 2. The spike check (SPIKES row plus `#[ignore]`) still comes before the mark. The event-poll rule of 56-04 did not change. With `--gate`, the script exits 1 when a test hit is `test-fixed-wait`. The stderr is `time-inventory: gate: N fixed wait(s); a real-time test waits for an event, not a fixed time (VT-03):`, then one line `  <file>:<line> fn <fn>` for each hit. The check of `test-unmarked` hits did not change. The default mode still exits 0 for test hits.
- **Self-test.** "F2: a fixed wait with an issue number fails the gate" (0, 1, `test-fixed-wait`), plus a check that the gate stderr names `crates/slicefs/tests/drain.rs:4`. "F3: a fixed wait with a former exception tag fails the gate" (0, 1). "F4: a fixed wait with any other tag fails the gate" (0, 1, `test-fixed-wait`; before it was `test-unmarked`). The old-form F4 case stays.
- **Header.** Phase 56 is named beside Phase 45. The VT-03 line, the `--gate` usage line, the `test-fixed-wait` class (any tag fails), the `test-unmarked` class ("an unknown tag" removed), the output records and the exit codes state the final rule. The `TEST_EXCEPTIONS` text is removed.
- **Comments.** `fuset_watch.rs:144`, `mount.rs:2306`, `mount.rs:2339`, `stop.rs:301`: `// real time: fixed wait (watchdog): ` became `// real time: watchdog: `. The reason text is the same. Only comment lines changed.
- **Docs.** `clocks.md`: a new paragraph after the CI sentence (event poll, the loop exits, fixed waits fail CI, by-hand spikes need a `SPIKES` row, the watchdog form). ADR 0002: the sentence about a test sleep with no `// real time:` reason is replaced by the rule (event poll, `SPIKES` row, a fixed wait fails CI) and the watchdog sentence of clocks.md (7d4bf660). `ctl_state` was not added to "The API for tests", because that list names clock APIs only.

## Verification

| Check | Result |
|-------|--------|
| `bash scripts/time-inventory.sh --self-test` | `TIME INVENTORY self-test ok`, exit 0, no `FAIL` line |
| `--self-test \| grep -c '^ok    F[234]: .* fails the gate$'` | 3 |
| `--self-test \| grep -c '^ok    E[3-8]:'` | 6 |
| the same self-test and `--gate` in `debian:bookworm-slim` (mawk 1.3.4) | self-test ok, gate exit 0 |
| `grep -c TEST_EXCEPTIONS scripts/time-inventory.sh` | 0 |
| `exception` records / `fixed` records of the inventory | 0 / 0 |
| `bash scripts/time-inventory.sh --gate > /dev/null` | exit 0 (after each task) |
| `bash scripts/time-inventory.sh \| tail -1` | `total prod=47 test=37 out-of-scope=36 bench=11 clock=11 clock-impl=9 primitive=1 wall=7 other-process=14 lock-stats=5 unclassified=0 event-poll=31 fixed-wait=0 unmarked=0 spike=6` |
| `grep -rn "real time: fixed wait" crates/slicefs crates/slicefs-cli crates/storage-engine crates/storage-s3 \| wc -l` | 0 |
| `cat fuset_watch.rs mount.rs stop.rs \| grep -c "real time: watchdog: "` | 4 |
| `git diff -U0` of the three `.rs` files | 4 `-` and 4 `+` lines, all `//` comment lines |
| `docs-check.py same-facts` (draft against final), each page | `same-facts: ok` |
| `docs-check.py pages docs/design/clocks.md docs/design/adr/0002-composition-root.md` | `pages: ok` |
| `docs-check.py inbound` (the two pages) | `inbound: ok` |
| `grep -c "event poll" docs/design/clocks.md` / `grep -c SPIKES docs/design/clocks.md` | 1 / 1 |
| `grep -c "has no .// real time:. reason" docs/design/adr/0002-composition-root.md` | 0 |

No cargo test was run: the only Rust changes are four comment lines in test modules. A comment change cannot change how a test builds or runs.

### Mutation check (not committed)

In a scratch copy of the tree (`git archive HEAD crates benchmarks` plus the new script), the comment above the sleep at `crates/slicefs-cli/tests/root_commit_tests.rs:581` was changed back to `// real time: fixed wait (other-process): the end of the client child process`. Result: `--gate` exit 1, with stderr:

```
time-inventory: gate: 1 fixed wait(s); a real-time test waits for an event, not a fixed time (VT-03):
  crates/slicefs-cli/tests/root_commit_tests.rs:582 fn client
```

## Disposition of the 21 HEAD fixed records (8bcf41b3) and the #390 table

The evidence is the inventory at 2c9d47e9 (`bash scripts/time-inventory.sh`, `hit` records) or the named test result in the SUMMARY of the plan.

| HEAD record | Plan | Disposition | Evidence |
|---|---|---|---|
| ctl_spool_tests.rs:340 (#451) | 56-02 | event: `ctl_state() == Some(CtlState::Stopping)` | no hit in `a_stop_with_no_shutdown_claims_no_more_requests`; the wait is in `wait_for` (`ctl_spool_tests.rs:335 test-event-poll wait_for`); 20/20 runs; a 500 ms delay in `stop_ctl` still passes (56-02) |
| fuse_callbacks.rs:1390 (#466) | 56-01 | event: pool on a ManualClock, `next_deadline()` shows the drain wait | the fixed sleep is gone; the one hit left is the flusher start poll `fuse_callbacks.rs:1382 test-event-poll destroy_drains_before_shutdown`; mutation (shutdown before drain) fails (56-01) |
| unmount.rs:655, 658 | 56-03 | events: HostPlaces `Poll` calls of `wait_store_free` | 0 hits in `unmount.rs`; 20/20 runs; mutation (store-lock check skipped) fails (56-03) |
| lock_wait_rows.rs:120 | 56-03 | **exception for the owner**, see below | 0 hits in `lock_wait_rows.rs` (`thread::sleep` count 0); 20/20 runs with `--features lock-stats` (56-03) |
| fuse_mount_tests.rs:86 | 56-03 | bounded poll of the container age (60 s bound) | `fuse_mount_tests.rs:89 test-event-poll wait_container_age`; Docker run 4 passed (56-03) |
| fuse_mount_tests.rs:179 | 56-06 | re-tag: poll of the FUSE unmount | `fuse_mount_tests.rs:182 test-event-poll unmount_with` |
| sigterm_mount_tests.rs:104 | 56-06 | re-tag: poll of the daemon exit | `sigterm_mount_tests.rs:104 test-event-poll wait_exit` |
| temp_branch_tests.rs:543 | 56-06 | re-tag: poll of the temp child | `temp_branch_tests.rs:543 test-event-poll spawn_temp_mount` |
| root_commit_tests.rs:582 | 56-06 | re-tag: poll of the client child | `root_commit_tests.rs:582 test-event-poll client` |
| gc_cli_tests.rs:471 | 56-06 | re-tag: poll of the gc hold child | `gc_cli_tests.rs:471 test-event-poll gc_after_a_killed_hold` |
| store_spec_tests.rs:43 | 56-04 | re-tag (tracer of the enclosing-loop rule) | `store_spec_tests.rs:43 test-event-poll slicefs` |
| stress_harness.rs:957 | 56-05, 56-08 | manual clock: commit loop on `StopSignal::wait` of the run clock; OP_TIME 4 ms, 20 runs | no hit in `commit_loop_every`; exact commit counts (10, 3, 9, 5); `passed=20 of 20` (56-05, 56-08) |
| stress_harness.rs:1710 | 56-05 | S7 sampler waits on `StopSignal` (no sleep) | no hit in `sample` (56-05) |
| stress_harness.rs:261 | 56-05 | event poll for a lock cycle (deadlock-detect build), conditional `break` | `stress_harness.rs:283 test-event-poll start_deadlock_watchdog` |
| stress_harness.rs:1963, 1967, 1997, 2012, 2041, 2048 | 56-04, 56-05 | by-hand spike S5: SPIKES row plus `#[ignore]` | `stress_harness.rs:2075, 2079, 2109, 2124, 2153, 2160 test-spike s5_gate_fairness`; record `spike ... s5_gate_fairness 6` |

That is 1 + 1 + 2 + 1 + 1 + 5 + 1 + 1 + 1 + 1 + 6 = 21 records.

The #390 table:

| File | Disposition | Evidence |
|---|---|---|
| `stress_harness.rs` | manual clock through `App` (`common::manual_app`), 56-05; OP_TIME calibrated and 20 runs, 56-08 | `manual_app` count 1; `passed=20 of 20`; hits left: 1 deadlock event poll, 1 S7 flusher-start event poll, 6 spikes |
| `lease_tests.rs` | manual clock since Phase 45; the sleeps left are event polls of real child processes | `manual_app` count 15; `lease_tests.rs:189 slicefs_client`, `:476 lease_child`, `:528 spawn_writer_with`, all `test-event-poll` |
| `collector_tests.rs` | manual clock since Phase 45 | `manual_app` count 8; no test hit |
| `follow_tests.rs` | manual clock since Phase 45 | `manual_app` count 13; no test hit |
| `lock_free_io.rs` | manual clock since Phase 45 | `manual_app` count 1; no test hit |
| `ctl_spool_tests.rs` | real time by design (real client processes write the spool; the ctl server waits on the system clock, `ctl.rs` `start_server`); after 56-02 it waits only for events | `ctl_spool_tests.rs:117, 183, 210, 335`, all `test-event-poll`; no `fixed` record |

## Exceptions for the owner

The owner accepts or rejects these items at the phase verification. They are not hidden.

**1. `lock_wait_rows.rs` stays on real time.** **Closed 2026-12-17 (VT-03 leftovers, owner decision):** the lock-stats recorder now reads the clock of the store, the test runs on a `ManualClock` with exact zero rows, and a lock held across the park shows a hold of `PARK`. The `lock-stats` class is gone from `scripts/time-inventory.sh`. The text below is the old record. CONTEXT [CI gate on fixed waits] (locked) moves this test to the manual clock. It stays on real time:
- Its rows come from the lock-stats recorder in `crates/chunk-store/src/sync.rs` (`Instant::now()` / `elapsed()`, gate class `lock-stats`). That recorder reads real time. Chunk-store is out of the scope of this phase (CONTEXT [scope]).
- The VT-06 owner override of 2026-12-15 keeps the file as the optional real-time test behind the `lock-stats` feature. That override covers VT-06 (no tight wall-clock sample). It does not cover VT-03 (the manual clock for tests).
- What 56-03 changed: the fixed wait is gone. The writer goes at the event "the readers have ended", the rows are window rows (`lock_stats::reset()` at the park, `snapshot()` before go), and the held-lock check reads `rank::held()` of the writer at the park.
- Gap (code review WR-03): the window rows cannot find a lock that the writer holds across the park. The recorder adds a hold when the guard drops, and that is after the snapshot. The old test checked each timed site in each build. Now only `rank::held()` checks a hold across the park. It sees only ranked locks, and only a debug build has the rank stack. A release build now fails each test of the file (it does not skip the check). An unranked lock held across the park is not checked. `parked_still` finds it only when the readers also take that lock. No CI workflow builds with `lock-stats`, so the test runs only by hand.
- Owner choice: accept, or reject (then a later phase moves the recorder of chunk-store to the clock).

**2. `other_files_do_not_wait_rows` checks `wal_pending`, not `wal_queue`** (56-03, deviation 1). No code takes the lock site `wal_queue` since 41-17, so the old check failed at HEAD too ("no samples for lock site wal_queue"). The test now checks `wal_pending` (the record queue of the write log, `journal.rs:72`; window count 100). Owner: confirm that `wal_pending` is the correct site for this test.

## Open item: stress binary time (from 56-08)

The "not slower" truth of 56-08 is **not met and not proved**. The median `finished in` of the default stress binary is 18.54 s (20 runs) against the 16.19 s baseline of 56-05. The runs were on a host with load average 11 to 27, and one setting spreads by up to 2x, so the cause is not isolated. No value was tuned to hide it. It must be measured again on a quiet host (setup, worker phase and verify of each run). It is recorded in `deferred-items.md` (item 2).

## Not read by the gate

The gate reads no file under `crates/slicefs-cli/examples`. These are example programs, not tests, so these real sleeps are not in the inventory:

- `crates/slicefs-cli/examples/s1_probe.rs:152`
- `crates/slicefs-cli/examples/crash_load/load.rs:270`
- `crates/slicefs-cli/examples/crash_load/refs.rs:765`
- `crates/slicefs-cli/examples/crash_load/refs.rs:912`

The deferred crates of CONTEXT [Deferred Ideas] (`chunk-store`, `metadata`, `storage`, `storage-cli` tests) are also not gated; they are `out-of-scope` in the inventory.

## af:plain

| file | kind | af:plain | same-facts |
|------|------|----------|------------|
| docs/design/clocks.md | changed | yes | ok |
| docs/design/adr/0002-composition-root.md | changed | yes | ok |

## Deviations from Plan

**1. The clocks.md list "The API for tests" is in ADR 0002, not in clocks.md.** The plan places the list in clocks.md. The list is at ADR 0002 lines 281-291. `ctl_state` is not a clock API, so the list was not changed (the plan allows this).

**2. Extra self-test line.** The F2 check of the stderr prints its own line, `ok    F2: the gate names the file and line of a fixed wait`. It does not end with "fails the gate", so the count of the acceptance grep is still 3.

**3. Deferred item from 56-05 recorded.** The clippy error of the default (newer) toolchain at `crates/slicefs-cli/tests/multi_handle_posix.rs:58` was there before this phase and is not changed. The pinned toolchain 1.100.0 of the clippy gate is clean. It is item 1 of `deferred-items.md`.

**5. The ADR watchdog sentence came in a second commit.** The first docs commit (2c9d47e9) had no watchdog sentence in ADR 0002. 7d4bf660 adds the sentence of clocks.md; same-facts, pages and inbound are ok again.

**4. Not changed: the comment of the CI step.** `.github/workflows/ci.yml` (step "Time inventory (VT-01, VT-03)") says that every real sleep in a test must have a `// real time:` reason. This is still true but not complete (a fixed-wait reason now fails). The plan does not list `ci.yml`, so the comment was not changed.

The ROADMAP, STATE and REQUIREMENTS updates were not run, as the orchestrator asked. The branch is `chore/56-virtual-time` (orchestrator-assigned, not an `agent-*` branch).

## Known Stubs

None.

## Threat Flags

None. T-56-16: self-tests F2, F3, F4 prove that every fixed wait fails, and CI runs `--self-test` before `--gate`. T-56-17: the exemption needs a SPIKES row and `#[ignore]` (S2, S3), and clocks.md names the table. T-56-18: both docs name `scripts/time-inventory.sh` and its rule.

## Self-Check: PASSED

- FOUND: scripts/time-inventory.sh, crates/slicefs/src/{fuset_watch,mount,stop}.rs, docs/design/clocks.md, docs/design/adr/0002-composition-root.md, deferred-items.md
- FOUND: e05bade9, 2458a6f9, 2c9d47e9, 8cac5360, 7d4bf660 (ancestors of HEAD)
- `docs-check.py summary ... develop`: `summary: ok`
