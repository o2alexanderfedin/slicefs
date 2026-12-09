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
| INT-01 (owner order 2026-12-04) | one hash per store: engine on SHA-256 and BLAKE3 | unit | `cargo test -p storage-engine --test hashes` | plan 41-30 |
| INT-01 (owner order 2026-12-04) | objects and chunks up to 16 MiB, 64 MiB packs | unit | `cargo test -p storage-engine --test big_objects`; `cargo test -p chunk-store --test front_parity` (cases BLAKE3, SHA-256, 1/4/16 MiB) | plans 41-31, 41-32 |
| INT-01 (owner order 2026-12-04) | `slicefs rehash` writes a copy with another hash or profile; crash and rerun | integration | `cargo test -p slicefs-cli --test rehash_tests --test hash_change_tests --test chunk_profile_tests`; `cargo test -p metadata rehash` | plan 41-33; refs in 41-34 |
| INT-01 (owner order 2026-12-04) | `sys/format` keeps hash and profile; the store hasher comes from its id | integration | `cargo test -p slicefs-cli --test store_header_tests --test engine_layout_tests` | plan 41-16 |
| INT-07 (owner order 2026-12-04) | peak RSS below 512 MiB with 16 MiB chunks | integration | `cargo test -p chunk-store --test front_bounded_memory` (`front_16mib_chunks_8_writers_stay_below_512mib`, Linux) | plan 41-10; real mount in 41-27 |
| INT-05, criterion 4 (#313, owner decision 2026-12-05) | lease liveness proof: rows 1, 2, 3; digests, record version 2, no raw ids in the lease bytes; the journal lock lives as long as the writer | unit | `PATH="$HOME/.cargo/bin:$PATH" timeout 590 cargo +1.100.0 test -p storage-engine --features conformance </dev/null` (`--test takeover`; `--lib` for `liveness` and `record`) | plan 41-35 |
| INT-05, criterion 4 (#313, owner decision 2026-12-05) | kill -9 and remount with no force at once (under 2 s; Linux in Docker, macOS host with the macOS ids); restart through the id seam at once; a copied store or local dir does not take over at once; a SIGSTOP writer stays busy; no raw id in any file of the store | integration | `PATH="$HOME/.cargo/bin:$PATH" timeout 590 cargo +1.100.0 test -p slicefs-cli --test lease_tests </dev/null` (macOS host and `scripts/docker-linux-test/run.sh all`) | plan 41-35 |
| INT-05, criterion 4 (#313) | Docker kill-remount with no `--force-takeover` below 2000 ms; scripts' own remounts with no force | Docker | `scripts/docker-linux-test/run.sh verify` (line `ok kill-remount <ms> ms`); `CRASH_ROUNDS=5 scripts/docker-linux-test/run.sh crash kill` | plan 41-35 |
| INT-05 (owner request 2026-12-05: docs through the af:plain skill) | the ref docs (`docs/user/roots.md`, `docs/user/refs-overview.md`, `docs/design/refs.md`, the pointer stub) state only the engine model; every fact has a file:line row that the script checks; each changed page has an `af:plain` row with a same-facts check; no home path; every link resolves | docs | `python3 -I scripts/docs-check.py selftest`, then `pages`, `facts`, `inbound` and `summary` (the commands of the verify block of plan 41-36 Task 3) | plan 41-36 (script created in Task 1) |
| criterion 3 | two machines on VersityGW and RustFS | Docker | `scripts/docker-linux-test/two-machine.sh versitygw` and `... rustfs` | Wave 0 |
| criterion 5 | per PR gates | CI | `scripts/safety/clippy.sh`; `scripts/docker-linux-test/run.sh coverage` with `COVERAGE_FLOOR=95.00`; `scripts/storage-s3/check-daemon.sh`; `cargo build -p slicefs-cli --features s3` | exist |

## Sampling Rate
- **Per task commit:** the crate's tests (`cargo test -p <crate>`), `cargo clippy -p <crate> --all-targets -- -D warnings`.
- **Per wave merge:** `cargo test --workspace`; `check-daemon.sh`.
- **Phase gate:** Linux `run.sh all`, `run.sh coverage`, `run.sh crash kill` (reduced rounds), both two-machine runs, `gh pr checks <N>` exits 0 before merge.

## Wave 0 Gaps
- [ ] `crates/object-core` crate and re-exports (PR 0a)
- [ ] `crates/storage/src/mem_shared.rs` + conformance run (PR 0f)
- [ ] `crates/chunk-store/tests/front_parity.rs`, `front_bounded_memory.rs` (plans 41-09, 41-10, 41-32)
- [ ] fault-ledger tests and the name-check script
- [ ] `scripts/docker-linux-test/two-machine.sh` + compose file; `slicefs-store bucket create`
- [ ] `Refs` wrong-kind and long-manifest GC tests (PR 2)
- [ ] **Per-crate coverage numbers before PR 1b**: the output line `COVERAGE tests workspace=<x> <crate>=<y> ...` of `scripts/docker-linux-test/run.sh coverage`; none was found in the repo this session, so the effect of deleting about 22,000 lines on the 95.00 floor is unmeasured. Code that is covered above the workspace average lowers the number when deleted.


---

## Manual-Only Verifications

| Behavior | Requirement | Why Manual | Test Instructions |
|----------|-------------|------------|-------------------|
| Full crash rounds (`run.sh crash kill` with the default round count) | INT-05 | long run, by hand or on main only (owner rule: long tests by hand) | `scripts/docker-linux-test/run.sh crash kill` in Docker |
| Owner limits on the real mount, also with 16 MiB chunks and 8 writers | INT-07, owner order 2026-12-04 | writes 10 GiB in Docker; by hand | `scripts/docker-linux-test/run.sh limits dir`, the same with `LIMITS_PROFILE=1M/4M/16M LIMITS_WRITERS=8`, then `limits.sh verdict` (plan 41-27) |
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
