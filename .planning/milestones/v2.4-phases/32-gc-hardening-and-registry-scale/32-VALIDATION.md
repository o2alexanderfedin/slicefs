---
phase: "32"
slug: "gc-hardening-and-registry-scale"
status: draft
nyquist_compliant: true
wave_0_complete: false
created: "2026-11-30"
---

# Phase 32 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution.

---

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | Rust built-in test harness (libtest); `proptest` in places; `tempfile` |
| **Config file** | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| **Quick run command** | `export PATH="$HOME/.cargo/bin:$PATH" && cargo test -p <crate> --test <file> </dev/null` (or `--lib <filter>`), plus `cargo check --workspace --all-targets` |
| **Full suite command** | `scripts/docker-linux-test/run.sh test` (always pass the mode) |
| **Commit gate** | `cargo test --workspace` green on the host before every commit; `cargo clippy --workspace --all-targets` with no warning in `crates/` |
| **Estimated runtime** | under 60 s per quick command (a test binary can take several seconds to start in the large main-tree `target/`); full suite several minutes |

---

## Sampling Rate

- **After every task commit:** the quick command(s) of the task (listed below)
- **After every plan (one plan per wave):** `scripts/docker-linux-test/run.sh test`
- **Before `/gsd-verify-work`:** full suite green
- **Max feedback latency:** 60 seconds (the bench of 32-05 Task 2 is by hand and is not a feedback gate)

---

## Per-Task Verification Map

From the RESEARCH.md "Validation Architecture" test map. Every command also runs `cargo check --workspace --all-targets`; each plan ends with `scripts/docker-linux-test/run.sh test`.

| Requirement | Behavior | Test file | Command |
|-------------|----------|-----------|---------|
| GC-02 (SC2) | raw-hash put_ref during a GC: GcRunning naming the ref; nothing changes | `crates/metadata/tests/ref_race_tests.rs` (new) | `cargo test -p metadata --test ref_race_tests` |
| GC-02 (SC2) | gc_state active through mark and sweep, cleared by finish, abort, error; counter per start | `crates/chunk-store/tests/gc_tests.rs`, `gc_fault_tests.rs` (add) | `cargo test -p chunk-store --test gc_tests gc_state`; `--test gc_fault_tests` |
| GC-02 (SC2) | verify of the closure; partly swept or content-only loss: TargetUnresolved | `ref_race_tests.rs` | `cargo test -p metadata --test ref_race_tests` |
| GC-02 (SC2) | a whole GC, a GC start, or a GC start and end inside the verify-to-publish hook | `ref_race_tests.rs` | `cargo test -p metadata --test ref_race_tests` |
| GC-02 (SC1) | floor plus current registry and head per part | `registry.rs` unit tests | `cargo test -p metadata --lib registry` |
| GC-02 (SC1) | refs made, moved, deleted during an exact GC and between parts of 2/3-part GCs lose nothing; WR-06 skip tests green | `crates/slicefs-cli/tests/registry_gc_tests.rs` (add) | `cargo test -p slicefs-cli --test registry_gc_tests` |
| GC-03 (SC3) | visit skip: no load of a skipped child; same nodes when nothing is skipped | `crates/prolly/src/tests.rs` (add) | `cargo test -p prolly --lib visit` |
| GC-03 (SC3) | same marked set at every visited-set cap; scrub reports damage under a shared node for each root | `crates/metadata/src/gc/mod.rs` unit tests (add) | `cargo test -p metadata --lib gc::` |
| GC-03 (SC3) | two roots of one state cost one walk plus the changed map (flipped test) | `crates/metadata/tests/gc_prolly_tests.rs` | `cargo test -p metadata --test gc_prolly_tests tag_roots` |
| GC-03 | mark heap does not grow with the map | `gc_prolly_memory_tests.rs` (exists) | `cargo test -p metadata --test gc_prolly_memory_tests` |
| GC-03 | temp-space estimate: largest root + fixed per other root | `gc/mod.rs` unit tests (add) | `cargo test -p metadata --lib gc::tests::temp_keys` |
| GC-03, REG-06 (SC3, SC4) | numbers at 1, 100, 10,000 refs sharing a 1M-file state | `crates/metadata/tests/ref_scale_bench.rs` (new, `#[ignore]`) | by hand: `cargo test --release -p metadata --test ref_scale_bench -- --ignored --nocapture` |
| REG-06 (SC4) | soft limit and numbers in the docs | `docs/user/limits.md`, `docs/design/limits.md`, `docs/research/ref-scale.md` | doc gates of 32-05 Task 2 |

Per task (planner, 2026-11-30):

| Plan-Task | Requirement | Command | Status |
|-----------|-------------|---------|--------|
| 32-01-T1 (tracer) | GC-02 | `cargo test -p metadata --test ref_race_tests --test segment_registry_tests --test gc_tests --test gc_prolly_tests` | ⬜ |
| 32-01-T2 | GC-02 | `cargo test -p chunk-store --test gc_tests gc_state`; `cargo test -p chunk-store --test gc_fault_tests` | ⬜ |
| 32-02-T1 | GC-02 | `cargo test -p metadata --test ref_race_tests --test segment_registry_tests --test gc_tests --test gc_prolly_tests` | ⬜ |
| 32-02-T2 | GC-02 | `cargo test -p metadata --test ref_race_tests --test segment_registry_tests`; `cargo test -p metadata --lib` | ⬜ |
| 32-03-T1 | GC-02 | `cargo test -p metadata --lib registry`; `cargo test -p metadata --test gc_tests --test gc_prolly_tests --test ref_race_tests` | ⬜ |
| 32-03-T2 | GC-02 | `cargo test -p slicefs-cli --test registry_gc_tests`; `cargo test -p slicefs-cli --test gc_online_tests --test gc_cli_tests --test gc_sweep_tests`; capture-order awk gate | ⬜ |
| 32-04-T1 | GC-03 | `cargo test -p prolly --lib visit` | ⬜ |
| 32-04-T2 | GC-03 | `cargo test -p metadata --lib gc::`; `cargo test -p metadata --test gc_prolly_tests tag_roots`; `cargo test -p metadata --test gc_prolly_tests --test gc_prolly_memory_tests --test ref_race_tests --test gc_tests`; `cargo test -p slicefs-cli --test scrub_report_tests --test registry_gc_tests` | ⬜ |
| 32-04-T3 | GC-03 | `cargo test -p metadata --lib gc::tests::temp_keys`; `cargo test -p metadata --lib gc::` | ⬜ |
| 32-05-T1 | GC-03, REG-06 | `cargo test -p metadata --test ref_scale_bench` (1 ignored); smoke `FILES=3000 REFS=1,3 cargo test -p metadata --test ref_scale_bench -- --ignored --nocapture` | ⬜ |
| 32-05-T2 | GC-03, REG-06 | by-hand release run to `target/ref-scale-bench.log`; doc gates (old sentences gone, links present, no local paths) | ⬜ |

*Status: ⬜ pending · ✅ green · ❌ red · ⚠️ flaky*

---

## Wave 0 Requirements

- [ ] `crates/metadata/tests/ref_race_tests.rs` — created by 32-01 (tracer), extended by 32-02
- [ ] `ChunkStore::gc_state()` — 32-01
- [ ] `DictMetadataStore::test_set_ref_verify_hook` — 32-02
- [ ] `run_partitioned_with` as `#[doc(hidden)] pub`, `SliceFsFilesystem::test_gc_partitioned` — 32-03
- [ ] `crates/metadata/tests/ref_scale_bench.rs` (`#[ignore]`) — 32-05

---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| mark cost, checkpoint size and commit time at 1, 100, 10,000 refs on a 1M-file state | GC-03, REG-06 | about 20 minutes or more of setup plus the marks; test-time budget (long runs by hand only) | `FILES=1000000 REFS=1,100,10000 cargo test --release -p metadata --test ref_scale_bench -- --ignored --nocapture > target/ref-scale-bench.log 2>&1` (32-05 Task 2) |

---

## Validation Sign-Off

- [x] All tasks have `<automated>` verify or Wave 0 dependencies
- [x] Sampling continuity: no 3 consecutive tasks without automated verify
- [x] Wave 0 covers all MISSING references
- [x] No watch-mode flags
- [x] Feedback latency < 60s (except the by-hand bench)
- [x] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
