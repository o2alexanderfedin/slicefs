---
phase: 44-engine-correctness
verified: 2026-12-10T11:32:41Z
status: passed
score: 5/5 must-haves verified (SC3 by owner override)
verified_code: "origin/develop 1689e971 (merge of PR #420), read in a detached worktree"
covered_files:
  - .planning/phases/44-engine-correctness/44-01-PLAN.md
  - .planning/phases/44-engine-correctness/44-01-SUMMARY.md
  - .planning/phases/44-engine-correctness/44-02-PLAN.md
  - .planning/phases/44-engine-correctness/44-02-SUMMARY.md
  - .planning/phases/44-engine-correctness/44-03-PLAN.md
  - .planning/phases/44-engine-correctness/44-03-SUMMARY.md
  - .planning/phases/44-engine-correctness/44-04-PLAN.md
  - .planning/phases/44-engine-correctness/44-04-SUMMARY.md
  - .planning/phases/44-engine-correctness/44-05-PLAN.md
  - .planning/phases/44-engine-correctness/44-05-SUMMARY.md
  - .planning/phases/44-engine-correctness/44-CONTEXT.md
covered_digest: "v4:sha256:01a3a7d3c9d28766ab2748bbd44026eae6fcef4e685acc5055c94333ea26f127"
behavior_unverified: 0
overrides_applied: 2
overrides:
  - must_have: "The bounds of wait_step, the busy-store retries, flush_wal and the commit gate read lock add up to less than the 200 s submit and drain limits"
    reason: "Owner standing rule: cure causes, never raise a bound or add timeouts or retries. flush_wal is an fsync that cannot be stopped, so it gets no time limit; it counts as progress for the no-progress watchdog (44-CONTEXT.md line 27). release and releasedir wait for the gate with no deadline, so they always free their handle (44-03 owner decision). The 130.2 s sum (REQUEST_MAX 120 s + one store wait 10 s + 0.2 s throttle) bounds wait_step, the busy-store retries and the commit gate read lock. No code change."
    accepted_by: "owner"
    accepted_at: "2026-12-15T02:09:27Z"
  - must_have: "A daemon on a slow disk that still makes progress does not abort (CORR-03, SC3 first sentence)"
    reason: "Owner answer of 2026-12-15: accept CORR-03. There is no flush time limit, by the rule 'cure causes, no timeouts'. The code and the unit tests of the no-progress watchdog are present and wired (see truth 3). The slow-disk check on a real slow disk stays open in #170 as a follow-up check; it does not block this phase."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:19:55Z"
re_verification:
  previous_status: human_needed
  previous_score: 4/5
  updated: "2026-12-15T04:19:55Z"
  change: "Second record update. The owner accepted CORR-03 on 2026-12-15 (no flush time limit; rule 'cure causes, no timeouts'; the slow-disk check stays in #170). SC3 is passed by override. The earlier update (2026-12-15T02:09:27Z) recorded the flush_wal wording override. No code was read again and no code changed."
overridden_unverified_items:
  - truth: "SC3 (first sentence): a daemon on a slow disk that still makes progress does not abort"
    test: "Run a heavy write load on a really slow Linux disk (real HDD, network disk or busy shared disk) with --workers 4 and with --workers 1, for longer than 200 s of queue pressure; or add a test that drives Pool::submit with a short limit and a job that does store puts for longer than the limit"
    expected: "No '[pool] ... no progress: abort' line, no abort, no EIO on write or fsync, no 'did not end in time' line"
    accepted: "owner override of 2026-12-15; the check stays open in #170 and does not block the phase"
    why_human: "Only the decision fn Watch::check is unit-tested with fixed instants. No test drives the real Pool::submit or drain past the limit with a slow job that ticks, and no test shows that a store put on a worker reaches Progress::store_ticks (44-03 and 44-04 SUMMARY say so). The real slow-disk check is the open close check of #170."
human_verification: []
follow_up_checks:
  - tracking_issue: "#170"
    test: "Slow-disk run of SC3 (see behavior_unverified_items): heavy write load on a really slow Linux disk, in Docker, for more than 200 s of queue pressure"
    expected: "The daemon does not abort; no EIO on write or fsync"
    why_human: "Needs a real slow disk and a FUSE mount in Docker; no automated test covers the full path (store put -> store_ticks -> submit watchdog)"
---

# Phase 44: Engine correctness Verification Report

**Phase Goal:** The engine has no known data-loss race. A read-only mount is safe from a collector on another machine. The worker pool does not abort a daemon that still makes progress.
**Verified:** 2026-12-10T11:32:41Z
**Status:** passed (SC3 by owner override)
**Re-verification:** Yes, two record updates. On 2026-12-15T02:09:27Z the owner override for the `flush_wal` wording of SC3 went into the frontmatter. On 2026-12-15T04:19:55Z the owner accepted CORR-03 as a whole (no flush time limit; rule "cure causes, no timeouts"; the slow-disk check stays in #170). The code was not read again.

**Code under check:** `origin/develop` at `1689e971` (merge of PR #420), in a detached worktree. The main checkout (`planning/phase-44-exec`) is behind `origin/develop` for every code file of this phase (for example `crates/slicefs/src/retry.rs` is not there). For that reason the fingerprint covers only the phase docs, not the code files. Read the evidence below against `1689e971`.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | A test stops the collector at each of the 5 race points of #325 during a fork or an adopt. The new branch or tag reads back all of its data. No read returns `Corrupt`. | VERIFIED | `crates/storage-engine/tests/fork.rs`: the `round()` helper stalls the collector actor with a Sim plan at three call-order markers and asserts that all three were reached. There are 12 `race_*` tests: all 5 points together, and each point alone, for fork and for adopt. Each test unwraps the read of the new name, so a `Corrupt` result fails it. The fix is in `collect.rs` step 8: `live_names_digest()` runs after the second lease read, and on a mismatch the round dooms nothing (`out.skipped += 1`, `doomed = []`). Run: `cargo test -p storage-engine --test fork`: 22 passed, with the 12 race tests and `a_skipped_round_leaves_a_clean_state`. Red evidence on the old code is in 44-01-SUMMARY (2 all-points cases gave `Corrupt`). |
| 2 | A read-only mount of an `ro_compat` store writes a hold lease and nothing else. A collector on a second host does not delete a pack that the mount needs. The mount shows no read error. | VERIFIED | `mount.rs` tests `ro_compat_mount_writes_only_its_hold_lease` (tree diff: exactly one `lease/<id>` record and its `local/lease+<id>.lock`; the tree after stop is equal to the tree before; the renew thread runs) and `a_ro_compat_mount_keeps_its_commit_against_a_collector_of_another_host` (a second `App` with its own local folder and other host ids writes a new head; its collector runs with no grace; `done.packs == 0`; every file reads back equal to the source). Run: `cargo test -p slicefs --lib ro_compat`: 9 passed. Scrub and stats: `cargo test -p slicefs-cli --test scrub_report_tests`: 15 passed, with `scrub_of_a_ro_compat_store_holds_against_a_collector_of_another_host` and `stats_of_...`. Collector hold rules: `cargo test -p storage-engine --test dead_leases`: 11 passed. Limit: the second host runs in the same process, with no FUSE kernel mount. |
| 3 | A daemon on a slow disk that still makes progress does not abort. The bounds of `wait_step`, the busy-store retries, `flush_wal` and the commit gate read lock add up to less than the 200 s submit and drain limits. | PASSED (override) | Present and wired: `request.rs` (`REQUEST_MAX` 120 s, one deadline for each job, entered in `MountedFs::run`); `wait_step`, `busy_retrying`, `handle_write_retrying` and `gate_shared_bounded` read it; `pool.rs` `submit` and `close_and_wait` use `Watch::check_now` (abort only after 200 s with no progress); progress comes from job end, `chunk_store::with_progress` store ticks, `tick()` in `wait_step` and `uninterruptible(flush_wal)`. Tests run: `cargo test -p slicefs --lib deadline` 12 passed (`wait_step_ends_at_the_request_deadline`, `a_busy_retry_stops_at_the_request_deadline`, `the_gate_wait_ends_at_the_request_deadline`, ...); `cargo test -p slicefs --lib pool::` 8 passed (`watch_*`, `a_job_end_is_progress_of_the_pool`, `uninterruptible_...`). Not shown by a test: the real `Pool::submit` past its limit with a slow job that still ticks, and the store-put path to `store_ticks`. Wording: the code does not bound `flush_wal` (it counts as progress) and gives `release`/`releasedir` no deadline. Both are owner decisions (44-CONTEXT.md line 27; 44-03 SUMMARY). **Second sentence (the sum): PASSED (override).** Override: the owner standing rule is "cure causes, never raise a bound or add timeouts or retries", so `flush_wal` gets no time limit and counts as progress; accepted by owner on 2026-12-15T02:09:27Z. **First sentence (no abort on a slow disk): PASSED (override).** No test drives this path end to end. The owner accepted CORR-03 on 2026-12-15; the slow-disk check stays open in #170 as a follow-up check. |
| 4 | With `--workers 1`, a mount answers other requests while one write waits on a busy store. | VERIFIED | `retry.rs` (`RetryPark`, `retry_or_park`, 1143 lines). The write, flush and fsync callbacks in `fuse_callbacks.rs` call `retry_or_park`. `mount.rs:1370` starts `RetryPark` for all worker counts, so also for 1 worker (no pool, the reader thread runs the job). Test `store_busy_tests::a_parked_write_lets_other_requests_run`: the write is parked, then `getattr` is answered on the same thread while the write has no reply yet, and the write completes with the right content. Run: `cargo test -p slicefs-cli --test store_busy_tests` 6 passed; `cargo test -p slicefs --lib retry::` 12 passed; `destroy_drains_the_park` passed. Limit (stated in the #174 close comment): the first attempt still runs on the request thread and can wait one store slot wait (10 s in a mount) before it parks. The test helper `park_write` copies the callback shape; it does not go through the fuser callback. |
| 5 | A crashed machine remounts its own branch with no 15-minute wait, shown by a test on `develop`. #313 and #174 are closed with their evidence, and the Linux job of `ci.yml` has a job-level `timeout-minutes`. | VERIFIED | `cargo test -p storage-engine --test takeover` on `1689e971`: 29 passed, with `same_host_remount_after_a_crash_is_fast` (under 2 s, `Verdict::SameKernel`, host with no machine id) and `a_restart_is_taken_over_on_a_dir_home` (`Verdict::Restarted`, 1.1 s to 5 s). GitHub: #313, #174, #325, #356 are CLOSED (2026-12-10) with evidence comments; #313's comment names both tests, the CI runs and the limits; #174's comment maps WR-01..03, IN-01..06 and the #170 items. `ci.yml`, Linux job: `timeout-minutes: 30` with a comment that names the source (21.5 min, run 47541659624, 691 runs). |

**Score:** 5/5 truths verified (SC3 by owner override; its slow-disk check stays in #170)

### Plan must-haves (merged in; none reduce the roadmap scope)

All plan truths of 44-01..44-05 map to the 5 rows above. The ones that are not in a row were checked here:

| Plan truth | Status | Evidence |
|------------|--------|----------|
| 44-01: no name list in RAM; a fixed-size digest | VERIFIED | `NamesDigest { count: u64, sum: u128 }`, folded during `walk_names` |
| 44-01: the skipped count shows in the round line | VERIFIED | key link `c.skipped` in `slicefs/src/collector.rs` (gsd key-links 3/3) |
| 44-02: ro_compat rule text says "lease records only" | VERIFIED | `git grep` on `origin/develop`: `header.rs` lines 23, 996, 1099 and `docs/design/store-format.md:308` ("write lease records only, never data") |
| 44-03: `--workers` above 65,536 refused; `Pool::new` does not overflow | VERIFIED | `cargo test -p slicefs-cli --lib workers_above` 2 passed; `pool_new_with_a_count_that_overflows_is_an_error` passed |
| 44-04: per-inode order; byte bound; drain at destroy; retry thread is a request thread | VERIFIED | `two_parked_writes_to_one_file_keep_their_order`, `retry::tests` (12), `destroy_drains_the_park`, `the_retry_thread_is_a_request_thread` all passed |
| 44-05: CI limit comment, #174/#313/#325/#356 closed, #170 mapped | VERIFIED | `ci.yml` read; commit `d54e2bb6` message has "21.5 min" and "run 47541659624"; `gh issue view`: 4 closed, #170 open with a mapping comment |

### Required Artifacts

`gsd-tools query verify.artifacts` with the worktree as the working folder: 44-01 3/3, 44-02 4/4, 44-03 4/4, 44-04 3/3, 44-05 1/1, all passed. (Run from the main checkout, 44-04 fails 0/3 because that branch does not have the code. This confirms that the check read the worktree.)

| Artifact | Status | Details |
|----------|--------|---------|
| `crates/storage-engine/src/collect.rs` | VERIFIED | `live_names_digest`, `NamesDigest`, step 8 skip, `Collected.skipped` |
| `crates/storage-engine/tests/fork.rs` | VERIFIED | 12 race tests, skipped-round test |
| `crates/slicefs/src/collector.rs` | VERIFIED | `skipped` in the round line and sums |
| `crates/slicefs/src/mount.rs`, `open.rs`, `lease.rs`, `scrub.rs`, `stats.rs` | VERIFIED | hold for the read-only arm, `start_hold`, `open_front(.., hold = true)` |
| `crates/slicefs/src/request.rs` | VERIFIED | 208 lines, `RequestScope`, `REQUEST_MAX` |
| `crates/slicefs/src/pool.rs` | VERIFIED | `Progress`, `Watch`, `tick`, `uninterruptible`, `WORKERS_LIMIT`, sum in comments |
| `crates/slicefs/src/retry.rs` | VERIFIED | `RetryPark`, `retry_or_park`; 3 `loom_retry_*` models present (not run here) |
| `.github/workflows/ci.yml` | VERIFIED | Linux job `timeout-minutes: 30` with source comment |

### Key Link Verification

`gsd-tools query verify.key-links` (worktree): 44-01 3/3, 44-02 3/3, 44-03 4/4, 44-04 4/4, 44-05 1/1, all verified. Read by hand too: `MountedFs::run` enters `RequestScope::enter(REQUEST_MAX)`; `serve` takes `gate_shared_bounded`; `submit`/`close_and_wait` call `Watch::check_now`; `chunk_store::note_progress` is called from `engine.rs` put/read and `lib.rs`; `flush_wal` runs in `pool::uninterruptible` (`handlers.rs:345,356`); `mount.rs` starts `RetryPark` and passes it to `MountedFs::with_park`.

### Data-Flow Trace (Level 4)

Not applicable: no rendered data. The data paths that matter (fork read-back, hold record to collector, parked write to file content) are covered by the read-back asserts of the tests above.

### Behavioral Spot-Checks

All run on `origin/develop` `1689e971`, one test target or filter per command:

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| 5-point fork/adopt race | `cargo test -p storage-engine --test fork` | 22 passed, 0.90 s | PASS |
| ro_compat mount hold, two hosts | `cargo test -p slicefs --lib ro_compat` | 9 passed | PASS |
| ro_compat scrub/stats hold | `cargo test -p slicefs-cli --test scrub_report_tests` | 15 passed | PASS |
| hold rules in the collector | `cargo test -p storage-engine --test dead_leases` | 11 passed | PASS |
| request deadline on each wait | `cargo test -p slicefs --lib deadline` | 12 passed | PASS |
| pool watchdog decision | `cargo test -p slicefs --lib pool::` | 8 passed | PASS |
| `--workers 1` park | `cargo test -p slicefs-cli --test store_busy_tests` | 6 passed | PASS |
| retry park units | `cargo test -p slicefs --lib retry::` | 12 passed | PASS |
| destroy drains the park | `cargo test -p slicefs --lib destroy_drains` | 2 passed | PASS |
| `--workers` limit | `cargo test -p slicefs-cli --lib workers_above` | 2 passed | PASS |
| crash remount (#313) | `cargo test -p storage-engine --test takeover` | 29 passed | PASS |
| slow disk, no abort | (no test exists) | - | SKIP (human) |

CI on `develop`: `ci.yml` run 48530514516 on `54f2c6f6` (all code merges of Phase 44) is green. Run 48534271263 on `1689e971` (the verified head, merge of PR #420) completed with success.

Crash gate (`crash.yml`, both modes, 50 rounds) on each merged PR head, checked with `gh run view`: #406 `d202cb52` run 48420507966 success; #409 `e4d26990` run 48448183124 success; #408 `ca10b57e` run 48449928801 success; #411 `dc5fd55b` run 48500656272 success.

### Probe Execution

No probes. The plans declare no `probe-*.sh` script, and this is not a migration or tooling phase.

### Requirements Coverage

| Requirement | Source Plan | Description (short) | Status | Evidence |
|-------------|-------------|---------------------|--------|----------|
| CORR-01 | 44-01 | Fork/adopt never loses a pack; 5-point test | SATISFIED | Truth 1 |
| CORR-02 | 44-02 | ro_compat read-only mount writes a hold lease; two-host test | SATISFIED | Truth 2 |
| CORR-03 | 44-03 | Real upper bound below 200 s; slow daemon does not abort | SATISFIED (override) | Truth 3: code and unit tests present. Owner override of 2026-12-15: no flush time limit (rule: cure causes, no timeouts). The slow-disk behavior is not tested; that check stays in #170 |
| CORR-04 | 44-04 | Busy retry holds no worker; `--workers 1` answers others | SATISFIED | Truth 4 (limit: the first attempt can wait 10 s) |
| CORR-05 | 44-03, 44-04, 44-05 | Linux job `timeout-minutes`; #174 info items fixed or closed with a reason | SATISFIED | `ci.yml`; #174 comment: IN-01/02/04/05 fixed (checked in code: each write attempt calls `fs.throttle_write()` in the callback closures; `retry.rs:524` prints `busy_wait_ms` apart from `gate_wait_ms`; `require_gate(true)` on the no-pool path in `MountedFs::run`; `WORKERS_LIMIT` test passed), IN-03 closed with a reason, IN-06 moved to #421, release/replay/commit busy items moved to #422 (both open) |
| CORR-06 | 44-05 | Crashed machine remounts with no 15-min wait; #313 closed | SATISFIED | Truth 5 |

No orphaned requirements: REQUIREMENTS.md maps CORR-01..06 to Phase 44, and each is claimed by a plan.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (phase files) | - | `TBD` / `FIXME` / `XXX` / `todo!` / `unimplemented!` | none | Only hit: `handlers.rs:1839`, test data `b"XXXXXXXXXX"`. Not a marker. |

Info items (not blockers):

- The crash run 48462605597 named in 44-04-SUMMARY failed in kill mode (`refs-check: ref ... was not made by the actor`) on the older head `e618a496`. The cause was the crash test model; PR #413 (`fix(crash): keep an in-flight tag or pin as "maybe" across rounds`) fixed it, and the merged head `dc5fd55b` has the green run 48500656272.
- 44-01 open question: the order "hold made after L2, name deleted before the re-read, then a fork from that reader" has no test. RESEARCH says it is the same rule as for any reader opened after step 6. It is not part of #325.
- Known cost of 44-01: a round that sees a commit during its step-8 name walk dooms nothing (`skipped N`). Under a constant stream of commits, rounds can skip many times.
- #421 and #422 are open follow-ups. No later phase of this milestone names them. They are recorded and not part of the Phase 44 criteria.

### Human Verification Required

#### 1. Slow-disk run (SC3, first sentence), tracked by #170: accepted by override

The owner accepted CORR-03 on 2026-12-15. This check does not block the phase. It stays open in #170.


**Test:** In Docker on Linux, put a heavy write load (for example 4 x 2 GiB) on a really slow disk (real HDD, network disk, or a busy shared disk) with `--workers 4`, and again with `--workers 1`, so that the request queue stays full for more than 200 s.
**Expected:** No `[pool] ... with no progress: abort` line, no abort, no EIO on write or fsync, no "did not end in time" line.
**Why human:** Only `Watch::check` is tested, with fixed instants. No test drives the real `Pool::submit` or drain past its limit with a slow job that still ticks, and no test shows that a store put on a worker reaches `Progress::store_ticks`. This is also the open close check of #170. An automated option: add a test that runs `Pool::with_limits(1, 1, .., short limit)`, keeps the queue full, and runs a job that does store puts for longer than the limit.

#### 2. Wording of the SC3 sum (owner): closed by override

The owner accepted the wording on 2026-12-15 by the standing rule "cure causes, never raise a bound or add timeouts or retries". `flush_wal` has no time limit and counts as progress. `release` and `releasedir` have no deadline. The 130.2 s sum bounds the other waits. The override is in the frontmatter (`overrides_applied: 1`). No code changed.

### Gaps Summary

No code gap was found. All five criteria have code on `develop` with tests that pass, except one part of SC3: the code and the unit tests for "a slow daemon that still makes progress does not abort" are present and wired, but no test runs that path end to end, and the real slow-disk check (#170) was not done. The SC3 sum is enforced for `wait_step`, the retries and the gate. It does not bound `flush_wal` or `release`/`releasedir`, by owner decision; the roadmap text does not say this. The wording item is closed by an owner override (rule: cure causes, no timeouts). On 2026-12-15 the owner also accepted the slow-disk part of CORR-03 by override; the real slow-disk check stays open in #170. Thus the status is `passed`.

---

_Verified: 2026-12-10T11:32:41Z_
_Verifier: Claude (gsd-verifier)_
