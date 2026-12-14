---
phase: "45"
slug: "virtual-time-in-tests"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-09"
---

# Phase 45 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (Rust harness); `storage_engine::ManualClock` (plan 45-01); tokio `test-util` paused time (plan 45-02, dev only); `loom` under `--cfg loom` |
| **Config file** | none (workspace `Cargo.toml`); loom via `scripts/safety/model.sh`; the gate via `scripts/time-inventory.sh` (plan 45-10) |
| **Quick run command** | the one test target that the task touches, for example `cargo test -p storage-engine --test manual_clock` or `cargo test -p slicefs-cli --test lease_tests` |
| **Full suite command** | `cargo test --workspace` (Linux FUSE: `scripts/docker-linux-test/run.sh all`) |
| **Estimated runtime** | quick: under 60 s per target after the build; full suite in CI |

---

## Sampling Rate

- **After every task commit:** the test target of the task (the `<automated>` lines of the plan), and for a test-only change the mutation check of that file (the test must fail with the clock on `SystemClock` or the event removed)
- **After every plan wave:** `cargo test -p storage-engine -p slicefs -p chunk-store` and the `slicefs-cli` test files of the wave; `bash scripts/storage-inventory.sh --gate`
- **Before `/gsd-verify-work`:** CI green (`gh pr checks N` exits 0) for every plan PR; `crash.yml` both modes 50 rounds green on the PR head for 45-01, 45-03, 45-04, 45-05, 45-08, 45-11; `crash.yml` on `develop` after 45-03, 45-04 and 45-11 merged (orchestrator, before 45-05 merges) and again at phase close (45-10 Task 3); loom `MODEL ok` for 45-04, 45-05, 45-08; `scripts/time-inventory.sh --gate` green in CI (45-10)
- **Repeat runs:** each converted lease, collector, follower and request test passes 200 runs in a row (45-03, 45-06, 45-07); the storage-s3 spike test passes 200 runs with no spurious timeout (45-02)
- **Max feedback latency:** 120 seconds

---

## Per-Task Verification Map

| Requirement | Behavior | Test Type | Automated Command | File Exists | Status |
|-------------|----------|-----------|-------------------|-------------|--------|
| VT-01 | a StopSignal loop wakes once per period on a ManualClock advance | unit | `cargo test -p slicefs --lib stop::` | ❌ W0 (45-01) | ⬜ pending |
| VT-01 | ManualClock: exact wake, settle of tracked loops and slice waiters, `drive`, `advance_until`, real-time caps | integration | `cargo test -p storage-engine --test manual_clock` | ❌ W0 (45-01) | ⬜ pending |
| VT-01 | clock contract on SystemClock, VirtualClock, ManualClock | integration | `cargo test -p slicefs --test clock_contract` | file yes, cases W0 (45-01) | ⬜ pending |
| VT-01 | the clock of App is the clock of its stores | integration | `cargo test -p slicefs --test clock_contract the_app_clock_is_the_clock_of_its_stores` | ❌ W0 (45-01) | ⬜ pending |
| VT-01 | renew threads on the store clock; a live mount keeps its lease on a ManualClock | integration | `cargo test -p slicefs-cli --test lease_tests a_live_mount_keeps_its_lease` | file yes, conversion W0 (45-03) | ⬜ pending |
| VT-01 | collector and follower threads run on the manual clock | integration | `cargo test -p slicefs-cli --test collector_tests a_collector_thread_runs_on_the_manual_clock`; `--test follow_tests a_follower_polls_on_the_manual_clock` | ❌ W0 (45-03) | ⬜ pending |
| VT-01 | upload slot wait and `keep_alive` on the store clock | integration | `cargo test -p storage-engine --test seal` and `cargo test -p storage-engine --test build` | file yes, cases W0 (45-11) | ⬜ pending |
| VT-01 | a parked busy write gives up at the busy limit of the mount clock | integration | `cargo test -p slicefs-cli --test store_busy_tests a_parked_write_gives_up_on_the_manual_clock` | ❌ W0 (45-04, after #411) | ⬜ pending |
| VT-01 | request deadline carries its clock | unit | `cargo test -p slicefs --lib request::` | file yes, cases W0 (45-04) | ⬜ pending |
| VT-01 | a request on a ManualClock file system ends at its deadline (tracer) | unit | `cargo test -p slicefs --lib fuse_callbacks::` | file yes, case W0 (45-04, after #411) | ⬜ pending |
| VT-01 | commit timer commits on the manual clock | integration | `cargo test -p slicefs-cli --test mount_clock_tests a_commit_timer_commits_on_the_manual_clock` | ❌ W0 (45-04) | ⬜ pending |
| VT-01 | pool, retry park, request deadline and gate models still pass | loom | `MODEL_CRATES=slicefs scripts/safety/model.sh` | yes | ⬜ pending |
| VT-01 | an idle dirty file is saved when the manual clock passes the idle time | integration | `cargo test -p slicefs-cli --test mount_clock_tests an_idle_file_is_saved_on_the_manual_clock` | ❌ W0 (45-05) | ⬜ pending |
| VT-01 | throttle and step waits end on the clock; `SyncWait::wait_on` | integration + unit | `cargo test -p slicefs-cli --test mount_clock_tests`; `cargo test -p chunk-store --lib sync::`; `cargo test -p slicefs --lib filesystem::` | ❌ W0 (45-05) | ⬜ pending |
| VT-01 | chunk-store and slicefs models after the flusher and SyncWait change | loom | `MODEL_CRATES="chunk-store slicefs" scripts/safety/model.sh` | yes | ⬜ pending |
| VT-01 | no private hook moves the flusher clock | grep gate | `git grep -c -e test_advance_clock -- crates` has no hit | n/a (45-08) | ⬜ pending |
| VT-01 | production waits and time reads go through the clock or a listed rule | script gate | `bash scripts/time-inventory.sh --self-test && bash scripts/time-inventory.sh --gate` | ❌ W0 (45-10) | ⬜ pending |
| VT-02 | the backoff of a busy server waits on paused tokio time; no spurious timeout in 200 runs | integration (spike) | `cargo test -p storage-s3 --test stub a_busy_server_waits_on_paused_time` | ❌ W0 (45-02) | ⬜ pending |
| VT-02 | all stub tests on paused time; no real sleep in storage-s3 | integration + grep | `cargo test -p storage-s3`; `git grep -c 'thread::sleep' -- crates/storage-s3` has no hit | file yes, conversion W0 (45-02) | ⬜ pending |
| VT-02 | paused tokio time drives the tokio Clock adapter from a non-worker thread | integration | `cargo test -p storage-s3 --test clock_adapter` | ❌ W0 (45-02) | ⬜ pending |
| VT-02 | the default daemon has no tokio, S3 or TLS crate | script | `scripts/storage-s3/check-daemon.sh` | yes | ⬜ pending |
| VT-03 | lease, collector, follower and ctl spool tests on one ManualClock per test; real waits have reasons | integration + awk gate | `cargo test -p slicefs-cli --test lease_tests --test collector_tests --test follow_tests --test ctl_spool_tests` | files yes, conversion W0 (45-06) | ⬜ pending |
| VT-03 | store-busy, lock-free I/O, pool and ctime tests off real waits | integration | `cargo test -p slicefs-cli --test store_busy_tests --test lock_free_io --test pool_tests --test coverage_boost_tests` | files yes, conversion W0 (45-07) | ⬜ pending |
| VT-03 | flusher tests and in-src tests on the manual clock; reasons on the rest | integration + unit | `cargo test -p slicefs-cli --test flusher_tests`; `cargo test -p slicefs --lib` | files yes, conversion W0 (45-08) | ⬜ pending |
| VT-03 | remaining storage-engine and slicefs-cli test waits: manual clock or a reason | integration | `cargo test -p storage-engine --test takeover --test stop`; `cargo test -p slicefs-cli --test mount_roots_tests` | files yes, conversion W0 (45-09) | ⬜ pending |
| VT-03 | every real sleep in a test of the converted crates is an event poll (`// real time: event poll: ..` in a loop) or a fixed wait that names an open issue or a listed exception (`// real time: fixed wait (#N or other-process, real-latency, watchdog): ..`) | script gate | `bash scripts/time-inventory.sh --gate` (test rule) | ❌ W0 (45-10) | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/storage-engine/tests/manual_clock.rs` and the `stop::tests` case (45-01), red before the clock wait
- [ ] the split `crates/slicefs/tests/clock_contract.rs` (45-01)
- [ ] `a_busy_server_waits_on_paused_time`, `a_busy_swap_waits_on_paused_time`, `crates/storage-s3/tests/clock_adapter.rs` (45-02)
- [ ] the red tests of 45-03 (lease tracer, collector, follower, `on_wait` throttle)
- [ ] the red tests of 45-11 (slot wait, `keep_alive`)
- [ ] `crates/slicefs-cli/tests/mount_clock_tests.rs` (45-04, extended by 45-05) and `a_parked_write_gives_up_on_the_manual_clock` (45-04)
- [ ] `scripts/time-inventory.sh` with its self-test fixtures (45-10)
- [ ] for each test-only conversion (45-06, 45-07, 45-08, 45-09): a mutation check per file, recorded in the SUMMARY

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Lease, GC, commit, shutdown, mount and pool code holds under crashes | VT-01 | `crash.yml` is dispatched by hand (owner rule), not on each PR | `gh workflow run crash.yml --ref <branch> -f mode=both -f rounds=50`; green on the PR head of 45-01, 45-03, 45-04, 45-05, and on `develop` after 45-03 and 45-04 both merged |
| Loom models of the changed waits | VT-01 | the safety job runs at release, not on a PR | `MODEL_CRATES=... scripts/safety/model.sh`; the last line is `MODEL ok` (45-04, 45-05, 45-08) |
| Test wall time goes down | VT-03 | a measure, not a pass/fail test | before/after times in the SUMMARY files of 45-02, 45-06, 45-07 |
| #390 evidence posted; #390 stays open for Phase 46 (#332) | VT-03 | GitHub issue state | `gh issue view 390 --comments`; the Phase 45 comment links the PRs and the gate |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 120s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
