---
phase: 45-virtual-time-in-tests
plan: 11
subsystem: storage-engine, storage-cli
tags: [clock, virtual-time, slot-wait, keep_alive, VT-01, VT-03]
requires: [45-01]
provides:
  - Writer::put slot wait on the store clock (one clock.slice(left) per wait)
  - keep_alive(clock, every, renew, f) on a Clock, tracked as "keep-alive"
affects: [45-04 (rig STORE_WAIT may move off real time after this merges), 45-10 (time-inventory gate)]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/build.rs
    - crates/storage-cli/src/main.rs
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/build.rs
requirements: [VT-01, VT-03]
status: complete
commits: 5
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: 1dec7b59e472ffacdd335b8610167c6435023944
actuals:
  tokens: 4210
  tasks: 3
  commits: 5
---

# Phase 45 Plan 11: Engine waits on the store clock Summary

The upload slot wait of `Writer::put` and the renewer of `keep_alive` now wait only through the injected clock; `seal.rs` has no fixed real wait.

`plan_head_before` is the merge commit of PR #416 on `origin/develop`. `actuals.tokens` is chars/4 over the diff (16840 chars).

- PR: **#423** into `develop`, branch `feature/45-11-engine-waits`, head `1dec7b59e472ffacdd335b8610167c6435023944`.
- Crash gate: `crash.yml` mode=both rounds=50, run id **48533435045**, head SHA `1dec7b59e472ffacdd335b8610167c6435023944` (dispatched once after the last push; queued, result not known at the time of this SUMMARY).
- PR #411 was already merged into `develop` when this PR opened.

## Commits

| Hash | Message |
| ---- | ------- |
| a8430160 | test(45-11): a slot wait ends on the store clock |
| 1580a1cd | feat(45-11): the slot wait reads the store clock |
| 13721c9c | test(45-11): keep_alive renews on the clock |
| a6d57d06 | feat(45-11): keep_alive renews on the store clock |
| 1dec7b59 | test(45-11): seal tests wait on events, not fixed times |

## API change (public)

`storage_engine::build::keep_alive` was `keep_alive(every, renew, f)`; it is now

```rust
pub fn keep_alive<T>(clock: &dyn Clock, every: Duration, renew: &(dyn Fn() -> Result<()> + Sync), f: impl FnOnce() -> T) -> T
```

An embedder passes the clock of the store whose lease it renews (the CLI passes `&*store.clock`). The renewer takes its track (`"keep-alive"`) and reads its start time before `f` runs (handshake), renews each time the clock passes `every` (next deadline = the turn's `now + every`), ends on `LeaseLost`, and ends at once when `f` returns or panics (a drop guard sets the stop flag under the lock and notifies).

## Red evidence

- Task 1 (commit a8430160, old real-time wait), `cargo test -p storage-engine --test seal a_slot_wait_ends_on_the_store_clock`:
  ```
  test a_slot_wait_ends_on_the_store_clock ... FAILED
  thread 'a_slot_wait_ends_on_the_store_clock' panicked at crates/storage-engine/tests/seal.rs:365:9:
  Ok(ObjectId(1e:c15b991aaee4c845))
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 8 filtered out; finished in 20.01s
  ```
  Differs from the plan text ("`drive` panics at its real-time cap"): `MemShared` lets a held call go after `HOLD_MAX` = 10 s of real time, so the uploads ended, a slot came free, and the put gave `Ok` after 20 s real, before the 60 s settle cap.
- Task 2 (commit 13721c9c), `cargo test -p storage-engine --test build keep_alive`: does not compile:
  ```
  error[E0061]: this function takes 3 arguments but 4 arguments were supplied
     --> crates/storage-engine/tests/build.rs:453:16
  453 |     let seen = keep_alive(&*manual, every, &renew, || {
      |                ^^^^^^^^^^ -------- unexpected argument #1 of type `&ManualClock`
  ```
- Task 3 mutation (not committed): `writer.rs` slot rule changed from `>=` to `>` (`if fl.packs.len() > t.seals_in_flight.max(1)`), so the third put does not wait:
  ```
  test a_third_full_pack_waits_for_a_slot ... FAILED
  thread 'a_third_full_pack_waits_for_a_slot' panicked at crates/storage-engine/tests/seal.rs:51:9:
  no put waits for a slot; held writes: 3
  test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 8 filtered out; finished in 10.04s
  ```
  Mutation reverted with `git checkout -- crates/storage-engine/src/writer.rs`.

Tracer gate (Task 1): verify re-run green (`--test seal` 9 passed), tracer test 15 repeated runs green, then expanded.

## Verification

- `cargo test -p storage-engine --test seal`: 9 passed (incl. `a_slot_wait_ends_on_the_store_clock ... ok`).
- `cargo test -p storage-engine --test build`: 9 passed (incl. `keep_alive_renews_on_the_clock ... ok`); 15 repeated runs of the keep_alive test green.
- `cargo test -p storage-engine`: exit 0, every "test result" ok.
- `cargo test -p storage-cli`: exit 0 (2 + 2 passed, 2 ignored).
- `storage-inventory.sh --self-test` and `--gate`: exit 0.
- `cargo clippy -p storage-engine -p storage-cli --all-targets`: exit 0, no warnings in this workspace code. `scripts/safety/clippy.sh`: `CLIPPY result=ok`, `UNSAFE result=ok` (only the known vendored `fuser` warnings).
- Acceptance greps: writer.rs production `Instant::now` 0; `wait_timeout` lines without `.slice(` 0 (writer.rs and build.rs); build.rs `recv_timeout` 0; `keep_alive(&*store.clock` in CLI 2; `ManualClock` in seal.rs >= 1.
- `grep -c 'thread::sleep' crates/storage-engine/tests/seal.rs` prints **1**: the bounded poll in the helper `until` (used by `wait_held` and the slot-waiter check), with `// real time: event poll: the held-writes count of the test backend, or a slot wait on the clock` on the line above and the `while` loop two lines above it. `MemShared` (in `crates/storage`, not in this plan's files) has no public wait on its condvar, so no event wait was added there.

## Deviations from Plan

1. **[Rule 1 - Bug guard] keep_alive start handshake.** Not in the plan text: the renewer must take its track and read its start time before `f` runs, else `advance` in `f` races the thread start (4 or 5 renewals). `keep_alive` waits (untimed condvar, an event) for a `started` flag that a drop guard sets, so a panic in the renewer before the flag cannot hang the caller.
2. **[Rule 2] Stop by drop guard.** The stop flag is set by a drop guard around `f`, so a panic in `f` still ends the renewer and the scope join does not hang (the old channel did this by drop of the sender).
3. **seal.rs helper.** `wait_held` became a thin call of a generic bounded poll `until(what, cond)`; `a_third_full_pack_waits_for_a_slot` runs on a `ManualClock` store and uses `until` on `manual.next_deadline().is_some()` (the third put is in its slot wait on the clock) instead of the 300 ms sleep. The clock never moves in that test; `hold_writes(false)` frees the slots.
4. **Tracer red output** differs from the predicted text (see Red evidence).
5. **GSD state files** (STATE.md, ROADMAP.md, REQUIREMENTS.md) not updated and no docs commit: owner execution rules forbid it. This SUMMARY is written in the main checkout, uncommitted.

## Issues filed

None. No flake seen.

## Known Stubs

None.

## Threat Flags

None. T-45-09 (same `slot_wait` rule on the store clock; a slice end is not a timeout; red-first tests; crash gate dispatched) and T-45-26 (`keep_alive` takes the store clock; CLI passes `&*store.clock`; renewals counted per period) mitigated as planned. No package added (T-45-SC).

## Self-Check: PASSED

Files modified exist; 5 commits from `54f2c6f6` to `1dec7b59` are on the pushed branch; PR #423 exists; crash run 48533435045 dispatched on head `1dec7b59`.
