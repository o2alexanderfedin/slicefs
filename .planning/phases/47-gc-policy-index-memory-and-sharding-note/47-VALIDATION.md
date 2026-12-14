---
phase: "47"
slug: "gc-policy-index-memory-and-sharding-note"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-10"
---

# Phase 47 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: 47-RESEARCH.md "Validation Architecture".

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust `cargo test` (unit tests in `src`, integration tests in `tests/`) |
| **Config file** | none (`Cargo.toml` features: `conformance`; new: `index-internals`) |
| **Quick run command** | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine --lib index:: </dev/null` or `PATH="$HOME/.cargo/bin:$PATH" cargo test -p slicefs-cli --test collector_service_tests </dev/null` |
| **Full suite command** | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine -p slicefs -p slicefs-cli </dev/null` |
| **Estimated runtime** | quick ~10 s warm; full several minutes |

---

## Sampling Rate

- **After every task commit:** the quick command of the crate touched
- **After every plan wave:** the full suite command, clippy as the repo does, and the grep gate of 47-04
- **Before `/gsd-verify-work`:** full suite green; `gh pr checks N` exits 0
- **Max feedback latency:** 60 seconds (quick command, warm build)

---

## Per-Task Verification Map

| Plan | Wave | Requirement | Test Type | Automated Command | File Exists | Status |
|------|------|-------------|-----------|-------------------|-------------|--------|
| 47-01 | 1 | ARCH-01 | integration | `cargo test -p slicefs-cli --test collector_service_tests` | ❌ W0 | ⬜ pending |
| 47-02 | 1 | ARCH-02 | integration | `cargo test -p index-bench` | ❌ W0 | ⬜ pending |
| 47-03 | 2 | ARCH-02 | unit | `cargo test -p storage-engine --lib index::` | ✅ | ⬜ pending |
| 47-04 | 2 | ARCH-01 | integration + grep gate | `cargo test -p slicefs-cli --test collector_tests --test gc_cli_tests` | ✅ | ⬜ pending |
| 47-05 | 3 | ARCH-02 | integration (feature) | `cargo test -p storage-engine --features index-internals --test index_reads` | ❌ W0 | ⬜ pending |
| 47-06 | 3 | ARCH-01 | integration (in-process mount) | `cargo test -p slicefs-cli --test collector_wiring_tests` | ❌ W0 | ⬜ pending |
| 47-07 | 4 | ARCH-02 | integration (feature) | `cargo test -p storage-engine --features index-internals --test index_memory` | ❌ W0 | ⬜ pending |
| 47-08 | 5 | ARCH-03 | doc check | `grep -cE "Decision: (yes|no|later)" docs/research/sharding.md` | ❌ W0 | ⬜ pending |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/slicefs-cli/tests/collector_service_tests.rs` (47-01) and `collector_wiring_tests.rs` (47-06)
- [ ] `crates/storage-engine/tests/index_reads.rs` (47-05) and `index_memory.rs` (47-07), with the `index-internals` feature
- [ ] `benchmarks/index-bench/` crate with a smoke test (47-02)

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Lookup ns not slower than `INDEX_LOOKUP_MARGIN` | ARCH-02 | Wall-clock numbers are noisy on shared runners; CI gates on read counts instead (D-25) | `cargo run --release -p index-bench -- --compare <baseline.json>`; paste in 47-07 summary |
| Put path with threads, before and after | ARCH-02 | Same reason | `cargo test -q --release -p storage-engine --test put_bench -- --ignored --nocapture` |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
