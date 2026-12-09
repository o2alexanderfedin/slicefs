---
phase: "44"
slug: "engine-correctness"
# status lifecycle: draft (seeded by plan-phase) → validated (set by validate-phase §6)
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-09"
---

# Phase 44 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (Rust harness), `Sim` world in `storage-engine`, `loom` under `--cfg loom` |
| **Config file** | none (workspace `Cargo.toml`); loom via `scripts/safety/model.sh` |
| **Quick run command** | `cargo test -p storage-engine --test fork` (or the one test file the task touches) |
| **Full suite command** | `cargo test --workspace` (Linux: `scripts/docker-linux-test/run.sh all`) |
| **Estimated runtime** | ~60 seconds quick; full suite in CI |

---

## Sampling Rate

- **After every task commit:** the single test file the task touches (`--test fork`, `--test takeover`, `--lib pool`, `--lib request`)
- **After every plan wave:** `cargo test -p storage-engine` and `cargo test -p slicefs --lib`
- **Before `/gsd-verify-work`:** CI green (`gh pr checks N` exit 0); `crash.yml` both modes 50 rounds on the same SHA for the collector, read-only lease and pool/retry PRs; loom job green
- **Max feedback latency:** 120 seconds

---

## Per-Task Verification Map

| Requirement | Behavior | Test Type | Automated Command | File Exists | Status |
|-------------|----------|-----------|-------------------|-------------|--------|
| CORR-01 | 5-point race, fork and adopt, read back whole, no `Corrupt` | integration (Sim) | `cargo test -p storage-engine --test fork` | file yes, cases W0 | ⬜ pending |
| CORR-01 | a skipped round leaves a clean state | integration | `cargo test -p storage-engine --test fork skipped` | ❌ W0 | ⬜ pending |
| CORR-02 | read-only `ro_compat` mount writes only a lease; second-host collector does not break reads | unit/integration | `cargo test -p slicefs --lib mount::tests::ro_compat` | changed + W0 | ⬜ pending |
| CORR-03 | request deadline clamps `wait_step`, retries, gate wait | unit | `cargo test -p slicefs --lib request` | ❌ W0 | ⬜ pending |
| CORR-03 | pool does not abort while progress moves; aborts when none | unit + loom | `cargo test -p slicefs --lib pool`; `scripts/safety/model.sh` | partly, W0 | ⬜ pending |
| CORR-04 | `--workers 1` answers others while a write is parked; order kept | integration | `cargo test -p slicefs-cli --test store_busy_tests` | file yes, cases W0 | ⬜ pending |
| CORR-04 | retry park: order, drain, no lost or double reply | loom | `scripts/safety/model.sh` | ❌ W0 | ⬜ pending |
| CORR-05 | `timeout-minutes` matches the measured rule | config check | `grep -n timeout-minutes .github/workflows/ci.yml` | yes | ⬜ pending |
| CORR-06 | takeover tests pass on `develop` | integration | `cargo test -p storage-engine --test takeover` | yes | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/storage-engine/tests/fork.rs` — the 5-point cases (red first on current code)
- [ ] `crates/slicefs/src/request.rs` — deadline unit tests with short durations
- [ ] `crates/slicefs/src/retry.rs` — loom models and order tests
- [ ] changed assertions in the `crates/slicefs/src/mount.rs` read-only tests
- [ ] short-limit pool test of the no-progress decision function

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| #313 and #174 closed with evidence | CORR-05, CORR-06 | GitHub issue state | `gh issue view 313 --json state`; comment links the CI run |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 120s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
