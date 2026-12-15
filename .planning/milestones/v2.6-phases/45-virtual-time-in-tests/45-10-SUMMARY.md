---
phase: 45-virtual-time-in-tests
plan: 10
subsystem: ci, docs
tags: [time-inventory, gate, VT-01, VT-03, adr]
status: complete
requires: [45-01, 45-02, 45-03, 45-04, 45-05, 45-06, 45-07, 45-08, 45-09, 45-11]
provides: [scripts/time-inventory.sh, "CI step Time inventory (VT-01, VT-03)", "ADR 0002 clock section after Phase 45"]
affects: [.github/workflows/ci.yml, docs/design/adr/0002-composition-root.md, docs/design/clocks.md]
tech-stack:
  added: []
  patterns: ["inventory script with RULES table, --gate and --self-test (model: storage-inventory.sh)"]
key-files:
  created: [scripts/time-inventory.sh]
  modified: [.github/workflows/ci.yml, docs/design/adr/0002-composition-root.md, docs/design/clocks.md]
decisions:
  - "Test regions of crates/chunk-store/src/sync.rs are out-of-scope (chunk-store tests are deferred by [Crate scope]); its prod regions are gated"
  - "The marker of a test sleep may be any line of the contiguous // comment block right above the sleep"
  - "Only sleeps count in test regions and test files; prod hits are sleep, timed wait, wall read, Instant::now and .elapsed()"
metrics:
  duration: "about 2 h"
  completed: 2026-12-11
estimate:
  tokens: 80000
  tasks: 3
actuals:
  tokens: 8883
  tasks: 3
  commits: 7
plan_head_before: 009225d3de74c31a7d00f6a7f3c7dc1440682f06
plan_head_after: 550cf6f340db50c56fd999eea28758e81fe4316f
---

# Phase 45 Plan 10: Time inventory gate Summary

`scripts/time-inventory.sh` classes every sleep, time read and timed wait of the production code of `slicefs`, `storage-engine` and `chunk-store/src/sync.rs` by a file+fn+text RULES table, gates real sleeps in tests on a `// real time:` reason, and runs in `ci.yml`; ADR 0002 (and clocks.md) say what the clock of `App` controls after Phase 45.

- PR: **#484** into `develop`, branch `feature/45-10-time-inventory-gate`, head `550cf6f340db50c56fd999eea28758e81fe4316f` (contains `origin/develop` 9bc5b934).
- Phase-close crash gate on `develop`: `crash.yml` mode=both rounds=50, run id **48778471835**, head SHA `009225d3de74c31a7d00f6a7f3c7dc1440682f06` (= `origin/develop` at dispatch). `develop` later moved to 9bc5b934 (PR #478, plan 46-11: only `crates/storage-engine/tests/takeover.rs`, 13+/8-), so the newest crash run is no longer on the head of `develop`; no second run was dispatched. Dispatched after the merged checks of `feature/45-03-periodic-threads`, `feature/45-04-request-clock`, `feature/45-11-engine-waits` each printed 1. Not waited for (in_progress).
- #390 comment: https://github.com/o2alexanderfedin/slicefs/issues/390#issuecomment-7619856679
- `actuals.tokens` = chars/4 of `git diff 009225d3..HEAD -- scripts .github docs` (35532 chars). `commits: 7` = `git rev-list --count --first-parent 009225d3..HEAD` (6 commits of this plan and one merge of `develop`).

## Commits

| Hash | Message |
|---|---|
| 442c2f4e | test(45-10): the time inventory self-test |
| ed7a1c79 | feat(45-10): the time inventory gates production waits in CI |
| 2ee7e351 | test(45-10): a real sleep in a test needs a reason |
| 0889d6e2 | feat(45-10): the time inventory gates real sleeps in tests |
| 6a7b2b8f | docs(45-10): the clock of App after Phase 45 |
| 319634e2 | fix(45-10): short labels for the test counts of the total line |
| 550cf6f3 | Merge develop into feature/45-10-time-inventory-gate |

## Red evidence

Task 1 red (442c2f4e, empty RULES, no classifier), `bash scripts/time-inventory.sh --self-test`, rc=1:
```
ok    A: a real sleep in a prod fn is unclassified
FAIL  B: a condvar wait with .slice( on its line is clock: default=1 (want 0) gate=1 (want 0) classes=[unclassified ] (want [clock ])
ok    B2: a wait whose time comes from an earlier line is unclassified
ok    H: a wall-clock read in a fn with no wall rule is unclassified
FAIL  H: a wall-clock read in a fn with a wall rule is wall: default=1 (want 0) gate=1 (want 0) classes=[unclassified ] (want [wall ])
ok    C: a sleep in a cfg(test) fn before the test module is test
ok    C2: a sleep after a cfg(test) impl block is prod
ok    D: a usage error exits 2
TIME INVENTORY self-test FAILED: 2 case(s)
```

Task 2 red (2ee7e351, no test rule), rc=1:
```
FAIL  C: a sleep in a cfg(test) fn before the test module is a test hit: default=0 (want 0) gate=0 (want 1) classes=[test ] (want [test-unmarked ])
FAIL  E: an event poll in a loop is test-event-poll: ... classes=[test ] (want [test-event-poll ])
FAIL  E2: an event poll with no loop is test-unmarked: ... gate=0 (want 1) classes=[test ] (want [test-unmarked ])
FAIL  F: a test sleep with no reason is test-unmarked: ... gate=0 (want 1) classes=[test ] (want [test-unmarked ])
FAIL  F: the gate does not name crates/storage-engine/tests/pause.rs:3
FAIL  F2: a fixed wait with an issue number is test-fixed-wait: ... classes=[test ] (want [test-fixed-wait ])
FAIL  F3: a fixed wait with a listed exception is test-fixed-wait: ... classes=[test ] (want [test-fixed-wait ])
FAIL  F4: a fixed wait with an unknown tag is test-unmarked: ... gate=0 (want 1)
FAIL  F4: the old form of the reason is test-unmarked: ... gate=0 (want 1)
ok    G: a test sleep under a deferred path is out-of-scope
TIME INVENTORY self-test FAILED: 9 case(s)
```
(G was already green: the deferred-path scope came in Task 1.)

Final self-test: 17 cases ok, `TIME INVENTORY self-test ok`, rc=0 (BSD awk on macOS; also mawk in the Debian `slicefs-fusetest` image, same total line apart from bench=0 because benchmarks/ was not copied).

## Mutation outputs (not committed; each file restored with `git checkout -- <file>`)

1. `std::thread::sleep(std::time::Duration::from_millis(10));` added as the first line of `timed_commit` in `crates/slicefs/src/commit_timer.rs`:
```
gate rc=1
time-inventory: 1 prod hit(s) unclassified:
  crates/slicefs/src/commit_timer.rs:64 fn timed_commit
```
2. Line 188 (`// real time: event poll: the end of a real child process`) removed from `crates/slicefs-cli/tests/lease_tests.rs`:
```
gate rc=1
time-inventory: gate: 1 test sleep(s) with no reason (see the classes of test hits in the header):
  crates/slicefs-cli/tests/lease_tests.rs:188 fn slicefs_client
default rc=0
```

## `total` line of `--gate` (head 550cf6f3)

```
total	prod=47	test=44	out-of-scope=35	bench=11	clock=11	clock-impl=9	primitive=1	wall=7	other-process=14	lock-stats=5	unclassified=0	event-poll=22	fixed-wait=22	unmarked=0
```

The test counts have the short labels `event-poll`, `fixed-wait` and `unmarked` (commit 319634e2); the hit records keep the class names `test-event-poll`, `test-fixed-wait` and `test-unmarked`. `bash scripts/time-inventory.sh | grep -c "test-unmarked"` prints 0.

## Rules and hit counts

| Class | File | Fn | Hits |
|---|---|---|---|
| clock | slicefs/src, storage-engine/src, chunk-store/src/sync.rs | * (text: `.wait_timeout(`/`.wait_for(` ... `.slice(` on one line) | 11 |
| clock-impl | storage-engine/src/store.rs | default (SystemClock start) | 1 |
| clock-impl | storage-engine/src/store.rs | now | 1 |
| clock-impl | storage-engine/src/store.rs | sleep | 1 |
| clock-impl | storage-engine/src/manual_clock.rs | settle, sleep | 6 |
| primitive | chunk-store/src/sync.rs | wait_for (`self.0.wait_for(&mut guard.g, timeout)`) | 1 |
| lock-stats | chunk-store/src/sync.rs | drop, acquire, try_lock | 5 |
| wall | slicefs/src/util.rs | epoch, ts | 2 |
| wall | slicefs/src/roots.rs | read | 1 |
| wall | slicefs/src/ctl.rs | send (UUIDv7 id) | 1 |
| wall | slicefs/src/filesystem.rs | now_pair, system_now | 2 |
| wall | slicefs/src/fuse_callbacks.rs | setattr | 1 |
| other-process | slicefs/src/ctl.rs | take_lock | 2 |
| other-process | slicefs/src/ctl.rs | send (`thread::sleep(POLL)`) | 1 |
| other-process | slicefs/src/header.rs | try_store_lock | 2 |
| other-process | slicefs/src/unmount.rs | run_unmount (`thread::sleep(Duration::from_secs(1))`) | 1 |
| other-process | slicefs/src/unmount.rs | wait_exit, wait_store_free, wait_daemon | 8 |

The loom twin of the condvar wrapper (sync.rs:152) has no hit now (it calls `wait`), so it has no rule.

## Rule-3 findings

None. Every production hit of the scan maps to a reason in the Facts list of the plan. The two production waits of `ctl.rs` after the `#[cfg(test)] impl Prepared` (lines 254 and 690, the 45-08 note) are prod hits (brace-matched region; fixture C2 covers this shape) with classes `other-process`.

## `test-fixed-wait` hits and tags

| Tag | Location |
|---|---|
| #451 (OPEN) | crates/slicefs-cli/tests/ctl_spool_tests.rs:340 |
| #466 (OPEN) | crates/slicefs/src/fuse_callbacks.rs:1387 |
| other-process | fuse_mount_tests.rs:86, fuse_mount_tests.rs:173, gc_cli_tests.rs:472, root_commit_tests.rs:531, store_spec_tests.rs:43, temp_branch_tests.rs:543 (slicefs-cli/tests); slicefs/src/unmount.rs:544, :547 |
| real-latency | lock_wait_rows.rs:120; stress_harness.rs:907, 1630, 1883, 1887, 1917, 1932, 1961, 1968 (slicefs-cli/tests); slicefs/src/fuset_watch.rs:132; slicefs/src/mount.rs:2199 |
| watchdog | crates/slicefs-cli/tests/stress_harness.rs:214 |

Counts: test-event-poll 22, test-fixed-wait 22 (other-process 8, real-latency 11, watchdog 1, issues 2), out-of-scope 35. No test sleep is unmarked; no `// real time:` line had to move (all 22 event polls have a loop line in the 6 lines above).

## Tests run

- `bash scripts/time-inventory.sh --self-test` rc=0; `--gate` rc=0 (each commit and before the push).
- `bash scripts/storage-inventory.sh --self-test` rc=0; `--gate` rc=0.
- `bash -n scripts/time-inventory.sh` ok. shellcheck is not on PATH.
- The script with mawk in Docker (`slicefs-fusetest` image): self-test ok, gate rc=0.
- The script with gawk in CI: step "Time inventory (VT-01, VT-03)" of the Linux job of run 48779981022 (head 550cf6f3): completed, success.
- No cargo test: no crate source changed. `scripts/safety/clippy.sh` not run (no Rust change).
- Plan verify: `grep -c "time-inventory.sh --gate" .github/workflows/ci.yml` = 1; `grep -c ManualClock docs/design/adr/0002-composition-root.md` = 2; `gh pr list --head feature/45-10-time-inventory-gate --base develop` = 1 PR; newest crash.yml run on develop headSha = `origin/develop` (same).

## Deviations from Plan

1. **[Precondition]** `git grep -c "clock: &dyn Clock" origin/develop -- crates/storage-engine/src/build.rs` printed 2, not 1 (a later plan added a second use). The fact it checks (the clock parameter in build.rs) is present; not blocking.
2. **[Rule 2 - docs] clocks.md updated too.** `docs/design/clocks.md` ("What does not read the clock") still said that the periodic threads, the flusher, the throttle and the step slices wait in real time. The ADR's dated note points to clocks.md as the current state, so it was fixed in the same docs commit (through af:plain). The dated note bullet of the ADR that said the same was also corrected. Files outside `files_modified`: `docs/design/clocks.md`.
3. **Task 1 total line.** The Task 1 commit double-counted test hits in `total` (test=88 for 44 hits; class = kind). The Task 2 commit removed that path; the final total is right.
4. **Missing SUMMARYs.** 45-05, 45-06, 45-08 and 45-09 have no SUMMARY file; the #390 comment takes their numbers from PR bodies #453, #464, #468 and #448.
5. **Scope choices** (decisions above): sync.rs test regions are out-of-scope; unscanned paths with real sleeps that are neither in scope nor in the plan's deferred list: `crates/storage-cli/src/main.rs:204`, `crates/slicefs-cli/examples/crash_load/{load.rs,refs.rs}`, `crates/object-core/src/hash.rs` (an `#[ignore]` speed test), `crates/storage-s3/src/lib.rs:235` (the tokio backoff of 45-02). They are listed here, not gated.
6. **clocks.md last line** (commit 319634e2): it now says that the inventory checks `slicefs` and `storage-engine`, not the write log timer or the S3 timer.
7. No STATE.md / ROADMAP.md / REQUIREMENTS.md update and no docs commit in the main checkout (exec rules).

## Issues filed

None. No flake was seen (no cargo tests were run; the script runs are deterministic).

## Self-Check: PASSED

- scripts/time-inventory.sh, .github/workflows/ci.yml step, ADR section: present on 550cf6f3.
- Commits 442c2f4e, ed7a1c79, 2ee7e351, 0889d6e2, 6a7b2b8f, 319634e2: ancestors of the PR head.
