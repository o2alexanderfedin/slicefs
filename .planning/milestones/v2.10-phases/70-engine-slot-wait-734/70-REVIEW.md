---
phase: 70-engine-slot-wait-734
reviewed: 2026-12-26T14:33:45Z
depth: deep
files_reviewed: 32
files_reviewed_list:
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/stall.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/error.rs
  - crates/storage-engine/src/busy.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/upload_slots.rs
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/file.rs
  - crates/chunk-store/src/hash_only.rs
  - crates/chunk-store/src/lib.rs
  - crates/chunk-store/tests/front_bounded_memory.rs
  - crates/chunk-store/tests/upload_slots.rs
  - crates/slicefs/src/opener.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs-cli/tests/patient_waits.rs
  - crates/slicefs-cli/tests/seed_existing_tests.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs-cli/tests/upload_slot_waits.rs
  - docs/design/chunk-store.md
  - docs/design/clocks.md
  - docs/design/request-handling.md
  - docs/releases/whats-new.md
  - docs/user/config.md
  - docs/user/limits.md
  - scripts/docker-linux-test/run.sh
findings:
  critical: 0
  warning: 2
  info: 6
  total: 8
  necessity: 1
status: issues_found
---

# Phase 70: Code Review Report

**Reviewed:** 2026-12-26T14:33:45Z
**Depth:** deep
**Files Reviewed:** 32
**Status:** issues_found

## Summary

Scope: the diff `origin/develop...HEAD` (HEAD `ea51fad7`), source, tests and docs. Planning files are out of scope.

I traced these call chains in the source:

- `put_as` / `place` / `store_in` / `store_at` / `slot_turn`.
- `try_put` and the `WINDOW` loop in `FileWriter::cut`.
- `wait_slot_free` and `wait_slot_event`, through `ChunkStore::with_writer`.
- The `Flight::events` counter. It goes up in `Core::upload`, in `Unwound::drop` and in `Core::wake_slot_waiters`.
- `HeldGuard::drop` and the lock order.
- `set_closing` in `ChunkStore::close`.
- `HandBack` in `retry_or_park` and `Req::attempt`.
- The three `retry_or_park` callers in `fuse_callbacks.rs` (write, flush and fsync). Their `first()` closures run only `handle_write_admitted` or `flush_once`. The fsync WAL step runs in `done`, outside the scope.
- `App::open_store` and the `slot_stall` default.

I found no Critical issue. The core rules hold:

- **No lost wake.** Each notifier changes its state, takes `flight`, and only then calls `notify_all`. The waiter holds `flight` from its checks to `wait_timeout`. This is true for `lost` and `closing` too: they are SeqCst stores before `wake_slot_waiters` takes `flight`.
- **No lock-order break.** `HeldGuard::drop` lets `held` go before it takes `flight`. I checked all 14 `self.held()` sites. No caller holds `open`, `flight`, the `uploads` thread list or `state` when a guard drops.
- **No `WINDOW` hold in a slot wait.** The cut waits before it takes `WINDOW`, and lets `WINDOW` go before `wait_slot_event`.
- **No double write on a retry.** A busy cut changes no `FileWriter` state. The mount stream also pushes into a clone (`stream_step_in`), so a parked retry does not add the bytes twice.
- **Correct error mapping.** `LeaseLost` marks the front failed. `Busy` sets the busy mark. `Stopped` gives a plain EIO.
- **No store format change.**
- **No test deleted.** The three `seal.rs` tests are renamed and rewritten (D-17). For example, the `wait_for_slots` test now runs 10 rounds of progress and then a stall. No `#[ignore]` is new.

Two Warnings stay:

- No check limits a `slot_stall` that the program sets. Thus the bound that the docs give is not enforced.
- A guard in `slot_turn` can never be false. The docs say that this guard is the reason why no wake is lost.

Not flagged, on purpose:

- The `HAND_BACK` thread-local in `stall.rs`. The owner approved it in D-10. It is the same pattern as `request::deadline`. It is a scope of one thread, set by the caller and given back by RAII. Thus it is not shared state.
- The items that the owner decided or deferred: `wait_for_slots` and its flag that nothing reads, store-wide progress, the waits of `flush` with no limit, `set_zstd_level`, `WINDOW` as one global, D70-06-1, D70-06-2, #842, #843.

What I read:

- In full: all product source in the list, the docs, the `seal.rs` diff, and the diffs of `patient_waits.rs`, `store_busy_tests.rs`, `seed_existing_tests.rs`, `front_bounded_memory.rs`, `stress_harness.rs` and `mount.rs`.
- In part:
  - `storage-engine/tests/upload_slots.rs`: lines 296-895 of 1291.
  - `chunk-store/tests/upload_slots.rs`: lines 337-362 and 420-650.
  - `upload_slot_waits.rs`: lines 240-351.
  - The first new test in `file.rs` in full. For the later `file.rs` tests (the `Seam` race tests), only the `fn` and `assert` lines.
  - `patient_wait_tests.rs`: only the names of the new tests and the D70-04-1 rig fix.

I read the necessity rubric. One finding (WR-02) is a necessity finding.

## Narrative Findings (AI reviewer)

## Warnings

### WR-01: No check limits a `slot_stall` that the program sets, so the bound in the docs is not enforced

**File:** `crates/slicefs/src/opener.rs:70-72`, `crates/storage-engine/src/writer.rs:1941-1986` (`check_tuning`), `crates/storage-engine/src/writer.rs:2369`
**Issue:**
- `check_stall_limit` (config.rs:246) checks only the config key `mount.stall_limit`.
- A value that the program sets through `AppBuilder::tuning` is kept as it is, because of the precedence rule at opener.rs:70.
- `check_tuning` does not read `slot_stall`.

Failing scenarios:
- **0 s.** `Stall::observe` is true at the first turn. Each put that finds the slots full gives `Busy(0)` at once. On a mount, the park then tries again and again until `stall_limit`.
- **Above 66 s.** A no-park job (a release or a truncate) waits up to `stall_limit` + `slot_stall` + 0.2 s with no progress. The repo already passes such a value: `seed_existing_tests.rs:410` gives an `App` a `slot_stall` of 7 h. With 300 s on a mount, the bound is 360.2 s. That is above `SUBMIT_WAIT` (200 s). The pool watchdog can then abort the daemon while the request queue is full.

The 120.2 s bound in `pool.rs:49-56` and `request-handling.md:118-131` is then false. The old `slot_wait` had the same gap. But this phase made the program value win over the config, and it wrote the bound into the docs.

**Fix:**
- Refuse `slot_stall == 0` in `check_tuning`. This applies to every store.
- At the start of a mount, where `check_stall_limit` already runs, refuse a store whose `slot_stall` is above `STALL_LIMIT_MAX`, or cap it there. The 66 s cap comes from the pool watchdog of a mount. Do not apply it in `App::open_store`, because that function also serves seeds and other commands that have no pool.
- If a test rig needs a larger value on a mount, give it a test-only switch, not a silent exception.

```rust
// check_tuning
if t.slot_stall.is_zero() {
    return Err(Error::BadInput("slot_stall is 0: each put that waits for a slot would give Busy at once".into()));
}
```

### WR-02: Impossible-state guard: `fl.events == seen` in `slot_turn` is always true, and the docs say that it keeps a wake

**File:** `crates/storage-engine/src/writer.rs:2372-2374` and `:2402-2404`; docs at `:2357-2362` and `Flight::events` at `:216-223`
**Category:** necessity
**Issue:**
- `seen` is read from `fl.events` at line 2374.
- The guard `fl` is held without a break until `wait_timeout` at line 2403. The claim path returns before that, and `claim` does not change `events`. No other code in between lets `flight` go.
- So the state "`events` changed between line 2374 and line 2402" cannot occur. The `if` runs at each turn and never skips the wait.

The doc says that the turn sleeps "unless `Flight::events` changed since the turn read it ... so an event between a check and the wait is not lost". That is not what keeps a wake. A wake is kept because each notifier takes `flight` before `notify_all`, and the waiter holds `flight` across its checks.

The counter does real work only in `wait_slot_event`, where `seen` comes from before `try_put`. The mutation logs have no mutant on line 2402. Such a mutant would be equivalent.

The risk: a later change trusts this guard and lets `flight` go between the checks and the wait (for example, to read the clock with no lock). Then wakes can be lost, while the doc says that they cannot be.

**Fix:** Remove `seen` and the `if` in `slot_turn`, and call `wait_timeout` directly. Rewrite the two docs: the `flight` lock keeps a wake, and `events` is for a caller that lets `flight` go between its look and its wait (`wait_slot_event`).

## Info

### IN-01: A long seed test sets `slot_stall` to 7 h because the uploads of the rig run off the clock

**File:** `crates/slicefs-cli/tests/seed_existing_tests.rs:396-412`
**Issue:**
- `long_tuning` sets `slot_stall` to `(STEP + expire + 4 x poll) x LONG_FILES`. That is (120 + 900 + 240) s x 20 = 25 200 s.
- The reason: the `after_file` hook moves the `ManualClock` by up to about 21 min per file, while the seed jobs upload packs in real time. The clock does not track those uploads.

70-03-SUMMARY records this as Deviation 2 ("a rig value"). It is not #843: #843 is the product window between the upload queue and the pack write. This is a rig that moves the clock across whole uploads. D70-04-1 cured the same kind of cause in `SlowBackend`: the pack write got a track on the clock.

The cost: this rig cannot see a slot-wait regression in the seed path below 7 h of virtual time. It is also a larger limit, not a cure, which the owner rule "cure causes; never raise a timeout" warns against.

**Fix:** In the rig, give the pack writes of the backend a clock track, as D70-04-1 did. Or let the hook wait until the seed has no pack write in flight before it moves the clock. Then remove the override.

### IN-02: `try_put` can compress under `WINDOW` and still give `NoSlot`

**File:** `crates/storage-engine/src/writer.rs:1613-1621`
**Issue:**
- The large-slot test at line 1614 takes `flight` and lets it go.
- Then the compression of up to 16 MiB runs with no lock.
- Then `store_at` tests the slot again.

Any other large put of the same writer that does not hold `WINDOW` can take the slot between the two tests. Then `try_put` gives `NoSlot { large: true }` after a full compression, with `WINDOW` held. The doc says "a try that finds no slot does not compress", and D-08 wanted no repeated compression under `WINDOW`.

This only costs CPU. Each lost race needs a free slot, which is progress. It is not a hang.
**Fix:** Change the doc to "usually does not compress". Or, if the cost matters, reserve the large slot under `flight` before the compression, and give it back on an error.

### IN-03: A commit that finds another head returns `LeaseLost` but wakes no slot waiter

**File:** `crates/storage-engine/src/writer.rs:3263-3267` (the line predates this phase: `fcc7896a9`)
**Issue:**
- `commit_on` returns `Error::LeaseLost` when the head moved ("another head is another writer"), but it does not set `held.lost`.
- Thus `Core::lost` stays false, and `HeldGuard::drop` wakes nobody.
- `ChunkStore::fail` marks the front failed, so new calls fail. But a put that already waits for a slot goes on waiting. It ends at a free slot, at the hand-back, at the stall, or when a later call meets the lost lease.

I expect the next `renew` to meet it: its `swap` gets a CAS conflict when the branch record changed, and that sets `held.lost` (writer.rs:2692-2694). I did not test this path. With the default `renew_every` of 15 s, the delay is then at most about 15 s.
**Fix:** Set `held.lost = true` before that `return`. Then the guard wakes the waiters at once, as for the other lease-loss exits. Now that the phase added a wake at lease loss, this exit is the only one that skips it.

### IN-04: The busy text says "waited 60 s" for a stall exit after a longer wait

**File:** `crates/chunk-store/src/lib.rs:64-69`, `crates/chunk-store/src/engine.rs:229`
**Issue:** `Busy(slot_stall)` becomes "the chunk store waited 60 s for a free upload slot of a pack". After the stall exit, the put may have waited many minutes. The rule is "no upload ended for 60 s", not "waited 60 s". Operator feedback is a top priority (owner decision), so the text should match the rule.
**Fix:** Give the stall exit and the hand-back their own words. For example, "no pack upload of the store ended for 60 s" for the stall exit, and "the chunk store waited 10 s for a free upload slot" for the hand-back. `engine.rs:229` cannot tell the two exits apart from `Busy(d)` alone. Compare `d` with `self.store.t.slot_stall`, or add a field to the inner error.

### IN-05: The front close test checks only `is_err()`, and its 1 s wake cap hides a missing notify

**File:** `crates/chunk-store/tests/upload_slots.rs:500-526`
**Issue:**
- `sc2_close_wakes_a_waiting_put_and_returns` asserts `got.is_err()`. Any error passes, for example "the chunk store is closed".
- The rig uses the default wake cap of 1 s and short `ManualClock` slices. So the test stays green if `set_closing` does not notify: the waiter wakes at the next slice and reads the flag.

The engine test `eng02_a_close_flag_wakes_the_waiter_by_its_notify` covers the notify. So this is a weak front test, not a hole in the gate.
**Fix:** Assert that the error is the `Stopped` text, "the call was stopped". Optionally, use the `whole` spy and `set_slot_wake(1 h)`, as the engine test does.

### IN-06: `config.md` says that a program value of `slot_stall` is always kept

**File:** `docs/user/config.md:108`
**Issue:** "A program that embeds SliceFS and sets `Tuning::slot_stall` keeps its own value." The code keeps it only when it is not 60 s (opener.rs:70). A program that sets exactly 60 s gets `mount.stall_limit`. `whats-new.md` says it correctly ("When the program keeps the default value ...").
**Fix:** Say: "keeps its own value when it is not the default (60 s)".

---

_Reviewed: 2026-12-26T14:33:45Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
