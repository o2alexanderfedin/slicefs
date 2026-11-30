---
phase: "31"
slug: "registry-commits-and-format-9"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-11-29"
---

# Phase 31 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness; `proptest` 1; `tempfile` 3 |
| **Config file** | none (workspace `Cargo.toml`) |
| **Quick run command** | `PATH=$HOME/.cargo/bin:$PATH cargo test -p metadata --lib` (or one `--test <file>`) |
| **Full suite command** | `scripts/docker-linux-test/run.sh test` (`cargo test -q --workspace` in Docker) |
| **Estimated runtime** | ~30 s per quick command; full suite several minutes |

---

## Sampling Rate

- **After every task commit:** the quick command for the touched crate
- **After every plan wave:** `scripts/docker-linux-test/run.sh test`
- **Before `/gsd-verify-work`:** full suite green
- **Max feedback latency:** 60 seconds

---

## Per-Task Verification Map

Filled by the planner from the RESEARCH.md "Phase Requirements -> Test Map". Each task must name one automated command from that map.

| Requirement | Test file | Command |
|-------------|-----------|---------|
| REG-03 (SC1) | `slicefs-cli` header unit tests, `store_header_tests.rs` | `cargo test -p slicefs-cli --lib header`; `--test store_header_tests` |
| CMT-01 (SC2) | `crates/metadata/tests/commit_tests.rs` (new) | `cargo test -p metadata --test commit_tests` |
| CMT-02 (SC2) | `write_log_tests.rs` (rewrite) | `cargo test -p metadata --test write_log_tests` |
| REG-02 (SC3) | `commit_crash_tests.rs` (extend), `segment_registry_tests.rs` (new), `wal_tests.rs` (add) | `cargo test -p metadata --test commit_crash_tests --test segment_registry_tests --test wal_tests` |
| GC-01 (SC3, SC4) | `crates/slicefs-cli/tests/registry_gc_tests.rs` (new) | `cargo test -p slicefs-cli --test registry_gc_tests` |
| REG-05 (SC4) | compile + grep | `cargo build --workspace` and no match for `snapshot_roots\|SnapshotRecord\|auto_snapshot` in `crates` |
| CMT-03 (SC5) | `gc_prolly_tests.rs` (new case), `registry_gc_tests.rs` | `cargo test -p metadata --test gc_prolly_tests` |
| REG-01 | `registry.rs` unit + proptest | `cargo test -p metadata --lib registry` |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/metadata/tests/commit_tests.rs` — CMT-01/02 (injectable clock)
- [ ] `crates/metadata/tests/segment_registry_tests.rs` — REG-02
- [ ] `registry.rs` / `commit.rs` unit and proptest modules — REG-01
- [ ] `wal_tests.rs` additions — four strategies sync registry records
- [ ] `crates/slicefs-cli/tests/registry_gc_tests.rs` — SC4/SC5/GC-01 fixture
- [ ] `tests/common/mod.rs` helper for default refs
- [ ] fault point `CommitFault::AfterCommitObject` in `store.rs`

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| kill -9 rounds over commit and rotation | REG-02 | long run; by hand per test-time budget | `scripts/docker-linux-test/run.sh crash kill` |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 60s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
