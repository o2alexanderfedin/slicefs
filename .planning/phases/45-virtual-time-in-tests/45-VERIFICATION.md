---
phase: 45-virtual-time-in-tests
verified: 2026-12-15T02:16:09Z
status: gaps_found
score: 3/4 must-haves verified
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .github/workflows/ci.yml
  - .planning/phases/45-virtual-time-in-tests/45-01-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-01-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-02-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-02-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-03-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-03-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-04-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-04-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-05-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-05-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-06-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-06-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-07-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-07-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-08-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-08-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-09-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-09-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-10-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-10-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/45-11-PLAN.md
  - .planning/phases/45-virtual-time-in-tests/45-11-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/fix-429-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/fix-431-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/fix-433-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/fix-434-SUMMARY.md
  - .planning/phases/45-virtual-time-in-tests/fix-flusher-passes-SUMMARY.md
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/sync.rs
  - crates/slicefs-cli/tests/collector_tests.rs
  - crates/slicefs-cli/tests/common/mod.rs
  - crates/slicefs-cli/tests/coverage_boost_tests.rs
  - crates/slicefs-cli/tests/ctl_spool_tests.rs
  - crates/slicefs-cli/tests/flusher_tests.rs
  - crates/slicefs-cli/tests/follow_tests.rs
  - crates/slicefs-cli/tests/fuse_mount_tests.rs
  - crates/slicefs-cli/tests/gc_cli_tests.rs
  - crates/slicefs-cli/tests/lease_tests.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/lock_wait_rows.rs
  - crates/slicefs-cli/tests/mount_clock_tests.rs
  - crates/slicefs-cli/tests/mount_roots_tests.rs
  - crates/slicefs-cli/tests/pool_panic_tests.rs
  - crates/slicefs-cli/tests/pool_tests.rs
  - crates/slicefs-cli/tests/root_commit_tests.rs
  - crates/slicefs-cli/tests/s3_front_tests.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/store_spec_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs-cli/tests/temp_branch_tests.rs
  - crates/slicefs-cli/tests/write_log_replay_tests.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/flusher.rs
  - crates/slicefs/src/follow.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/lease.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/request.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/stop.rs
  - crates/slicefs/src/unmount.rs
  - crates/slicefs/tests/clock_contract.rs
  - crates/storage-cli/src/main.rs
  - crates/storage-engine/src/build.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/manual_clock.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/tests/big_objects.rs
  - crates/storage-engine/tests/build.rs
  - crates/storage-engine/tests/manual_clock.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/stop.rs
  - crates/storage-engine/tests/takeover.rs
  - crates/storage-engine/tests/writer_get.rs
  - crates/storage-s3/Cargo.toml
  - crates/storage-s3/src/clock.rs
  - crates/storage-s3/src/lib.rs
  - crates/storage-s3/src/shared.rs
  - crates/storage-s3/tests/clock_adapter.rs
  - crates/storage-s3/tests/common/mod.rs
  - crates/storage-s3/tests/emulator.rs
  - crates/storage-s3/tests/stub.rs
  - docs/design/adr/0002-composition-root.md
  - docs/design/clocks.md
  - scripts/time-inventory.sh
covered_digest: "v4:sha256:41c483b9a710799f60dc67284cdd60fb7c27121a142fe58a924cc33713c84dc4"
behavior_unverified: 0
overrides_applied: 0
gaps:
  - truth: "SC4 (VT-03): a test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time"
    status: partial
    reason: "Two in-process tests wait a fixed real time. No real process, signal or FUSE mount is their point. Both are open bugs. The phase gate accepts them because the reason comment names an issue, but the requirement text does not allow a fixed wait."
    artifacts:
      - path: "crates/slicefs-cli/tests/ctl_spool_tests.rs"
        issue: "line 340: a_stop_with_no_shutdown_claims_no_more_requests sleeps a fixed 300 ms (#451 open). The test is in process (App and start), and it is in the #390 table."
      - path: "crates/slicefs/src/fuse_callbacks.rs"
        issue: "line 1389: destroy_drains_before_shutdown sleeps a fixed 100 ms in a pool job (#466 open). It is an in-src unit test, not a test of a real process."
    missing:
      - "#451: a test hook that shows that stop_ctl has set its signal; the test waits for that hook, not 300 ms"
      - "#466: an event that shows that destroy waits for a job in flight; the job waits on a channel, not 100 ms"
      - "Or: an owner override that accepts these two waits until #451 and #466 are fixed (see the override suggestion in the report)"
  - truth: "SC4 (VT-03): the exception list of the requirement (real processes, signals, FUSE mount) is the only reason for real time in a test"
    status: partial
    reason: "Plan rule 3 of 45-02 to 45-11 and the TEST_EXCEPTIONS table of scripts/time-inventory.sh add a 'real-latency' class and allow fixed waits under 'other-process'. The requirement text has no real-latency reason, and CONTEXT.md does not record it. No owner override exists. The tests are reasonable, but the text is not met as written."
    artifacts:
      - path: "crates/slicefs-cli/tests/stress_harness.rs"
        issue: "first row of the #390 table; in process, no manual clock; 8 fixed waits tagged real-latency and 1 watchdog. Its point is real latency, not a process, a signal or a FUSE mount."
      - path: "crates/slicefs-cli/tests/lock_wait_rows.rs"
        issue: "line 120: fixed wait tagged real-latency (the lock-stats rows measure real time)"
      - path: "crates/slicefs/src/unmount.rs"
        issue: "lines 655 and 658: fixed 200 ms waits that order a lock release after the wait began (tag other-process; a fixed time, not an event)"
    missing:
      - "An owner override that adds 'real-latency' (the real time is what the test measures) and the fixed lock-order waits to the VT-03 exceptions, or a change of these tests"
---

# Phase 45: Virtual time in tests Verification Report

**Phase Goal:** Tests that depend on time run on a virtual clock. They are fast, and they do not depend on the speed of the machine.
**Verified:** 2026-12-15T02:16:09Z
**Status:** gaps_found
**Re-verification:** No. This is the first verification.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. The worktree differs from `9338c6b6` only in `.planning/`. CI run 49436092398 (`ci.yml`, head `b0d317f0`) is green. `git diff --stat b0d317f0 9338c6b6 -- crates scripts .github docs` is empty, so that run tests the same code.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | `slicefs` and `storage-engine` read time and wait only through the injected `Clock`. No `std::thread::sleep` and no `Instant::now` stay in their `src`, except a short listed set, each with a reason. | VERIFIED | `bash scripts/time-inventory.sh --gate` on this tree: rc=0, `prod=47 ... unclassified=0`. In `crates/slicefs/src` and `crates/storage-engine/src` the production hits are `clock` (waits with `.slice(`), `clock-impl` (`SystemClock` in `store.rs`, `ManualClock` in `manual_clock.rs`), `wall` (7: timestamps in `util.rs`, `roots.rs`, `ctl.rs`, `filesystem.rs`, `fuse_callbacks.rs`) and `other-process` (14: flock retries in `ctl.rs` and `header.rs`, the ctl client poll, `unmount.rs`). Each rule has a reason in the RULES table of `scripts/time-inventory.sh` (for example line 153 to 154). A raw grep for `Instant::now`, `thread::sleep`, `SystemTime::now`, `recv_timeout`, `wait_timeout`, `park_timeout` and `.elapsed()` found 53 lines that the gate does not list. All 53 are in `#[cfg(test)]` modules (watchdogs and channel bounds), and only sleeps count there. CI step "Time inventory (VT-01, VT-03)" (`ci.yml` line 64 to 67) ran green in run 49436092398. |
| 2 | A manual test clock wakes each sleeper when a test advances it. | VERIFIED | `crates/storage-engine/src/manual_clock.rs`: `advance` (line 250), `run_for`, `drive`, `advance_until`, `next_deadline`; re-exported from `storage_engine` (`lib.rs:49`) and `slicefs` (`lib.rs:102`); `App::clock()` is `pub` (`app.rs:121`). Behavior: the macOS job of run 49436092398 logs `a_sleeper_wakes_at_its_deadline_and_not_before`, `sleepers_wake_in_the_order_of_their_deadlines`, `one_big_advance_wakes_all_sleepers_each_at_its_own_time`, `an_advance_wakes_a_loop_whose_deadline_passed` and `the_manual_clock_wakes_a_sleeper_on_advance` as `ok`. |
| 3 | The `storage-s3` tests use `tokio::time::pause()` and `advance()`. No real sleep stays in them. | VERIFIED | `crates/storage-s3/tests/common/mod.rs:43-51`: `paused()` builds a current-thread runtime with `start_paused(true)` (this is the same as `pause()` at the start). `stub.rs`, `layout.rs`, `fixed_commit_requests.rs` and `base_lookup_requests.rs` use `paused_store` or `paused_shared`. `clock_adapter.rs` uses `start_paused(true)` and `tokio::time::advance` (lines 13, 43, 48). `stub.rs:412` and `:428` check that the backoff waits on tokio time. There is no `thread::sleep` and no `tokio::time::sleep` in `crates/storage-s3/tests`. The emulator test builds an unpaused runtime, but it is `#[ignore]` (it needs an S3 server). See the note on `tls.rs` under Anti-Patterns. |
| 4 | The tests of the #390 table run on the manual clock in process through `App`. A test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time. | FAILED (partial) | Most of it is done. Lease, collector, follow, lock-free I/O, store-busy and pool tests use `ManualClock` through `common::manual_app` (`common/mod.rs:71`). Every remaining real sleep in a test has a `// real time:` reason, and the gate shows `unmarked=0` (event-poll 23, fixed-wait 21). But the second sentence is not met for all tests. (a) `ctl_spool_tests.rs:340` (#451, 300 ms) and `fuse_callbacks.rs:1389` (#466, 100 ms) are in-process tests with a plain fixed wait. (b) `stress_harness.rs` (first row of the #390 table) stays on real time with no manual clock. Its 8 `real-latency` fixed waits and the one in `lock_wait_rows.rs:120` use an exception class that the requirement does not list. (c) `unmount.rs:655/658` order a lock release with fixed 200 ms waits. The phase changed the rule to "a fixed wait names an open issue or a listed exception" (45-10-PLAN, TEST_EXCEPTIONS). No owner override records this change. |

**Score:** 3/4 truths verified (0 present, behavior-unverified)

Note on the `other-process` fixed waits: `fuse_mount_tests.rs:179`, `gc_cli_tests.rs:471`, `root_commit_tests.rs:582`, `sigterm_mount_tests.rs:104`, `store_spec_tests.rs:43` and `temp_branch_tests.rs:543` are pauses inside bounded loops that wait for a real child process or a FUSE unmount. They wait for an event, so they meet SC4 and are not part of the gap. `fuse_mount_tests.rs:86` waits until the container is 45 s old before a FUSE mount (a host condition of the FUSE test). This also is not part of the gap.

### Required Artifacts

`gsd-tools query verify.artifacts` on each of the 11 PLANs: all artifacts pass (45-01 4/4, 45-02 3/3, 45-03 2/2, 45-04 3/3, 45-05 3/3, 45-06 4/4, 45-07 3/3, 45-08 3/3, 45-09 3/3, 45-10 3/3, 45-11 3/3).

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/storage-engine/src/manual_clock.rs` | public `ManualClock` | VERIFIED | `advance`, `run_for`, `drive`, `advance_until`, `settle`; tests pass in CI |
| `crates/storage-engine/src/store.rs` | `Clock` with `now`, `sleep`, `slice`, `track` | VERIFIED | lines 46 to 77; `SystemClock` lines 168 to 183 |
| `crates/storage-s3/src/clock.rs` | tokio `Clock` adapter | VERIFIED | `sleep_until` on tokio time; `clock_adapter.rs` passes in CI |
| `scripts/time-inventory.sh` | gate with RULES, `--gate`, `--self-test` | VERIFIED | 626 lines; self-test ok and gate rc=0 on this tree; step in `ci.yml` |
| `docs/design/adr/0002-composition-root.md`, `docs/design/clocks.md` | clock section after Phase 45 | VERIFIED | `clocks.md:115` names the inventory |

### Key Link Verification

`verify.key-links` passed 14 of 22 links. The other 8 links have a pattern that the tool cannot parse ("not valid RE2 syntax"). They were checked by hand with a fixed-string grep:

| From | To | Pattern | Status |
|------|----|---------|--------|
| `slicefs/src/stop.rs` | `storage-engine/src/store.rs` | `slice(` | WIRED (1) |
| `slicefs/src/fuse_callbacks.rs` | `slicefs/src/request.rs` | `RequestScope::enter(` | WIRED (4) |
| `slicefs/src/filesystem.rs` | `chunk-store/src/engine.rs` | `FlushCtl::new(` | WIRED (`filesystem.rs:1493`, `FlushCtl::new(clock)`) |
| `slicefs/src/filesystem.rs` | `chunk-store/src/sync.rs` | `wait_on(` | WIRED (1) |
| `slicefs-cli/tests/common/mod.rs` | `slicefs/src/app.rs` | `.clock(` | WIRED (1) |
| `slicefs-cli/tests/follow_tests.rs` | `slicefs/src/open.rs` | `collector_store(` | WIRED (4) |
| `slicefs-cli/tests/flusher_tests.rs` | `slicefs/src/filesystem.rs` | `advance(` | WIRED (17) |
| `storage-cli/src/main.rs` | `storage-engine/src/build.rs` | `keep_alive(&*store.clock` | WIRED (2) |

### Data-Flow Trace (Level 4)

Not applicable. The phase changes how code waits and reads time. It renders no dynamic data.

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Gate on this tree | `bash scripts/time-inventory.sh --gate` | rc=0; `unclassified=0 ... unmarked=0` | PASS |
| Gate self-test | `bash scripts/time-inventory.sh --self-test` | `TIME INVENTORY self-test ok` | PASS |
| Manual clock wakes sleepers | macOS job log of CI run 49436092398 | the 5 tests of truth 2 are `ok` | PASS |
| Engine waits on the store clock | same log | `a_slot_wait_ends_on_the_store_clock ... ok`, `keep_alive_renews_on_the_clock ... ok` | PASS |
| Phase-close crash gate | `gh run view 48778471835` | `completed success`, head `009225d3` | PASS |

No local `cargo test` was run. The CI run tests the same code.

### Probe Execution

Step 7c: SKIPPED. The phase declares no probe, and the repository has no `scripts/*/tests/probe-*.sh`.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| VT-01 | 45-01, 45-03, 45-04, 45-05, 45-10, 45-11 | Waits and time reads of `slicefs` and `storage-engine` go through `Clock`; a listed few with a reason; the manual clock wakes sleepers | SATISFIED | Truths 1 and 2 |
| VT-02 | 45-02 | `storage-s3` tests use `pause()` and `advance()` in place of real sleeps | SATISFIED | Truth 3 |
| VT-03 | 45-03, 45-06, 45-07, 45-08, 45-09, 45-10, 45-11 | #390 tests on the manual clock through `App`; real time only for real processes, signals or a FUSE mount, and then an event wait | BLOCKED (partial) | Truth 4: #451 and #466 are fixed waits in in-process tests; the `real-latency` class has no owner override |

No orphaned requirements: REQUIREMENTS.md maps only VT-01, VT-02 and VT-03 to Phase 45.

Record gaps (not code gaps):
- The 11 plan SUMMARY files use the frontmatter key `requirements`, not `requirements-completed`.
- REQUIREMENTS.md marks VT-03 `[x]` Complete. This report finds it partial.
- ROADMAP.md shows the 11 plans of Phase 45 as `[ ]`. All 11 PRs (#415, #416, #423, #427, #428, #448, #453, #464, #468, #477, #484) are MERGED.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `crates/slicefs-cli/tests/ctl_spool_tests.rs` | 340 | fixed real wait, 300 ms (#451) | Blocker for VT-03 text | On a busy host the test can pass with no check of its case |
| `crates/slicefs/src/fuse_callbacks.rs` | 1389 | fixed real wait, 100 ms (#466) | Blocker for VT-03 text | On a slow host the test can pass with no check of the drain |
| manual-clock tests (lease, collector, follow) | - | 60 s real-time watchdog fires under high disk load (#463) | Warning | Touches the goal clause "do not depend on the speed of the machine". The watchdog is the hang guard of CONTEXT.md, so no SC text is broken. |
| `crates/storage/src/mem_shared.rs` (test store) | - | a held call goes after 10 s of real time (#460) | Warning | `seal.rs` held-call tests can fail on a starved host. The `storage` crate is out of scope by CONTEXT.md [Crate scope]. |
| `crates/storage-s3/tests/tls.rs` | 83, 92 | `S3Store::connect` with a real-time runtime | Info | The test has no sleep. If the untrusted-certificate call is retried, the library backoff (`lib.rs:228-235`, 20 ms times 4 per try, 4 tries) waits in real time. Not confirmed. The test takes 0.89 s in CI. |

No `TBD`, `FIXME` or `XXX` and no `TODO`, `HACK` or `PLACEHOLDER` in the 68 code, script and doc files of the 11 phase PRs.

### Human Verification Required

None as a separate item. The override decision below is part of the gap.

### Gaps Summary

One root cause: the phase changed the VT-03 rule. The requirement says that a real-time test "waits for an event, not for a fixed time", and only for real processes, signals or a FUSE mount. The plans (rule 3) and the gate allow a fixed wait that names an open issue or a listed exception (`other-process`, `real-latency`, `watchdog`). The gate checks this changed rule, so it is green. The requirement text is stricter.

The real misses are small:
1. Two in-process tests have a fixed wait with no event: #451 and #466. Both are open bugs. Fix each with a test hook (the issues say how), or accept them with an owner override.
2. The `real-latency` exception (the stress harness and the lock-stats rows) and the fixed lock-order waits of `unmount.rs` are not in the requirement text. These tests measure real time, so a virtual clock cannot replace it. This needs an owner decision.

Tech debt that does not break an SC text: #460 and #463. Both are open, with label `bug`. Phase 46 (complete) does not cover them.

The #390 closing comment (2026-12-14) says "The open follow-ups #451, #460, #463 and #466 stay open." That is a record of the follow-ups. It is not an override of the VT-03 text.

**Override suggestion.** If the owner accepts the current state, add this to the frontmatter and verify again:

```yaml
overrides:
  - must_have: "SC4 (VT-03): a test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time"
    reason: "A test may also stay on real time when real time is what it measures (real-latency: stress harness, lock-stats rows). Fixed waits that order a lock release against a real flock wait are accepted. The two in-process fixed waits of #451 and #466 are accepted until those bugs are fixed."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

---

_Verified: 2026-12-15T02:16:09Z_
_Verifier: Claude (gsd-verifier)_
