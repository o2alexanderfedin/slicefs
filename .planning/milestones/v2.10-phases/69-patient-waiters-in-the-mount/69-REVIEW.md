---
phase: 69-patient-waiters-in-the-mount
reviewed: 2026-12-25T15:04:29Z
depth: deep
files_reviewed: 26
files_reviewed_list:
  - crates/chunk-store/src/sync.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/patient_waits.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/follow.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/mount_target.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/rehash.rs
  - crates/slicefs/src/request.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/roots.rs
  - crates/storage-engine/src/busy.rs
  - crates/storage-engine/src/manual_clock.rs
  - docs/design/request-handling.md
  - docs/user/commands.md
  - docs/user/config.md
  - docs/user/limits.md
findings:
  critical: 1
  warning: 5
  info: 6
  total: 12
  necessity: 1
status: issues_found
---

# Phase 69: Code Review Report

**Reviewed:** 2026-12-25T15:04:29Z
**Depth:** deep (cross-file: lock order, wakeups, clock tracks, stop-flag paths)
**Files Reviewed:** 26 (`git diff 3097a737..HEAD -- crates docs scripts`; `scripts/` has no change)
**Status:** issues_found

## Summary

I read the whole diff and the code that it calls: `Stall`/`StopFlag` (storage-engine `stall.rs`), `ManualClock` (`advance`, `settle`, `due_wakes`, tracks), `SliceScope`, the lock ranks in `chunk-store/src/sync.rs`, `pool::tick`/`Progress`, `MountedFs::destroy` and `Started::stop`. I also read 69-CONTEXT and the six SUMMARY files with their deviations. I read `necessity-review.md` before I classified findings.

What holds up (checked, no finding):

- **Lock order and ranks.** The gate turn calls `pause_watch` with only the `Rank::Gate` bookkeeping entry (no real lock). The `SyncWait` mutex is `Rank::Store` (7), which is above `Gate` (1), so the order is correct. `retry_busy` keeps its `debug_assert!` that no rank lock is held. In the park, `space_track` (state lock, then clock lock, then `space_tracks`) and `space_freed` (state lock, then `space_tracks`, then clock lock) both run under the park state lock, so they cannot deadlock. `ManualClock::advance` drops its lock before it calls a wake.
- **Lost wakeups.** `wait_on_until` registers `waits(Some(until))` and its wake before it takes the lock, and it reads the time under the lock before it blocks. A wake that comes early is therefore safe. `admit` changes its track under the state lock, and the wake takes that lock.
- **Exits are never early because of a missed cancel.** Each exit decision is made in `Patience::check`, and `check` reads the current count. A progress that a cancel misses (`retry_busy`, `admit`) only makes the exit later (at most one pause or slice, 1 s), never earlier. But see CR-01: progress between two waits is a different problem.
- **The tie and the deadline direction.** The `Deadline` check comes before the `Stalled` check (M10). `extend` uses `fetch_max`, so the deadline never moves back (M16). Inside a request scope a new `Patience` always stalls at or after the deadline, so only `request_deadline`, `gate_deadline` and `parked_queue_space` count there. This agrees with PR note (b).
- **Counters and JSON keys.** Every exit maps as 69-CONTEXT says: `Stopped` and `ShutDown` count nothing, and a closed park counts nothing. `busy.rs` changed only in its docs, so the `BusySnapshot` keys are the same.
- **Shared `ManualClock` change (69-03).** The nested tracks with serials are correct. An end out of order removes only its own hidden record. A change from another thread to a hidden track goes to its own record. A `Weak` upgrade that ends a track on another thread is safe because `end` uses the owner id and the serial. The clock is now stricter: before, the end of an inner track removed the outer record, and the clock then ran ahead. So this change makes runaway time bugs less likely. The only cost is a behaviour change of a public test helper for programs that embed SliceFS (put it in the release notes). The `SystemClock` returns `None` from `track`, so production does not change.
- **69-04 deviation (the pause ends early only at a stop).** This is correct. On the system clock a pause is at most 1 s, which is one slice of `wait_on_until`, and nothing notifies `nap` on progress. So a progress cancel could only act in the short gap between the check and the start of the pause. The rule "exit at most one pause after the progress" holds. No test holds the rule, though (WR-02).
- **Per-file memory, DI and globals.** Each item holds one `Patience`. `space_tracks` holds one `Weak` for each waiter and is pruned when a new waiter registers. The code adds no global. The stall limit comes from `Config` through `App` (`HostPlaces::stall_limit`).

Main concerns:

1. The sliding deadline does not see store progress that happens between two waits of one request. A request can therefore fail with `EIO` long before `stall_limit` with no progress (CR-01).
2. The step wait and the gate wait no longer have an upper bound. They also tick the pool watchdog on progress anywhere in the store, so a stuck holder can be hidden (WR-01).
3. These items have only statistical evidence or no test: the 69-04 rule, `space_freed`, the `EIO` path at unmount, and the stall limit on the recovery and follow paths. The owner rule asks for tests at every level and a mutation check for each change (WR-02 to WR-05).

## Critical Issues

### CR-01: The sliding deadline does not see store progress between two waits, so a request can get `EIO` long before `stall_limit` with no progress

**File:** `crates/slicefs/src/request.rs:275-278` (`Patience::start`), `crates/slicefs/src/request.rs:295-311` (`check`), `crates/slicefs/src/fuse_callbacks.rs:125` (`request_scope`), `crates/slicefs/src/filesystem.rs:718`
**Issue:** The request deadline moves only when a `Patience::check` sees the key change. `Patience::start` takes `content.progress()` as its base and does not compare it with the count that the deadline last saw. `request_scope` makes the deadline with no count at all. So no wait sees the progress in these two cases, and the deadline does not move for it:

- progress that happens before the first wait of a job;
- progress that happens between two waits of a job.

A concrete production case on a busy store: a write job starts at t0. Its first attempt does store puts (a hard-cap `cap_step`/`rebase_unlocked`, and each slot wait can take 10 s), and packs finish uploading during those puts, for example at t0+45 s. At t0+50 s the attempt reaches `wait_step` for a held step. That `Patience` takes the count after t0+45 s as its base, so it sees no change. The deadline is still t0+60 s, and the wait ends with `Deadline` at t0+60 s, which counts `request_deadline`. The step-wait `EIO` carries no busy mark, so `retry_or_park` does not try the write again, and the program gets `EIO` only 15 s after the last store progress. Before Phase 69 this case had a fixed 120 s.

This breaks the WAIT-02 contract and three docs that state it:

- `docs/design/request-handling.md:60`: "a request ends at its deadline only after `stall_limit` with no store progress";
- `docs/user/config.md:103`: "it ends with `EIO` when the store makes no progress for this time";
- the `--stall-limit` help.

The unit test `filesystem.rs:6492` (`wait_step_ends_at_the_request_deadline`) even asserts "a new step token does not restart the clock". So the gap is encoded in a test but is not in any document.

**Fix:** Let the deadline remember the store count that it last saw, so that each new `Patience` can see the progress since then:

```rust
// request.rs
pub struct Deadline { clock: Arc<dyn Clock>, at: Arc<AtomicU64>, limit: Duration, seen: Arc<AtomicU64> /* store count at the last extend; u64::MAX = unknown */ }

// fuse_callbacks.rs: request_scope
RequestScope::enter_until(Deadline::after(fs.clock(), fs.stall_limit()).map(|d| d.seeing(fs.content().progress())))

// Patience::start: progress since the last extend is a change too
let count = content.progress();
if let Some(d) = &deadline { if d.swap_seen(count) != count { d.extend(clock.now()); crate::pool::tick(); } }
// Patience::check: on a change, also d.store_seen(count)
```

If the owner prefers the current behaviour, change the three docs to say "after `stall_limit` with no progress that a wait of the request saw". Then add a regression test in `patient_wait_tests.rs`, written red first:

- enter `RequestScope::enter(fs.clock(), LIMIT)` at t=0;
- the script bumps the progress at 50 s while the thread does not wait (it sleeps on the clock to 55 s inside `drive`);
- then `test_write` on a held step.

Assert that there is no `EIO` before 110 s (today the test gets `EIO` at 60 s). The mutation for the fix: remove the compare in `Patience::start`.

## Warnings

### WR-01: The step wait and the gate wait have no upper bound, and every waiter ticks the pool watchdog on progress anywhere in the store, so a stuck holder can be hidden

**File:** `crates/slicefs/src/filesystem.rs:718-737` (`wait_step`), `crates/slicefs/src/filesystem.rs:2466-2490` (`gate_shared_bounded`), `crates/slicefs/src/request.rs:301-303` (`pool::tick()` in `check`)
**Issue:**

- **No upper bound.** `STEP_WAIT_MAX` (120 s) is gone. The key of the step wait is the token count of the holder *or* the progress count of the whole engine store. The commit gate wait has the same rule (`NO_PART`). The store count also moves for these sources: uploads of the flusher, uploads of the commit timer, the writes of other files and, with several mounts on one store process, the uploads of the other mounts. A holder that does not move at all, for example one that waits forever on a lock (a deadlock bug), therefore keeps its waiter alive with no limit while the store is busy elsewhere.
- **The watchdog cannot see it.** Each such store change ticks `pool::tick()`. Before, `Progress::ticks` (`pool.rs:85`, whose doc still says "a step wait saw the step move") counted only the step of the holder. Now a waiter behind a deadlocked holder feeds the `SUBMIT_WAIT`/`DRAIN_WAIT` watchdog of its mount, so that watchdog never aborts. A worker is lost with no message and no counter. A writer that holds the commit gate shared during the wait also stops every commit for that time.

The requirement (WAIT-01: "step token progress + `content.progress()`"; WAIT-03: "every wait that sees progress ticks the pool watchdog") asks for this behaviour. But no document records the liveness cost, and no test shows how long a wait lasts in the worst case.

**Fix:** This needs an owner decision. One of these:

- (a) Tick the pool only when the waited part changes (the holder token), not on store-wide progress. Then a deadlocked holder still trips the watchdog.
- (b) Keep the rule, write the cost in `docs/design/request-handling.md` ("a step wait has no upper bound while the store moves"), and add a test that holds the holder still while other uploads end. That test shows that the waiter's pool still sees the stuck holder (or records that it does not).

Do not bring back a fixed maximum without an owner decision (owner rule: no raised timeouts).

### WR-02: The 69-04 rule "only a stop ends a busy-retry pause" has no test and no mutation row

**File:** `crates/slicefs/src/handlers.rs:656`
**Issue:** `pause_watch(&nap, .., pause.min(p.left()), &|| p.stopped())`. If someone adds `|| p.changed(NO_PART)` back, the gate wait looks the same (`filesystem.rs:2483`), and no deterministic test fails. The only test that showed the problem (`a_blocking_write_retry_waits_while_real_uploads_end`) hung only through a race, and only in the integration rig. The owner rule asks for a mutation check for each change. This change has none.

A black-box test on the manual clock cannot catch the progress wake without a real-time "absence" wait. The clock can advance to the end of the pause before the woken waiter reads its cancel.

**Fix:** Make the predicate a named function and test it deterministically. Then add a mutation row (`p.stopped() || p.changed(NO_PART)`) to the 69-04 mutation log.

```rust
// handlers.rs
/// The cancel of a busy-retry pause: only a stop (69-04).
fn pause_ends(p: &Patience) -> bool { p.stopped() }
// ... pause_watch(&nap, &**p.clock(), pause.min(p.left()), &|| pause_ends(&p));

#[test]
fn retry_busy_pause_ends_at_a_stop_and_not_at_progress() {
    let (fs, manual, _dir, progress) = manual_fs_with_progress(LIMIT);
    let p = Patience::start(fs.content(), LIMIT, None);
    progress.fetch_add(1, Ordering::Release);
    assert!(!pause_ends(&p), "store progress does not end the pause");
    fs.stop_flag().stop_own();
    assert!(pause_ends(&p), "a stop ends the pause");
}
```

### WR-03: The cure for the `space_freed` flake has only statistical evidence; a deterministic test is possible

**File:** `crates/slicefs/src/retry.rs:216-221`, `:453`, `:565`
**Issue:** M32 is red in 4 of 40 runs. 69-05 says "a deterministic test needs a view of the phase of a loop" and "`next_deadline()` also lists the slice wait of the waiter". That is not quite right. `ManualLoop::set(Phase::Running)` also does `st.slices.remove(&self.id)`, so `runs()` removes **both** the loop deadline and the slice of the waiter from `deadlines()`. The waiter cannot leave `space.wait_timeout` while the test holds the park state lock, so the test can see the state at that moment.
**Fix:** Add a unit test in `retry::tests`, written red first by removing the call in `pop_head`:

1. Make a `RetryPark::with_limits(.., pause = 1000 s, .., max_bytes = 10, ..)` on a manual clock. The retry thread then waits until 1000 s.
2. Park one item of weight 10 (head A). Start a request of weight 5 with a `Patience` of stall limit 10 s on a thread. It waits in `admit`.
3. Wait for `manual.next_deadline() == Some(10 s)`. The waiter is blocked.
4. `let mut st = park.shared.lock(); pop_head(&park.shared, &mut st, ino_a);`
5. With `st` still held, assert `manual.next_deadline() == Some(1000 s)`. With the cure the waiter is `Running`, and its 10 s loop deadline and its slice are gone. Without the cure it stays `Some(10 s)`.
6. Drop `st`, `notify_all`, and drain.

This test is deterministic, because the waiter needs the state lock to change anything. Use the same shape for `close_and_drain`: call `s.space_freed()` through a test hook under the lock.

### WR-04: The unmount and first-signal behaviour changed, but the `EIO` path has no test and `limits.md` describes only part of it

**File:** `crates/slicefs/src/fuse_callbacks.rs:384` (stop before the drains), `:1508` (`destroy_drains_the_park`), `crates/slicefs/src/retry.rs:547`, `docs/user/limits.md:290-292`
**Issue:**

- **No test of the `EIO` path at `destroy`.** `destroy_drains_the_park` was rewritten so that the retry is `Ok` after the stop. Only the success path of "one last attempt" is now tested through `destroy`. No test goes through `Filesystem::destroy` with a store that stays busy and asserts both:
  - exactly one attempt after the stop;
  - `EIO` as the reply, with no counter changed.

  `s04_a_stop_ends_a_parked_item_at_once` sets `stop_own` directly. It does not count the attempts after the stop.
- **Other requests also change at a stop.**
  - Pool jobs still in the queue when `destroy` drains them get `EIO` at their first busy attempt, with no retry (`retry_or_park` gets `Stopped`).
  - A request that waits for park space gets `EIO` with no attempt (`admit` returns `Err` on `Stopped`).
  - At the **first stop signal** the process part of the flag is set. Each mount of the process then gives `EIO` at once for a busy store for the whole `unmount_limit` window, while programs still use the mount.
- **The docs.** `limits.md` #170 says only "At unmount, the daemon gives every parked request one last try". `config.md` gives the signal case in one sentence, and the PR notes (g) list it.

**Fix:**

- Add `destroy_gives_a_parked_request_on_a_busy_store_one_last_attempt_then_eio` to `fuse_callbacks::tests`. The retry closure stays busy and counts its calls. Assert one call after `destroy` started, the `EIO` reply, an empty park, and an unchanged `BusySnapshot`.
- Add one sentence to `limits.md` #170: "The first stop signal does the same at once: a write, a `flush` or an `fsync` on a busy store then fails with `EIO`, also before the unmount." Use plain English.

### WR-05: Nothing proves that the stall limit reaches the file system on the recovery, rehash, roots and follow paths; the setter design lets a new path miss it with no error

**File:** `crates/slicefs/src/mount.rs:312`, `crates/slicefs/src/follow.rs:242`, `crates/slicefs/src/rehash.rs:727`, `crates/slicefs/src/roots.rs:436,711`, `crates/slicefs/src/filesystem.rs:1611,1646-1664`
**Issue:**

- **No behaviour test.** `SliceFsFilesystem::new` sets `STALL_LIMIT_DEFAULT`, and each production builder must call `set_stall_limit` after it. Only `start_in` has a behaviour test (`the_stall_limit_of_the_config_reaches_the_file_system`, M8). 69-02 and 69-06 note (e) say that grep gates hold the recovery and follow calls, not a test. If someone removes `fs.set_stall_limit(opts.stall_limit)` in `recover_pending`, a replay `Flush` (`retry_busy`) on a store with `mount.stall_limit = 7` waits 60 s, and no test fails. This breaks the owner rule (a test at every level and a mutation check for each change).
- **DI design.** A setter after construction with a silent default is weak DI: the next builder of a file system can forget it, and nothing reports it.

**Fix:**

- Preferred: pass the limit into the constructor (`SliceFsFilesystem::new(meta, io, path, stall_limit)`), or into one factory that the composition root owns. Then the compiler checks each path.
- Also, or as a minimum: add one test for each path. Each test sets `mount.stall_limit = 7`, runs `recover_pending` (and `follow::open_view`) on a manual clock, and asserts `fs.stall_limit() == 7 s`. Add a mutation row for each removed call.

## Info

### IN-01: Dead helpers and stale docs about the old fixed limits

**File:** `crates/slicefs/src/request.rs:19`, `:27`, `:161-180`; `crates/slicefs/src/pool.rs:85`
**Issue:**

- `request::pause` has no caller at all, and `request::clamp` has none outside the tests of `request.rs`. `request::expired` has one caller in a test (`retry.rs:1395`) and none in production.
- `pause` is a plain `clock.sleep` that a stop cannot end. If Phase 71 uses it by mistake instead of `pause_watch`, a wait will not end at a stop.
- The module doc still says "Code that runs with no scope ... behaves as before" (line 19). That is false: such code now ends after `stall_limit` and counts `step_wait` or `busy_limit`.
- The module doc still says "the pauses of a request wait on that clock ([`pause`])" (line 27).
- The doc of `Progress::ticks` (`pool.rs:85`) still says "a step wait saw the step move".

**Fix:** Delete `pause` and `clamp`. Change the `retry.rs:1395` test so that it reads `request::remaining()`, then delete `expired`. Correct the three doc lines.

### IN-02: User text says "at once", but the code reads the stop flag only once a second

**File:** `crates/slicefs-cli/src/cli.rs:365-366` (and the generated `docs/user/commands.md`), `docs/user/config.md:108`
**Issue:** On the system clock no wait is notified at a stop. `wait_on_until`, `admit` and the retry thread poll in slices of at most 1 s (`WAKE`, `WAIT_SLICE`, `PAUSE_MAX`). The design page says this correctly ("at least one time each second"). The help text and `config.md` say "ends the wait at once".
**Fix:** In the help text and in `config.md`, write "ends the wait within one second". Then regenerate `commands.md` with `docs-check.py commands --write`.

### IN-03: The `Deadline::at` doc says that `extend` does not move it, but it does

**File:** `crates/slicefs/src/request.rs:75-79`, `:95-98`
**Issue:** With `limit == 0`, `extend(now)` does `fetch_max(now)`. A deadline that has passed therefore moves forward to `now`, and its `time()` changes. It still counts as passed, so no behaviour breaks, but the doc ("an `extend` does not move it") is false. A comparison through `earlier()` can also pick a different deadline after the move.
**Fix:** Make `extend` return at once when `self.limit.is_zero()`, or change the doc.

### IN-04: `Patience::check` extends the deadline with the time of its own clock, not the clock of the deadline

**File:** `crates/slicefs/src/request.rs:297-308`; also `crates/slicefs/src/filesystem.rs:713,736`
**Issue:** `now` comes from `content.clock()`, but `d.extend(now)` sets a time on `d.clock()`. `wait_step` waits on the deadline clock for a `left` computed on the content clock. In a mount these clocks are the same `Arc`, because `fs.clock()` is `content.clock()`. A test or an embedder that enters a scope on another clock gets a wrong deadline with no error. The removed handlers test with `deadline_clock` was this exact case.
**Fix:** Use `d.extend(d.clock().now())`, or add `debug_assert!(Arc::ptr_eq(...))` in `Patience::start` to check that the deadline is on the content clock.

### IN-05: Already defended elsewhere: the progress cancel of the gate pause

**File:** `crates/slicefs/src/filesystem.rs:2483`
**Category:** necessity
**Issue:** The gate pause is at most 10 ms (`PAUSE_MAX` in `hold_shared_until`, `filesystem.rs:2616`), and each turn begins with `p.check(NO_PART)`, which sees any progress. `p.changed(NO_PART)` in the cancel therefore saves at most 10 ms. 69-04 removed the same term from `retry_busy` for the race that it adds on the manual clock. The two waits now use different rules for the same reason.
**Fix:** Use `&|| p.stopped()` here as well, so that the rule is the same as in 69-04, or write down why the gate needs it.

### IN-06: The script-end fix (69-06 deviation 3) can have a deterministic test

**File:** `crates/slicefs/src/patient_wait_tests.rs:154-201` (also `crates/slicefs-cli/tests/patient_waits.rs`, `crates/slicefs-cli/tests/store_busy_tests.rs`)
**Issue:** The fix is correct by construction: the store of `done` happens inside the tracked region, so `advance_until` cannot pass it. But the evidence is only 0 failures in 200 runs. The summary says that a deterministic test "needs a hook between the end of the track and the thread exit". A thread-local destructor is such a hook, and it needs no production change.
**Fix:** Add a test. The last event of the script sets a `thread_local!` value whose `Drop` blocks on a std channel. TLS destructors run after the closure returns, so they run after `_track` drops. Assert:

- `advance_until(STEP, LIMIT, || s.ended())` returns at the time of the event, not at `LIMIT`;
- `!s.h.is_finished()` at that point, so the thread is still alive.

Then release the channel and join. With the old condition (`is_finished` only), the test runs to the limit every time.

---

_Reviewed: 2026-12-25T15:04:29Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
