---
phase: "68"
slug: "stall-primitive-and-progress-sources"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-24"
---

# Phase 68 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Source: 68-RESEARCH.md "Validation Architecture".

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (libtest); CI coverage through `cargo nextest` (`run.sh coverage`) |
| **Quick run command** | `cargo test -p storage-engine --lib stall` / `--test progress` / `cargo test -p chunk-store --lib` / `cargo test -p slicefs --lib <name>` / `cargo test -p slicefs-cli --lib config_file` |
| **Full suite command** | `scripts/docker-linux-test/run.sh test`; coverage floor 95.00 |
| **Estimated runtime** | quick: under 120 s |

## Sampling Rate

- **After every task commit:** the named test of the task, plus `scripts/time-inventory.sh --gate` when a test file is new
- **After every plan wave:** `cargo test -p storage-engine`, `-p chunk-store --lib`, `-p slicefs --lib`, `-p slicefs-cli --lib`, `store_busy_tests`
- **Before verify:** `run.sh test` green, coverage 95.00, docs checks, `gh pr checks N` exits 0
- **Max feedback latency:** 120 seconds

## Per-Task Verification Map

| Req / criterion | Behavior | Automated Command | File Exists | Status |
|-----------------|----------|-------------------|-------------|--------|
| STALL-01 / 1 | `Stall` no progress at exactly `limit`, not before; progress restarts | `cargo test -p storage-engine --lib stall::` | W0 | ⬜ |
| STALL-01 / 2 | count +1 per pack upload end, read from another thread, survives writer replace | `cargo test -p storage-engine --test progress` | W0 | ⬜ |
| STALL-01 / 2 | `ChunkStore::progress()` same count, no slot lock | `cargo test -p chunk-store --lib progress` | W0 | ⬜ |
| STALL-02 / 3 | 1..=66 ok, 0/67 refused, message names the bound; precedence; store-wide mismatch refused | `cargo test -p slicefs --lib config::tests`, `cargo test -p slicefs-cli --lib config_file`, `cli::` | extend | ⬜ |
| STALL-02 | docs match `--help` | `python3 -I scripts/docs-check.py commands target/debug/slicefs` | ✅ | ⬜ |
| STALL-03 / 4 | mark set at `timed_out`; survives an untyped error; commit keeps it | `cargo test -p chunk-store --lib store_busy`, `store_busy_tests -- a_commit_that_meets_a_busy_store_keeps_the_busy_mark` | W0 | ⬜ |
| STALL-04 / 5 | `check` -> Stopped with no clock advance; own flag vs process flag | `cargo test -p storage-engine --lib stall::`, `store_host::`, `destroy_sets_the_stop_flag_before_the_drain` | W0 | ⬜ |
| All | no time rule added, no real wait | `bash scripts/time-inventory.sh --gate` | ✅ | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

## Wave 0 Requirements

- [ ] `crates/storage-engine/src/stall.rs` + unit tests
- [ ] `crates/storage-engine/tests/progress.rs`
- [ ] chunk-store tests for the mark and `progress()`
- [ ] `a_commit_that_meets_a_busy_store_keeps_the_busy_mark`
- [ ] `destroy_sets_the_stop_flag_before_the_drain`

## Manual-Only Verifications

All phase behaviors have automated verification.

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
