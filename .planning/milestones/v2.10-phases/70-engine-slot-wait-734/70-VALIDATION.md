---
phase: "70"
slug: "engine-slot-wait-734"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-25"
---

# Phase 70 — Validation Strategy

> Per-phase validation contract. Source: 70-RESEARCH.md "Validation Architecture" and the plans 70-01..70-07.

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (libtest), `ManualClock` virtual time; CI coverage through the Safety workflow (`scripts/docker-linux-test/coverage.sh`) |
| **Quick run command** | `cargo test -p storage-engine --test upload_slots` and `cargo test -p chunk-store --lib file::` |
| **Full suite command** | `cargo test -p storage-engine -p chunk-store -p slicefs -p slicefs-cli`; `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test`; the Safety workflow (coverage floor 95.00) |
| **Estimated runtime** | quick: under 120 s |

## Sampling Rate

- **After every task commit:** the named tests of the task, plus `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate` and `scripts/fault-ledger.sh --strict` when a test or a wait is added.
- **After every plan:** the four crates with the exact ignored count of each binary (Plans 70-04 and 70-05 list them), `scripts/safety/clippy.sh`, `scripts/safety/model.sh` when `chunk-store` or `slicefs` sync code changes, and the mutation log of the plan.
- **Before verify:** the Linux suite green (Plans 70-06 and 70-07), the docs checks, the tally of 44 mutations, the Safety workflow on the pushed branch with `COVERAGE floor=95.00 result=ok`, `gh pr checks N` exits 0.
- **Max feedback latency:** 120 seconds.

## Per-Requirement Verification Map

| Req / SC | Behavior | Level | Command | Plan |
|----------|----------|-------|---------|------|
| ENG-01 / SC1 | 10 rounds of an upload end every 59 s: no `Busy`, then Ok, in each of the 3 cases; no upload end: `Busy` at exactly the stall limit | unit (regression, red on base) | `cargo test -p storage-engine --test upload_slots sc1_` | 70-01, 70-03 |
| ENG-01 | a front put while another front ends uploads; eight big-chunk file writers | integration | `cargo test -p chunk-store --test upload_slots` | 70-01, 70-04 |
| ENG-01 | a release, a flusher step and a commit wait while uploads end, with no hand-back | e2e + integration | `cargo test -p slicefs --lib patient_wait_tests::e2e_eng03_`; `cargo test -p slicefs-cli --test upload_slot_waits` | 70-01, 70-04 |
| ENG-01 / D-02 | `mount.stall_limit` reaches each store; a program value of `Tuning::slot_stall` stays | unit + e2e | `cargo test -p slicefs --lib opener::tests`; `patient_wait_tests::e2e_eng01_` | 70-03 |
| ENG-02 / SC2 | wake at an upload end, an upload failure, a lost lease and `close()`, with no clock move; each notify proven with an injected 1 h wake cap | unit | `cargo test -p storage-engine --test upload_slots sc2_ eng02_` | 70-01, 70-05 |
| ENG-02 / SC2 | the lost-lease and close wakes on a mount; the committed data reads back | e2e (red before the wake) | `cargo test -p slicefs --lib patient_wait_tests::e2e_eng02_` | 70-05 |
| ENG-02 / SC3 | renewal goes on while a put waits through three stall periods; `close()` returns | integration | `cargo test -p chunk-store --test upload_slots sc3_ sc2_close` | 70-01, 70-04, 70-05 |
| ENG-02 / SC3 | another thread takes `WINDOW` while a big-chunk cut waits; two big-chunk writes on a mount both hand back at 10 s | unit + e2e | `cargo test -p chunk-store --lib file::tests`; `patient_wait_tests::e2e_eng02_two_big_chunk_writes_` | 70-01, 70-06 |
| ENG-02 | the memory bound of `WINDOW` (VmHWM below 512 MiB) | integration (Linux) | `run.sh test` | 70-06, 70-07 |
| ENG-03 / SC4 | the mount park hands back at 10 s, the thread is free, the write finishes and reads back (cases 1 and 2); the engine default has no hand-back | e2e + unit | `patient_wait_tests::e2e_eng03_`; `upload_slots sc1_ eng03_` | 70-02, 70-03, 70-04 |
| D-10 | `HandBack` nests, restores at a panic, is per thread; only `retry.rs` enters it | unit | `cargo test -p storage-engine --lib stall::tests`; `cargo test -p slicefs --lib retry::tests` | 70-02 |
| O1 | `Tuning` has `slot_stall` and no `slot_wait`; the release note names the rename | gate | `cargo check --workspace --all-targets`; the field grep; `grep Tuning::slot_stall docs/releases/whats-new.md` | 70-03, 70-04, 70-07 |
| No fixed wait | no new sleep outside the clock; the slice line keeps `.slice(` | gate | `scripts/time-inventory.sh --gate` | all |
| Lints | | gate | `RUST_STABLE=stable scripts/safety/clippy.sh` | all |
| Loom | the models of `chunk-store` and `slicefs` (the engine has none) | model | `RUST_STABLE=stable scripts/safety/model.sh` | 70-02, 70-03, 70-05, 70-06, 70-07 |
| Docs | pages, index, facts, `--help` = commands.md, the release notes self-test | gate | `python3 -I scripts/docs-check.py pages docs/user/*.md README.md` and the others; `bash scripts/release/make-notes.sh --self-test` | 70-07 |
| Coverage | floor 95.00 on the Linux tests | CI | the Safety workflow dispatched on the phase branch | 70-07 |
| Mutation | 44 breaks, each turns a named test red (M1-M44) | manual | the mutation logs of Plans 70-02..70-06 | 70-02..70-07 |

## Wave 0

- [ ] The `Turnstile` test backend (holds the next n pack writes by count; release or fail one at a time), in the test files only (no new `MemShared` switch).
- [ ] The two-writer rig on one `Store` (one shared `Store::progress`).
- [ ] `slow_mount_with(tuning)` for the end-to-end tests.
- [ ] Red logs of the criterion tests on base `030a3894`, saved in the phase folder (Plan 70-01).
