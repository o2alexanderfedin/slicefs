---
phase: "41"
slug: "mount-slicefs-on-the-new-store"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-04"
---

# Phase 41 — Validation Strategy

> Per-phase validation contract for feedback sampling during execution. Seeded from 41-RESEARCH.md "Validation Architecture".

---

## Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (std harness), `proptest`, `criterion` benches; shell drivers in `scripts/docker-linux-test/` |
| Config file | workspace `Cargo.toml`; coverage floor `scripts/safety/coverage-floor.txt` (95.00); `.github/workflows/{ci,safety,storage-s3,crash}.yml` |
| Quick run command | `cargo test -p storage-engine -p storage -p chunk-store` (per crate while editing) |
| Full suite command | `cargo test --workspace` (macOS) and `scripts/docker-linux-test/run.sh all` (Linux, FUSE) |

## Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| INT-01 | the front passes the parity suite on the engine | unit/integration | `cargo test -p chunk-store --test front_parity` | Wave 0 (new) |
| INT-02 | no old file kind in a store; FORMAT 9 refused | integration | `cargo test -p slicefs-cli --test store_header_tests` and new `engine_layout_tests` | partly (header tests exist) |
| INT-03 | each ledger row has a test with `fired > 0` | unit | `bash scripts/fault-ledger.sh` (name check; `--strict` in CI after plan 41-21) and `cargo test -p storage --test mem_shared` | Wave 0 |
| INT-04 | journal faults before the log moves | unit | `cargo test -p storage-engine --test branch_log_faults` | Wave 0 |
| INT-05 | replay, cover, takeover, lease, crash rounds | unit + Docker | `cargo test -p metadata --test commit_crash_tests`; `cargo test -p storage-engine --test takeover`; `scripts/docker-linux-test/run.sh crash kill` (CRASH_ROUNDS small by hand) ; `run.sh verify` | partly |
| INT-06 | no engine call under a `Store` lock | debug-build check over the full suite | `cargo test --workspace` (debug) with the check on; plus a unit test that violates it and expects the panic | Wave 0 |
| INT-07 | bounded memory on local and emulator | integration | `cargo test -p chunk-store --test front_bounded_memory --release` (local); `scripts/storage-s3/emulator.sh test versitygw` (emulator, new test `front_bounded_memory`) | Wave 0 |
| criterion 3 | two machines on VersityGW and RustFS | Docker | `scripts/docker-linux-test/two-machine.sh versitygw` and `... rustfs` | Wave 0 |
| criterion 5 | per PR gates | CI | `scripts/safety/clippy.sh`; `scripts/docker-linux-test/run.sh coverage` with `COVERAGE_FLOOR=95.00`; `scripts/storage-s3/check-daemon.sh`; `cargo build -p slicefs-cli --features s3` | exist |

## Sampling Rate
- **Per task commit:** the crate's tests (`cargo test -p <crate>`), `cargo clippy -p <crate> --all-targets -- -D warnings`.
- **Per wave merge:** `cargo test --workspace`; `check-daemon.sh`.
- **Phase gate:** Linux `run.sh all`, `run.sh coverage`, `run.sh crash kill` (reduced rounds), both two-machine runs, `gh pr checks <N>` exits 0 before merge.

## Wave 0 Gaps
- [ ] `crates/object-core` crate and re-exports (PR 0a)
- [ ] `crates/storage/src/mem_shared.rs` + conformance run (PR 0f)
- [ ] `crates/chunk-store/tests/front_parity.rs`, `bounded_memory.rs` (PR 1a)
- [ ] fault-ledger tests and the name-check script
- [ ] `scripts/docker-linux-test/two-machine.sh` + compose file; `slicefs-store bucket create`
- [ ] `Refs` wrong-kind and long-manifest GC tests (PR 2)
- [ ] **Per-crate coverage numbers before PR 1b**: the output line `COVERAGE tests workspace=<x> <crate>=<y> ...` of `scripts/docker-linux-test/run.sh coverage`; none was found in the repo this session, so the effect of deleting about 22,000 lines on the 95.00 floor is unmeasured. Code that is covered above the workspace average lowers the number when deleted.


---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Full crash rounds (`run.sh crash kill` with the default round count) | INT-05 | long run, by hand or on main only (owner rule: long tests by hand) | `scripts/docker-linux-test/run.sh crash kill` in Docker |
| QUAL-02 indicative A/B speed per PR | QUAL-02 (Phase 43) | the BASE-01 baseline is deferred | run `chunk-bench`/`index-bench` before and after in Docker; record in the PR |

---

## Validation Sign-Off

- [ ] All tasks have `<automated>` verify or Wave 0 dependencies
- [ ] Sampling continuity: no 3 consecutive tasks without automated verify
- [ ] Wave 0 covers all MISSING references
- [ ] No watch-mode flags
- [ ] Feedback latency < 600s
- [ ] `nyquist_compliant: true` set in frontmatter

**Approval:** pending
