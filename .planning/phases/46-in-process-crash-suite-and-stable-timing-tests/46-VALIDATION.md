---
phase: "46"
slug: "in-process-crash-suite-and-stable-timing-tests"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-10"
---

# Phase 46 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: 46-RESEARCH.md "Validation Architecture".

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (`cargo test`) |
| **Config file** | none |
| **Quick run command** | `cargo test -p slicefs-cli --test crash_inproc` |
| **Full suite command** | `cargo test --workspace` (macOS leg) / `scripts/docker-linux-test/run.sh all` (Linux leg) |
| **Estimated runtime** | quick: tens of seconds; CI step bounded by `timeout-minutes: 10` |

---

## Sampling Rate

- **After every task commit:** the single test of the task (`--exact`); for a harness change, `cargo test -p slicefs-cli --test crash_inproc`
- **After every plan wave:** `cargo test -p slicefs-cli --test crash_inproc --test lease_tests --test gc_clock_tests --test gc_cli_tests`
- **Before `/gsd-verify-work`:** `gh pr checks <N>` exits 0 on each PR; the 10-run window on `develop` (D-11)
- **Max feedback latency:** 600 seconds

---

## Per-Task Verification Map

Filled by the plans: each task has an `<automated>` command with `<fails_when>`. Requirement map:

| Requirement | Behavior | Test Type | Automated Command |
|-------------|----------|-----------|-------------------|
| VT-04 | A halted at a seeded point; B takes over after `expire` of virtual time, recovers, runs GC; data matches the model | integration | `SLICEFS_CRASH_SEEDS=30 cargo test -p slicefs-cli --test crash_inproc -- crash_rounds` |
| VT-04 | one seed replays one round | integration | `SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed` |
| VT-04 | fixed CI seeds hit every kind of stop | unit | `cargo test -p slicefs-cli --test crash_inproc -- the_fixed_seeds_hit_every_kind_of_stop` |
| VT-04 (D-10) | a known lease bug makes the suite red | mutation | put the bug back, run the suite, record red output, revert |
| VT-05 | the suite is a `ci.yml` step on each PR, no path filter | CI / text | `grep -n "crash_inproc" .github/workflows/ci.yml` |
| VT-05 | the gate rule is written down | text | `grep -n "optional" .github/workflows/crash.yml docs/design/write-log.md` |
| VT-06 | each converted test is stable and red under its mutation | stress + mutation | 200 runs of the `--exact` test; mutation red |
| VT-06 | 10 CI runs in a row on `develop` green | CI evidence | `gh run list --workflow ci.yml --branch develop --event push --limit 10 --json conclusion` |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/slicefs-cli/tests/crash_inproc/` (new test target) for VT-04
- Existing harness covers VT-05 and VT-06.

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| 10 green CI runs in a row on `develop` | VT-06 | needs merges over time | `gh run list` after the last merge (no re-runs) |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 600s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
