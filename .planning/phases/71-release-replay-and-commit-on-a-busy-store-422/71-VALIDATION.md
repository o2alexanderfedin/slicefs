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
| **Full suite command** | One command per crate, each under 600 s: `~/.cargo/bin/cargo test -p storage-engine`, `-p chunk-store`, `-p metadata`, `-p slicefs`, `-p slicefs-cli`. Never one four-crate command. |
| **Linux** | `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` (background, bounded wait) |
| **Estimated runtime** | quick < 60 s; each crate < 600 s |

---

## Sampling Rate

- **After every task commit:** the named quick test of the task.
- **After every plan wave:** `cargo test -p <crate>` for each changed crate (one per command), then the gates: `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`, `scripts/safety/model.sh` (when `retry.rs`, the gate wake or the park change).
- **Before `/gsd-verify-work`:** Linux suite `exit=0`; `COVERAGE floor=95.00 result=ok` from `safety.yml` on the final head; SC7 loop (120 or more runs at 6 in parallel) green; `docs-check` all modes.
- **Max feedback latency:** 600 seconds.

---

## Per-Task Verification Map

Filled by the planner from the plans. Requirement-to-test map (from research):

| Requirement | Behaviour | Test Type | Automated Command | File Exists | Status |
|-------------|-----------|-----------|-------------------|-------------|--------|
| REL-01 | release frees the handle once, keeps data, replies at once, finishes in the park, order per inode | unit + e2e | `cargo test -p slicefs --lib retry::tests`; `... patient_wait_tests::rel01_` | ❌ W0 | ⬜ pending |
| REL-01 / SC5 | gate wait of release and releasedir ends at the stall and at the stop | integration | `cargo test -p slicefs --lib patient_wait_tests::sc5_` | ❌ W0 | ⬜ pending |
| REL-02 | replay waits; no progress fails at the stall and keeps the log; next start gives full content | integration + regression | `cargo test -p slicefs --lib mount::tests::rel02_` | ❌ W0 | ⬜ pending |
| REL-03 | three commit callers: progress gives success, no progress gives `MetaError::Busy` | integration | `cargo test -p slicefs --lib patient_wait_tests::rel03_`; `cargo test -p slicefs-cli --test store_busy_tests` | ❌ W0 | ⬜ pending |
| REL-03 / D-15 | commit retry ends with success under sustained writes | integration | `cargo test -p slicefs --lib patient_wait_tests::commit_retry_ends_with_success_while_writers_keep_the_slots_busy` | ❌ W0 | ⬜ pending |
| REL-03 / SC4 | whole-commit retry after a made cut loses nothing | crash suite | `cargo test -p slicefs-cli --test crash_inproc` | ❌ W0 | ⬜ pending |
| SC6 | busy final commit of the stress harness ends | integration | `cargo test -p slicefs-cli --test stress_harness` | ❌ W0 | ⬜ pending |
| SC7 | g839 green, 120+ runs at 6 in parallel | loop + guard | loop runner + `cargo test -p slicefs --lib patient_wait_tests::rig_` | ❌ W0 | ⬜ pending |
| Q1 | `MetaError::Busy` typed on every commit path; errno arms | unit + integration | `cargo test -p metadata`; `cargo test -p slicefs-cli --test coverage_boost_tests` | partly | ⬜ pending |
| Q2 | exit code 75 per command | unit + e2e | `cargo test -p slicefs-cli --lib cmd::`; `--test store_busy_tests` | ❌ W0 | ⬜ pending |
| Q3 | engine flush and sync end with Busy at the stall; wakes kept | engine integration | `cargo test -p storage-engine --test upload_slots flush_`; `cargo test -p chunk-store --test upload_slots` | ❌ W0 | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

Mutation list: 24 mutations with expected red tests, in `71-RESEARCH.md` (Validation Architecture). Each plan saves its mutation output in `71-NN-mutations.log`.

---

## Wave 0 Requirements

- [ ] `crates/slicefs/src/patient_wait_tests.rs`: `rel01_*`, `sc5_*`, `rel03_*`, sustained-writes test, `rig_a_commit_makes_no_disk_sync` (red logs saved)
- [ ] `crates/slicefs/src/mount.rs` tests: `rel02_*`, the O_TRUNC and setattr-size replay tests
- [ ] `crates/slicefs-cli/tests/crash_inproc`: the hold-packs fault and the SC4 round
- [ ] `crates/slicefs-cli/tests/stress_harness.rs`: the SC6 test
- [ ] `crates/storage-engine/tests/upload_slots.rs`: `flush_*` tests
- [ ] CLI exit-code tests per command
- [ ] SC7 loop runner (scratch script, not committed)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Coverage gate on the final head | all | runs in GitHub Actions | `gh workflow run safety.yml --ref gsd/phase-71-busy-store`; log must show `COVERAGE floor=95.00 result=ok` |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 600 s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
