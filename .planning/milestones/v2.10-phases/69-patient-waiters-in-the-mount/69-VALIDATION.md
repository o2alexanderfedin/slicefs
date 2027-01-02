---
phase: "69"
slug: "patient-waiters-in-the-mount"
status: draft
nyquist_compliant: false
wave_0_complete: false
created: "2026-12-25"
---

# Phase 69 — Validation Strategy

> Per-phase validation contract. Source: 69-RESEARCH.md "Validation Architecture".

## Test Infrastructure

| Property | Value |
|----------|-------|
| **Framework** | `cargo test` (libtest); CI coverage through `cargo nextest` (`run.sh coverage`) |
| **Quick run command** | `cargo test -p slicefs --lib -- request:: retry:: handlers:: filesystem::tests::wait_step` |
| **Full suite command** | `scripts/docker-linux-test/run.sh test`; coverage floor 95.00 |
| **Estimated runtime** | quick: under 120 s |

## Sampling Rate

- **After every task commit:** the named test of the task, plus `bash scripts/time-inventory.sh --gate` when a test or a wait is added.
- **After every plan wave:** `cargo test -p chunk-store --lib`, `-p slicefs --lib`, `-p slicefs-cli --lib`, `-p slicefs-cli --test store_busy_tests --test lock_free_io --test reply_after_locks`, `scripts/safety/model.sh`, `scripts/safety/clippy.sh`.
- **Before verify:** `run.sh test` green, coverage 95.00, docs checks, `gh pr checks N` exits 0, mutation list run once by hand (each break red).
- **Max feedback latency:** 120 seconds.

## Per-Requirement Verification Map

| Req | Behavior | Type | Command |
|-----|----------|------|---------|
| WAIT-01 | step waiter: no EIO at a 40 s upload; EIO at `stall_limit` with no progress; `STEP_WAIT_MAX` absent | unit + integration | `cargo test -p slicefs --lib -- filesystem::tests::wait_step`; `cargo test -p slicefs-cli --test lock_free_io`; `! grep -rn STEP_WAIT_MAX crates` |
| WAIT-02 | deadline, gate, `admit`, park item: 59 s rounds give no EIO; no progress ends at the limit with the counter | unit + integration | `cargo test -p slicefs --lib -- request:: retry::`; `cargo test -p slicefs-cli --test store_busy_tests` |
| WAIT-03 | `retry_busy` waits while uploads end, typed give-up at the limit, ticks the pool; harness commit | unit | `cargo test -p slicefs --lib -- retry_busy` |
| STALL-04 | stop ends each wait with no clock advance | unit | `cargo test -p slicefs --lib -- stop`; `cargo test -p chunk-store --lib -- wait_on_until` |
| Plumbing | `stall_limit` reaches the fs; a failed start sets the own flag | unit | `cargo test -p slicefs --lib -- stall_limit` |
| Counters | exit → counter map, JSON keys unchanged | unit | `cargo test -p slicefs --lib stats::`; `store_busy_tests` |
| Loom | gate and park models pass | model | `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` |
| No fixed wait | no new sleep outside the clock | gate | `bash scripts/time-inventory.sh --gate` |
| Lints | | gate | `RUST_STABLE=stable scripts/safety/clippy.sh` |
| Docs | `--help` = commands.md; pages | gate | `python3 -I scripts/docs-check.py commands target/debug/slicefs`; `pages docs/user/*.md README.md` |
| Mutation | each target in RESEARCH "mutation targets" makes a test red | manual | listed in the plan |

## Wave 0

- [ ] `set_stall_limit` + `test_set_stall_limit` (replace the two old hooks).
- [ ] Rig handle on `store.progress` in `store_busy_tests.rs`, `filesystem.rs` `fs_on`, `lock_free_io.rs` `fs_of`.
- [ ] `SyncWait::wait_on_until`, `request::pause_watch`, `Patience` with unit tests.
- [ ] Spike: `SlowBackend` through `AppBuilder::backend` + `mount::start`.
- [ ] Red logs of new tests on the unchanged tree, saved in the phase folder.
