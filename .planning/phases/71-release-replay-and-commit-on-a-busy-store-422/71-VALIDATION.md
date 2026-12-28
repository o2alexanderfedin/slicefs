---
phase: "71"
slug: "release-replay-and-commit-on-a-busy-store-422"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-26"
---

# Phase 71 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: `71-RESEARCH.md` section "Validation Architecture".

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `cargo test` (libtest); loom models (`scripts/safety/model.sh`); in-process crash suite (`crates/slicefs-cli/tests/crash_inproc`) |
| **Config file** | none (per-crate `Cargo.toml`) |
| **Virtual time** | `storage_engine::ManualClock` or tokio pause only. No real sleeps. |
| **Quick run command** | `~/.cargo/bin/cargo test -p slicefs --lib <module>::<test>` (the named test of the task) |
| **Full suite command** | Whole crates and big test binaries run only in the background through the suite runner `PD/71-suites.sh LOG CAP_MIN "<cargo test args>"...` (one `cargo test` per crate, a stated cap; a whole-crate run of Phase 70 took 30 min), at most once per plan and the full set once in Plan 71-14. The log ends with `SUITES runs=<n> failed=<k>`. Never one four-crate command. |
| **Linux** | `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` (background, bounded wait) |
| **Estimated runtime** | quick < 60 s; each foreground command < 600 s; a whole crate can take 30 min or more (background only) |

---

## Sampling Rate

- **After every task commit:** the named quick test of the task.
- **After every plan wave:** one background suite job of the changed crates (`PD/71-suites.sh`, cap stated in the plan), then the gates: `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`, `scripts/safety/model.sh` (when `retry.rs`, the gate wake or the park change).
- **Before `/gsd-verify-work`:** Linux suite `exit=0`; `COVERAGE floor=95.00 result=ok` from `scripts/safety/coverage.sh` (the command of the `coverage` job of `safety.yml`) on the final head; SC7 loop (120 or more runs at 6 in parallel) green; `docs-check` all modes.
- **Max feedback latency:** 600 seconds.

---

## Per-Task Verification Map

Filled by the planner from the plans. Requirement-to-test map (from research):

| Requirement | Behaviour | Test Type | Automated Command | File Exists | Status |
|-------------|-----------|-----------|-------------------|-------------|--------|
| REL-01 | release frees the handle once, keeps data, replies at once, finishes in the park, order per inode | unit + e2e | `cargo test -p slicefs --lib retry::tests`; `... patient_wait_tests::rel01_` | ❌ W0 | ⬜ pending |
| REL-01 / SC5 | gate wait of release and releasedir ends at the stall and at the stop | integration | `cargo test -p slicefs --lib patient_wait_tests::sc5_` | ❌ W0 | ⬜ pending |
| REL-02 | replay waits; no progress fails at the stall and keeps the log; next start gives full content; a busy truncate waits on top of #847 | integration + regression | `cargo test -p slicefs --lib mount::tests::rel02_`; `... mount::tests::replay_truncate_whose_o_trunc_open_meets_a_busy_store_waits` | ❌ W0 | ⬜ pending |
| REL-03 | three commit callers: progress gives success, no progress gives `MetaError::Busy` | integration | `cargo test -p slicefs --lib patient_wait_tests::rel03_`; `cargo test -p slicefs-cli --test store_busy_tests gives_meta_error_busy` | ❌ W0 | ⬜ pending |
| REL-03 / D-15 | commit retry ends with success under sustained writes | integration | `cargo test -p slicefs --lib patient_wait_tests::commit_retry_ends_with_success_while_writers_keep_the_slots_busy` | ❌ W0 | ⬜ pending |
| REL-03 / SC4 | whole-commit retry after a made cut loses nothing | crash suite | `cargo test -p slicefs-cli --test crash_inproc commit_retry::` | ❌ W0 | ⬜ pending |
| SC6 | busy final commit of the stress harness ends | integration | `cargo test -p slicefs-cli --test stress_harness sc6_` | ❌ W0 | ⬜ pending |
| SC7 | g839 green, 120+ runs at 6 in parallel | loop + guard | loop runner + `cargo test -p slicefs --lib patient_wait_tests::rig_` | ❌ W0 | ⬜ pending |
| Q1 | `MetaError::Busy` typed on every commit path; errno arms | unit + integration | `cargo test -p metadata busy`; `cargo test -p slicefs-cli --test coverage_boost_tests` | partly | ⬜ pending |
| Q2 | exit code 75 per command | unit + e2e | `cargo test -p slicefs-cli --lib cmd::`; `--test busy_exit_codes` | ❌ W0 | ⬜ pending |
| Q3 | engine flush and sync end with Busy at the stall; wakes kept | engine integration | `cargo test -p storage-engine --test upload_slots flush_`; `cargo test -p chunk-store --test upload_slots` | ❌ W0 | ⬜ pending |
| #853 rule | every new stall wait reads the progress count and the clock as one snapshot (`storage_engine::progress_at`) | unit + integration | `... upload_slots flush_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock`; `... patient_wait_tests::sc5_a_release_gate_wait_sees_progress_between_its_reads_of_the_count_and_the_clock`; `... request::tests::patience_restart_reads_the_count_and_the_clock_as_one_snapshot`; `... handlers::tests::retry_busy_with_heedless_reads_the_count_and_the_clock_as_one_snapshot` | ❌ W0 | ⬜ pending |
| REL-03 / D-28 | the final unit retries on top of the per-WAL branches of PR #850; a success after a busy try gives the lease back; the #850 destroy tests stay green | integration + e2e | `cargo test -p slicefs --lib patient_wait_tests::rel03_the_final_`; `... patient_wait_tests::rel03_a_busy_close_after_the_final_commit_` | ❌ W0 | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

### Per-plan map (filled by the planner)

| Plan | Wave | Requirement / criterion | Red log | Quick command | Mutations |
|------|------|-------------------------|---------|---------------|-----------|
| 71-01 | 1 | REL-02 (D-10, D-11, D-12, D-13) red tests (the busy truncate on the #847 rig); D-28 precondition (met at the revision: PR #850, merge `28afd524`) | `71-01-red-truncate.log`, `71-01-red-replay.log` | `cargo test -p slicefs --lib mount::tests` | none (red tests only) |
| 71-02 | 1 | SC7 (#842) | `71-02-loop-base.log`, `71-02-red-guard.log` | `PD/71-sc7-loop.sh 120 6` | M22 |
| 71-03 | 2 | Q3 (engine upload-wait bound) | `71-03-red-flush.log` | `cargo test -p storage-engine --test upload_slots flush_` | M18, M19, M20, M43 |
| 71-04 | 3 | Q1 (`MetaError::Busy`) | `71-04-red-busy.log` | `cargo test -p slicefs-cli --test store_busy_tests gives_meta_error_busy` | M12, M24, M32 |
| 71-05 | 4 | REL-01 split, SC5 | `71-05-red-release.log` | `cargo test -p slicefs --lib patient_wait_tests::sc5_` | M1, M2, M6, M7, M44 |
| 71-06 | 5 | REL-01 / SC1 park | `71-06-red-park.log` | `cargo test -p slicefs --lib patient_wait_tests::rel01_` | M3, M4, M5, M29, M33, M34, M45 |
| 71-07 | 5 | REL-02 / SC2 (the waits on top of PR #850; the `Write` open rule R3-W1 is done by `222152d3`, M35 checks that it stays) | `71-07-red-replay.log` | `cargo test -p slicefs --lib mount::tests::rel02_` | M8, M9, M10, M11, M35 |
| 71-08 | 6 | REL-03 / SC3 (root commit, commit after replay), D-15 | `71-08-red-commit.log` | `cargo test -p slicefs --lib patient_wait_tests::rel03_` | M13, M14, M15, M30, M46 |
| 71-09 | 7 | REL-03 / SC3 (final commit, on the per-WAL branches of PR #850), SC6 | `71-09-red-final.log` | `cargo test -p slicefs-cli --test stress_harness sc6_` | M16, M21, M28, M36, M37, M38, M39, M47 |
| 71-10 | 7 | REL-03 / SC4 | `71-10-red-sc4.log` | `cargo test -p slicefs-cli --test crash_inproc commit_retry::` | M25 |
| 71-11 | 8 | Q2 (root commit, replay, recover) | `71-11-red-exit.log` | `cargo test -p slicefs-cli --lib cmd::` | M17, M23, M27, M40, M41 |
| 71-12 | 9 | Q2 (mount start/end, other commands, help) | `71-12-red-exit.log` | `cargo test -p slicefs-cli --lib` | M26, M31, M42 |
| 71-13 | 10 | D-25 docs | none (docs) | `python3 -I scripts/docs-check.py pages docs/user/*.md README.md` | none |
| 71-14 | 11 | final gate, SC7 on the final head, coverage (local `scripts/safety/coverage.sh`; no push, no PR) | `71-14-*.log` | `PD/71-sc7-loop.sh 120 6`; `scripts/safety/coverage.sh` | tally M1-M47 |

PD is `.planning/phases/71-release-replay-and-commit-on-a-busy-store-422`. The mutation numbers M1-M24 come from the research; M25-M47 are added by the plans (M33-M42 by the checker round 3 revision: M33, M34 order per inode and new writer in the park; M35 the `Write` open (since the revision after PR #850: a check that the rule of `222152d3` stays, red on the #850 tests); M36-M39 the final unit and the harness retry; M40, M41 the typed replay and commit errors; M42 `MountEnd.busy`; M43-M47 by the revision after PR #850, #852 and #857: M43 the flush turn, M44 the release gate wait, M45 `Patience::restart`, M46 the `Patience` with no stop, each read as two plain reads in place of the `progress_at` snapshot of #853; M47 the keep of the lease (#849) not reset after a busy try of the final unit). Each number belongs to one plan. Where a plan redefines a research mutation (M1, M9, M12), the plan text wins (M9 is now "the `Truncate` open with no retry", because the base has the #847 rule).

Mutation list: 24 mutations with expected red tests in `71-RESEARCH.md` (Validation Architecture), and 23 more in the plans (47 in all). Each plan saves its mutation output in `71-NN-mutations.log`.

---

## Wave 0 Requirements

- [ ] `crates/slicefs/src/patient_wait_tests.rs`: `rel01_*`, `sc5_*`, `rel03_*`, sustained-writes test, `rig_a_commit_makes_no_disk_sync` (red logs saved)
- [ ] `crates/slicefs/src/mount.rs` tests: `rel02_*`, the busy `O_TRUNC` (on the #847 rig) and setattr-size replay tests
- [ ] `crates/slicefs-cli/tests/crash_inproc`: the hold-packs fault and the SC4 round
- [ ] `crates/slicefs-cli/tests/stress_harness.rs`: the SC6 test
- [ ] `crates/storage-engine/tests/upload_slots.rs`: `flush_*` tests
- [ ] CLI exit-code tests per command
- [ ] SC7 loop runner `71-sc7-loop.sh` (committed, Plan 71-02) and suite runner `71-suites.sh` (committed, Plan 71-01)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| The Safety workflow on a PR | all | this phase run does not push, open a PR or dispatch a workflow (the orchestrator pushes once after Plan 71-14) | Not run here; the PR step runs it. Its `coverage` job runs `scripts/safety/coverage.sh`, which Plan 71-14 runs locally on the final head (`COVERAGE floor=95.00 result=ok`). |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 600 s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
