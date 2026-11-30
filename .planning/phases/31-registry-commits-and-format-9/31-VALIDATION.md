---
phase: "31"
slug: "registry-commits-and-format-9"
status: draft
nyquist_compliant: true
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

Per task (planner, 2026-11-29; every command also runs `cargo check --workspace --all-targets`; each plan ends with `scripts/docker-linux-test/run.sh test`):

| Plan-Task | Requirement | Command | Status |
|-----------|-------------|---------|--------|
| 31-01-T1 (tracer) | CMT-01 | `cargo test -p metadata --test commit_tests --test segment_tests --test wal_tests --test gc_tests --test segment_frame_tests --test segment_store_tests --test commit_counter_tests`; `cargo test -p metadata --lib`; `cargo test -p slicefs-cli --test commit_object_tests --test snapshot_switch_gc_tests --test rehash_tests` | ⬜ |
| 31-01-T2 | CMT-02 | `cargo test -p metadata --test commit_tests --test write_log_tests` | ⬜ |
| 31-02-T1 | REG-01 | `cargo test -p metadata --lib registry` | ⬜ |
| 31-02-T2 | REG-02 | `cargo test -p metadata --test commit_tests`; `cargo test -p slicefs-cli --test commit_object_tests --test rehash_tests` | ⬜ |
| 31-03-T1 | REG-02 | `cargo test -p metadata --test segment_registry_tests --test segment_tests --test write_log_tests` | ⬜ |
| 31-03-T2 | GC-01 (background path deleted, OQ8) | `cargo test -p metadata --test gc_tests`; `cargo test -p slicefs-cli --test gc_cli_tests --test crash_recovery_tests` | ⬜ |
| 31-04-T1 | REG-02 | `cargo test -p metadata --lib wal`; `--test wal_tests`; `cargo test -p slicefs-cli --test mount_lifecycle_tests --test fsync_tests` | ⬜ |
| 31-04-T2 | REG-02 | `cargo test -p metadata --test segment_registry_tests --test commit_crash_tests` | ⬜ |
| 31-05-T1 | REG-03 | `cargo test -p slicefs-cli --lib`; `--test store_header_tests --test boundary_salt_tests --test chunk_profile_tests --test hash_change_tests --test rehash_tests` | ⬜ |
| 31-05-T2 | REG-03 | `cargo test -p slicefs-cli --test commit_object_tests --test boundary_salt_tests --test chunk_profile_tests --test hash_change_tests --test rehash_tests --test write_log_replay_tests`; `cargo test -p metadata --test commit_tests --test segment_registry_tests`; `bash -n scripts/docker-linux-test/crash.sh`; format-8 grep gates | ⬜ |
| 31-06-T1 | REG-05 | `cargo test -p slicefs-cli --lib`; `--test store_header_tests --test rehash_tests --test gc_sweep_tests --test scrub_report_tests --test e2e_filesystem_tests --test integration_tests --test coverage_boost_tests` | ⬜ |
| 31-07-T1 | REG-05 | negative grep over scripts, .github, README.md, docs/user, docs/design; `bash -n` on every edited script; plan gate `run.sh verify` | ⬜ |
| 31-08-T1 | GC-01, CMT-03 | `cargo test -p metadata --lib registry`; `cargo test -p slicefs-cli --lib`; `--test gc_cli_tests --test gc_online_tests --test gc_sweep_tests --test rehash_tests --test commit_object_tests --test scrub_report_tests` | ⬜ |
| 31-08-T2 | GC-01, CMT-03, REG-05 | `cargo test -p slicefs-cli --test registry_gc_tests` | ⬜ |
| 31-09-T1 | GC-01 (rehash) | `cargo test -p metadata --lib rehash`; `cargo test -p slicefs-cli --test rehash_tests --test registry_gc_tests` | ⬜ |
| 31-09-T2 | CMT-03, GC-01 (scrub via gc_roots) | `cargo test -p slicefs-cli --test scrub_report_tests`; gate `grep -c gc_roots scrub.rs >= 1` | ⬜ |
| 31-10-T1 | REG-05 | `cargo test -p metadata --lib`; `--test write_log_tests --test segment_registry_tests --test wal_tests --test gc_tests --test gc_prolly_tests --test segment_store_tests`; `cargo test -p slicefs-cli --lib`; `--test replay_memory_tests --test store_header_tests --test write_log_replay_tests --test rehash_tests`; identifier grep == 0 | ⬜ |
| 31-10-T2 | CMT-03 | `cargo test -p metadata --test gc_prolly_tests --test gc_tests` | ⬜ |

Planner notes: the `tests/common/mod.rs` helper is `load_attached` (plan 31-05; research called it `attach_default_refs`); the fault point `CommitFault::AfterCommitObject` is in plan 31-04.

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

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [ ] Feedback latency < 60s
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
