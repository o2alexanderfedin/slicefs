---
phase: "67"
slug: "evidence-counters-and-red-tests"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-24"
---

# Phase 67 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (libtest); CI coverage uses `cargo nextest` through `run.sh coverage` |
| **Config file** | `scripts/docker-linux-test/nextest.toml` (coverage only) |
| **Quick run command** | `cargo test -p slicefs --lib <name>` / `cargo test -p slicefs-cli --test <file> -- <name>` / `cargo test -p storage-engine --test seal -- <name>` |
| **Full suite command** | `scripts/docker-linux-test/run.sh test`; coverage: `COVERAGE_FLOOR=95.00 scripts/docker-linux-test/run.sh coverage` |
| **Estimated runtime** | quick: under 120 s; full: CI |

---

## Sampling Rate

- **After every task commit:** the named test of the task, plus `scripts/time-inventory.sh --gate` when a test or a wait changed
- **After every plan wave:** `cargo test -p slicefs --lib` and the touched integration test files
- **Before `/gsd-verify-work`:** `run.sh test` green, coverage floor 95.00 held, `gh pr checks N` exits 0
- **Max feedback latency:** 120 seconds

---

## Per-Task Verification Map

| Req | Behavior | Test Type | Automated Command | File Exists | Status |
|-----|----------|-----------|-------------------|-------------|--------|
| EVID-01 slot_wait | one slot `Busy` -> `slot_wait` +1 | integration (ManualClock) | `cargo test -p storage-engine --test seal -- a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` | extend | ⬜ pending |
| EVID-01 step_wait | no-progress step slice -> +1 | integration | `cargo test -p slicefs-cli --test lock_free_io -- a_writer_waits_for_a_step_while_it_makes_progress` | extend | ⬜ pending |
| EVID-01 step_tries | 16 dropped steps -> +1 | integration | `cargo test -p slicefs-cli --test lock_free_io -- sixteen_dropped_stream_steps_give_eio` | extend | ⬜ pending |
| EVID-01 request_deadline | wait at the deadline -> +1 | unit | `cargo test -p slicefs --lib wait_step_ends_at_the_request_deadline` | extend | ⬜ pending |
| EVID-01 gate_deadline | gate wait past deadline -> +1 | unit | `cargo test -p slicefs --lib the_gate_wait_ends_at_the_request_deadline` | extend | ⬜ pending |
| EVID-01 parked_queue_space | park over the bound -> +1 | unit | `cargo test -p slicefs --lib a_park_over_the_bound_ends_at_its_deadline_with_give_up` | extend | ⬜ pending |
| EVID-01 busy_limit | busy retry past the 60 s limit (deadline not passed) -> +1; deadline exit -> request_deadline only | unit (no wait) + integration (ManualClock) | `cargo test -p slicefs --lib a_busy_retry_at_its_limit_counts_busy_limit` and `cargo test -p slicefs-cli --test store_busy_tests -- --exact a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` | W0 (67-04) | ⬜ pending |
| EVID-01 end to end | forced gate deadline seen through `Op::Stats` of a started host | unit | `cargo test -p slicefs --lib a_stats_request_reads_the_live_counters_of_every_root` | W0 (67-01) | ⬜ pending |
| EVID-01 ctl op | `Op::Stats` round trip, old-server text | unit | `cargo test -p slicefs --lib ctl::tests` | W0 | ⬜ pending |
| EVID-01 stats output | `live` present/absent, human section, bounded wait | unit | `cargo test -p slicefs --lib stats::tests` | W0 | ⬜ pending |
| EVID-02 | S7 run recorded | manual (Docker) | `STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 scripts/docker-linux-test/run.sh harness s7_budget_baseline` | W0 (harness edits) | ⬜ pending |
| EVID-03 | replay loses no data on busy last release | unit | `cargo test -p slicefs --lib a_busy_store_at_the_last_release_of_a_replay_loses_no_data` | ✅ | ⬜ pending |
| EVID-04 | busy page put installs no ZERO digest | integration (ManualClock) | `cargo test -p slicefs-cli --test store_busy_tests -- --exact a_busy_manifest_page_put_installs_no_zero_digest` | W0 (67-02) | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] Counters plumbing (engine, store, opener, fs) before any counter test and before the S7 run
- [ ] Harness edits: `LOG_SYNCS` on, print the seven counters, one line per commit
- [ ] One new stderr line for the head part of the commit
- [ ] New ctl and stats tests
- [ ] EVID-04 test and rig (the #793 test as template)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| S7 evidence run | EVID-02 | Long Docker run (minutes), result is a record, not a pass/fail | Run the command above in background with a bounded wait; append the record to `.planning/debug/170-eio-under-load.md` |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 120s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
