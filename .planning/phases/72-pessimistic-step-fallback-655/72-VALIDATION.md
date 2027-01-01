---
phase: "72"
slug: "pessimistic-step-fallback-655"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-29"
---

# Phase 72 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: 72-RESEARCH.md "Validation Architecture".

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | cargo test (libtest), `ManualClock` virtual time, stress harness `crates/slicefs-cli/tests/stress_harness.rs` |
| **Config file** | none; coverage floor `95.00` in `scripts/safety/coverage-floor.txt` |
| **Quick run command** | `~/.cargo/bin/cargo test -p slicefs-cli --test step_fallback` and `~/.cargo/bin/cargo test -p slicefs --lib <filter>` (each under `timeout 590`) |
| **Full suite command** | one cargo per test target, each under `timeout 590`, for `-p storage-engine -p chunk-store -p slicefs -p slicefs-cli`; Linux: `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh all` |
| **Estimated runtime** | quick < 120 s |

---

## Sampling Rate

- **After every task commit:** the named tests of the task; `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict` when a test or wait is added.
- **After every plan wave:** `cargo test -p slicefs -p slicefs-cli` per target; clippy (`RUST_STABLE=stable scripts/safety/clippy.sh`, 1.100.0); the mutation log of the plan.
- **Before verify:** full suite, Linux run, coverage floor, docs-check, loom (`RUST_STABLE=stable scripts/safety/model.sh`).
- **Max feedback latency:** 120 seconds.

---

## Per-Requirement Verification Map

| Req | Behavior | Test Type | Automated Command | File Exists | Status |
|-----|----------|-----------|-------------------|-------------|--------|
| STEP-01 / SC1 | each site succeeds with `test_drop_steps` 15 (control), 16, 17, 1000; sites B and C judged by state on return | unit + integration, red first | `cargo test -p slicefs-cli --test step_fallback sites_` | ❌ W0 | ⬜ pending |
| STEP-01 | real store error keeps its errno through a locked step | unit | `cargo test -p slicefs --lib step_fallback_` | ❌ W0 | ⬜ pending |
| STEP-01 / SC2 | `off` keeps EIO at 16 (`step_tries` +1); default writes through | regression | `cargo test -p slicefs-cli --test lock_free_io sixteen_dropped` | ✅ (rewrite) | ⬜ pending |
| STEP-01 | policy trait, counting fake, `AlwaysLocked` regression over write shapes | unit | `cargo test -p slicefs-cli --test step_fallback policy_` | ❌ W0 | ⬜ pending |
| STEP-01 | config key flag/env/TOML, 0 refused, default 3, App -> fs | unit + e2e | `cargo test -p slicefs --lib config::` / `mount::tests::` ; `cargo test -p slicefs-cli` | ❌ W0 | ⬜ pending |
| STEP-02 / SC3 | `steps_dropped` and `step_fallbacks` rise; text rows; JSON `live` keys; old client parse | unit + e2e | `cargo test -p slicefs --lib stats:: store_host::` | ❌ W0 | ⬜ pending |
| STEP-03 / SC4 | read of file B not blocked during A's locked step; same-file read and queued commit end after; stalled store ends the locked step at the stall limit | integration (spike) | `cargo test -p slicefs --lib step_fallback_spike_` | ❌ W0 | ⬜ pending |
| STEP-03 | real fsync inside `to_overlay` Phase B: one drop, no EIO; `After(1)`: one fallback | integration | `cargo test -p slicefs-cli --test step_fallback real_fsync_` | ❌ W0 | ⬜ pending |
| STEP-03 | one-file writer + fsync loop with `drop_every` 1 and 3, debug build (rank checker) | stress | `cargo test -p slicefs-cli --test stress_harness short_` | ❌ W0 | ⬜ pending |
| all | mutation checks M1..M18 (72-RESEARCH.md) | manual log | `.planning/phases/72-*/72-0N-mutations.log` | ❌ W0 | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `StepPolicy` with `Off`, `After`, `AlwaysLocked`, a counting fake, `set_step_policy`
- [ ] `crates/slicefs-cli/tests/step_fallback.rs`
- [ ] push-hook seam at the end of `overlay_base`
- [ ] `short_one_file` drop cases in `stress_harness.rs`
- [ ] red logs on the base commit in the phase folder

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| long stress run, release | STEP-03 | long run, not in the default suite | `STRESS_DROP_EVERY=1` and `=3`, `STRESS_MODE=one-file STRESS_THREADS=8 STRESS_SECS=20 cargo test --release -p slicefs-cli --test stress_harness long_run -- --ignored --nocapture` under `timeout 590` |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 120s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
