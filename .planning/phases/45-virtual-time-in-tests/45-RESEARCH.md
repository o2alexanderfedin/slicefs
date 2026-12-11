# Phase 45: Virtual time in tests - Research

**Researched:** 2026-12-09
**Domain:** Rust, std-thread daemon (`slicefs`, `storage-engine`) with an injected `Clock`; one tokio crate (`storage-s3`)
**Confidence:** MEDIUM. The inventory of time reads and waits is HIGH (read in source). The manual-clock design and the tokio `pause()` fit for `storage-s3` are reasoned, not run; plan 45-01 and plan 45-02 each start with a spike for that reason.

All `file:line` references are at `origin/develop@ade20ff1` (merge of PR #408, 2026-12-09). Branch `feature/44-04-retry-park` (PR #411, open) is **not** on `develop`: `retry.rs` and the `slow_disk` helper of `store_busy_tests` are not in the inventory below unless the text says so. Plan 45-01 must wait for PR #411 to merge, or rebase on it.

<user_constraints>
## User Constraints (from ROADMAP, REQUIREMENTS and issue #390; there is no 45-CONTEXT.md)

There is no CONTEXT.md for this phase (`.planning/phases/45-virtual-time-in-tests/` did not exist). The constraints below are copied from `.planning/ROADMAP.md` (Phase 45), `.planning/REQUIREMENTS.md` (VT-01..VT-03), issue #390 (body and the owner comment "Use as a library") and issue #332. Treat them as locked.

### Locked Decisions
- Phase goal: "Tests that depend on time run on a virtual clock. They are fast, and they do not depend on the speed of the machine."
- Success criterion 1: "`slicefs` and `storage-engine` read time and wait only through the injected `Clock`. No `std::thread::sleep` and no `Instant::now` stay in their `src`, except a short listed set, each with a reason."
- Success criterion 2: "A manual test clock wakes each sleeper when a test advances it."
- Success criterion 3: "The `storage-s3` tests use `tokio::time::pause()` and `advance()`. No real sleep stays in them."
- Success criterion 4: "The tests of the #390 table run on the manual clock in process through `App`. A test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time."
- #390, rule for new code: "new code that waits or reads the time uses `Clock`. New tests use no real sleep when a virtual clock can drive them."
- #390, done when: "No real `thread::sleep` in tests, except tests that use real processes or real signals, and each of those has a comment that tells why." and "The timed lease tests pass at any machine load, and #332 is closed." (the #332 close-out is VT-06, Phase 46)
- #390 comment "Use as a library": `Clock` stays a public service of `App`, set with `AppBuilder::clock`; "Ship the manual test clock as a public type (for example `ManualClock`, with `advance`), not only in this repo's tests."; "An optional adapter can read and sleep on a tokio clock ... The adapter must work from threads that are not tokio workers, and the tests must show that paused tokio time drives it."; "The tests of this repo use the same public API (`App`, `AppBuilder::clock`). A test that needs a private hook to control time shows a gap in the library API."
- Order named in #390: "First the lease, collector and follow paths, because they have the most waits and the #332 flakes."
- Phase 45 "comes after Phase 44, so the lease and collector fixes are in before their time code moves" (ROADMAP line 240).
- Owner rules from project memory that apply: docs pages are written through the `af:plain` skill; every background wait loop has a timeout; a once-seen flake gets a fix the same day; lease/GC/shutdown/store-wiring PRs run `crash.yml` (both, 50 rounds) on the branch before merge; no work-side project names in text; commit trailer rule.

### Claude's Discretion
- All design of the manual clock, of the wait primitive, of the allow-list gate and of the split into plans is open (nothing is decided). This file recommends; the planner may change it.

### Deferred Ideas (OUT OF SCOPE)
- VT-04, VT-05, VT-06 (in-process crash suite, its CI gate rule, the six #332 tests): Phase 46. Phase 45 only supplies the manual clock they need.
- Real-process, real-signal and FUSE-mount tests (`crash.yml`, `fuse_mount_tests`) stay on real time.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| VT-01 | Each wait and each time read in `slicefs` and `storage-engine` goes through the injected `Clock`; no `std::thread::sleep`, no `Instant::now` in their `src` except a listed few; a manual test clock wakes sleepers on advance | Section 1 (full inventory by module and by difficulty), Section 2 (what `Clock` lacks), Architecture Patterns 1-4, plans 45-01, 45-03, 45-04 |
| VT-02 | `storage-s3` tests use `tokio::time::pause()` and `advance()` in place of real sleeps | Section 3: the tests have no real sleeps; the waits are `std::thread::sleep` in `src`; `pause()` needs a `current_thread` runtime and `test-util`; plan 45-02 with a spike first |
| VT-03 | The #390 table tests run on the manual clock in process through `App`; real time only for real processes, signals or FUSE, and then event waits | Section 4 (status and class of each test), Architecture Pattern 5, plan 45-05 |
</phase_requirements>

## Summary

The daemon already has one injected clock, but it is small and reaches little. `storage_engine::Clock` has two methods, `now` and `sleep` (`crates/storage-engine/src/store.rs:20-24`). `App` sets it into each `Store` at one place (`crates/slicefs/src/opener.rs:59`), and only the engine's collector and writer code reads it (`collect.rs`, `writer.rs`, `slicefs/src/collector.rs:90-115`). Everything else in `slicefs` that waits does so on real time. The six periodic mount threads (lease renew, view renew, collector, follower, commit timer, FUSE-T watcher) plus the `ctl` server all wait through one type, `StopSignal` (`crates/slicefs/src/stop.rs`), which has a real `Condvar::wait_timeout` and no clock. The request path has its own `Instant` deadline (`request.rs`), the pool has a watchdog on `Instant` (`pool.rs`), the flusher has a third private clock (`FlushCtl::now_ms`, `filesystem.rs:273,995-998`, with a test offset) and the busy-store retry sleeps with `std::thread::sleep` (`request.rs:71-79`). The existing `VirtualClock` is not the manual clock the roadmap asks for: its `sleep` moves time itself (`conformance/log_home.rs:175-190`), so it cannot "wake sleepers when a test advances".

On `develop`, `slicefs` `src` (outside `#[cfg(test)]` modules) has 7 `std::thread::sleep` calls, 27 `Instant::now` calls, 7 `SystemTime::now` calls and 6 timed condvar waits; `storage-engine` `src` has 1 `thread::sleep` (inside `SystemClock`), 2 `Instant::now`, and 2 timed waits (`writer.rs:975`, `build.rs:515`). Another 47 time reads or waits live in `#[cfg(test)]` modules inside `slicefs/src` and 2 in `storage-engine/src` (the "src" of the #390 done-criterion read literally includes these). The #390 table is unchanged on `develop`: every count in the issue still matches (78 `thread::sleep` in `crates/*/tests` in total).

The cheapest path to criterion 1 and 2 is one new wait primitive on `Clock` plus one change to `StopSignal`: that converts all the periodic threads, which carry most of the #390 table (lease, collector, follow, commit-timer tests), in one PR. The harder part is the request pool and the filesystem waits (`pool.rs`, `filesystem.rs`, `flusher.rs`), which sit under loom models and use the `chunk_store::sync` condvar. `storage-s3` does not fit the roadmap text as written: its tests contain no real sleeps, the waits are `std::thread::sleep` in `src`, the runtime is multi-thread, and tokio `pause()` panics outside a `current_thread` runtime and needs the `test-util` feature. VT-02 can still be met, but only with a small change to how `S3Store` builds its runtime and backs off.

**Primary recommendation:** Add to `Clock` a bounded real-time "slice" for condvar waits and a precise wake for `sleep`; add a public `ManualClock` (`advance`, blocking `sleep`, a bounded watchdog); make `StopSignal` take an `Arc<dyn Clock>`; then move the request, pool and flusher time reads onto the clock held by the mount; then convert the #390 tests; then add a script gate (like `scripts/storage-inventory.sh --gate`) that fails on a new `thread::sleep` or `Instant::now` in the two crates outside a reasoned allow-list.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| The `Clock` trait, `SystemClock`, `ManualClock` | `storage-engine` (library) | `slicefs` re-export | `Clock` already lives there (`store.rs:20`); `chunk-store` and `metadata` depend on `storage-engine`, so every crate that waits can name it. No tokio. |
| Condvar wait with a deadline on the clock | `storage-engine` (helper) | `chunk-store::sync` (wrapper over the lock shim) | `pool.rs`, `filesystem.rs`, `flusher.rs` use `chunk_store::sync` condvars (loom-switchable); `writer.rs` and `stop.rs` use std condvars. One rule, two thin call forms. |
| Periodic mount threads (renew, collector, follower, commit timer, watcher, ctl) | `slicefs` (`StopSignal`) | `App` (gives the clock) | One type, `StopSignal`, is the only wait of all of them. |
| Request deadline, pool watchdog, busy-store retry pause | `slicefs` request layer (`request.rs`, `pool.rs`, `handlers.rs`) | `SliceFsFilesystem` (holds the clock handle) | They need a clock where no `App` is in reach today. |
| Wall-clock times (file mtime/ctime, `RefId::new_v7`, log prefixes) | `slicefs` (`SystemTime`) | `oplog::Clock` freeze | `Clock::now` is monotonic and "Two processes never compare it"; wall time is a different thing (ADR 0002 says the same). |
| S3 retry backoff and call limits | `storage-s3` (tokio, own runtime) | none | The only tokio code; not in the daemon tree (`scripts/storage-s3/check-daemon.sh`). |
| Enforcement of "no new real sleep" | CI script (`scripts/`) | `safety.yml` clippy (release gate only) | CI Linux job has no clippy step; precedent is `scripts/storage-inventory.sh --gate`. |

## Standard Stack

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `storage_engine::Clock` (in-repo trait) | n/a | The one injected clock of the daemon | Already public, already set by `AppBuilder::clock` (`app.rs:198`) |
| `std::sync::{Mutex, Condvar}` | std | `ManualClock` internals and `StopSignal` | The daemon uses std/parking_lot locks; no new crate |
| `chunk_store::sync` (in-repo lock shim over `parking_lot`, loom-switchable) | n/a | Condvar waits in the pool, flusher and filesystem | Existing rank checker and loom switch must stay (`sync.rs:19-21` says loom wraps the same types) |
| `tokio` | 1.54.1 in `Cargo.lock` [VERIFIED: Cargo.lock at origin/develop] | `pause()` / `advance()` in `storage-s3` tests only | Already a dependency of `storage-s3`; needs the extra `test-util` feature in `[dev-dependencies]` only |
| `loom` | 0.7.3 in `Cargo.lock` [VERIFIED: Cargo.lock at origin/develop] | Existing lock models | `Condvar::wait_for` under loom never times out (`chunk-store/src/sync.rs:149-153`) |

### Supporting
| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `scripts/storage-inventory.sh` pattern (bash, awk, grep) | n/a | Model for a `scripts/time-inventory.sh --gate` with `--self-test` | The per-PR gate for "no new real sleep or `Instant::now`" |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Short real-time slices for virtual condvar waits (recommended) | Listener callbacks that the clock calls on each advance | Listeners are exact but each site needs a subscription and a lock-then-notify callback (lost-wakeup and lock-rank risk, more code at ~10 sites). Slices are a 2-line change per site and cannot lose a wake. |
| `ManualClock` public in `storage_engine` | Keep only `conformance::VirtualClock` | `VirtualClock::sleep` advances time by itself (log_home.rs:175-190) and `slicefs/tests/clock_contract.rs` encodes that; it cannot wake a sleeper on advance. Keep it for the single-thread tests that use it (12+ files); do not extend it. |
| Plain `tokio::time::pause()` in `storage-s3` tests | An injectable backoff `Sleeper` in `S3Config` | See Section 3: pause only drives tokio timers, and the backoff is a `std::thread::sleep` |
| `clippy::disallowed_methods` for the gate | A grep script gate | The CI Linux job has no clippy step; `safety.yml` runs clippy only on tags, manual dispatch, release calls and a nightly cron (`safety.yml:22-28`) |

**Installation:** No new crate. One feature of an existing crate: `tokio = { version = "1", features = ["test-util"] }` under `[dev-dependencies]` of `storage-s3` (and `macros`/`rt` if `#[tokio::test]` is used).

**Version verification:** `tokio` 1.54.1 and `loom` 0.7.3 are the locked versions (`git show origin/develop:Cargo.lock`). `docs.rs` shows tokio 1.54.1 as current for `time::pause` [CITED: docs.rs/tokio/latest/tokio/time/fn.pause.html].

## Package Legitimacy Audit

No new external package is added by this phase. The only dependency change is the `test-util` feature on `tokio`, a crate already locked at 1.54.1 and already a normal dependency of `storage-s3`. `gsd-tools package-legitimacy check` was not run: there is no package to check.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| tokio (feature `test-util` only) | crates.io | existing | existing | github.com/tokio-rs/tokio | n/a, not new | Approved (feature of a locked crate) |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
 test thread                                  daemon threads (all std threads, no tokio)
 -----------                                  ---------------------------------------
 App::builder(cfg)                            RenewThread / renew_views_loop (lease.rs:250,274)
   .clock(Arc<ManualClock>) ---> Store.clock  CollectorThread (collector.rs:151)
   .tuning(short)                (opener.rs:59) Follower (follow.rs:353)
        |                                     commit timer (commit_timer.rs:136)
        v                                     FUSE-T watcher (fuset_watch.rs:79)
 mount::start(&app, ...)                      ctl server (ctl.rs:262)     <-- all wait in StopSignal::wait(d)
        |                                              |
        |  clock handle goes to:                       v
        |   - StopSignal::new(clock)          StopSignal::wait(d):
        |   - SliceFsFilesystem (request,       deadline = clock.now() + d
        |     pool, flusher, throttle)          loop { stopped? -> true
        v                                              left = deadline - clock.now(); left == 0 -> false
 clock.advance(d)  ------------------------->          cv.wait_for(guard, clock.slice(left)) }
   ManualClock { now, sleepers }                clock.slice(left): SystemClock -> left (one real wait)
   moves now; wakes sleep() callers;                              ManualClock -> short real tick (re-check)
   enforces a real-time watchdog
        |
        v
 test waits for an EVENT (line in sink, state change), never for a fixed real time
```

### Recommended Project Structure
```
crates/storage-engine/src/
├── store.rs            # Clock trait gains slice() and real(); SystemClock updated
├── manual_clock.rs     # NEW: pub ManualClock (std only, no feature gate)
└── conformance/        # VirtualClock stays; sim.rs Host keeps its own Clock impl
crates/slicefs/src/
├── stop.rs             # StopSignal::with_clock(Arc<dyn Clock>) (new() keeps SystemClock)
├── request.rs          # RequestScope holds the clock; now()/pause() read it
└── (pool.rs, filesystem.rs, flusher.rs, handlers.rs, retry.rs after PR #411)
scripts/
└── time-inventory.sh   # NEW: --gate and --self-test, allow-list with a reason per hit
```

### Pattern 1: `Clock` wait slice (condvar waits)
**What:** A timed condvar wait on a virtual clock cannot use a real timeout equal to the virtual time left. The caller asks the clock how long to block in real time: `SystemClock` answers `left` (so a production wait is the same single timed wait as today); a manual clock answers a short fixed real tick (suggest 5 ms), and the caller re-reads `clock.now()` after each tick. No wake can be lost, because the caller always re-checks the condition and the clock.
**When to use:** every `Condvar::wait_timeout` / `wait_for` site: `stop.rs:59`, `filesystem.rs:711` (via `SyncWait::wait_timeout`, `chunk-store/src/sync.rs:722-733`), `filesystem.rs:2233`, `flusher.rs:102`, `pool.rs:434,475`, `writer.rs:975`.
**Example (proposed signature; design, not existing code):**
```rust
// storage-engine/src/store.rs
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
    /// Real time that a thread may block while it waits `left` of this clock's time.
    /// `SystemClock`: `left`. A manual clock: a short tick, so the caller looks again.
    fn slice(&self, left: Duration) -> Duration { left.min(Duration::from_millis(5)) }
}
// At a site:
let deadline = clock.now().saturating_add(d);
loop {
    if done(&state) { return true; }
    let left = deadline.saturating_sub(clock.now());
    if left.is_zero() { return false; }
    cv.wait_for(&mut guard, clock.slice(left));
}
```
Under `--cfg loom` `wait_for` never times out (`chunk-store/src/sync.rs:149-153`), so a model never sees the slice. Keep that: the new code must compile and behave the same under loom. [VERIFIED: crates/chunk-store/src/sync.rs:149-153, quoted: "loom 0.7.3 never times out: this is `wait`."]

### Pattern 2: `StopSignal` with a clock
**What:** `StopSignal::wait(d)` (`stop.rs:46-65`) is the one wait of the periodic threads. Give it an `Arc<dyn Clock>` and use Pattern 1. `StopSignal::new()` stays (SystemClock) so test helpers and loom code do not change; mount code uses `StopSignal::with_clock(app.clock())`. Eight production call sites: `collector.rs:149`, `ctl.rs:260`, `follow.rs:351`, `fuset_watch.rs:127` (test), `mount.rs:1085`, `mount.rs:1347`, `lease.rs:211`, `lease.rs:222`.
**Why first:** one change moves `renew_loop`, `renew_views_loop`, `collect_loop`, the follower, the commit timer and the FUSE-T watcher at once. These carry the lease, collector and follow tests of #390.

### Pattern 3: `ManualClock` contract
**What:** `advance(d)` moves `now`; `sleep(d)` blocks until `now >= start + d` (a real `Condvar` inside the clock, woken by `advance`); `slice()` returns a short tick. Plus `sleepers()` (count and nearest deadline) and `advance_to_next_deadline()`.
**Hard rules for the type (each is a pitfall below):**
1. A `sleep` that nobody advances must fail loudly after a real-time cap (suggest 60 s, a panic that names the sleeper), never hang. (Owner rule: every wait loop has a timeout.)
2. `advance` must not call into daemon code while holding the clock lock (clone what to wake, release, then notify).
3. `advance(d)` for a long `d` must step through each due deadline in order, not jump once: a renew thread with `every = 200 ms` must wake 15 times across an `advance(3 s)`, otherwise a lease looks idle and is taken over. Provide `run_for(total, step)` which advances in `step` increments and lets woken threads run (bounded real `yield`/tick between steps).
4. It must pass the shared `Clock` contract of `crates/slicefs/tests/clock_contract.rs` for the part that does not depend on who advances (monotonic `now`); the "sleep moves now by at least d" clause needs a driver thread for the manual clock (see Open Question 3).

### Pattern 4: One clock handle per mount for the request layer
**What:** `request.rs` says "Every read of the time for this deadline is in `now`. A virtual clock (Phase 45) changes that one place." (`request.rs:16-17`). `now()` returns `Instant` and the deadline is a thread-local `Cell<Option<Instant>>` (`request.rs:28`). Change the deadline to a clock-relative `Duration` and let `RequestScope::enter` also carry the `Arc<dyn Clock>` in the thread-local, so `now()` and `pause()` read the clock of the request, with no global. `pool::Watch`, `hold_shared_until(deadline: Option<Instant>)`, `filesystem.rs:699-721` (`wait_step`) and `handlers.rs:534,572` take the same `Duration` type. `retry.rs` (PR #411) has the same shape (`fn now() -> Instant` at `retry.rs:69`, `Option<Instant>` fields at 109-115) and joins it.
**Why the thread-local:** `SliceFsFilesystem` is built in many tests with no `App` (`common::new_fs_with`), so a constructor argument would touch dozens of tests; a default `SystemClock` plus `with_clock()` keeps them unchanged.

### Pattern 5: Test shape for the #390 table
**What:** Build the `App` with `common::builder(config).tuning(short()).clock(manual.clone())`; every store the test makes must come from that `App` (`slicefs_cli::open::collector_store(&app, ...)`), not from `chunk_store::engine::dir_store` (which uses `SystemClock`). Drive time with `manual.run_for(...)` and wait on events (a line in the `Lines` sink, a state read), with a bounded event wait that does not sleep for a fixed time. A test that spawns `CARGO_BIN_EXE_slicefs` or `kill -STOP` keeps real time and gets a comment that says why.

### Anti-Patterns to Avoid
- **A global/static clock:** `CLOCK_EPOCH` (`filesystem.rs:273`) is already one; do not add another. Carry the handle.
- **Auto-advancing a manual clock whenever no one sleeps:** the daemon has threads blocked on I/O the clock cannot see; an auto-advance fires `expire` while a writer is mid-renew. Only a test advances.
- **Cross-process pollers on a manual clock:** the `ctl` server loop polls a spool directory that a real `slicefs root ...` child writes (`ctl.rs:71`, `266`); on a manual clock a real client would wait forever. Keep it on real time when a test uses real clients (see Pitfall 5).
- **Changing a limit to make a timing test pass:** the owner's comment on #332 says "Do not raise the limit. Cure the cause".

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Stop flag + timed wait for a thread | A new per-thread `AtomicBool` + `sleep` loop | `StopSignal` with a clock | Under its lock a stop cannot be missed (`stop.rs:31-37`) |
| A virtual clock for multi-actor in-process crash runs | A second scheduler | `conformance/sim.rs` `Host` (Phase 46 decision) | `Host: Clock` is a cooperative seeded scheduler: "Time is a number: it goes up when somebody calls, and it jumps when all actors sleep" (`sim.rs:1-8`); it only works for actors that call the store or the clock, not for free daemon threads. `ManualClock` is the other tool (external driver). Do not merge them in this phase. |
| Async time for the daemon | `tokio` in `slicefs` | `Clock` | `check-daemon.sh` fails if `slicefs-cli` depends on tokio |
| Wall-clock freezing | A new freeze hook | `oplog::Clock::freeze_at` (`filesystem.rs:2344-2352`, `oplog.rs:58-75`) | Already freezes file times for replay |
| Quiescence detection by counting threads | A thread registry | Event waits in tests | The clock cannot see threads blocked on I/O or locks |

**Key insight:** most `thread::sleep` in the #390 table are not waits for time; they are polls for an event (`wait_until`, `wait_for`, child-ready loops). Replace those with a bounded event wait, and only the "fixed time must pass" ones need the manual clock.

## Runtime State Inventory

Not a rename/refactor/migration phase. Omitted. (The only stored-state change is the type of an in-memory deadline; nothing persists a time that this phase changes.)

## Common Pitfalls

### Pitfall 1: Test hangs because nobody advances the clock
**What goes wrong:** a daemon thread calls `clock.sleep` or `StopSignal::wait` on a `ManualClock`; the test body waits for an event that needs that thread; deadlock until CI times out (30 min job limit, `ci.yml:21`).
**Why:** a manual clock never moves by itself.
**How to avoid:** the `ManualClock` real-time watchdog (Pattern 3 rule 1); a per-test watchdog thread as in `stress_harness.rs:195-213` (`start_deadlock_watchdog`).
**Warning signs:** a test that "works with `--test-threads=1` only".

### Pitfall 2: Lease taken over because the renew thread did not run
**What goes wrong:** `advance(EXPIRE + x)` in one jump; the watcher in `Writer::open` (`writer.rs:1583,1640`, `store.clock.sleep(store.t.poll)`) sees an unchanged lease record for `expire` of virtual time and takes it, while the live mount's renew thread (`every = renew/2`, `Tuning::renew_every`, `store.rs:132-134`) never got a turn.
**How to avoid:** `run_for(total, step)` with `step <= renew_every`, and a bounded yield between steps (Pattern 3 rule 3). `VirtualClock::beside` solves this for single-thread tests with a hook (`log_home.rs:195`); the threaded equivalent is the stepped advance.
**Warning signs:** `lost lease` lines in a test that expects a live mount.

### Pitfall 3: Two clocks in one test
**What goes wrong:** a test helper builds a store without the `App` (`lease_tests.rs` `a_tag_mount_keeps_its_lease` uses `chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(&store)...)`; `follow_tests.rs` `collector_store` does the same). That store has `SystemClock`; the mount has the manual clock; lease expiry is judged on two different clocks.
**How to avoid:** build every store from the `App`; add a helper in `crates/slicefs-cli/tests/common/mod.rs` for the collector store.

### Pitfall 4: Loom models break
**What goes wrong:** `pool.rs`, `filesystem.rs` (`throttle_wait`, `flusher_loop`) and `request.rs` have loom models (`pool.rs:673`, `filesystem.rs:7849`, `request.rs:73-78`). They run only in `safety.yml` (tags, dispatch, release call, nightly), not on PRs. A change that does not compile under `--cfg loom` shows up late.
**How to avoid:** every plan that touches those files runs `scripts/safety/model.sh` by hand (command in Validation). Keep the loom branch of every new wait ("yield" or "wait forever", as `request::pause` does at `request.rs:71-79`). Convert the pure `Watch` helpers (`pool.rs:114-143`) to `Duration`; the models call them with explicit values.

### Pitfall 5: Real clients against a manual-clock ctl server
**What goes wrong:** `lease_tests` and `ctl_spool_tests` start `slicefs root ...` as real child processes against an in-process mount. If the mount's ctl thread waits on the manual clock, the child's request is not served.
**How to avoid:** the ctl server keeps real time (listed exception, "a real client process polls this spool") unless the test also pumps `advance`. `ctl::send` (`ctl.rs:646`) and the flock retries (`ctl.rs:211`, `header.rs:1041`) are cross-process waits: listed exceptions.

### Pitfall 6: `Instant` types leak through public signatures
**What goes wrong:** `hold_shared_until(gate, Option<Instant>)` (`filesystem.rs:2256`), `RequestScope::enter_until(Option<Instant>)` (`request.rs:113`), `pool::Watch::new(.., now: Instant)` (`pool.rs:119`) are `pub(crate)`/`pub` with `Instant`. Changing them to `Duration` touches the loom models and the unit tests that build instants (`request.rs:176`, `pool.rs:572-595`).
**How to avoid:** do that in one plan (45-04) that owns `request.rs`, `pool.rs` and `filesystem.rs`.

### Pitfall 7: tokio `pause()` with real sockets (storage-s3)
**What goes wrong:** with paused time the runtime auto-advances to the next timer "if time is paused and the runtime has no work to do" [CITED: docs.rs tokio `time::pause`]. The stub server in `storage-s3/tests/common/stub.rs` is a real TCP server on another thread; while the client waits for its reply the runtime can look idle, so the 5 s connect timeout and the 120 s operation timeout (`lib.rs:362-366`, `55`) could fire at once. The page does not describe how ordinary async I/O affects auto-advance; its only related advice is that a running blocking task (`spawn_blocking`) inhibits auto-advance [CITED: same page]. So the risk is `[ASSUMED]` until the plan 45-02 spike runs it.
**How to avoid:** the spike (below); prefer `advance()` driven by the test and `start_paused` only where no real I/O is pending.

### Pitfall 8: Wall-clock tests
**What goes wrong:** `coverage_boost_tests.rs:995,1016` sleep 2 ms "to ensure ctime changes". Times come from `SystemTime::now` (`filesystem.rs:2346-2351`), which `Clock` does not provide. A manual clock does not help.
**How to avoid:** use `oplog::Clock::freeze_at` or compare the ordering with an injected frozen time; or accept a listed exception. Do not add wall time to `Clock` in this phase (Open Question 2).

## Code Examples

### The clock contract today (verbatim, for the new method defaults)
```rust
// Source: crates/storage-engine/src/store.rs:20-43 (origin/develop@ade20ff1)
/// Time that only goes up. Two processes never compare it.
pub trait Clock: Send + Sync {
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
}

/// The clock of this process.
pub struct SystemClock(Instant);
impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}
```

### How `App` gives the clock (verbatim)
```rust
// Source: crates/slicefs/src/app.rs:197-201 and crates/slicefs/src/opener.rs:59
/// The clock of every store (default: `SystemClock`).
pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
    self.clock = Some(clock);
    self
}
// opener.rs:59
store.clock = self.clock();
```
Note: `App::clock()` is `pub(crate)` (`app.rs:98`); `mount::start` and the follower/collector code can reach it, an embedding program cannot. Adding a `pub fn clock(&self) -> Arc<dyn Clock>` is part of the "library API gap" the owner comment asks to close.

### `StopSignal::wait` today (what changes)
```rust
// Source: crates/slicefs/src/stop.rs:46-65
pub fn wait(&self, d: Duration) -> bool {
    let deadline = Instant::now().checked_add(d);
    let mut g = self.lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if self.is_stopped() { return true; }
        g = match deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline { return false; }
                self.wake.wait_timeout(g, deadline - now).unwrap_or_else(PoisonError::into_inner).0
            }
            None => self.wake.wait(g).unwrap_or_else(PoisonError::into_inner),
        };
    }
}
```

### A virtual-clock test that exists (for style)
`crates/storage-engine/tests/dead_leases.rs:75-77` builds `Arc<VirtualClock>` and sets `s.clock`; `crates/slicefs-cli/tests/gc_clock_tests.rs:68` passes `Arc::new(VirtualClock::default())` to an `App`. These are single-thread sleeps. The manual clock is for tests with running mount threads.

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Real sleeps in lease/collector/follow tests (3-3.5 s `EXPIRE` waits) | Stepped `ManualClock::run_for` plus event waits | this phase | Fast, load-independent tests |
| Three private time seams (`request::now`, `FlushCtl::now_ms` + `test_advance_clock`, `oplog::Clock`) | One `Clock` per mount; `oplog::Clock` stays for wall time | this phase | `test_advance_clock` (used in `flusher_tests.rs` and `filesystem.rs`) can go: it is the "private hook" the owner comment calls a library gap |

**Deprecated/outdated:** `docs/design/adr/0002-composition-root.md:245-255` says the `Clock` "does not control ... the real sleeps of `RenewThread`, the flusher and the commit timer" and "the `Instant::now()` that limits the progress lines". This phase makes that false; update the ADR (through `af:plain`).

## Section 1: Time reads and waits in `slicefs` and `storage-engine` `src`

Counts are for production code (before the first `#[cfg(test)]`/`#[cfg(all(test` module of each file). All at `origin/develop@ade20ff1`. "Decides" = changes behavior; "metric" = only measures for a log line or stat; "cross-process" = waits on another process or the OS; "wall" = real-world time.

### 1.1 Already on the `Clock` (no work)
- `crates/slicefs/src/collector.rs:90,112,115` (`run_rounds`: `store.clock.now()`, `store.clock.sleep(store.t.poll)`).
- `crates/storage-engine/src/collect.rs:229,392,771,792`; `writer.rs:1049,1583,1640`; `store.rs:247` (`self.clock.sleep(Duration::from_millis(20) * tried)`): all `store.clock.sleep`.

### 1.2 `storage-engine` (2 hard, 1 listed)
| Site | What | Class | Difficulty |
|------|------|-------|------------|
| `store.rs:27-43` `SystemClock` (`Instant`, `thread::sleep`) | the real clock | listed exception, by definition | n/a |
| `writer.rs:891-908` `waiting: Option<Instant>`, `since.elapsed()` | slot-wait limit `t.slot_wait` | decides | Easy: `store.clock.now()` |
| `writer.rs:975` `self.slot.wait_timeout(fl, d)` (std `Condvar`) | wait for an upload slot | decides | Medium: Pattern 1 with a std condvar |
| `build.rs:507-526` `keep_alive`: `stopped.recv_timeout(every)` on a scoped thread | renews a lease beside a restore | decides | Hard-ish: a channel timeout. Replace the channel by a `StopSignal`-like flag+condvar over the clock, or pass the `Clock`. It has no `Store`; it gets `every` and a `renew` closure. Signature change of a `pub fn`. |
| `conformance/model.rs` (`store.clock.sleep(...)` x7), `sim.rs:451` | test support | already clock | none |

### 1.3 `slicefs` periodic threads (one change: `StopSignal`)
All wait through `StopSignal::wait` (`stop.rs:46`): `lease.rs:252,276` (renew, view renew), `collector.rs` `collect_loop`, `follow.rs:354`, `commit_timer.rs:140`, `fuset_watch.rs:94,98`, `ctl.rs:266`. **Easy once `StopSignal` has a clock.** Creation sites: `collector.rs:149`, `ctl.rs:260`, `follow.rs:351`, `mount.rs:1085`, `mount.rs:1347`, `lease.rs:211,222`.

### 1.4 `slicefs` request and filesystem path
| Site | What | Class | Difficulty |
|------|------|-------|------------|
| `request.rs:32-34` `now()` (`Instant::now`), `28` thread-local `Cell<Option<Instant>>`, `71-79` `pause` (`thread::sleep`, loom: yield) | the request deadline and backoff | decides | Medium: Pattern 4 (Instant to Duration, carry the clock) |
| `handlers.rs:534,545,572,583` | busy-retry window `start.elapsed()`; `BUSY_PAUSE_MIN = 50 ms` (`handlers.rs:514`) | decides | Easy once `request::now()` is a clock read |
| `filesystem.rs:699-721` `wait_step`: `Instant::now`, `start.elapsed() >= STEP_WAIT_MAX`, `token.done.wait_timeout(slice)` | wait for a step in flight | decides | Hard: `SyncWait::wait_timeout` is in `chunk-store/src/sync.rs:722-733` (`std::time::Instant` + `Condvar::wait_for`); outside the two crates but used by this site; loom-switchable |
| `filesystem.rs:2206-2236` `throttle_wait`: `Instant::now`, `ctl.freed.wait_for(.., left.min(THROTTLE_SLICE))` | dirty-budget throttle | decides | Hard: loom model (`filesystem.rs:8012,8040`), `FlushCtl` has no clock |
| `filesystem.rs:2256-2290` `hold_shared_until(gate, Option<Instant>)`, `request::pause(pause)` at `2276` | bounded commit-gate read | decides | Medium |
| `filesystem.rs:273,995-998` `CLOCK_EPOCH`, `now_ms()` + `clock_offset_ms`; `1637` `test_advance_clock` | the flusher clock | decides | Medium: replace by `clock.now()`; delete the offset hook |
| `flusher.rs:102` `ctl.wake.wait_for(&mut f, pass)` | flusher pass interval | decides | Hard: loom model `flusher_loop` (`filesystem.rs:8035`); `FlushCtl` needs the clock |
| `pool.rs:114-143` `Watch`, `142` `Instant::now`, `415,466,572-595`, `434` `not_full.wait_timeout`, `475` `done.wait_timeout`, `556` `submitted.elapsed()` | no-progress watchdog and submit/drain waits | decides + metric (`556`) | Hard: loom model; `Pool::new` has no clock |
| `filesystem.rs:3013,3024,4173-4175,4245-4312`; `fuse_callbacks.rs:198-215`; `commit_timer.rs:105-125` | durations for log lines, stats (`CommitTimes`) | metric | Easy but pointless on a virtual clock; either read `clock.now()` or list as one exception group "metrics". Recommend: clock reads, so the gate has no exception group to maintain. |
| `lease.rs:68-72` `print_every` throttle of the wait line (`Instant`) | rate limit of a log line | metric | Easy |
| `stop.rs:47,55` | `StopSignal::wait` | decides | see 1.3 |

### 1.5 Cross-process or OS waits (recommended allow-list, each with a reason)
| Site | Reason |
|------|--------|
| `unmount.rs:51` (`sleep(1 s)` after killing mount holders), `289-295`, `305-313`, `327-340` (`wait_exit` polls for real daemon exit) | waits on real processes and the OS |
| `ctl.rs:207-211` (`take_lock`: `try_lock` retry, `LOCK_STEP = 10 ms`, `LOCK_RETRY = 250 ms`), `header.rs:1037-1041` (same pattern) | `flock` contention with another process |
| `ctl.rs:646` (`send`: `thread::sleep(POLL)` in the client) | the client polls files that another process writes |
| `ctl.rs` server loop `signal.wait(POLL)` (`ctl.rs:266`) | polls a spool that real client processes write: keep real unless a test pumps (Pitfall 5) |
| `SystemClock` itself (`store.rs:40-42`) | the real implementation |

### 1.6 Wall clock (not named by criterion 1; recommend a listed group)
`util.rs:8,14-15` (`epoch()` for log prefixes), `ctl.rs:602` and `roots.rs:213` (millisecond input to `RefId::new_v7`), `filesystem.rs:2321-2351` (`system_time_to_pair`, `now_pair`; `oplog::frozen_now()` first), `fuse_callbacks.rs:1078` (`TimeOrNow::Now`). 7 `SystemTime::now` in total. ADR 0002 already says wall time is outside `Clock` (`0002-composition-root.md:252-253`).

### 1.7 Tests inside `src` (`#[cfg(test)]` modules)
47 hits in `slicefs/src` (`commit_timer.rs` 8, `flusher.rs` 7, `filesystem.rs` 5, `fuse_callbacks.rs` 5, `ctl.rs` 4, `pool.rs` 4, `stop.rs` 3, `unmount.rs` 3, `mount.rs` 3, `fuset_watch.rs` 2, `request.rs` 1, `header.rs` 1, `lease.rs` 1) and 2 in `storage-engine/src`. Criterion 1 and #390 "done when" say "in `src`"; read literally, these count. Open Question 1 asks the owner. The ones named by Phase 44: `fuse_callbacks.rs:1266` `a_busy_flush_pauses_with_no_gate_held` (50 ms `BUSY_PAUSE_MIN` via `request::pause`), `fuse_callbacks.rs:1332` `done_rx.recv_timeout(Duration::from_millis(200))` in `a_release_after_a_passed_deadline_still_frees_its_handle` (the 200 ms wait that only keeps a gate held; replace by a barrier or event).

### 1.8 Crates outside VT-01 that `slicefs` waits in (open question 4)
`chunk-store/src/sync.rs:722-733` (`SyncWait::wait_timeout`, used by `wait_step`), `metadata/src/wal/mod.rs:246-248` and `wal/periodic.rs:53` (`recv_timeout(interval)` for the periodic WAL sync), `metadata/src/scrub_walk.rs:309-312` (renew every), `metadata/src/rehash/mod.rs:194-197`, `metadata/src/store.rs:428,1198,1278,1492` (wall and metric), `storage/src/journal.rs:130` (`thread::sleep(5 ms)`), `storage/src/mem_shared.rs:293-302` (`HOLD_MAX` test backend), `chunk-store/src/engine.rs:568`, `lock_stats.rs` and `sync.rs` (lock timing metrics, `Instant`), `storage-s3/src/lib.rs:222-223`, `shared.rs:241`. `chunk-store/src/sync.rs` must change anyway for `wait_step`. The rest are out of the two named crates: recommend listing them as follow-up, not gating them in Phase 45.

### 1.9 Easy versus hard, summary
- **Easy (route through an existing clock read):** `writer.rs:891-908`, `handlers.rs`, `lease.rs:68-72`, all metric `Instant` reads, `request.rs now()`.
- **Medium:** `StopSignal` (one type, 8 creation sites), `request.rs` and `hold_shared_until` (type change), flusher clock.
- **Hard:** timed condvars that sit under loom models (`pool.rs` 2 waits, `throttle_wait`, `flusher_loop`), `SyncWait::wait_timeout` (another crate), `keep_alive`'s `recv_timeout` (channel plus a scoped thread, a `pub fn` signature).

## Section 2: The `Clock` abstraction and what it lacks

**Trait:** `now(&self) -> Duration` and `sleep(&self, d: Duration)` (`store.rs:20-24`, quoted above). `SystemClock(Instant)` (`store.rs:27-43`).
**Implementations:**
- `SystemClock` (`store.rs:35`).
- `conformance::VirtualClock { now: Mutex<Duration>, hook: Mutex<Option<Hook>> }` (`conformance/log_home.rs:170-175`): `sleep` adds `d` to `now` and calls the optional hook. Doc: "A clock that only `sleep` moves, so no test waits." `VirtualClock::beside(live, f)` runs `f` while `live` runs after each sleep (`log_home.rs:195`). Used by `takeover.rs`, `dead_leases.rs`, `branch_log_faults.rs`, `library_commit.rs`, `gc_clock_tests.rs`, `names_tests.rs`, `clock_contract.rs`.
- `conformance::sim::Host` (`sim.rs:446-458`): `sleep` is `self.sim.pass(s, id, until)`, a cooperative seeded scheduler where "Time is a number: it goes up when somebody calls, and it jumps when all actors sleep" (`sim.rs:1-8`).
- A private `TestClock` in `storage-engine/tests/build.rs:18-39` (same style as `VirtualClock`).
**Injection:** `AppBuilder::clock` (`app.rs:197-201`), stored in `Inner.clock` (`app.rs:72`), default `SystemClock::default()` (`app.rs:255`), read by `App::clock()` (`pub(crate)`, `app.rs:98`), put into each store at `opener.rs:59` (`store.clock = self.clock();`). Nothing else in `slicefs` reads `App::clock()`. `StopSignal::new()` takes no argument (`stop.rs:20`). `Tuning` (times only) is separately injected (`store.t`, `opener.rs:60`): fields used here, verbatim from `store.rs:60-96`: `pub expire: Duration,` (lease dead after unchanged for this time), `pub renew: Duration,`, `pub poll: Duration,`, `pub slot_wait: Duration,`; `renew_every()` is `self.renew / 2` (`store.rs:132-134`).
**What it lacks for the sites in Section 1:**
1. **A timed wait on a condvar.** `Clock::sleep` only blocks a thread for the whole time. A wait that a stop, a kick or a completed step can end early needs "wait until notified or the clock reaches T". Missing: Pattern 1 (`slice`).
2. **A sleep that a test advance wakes.** `VirtualClock::sleep` moves time itself, which is the opposite of criterion 2; `clock_contract.rs:20-26` encodes "sleep moves `now` by at least `d`" for every clock. A `ManualClock` must keep `now()` monotonic and make `sleep` block until advanced. The contract test must be split into "all clocks" (monotonic `now`) and "self-driving clocks" (sleep advances).
3. **A way to know woken threads have run.** After `advance`, a test must know that the renew thread ran before the next advance (Pitfall 2). The clock can count threads that are inside `sleep`, but not threads that are blocked in I/O or a lock. Do not promise quiescence from the clock; give `run_for(total, step)` with a bounded yield between steps, and tell tests to wait on events.
4. **A public handle on `App`.** `App::clock()` is `pub(crate)`; an embedding program cannot read the clock it set, and cannot give it to its own threads. Make it `pub`.
5. **Other seams to fold in:** `FlushCtl::now_ms` with `clock_offset_ms` (`filesystem.rs:273,995-998,923-926`), `request::now` (`request.rs:32`), `retry::now` (`retry.rs:69`, PR #411), `oplog::Clock` (wall time only; keep).
6. **No wall time.** `Clock::now` has no epoch (doc: "Two processes never compare it"). File mtimes and ref ids use `SystemTime`. Out of scope (Open Question 2).

## Section 3: `storage-s3`

**Where the real waits are:** none in the tests. `grep` for `thread::sleep` in `crates/storage-s3/tests` finds nothing. The waits are in `src`: `lib.rs:222-224` `fn pause(tried: u32) { std::thread::sleep(WAIT * 4u32.pow(tried)); }` with `WAIT = 20 ms` (`lib.rs:58`), `TRIES = 4` (`lib.rs:57`), used by `again` (`lib.rs:228-238`) and `settle` (`lib.rs:241-290`); and `shared.rs:241` `std::thread::sleep(std::time::Duration::from_millis(20) * 4u32.pow(tried))`. The fault tests in `tests/stub.rs` (`a_busy_server_gets_more_tries_and_then_nothing_has_changed` at `stub.rs:336`, the `stub.fault("PUT ", ...)` tests) hit these paths and pay 20 + 80 + 320 ms per exhausted call. Not measured; per-call cost is computed from the constants. `tests/emulator.rs:128-135` (`#[ignore = "needs an S3 server"]`) uses `Instant::now() + 120 s` and `recv_timeout(s.t.renew)`; it needs a real server and stays real.
**Runtime:** `S3Store` owns a multi-thread runtime, built inside `connect` (`lib.rs:305-307`: `tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all()`), and every call is a sync `rt.block_on(...)` (e.g. `lib.rs:387,436,444`). The call limit is `tokio::time::timeout(CALL_LIMIT, read)` (`lib.rs:436`) plus SDK `connect_timeout(5 s)` and `operation_timeout(CALL_LIMIT)` (`lib.rs:362-366`). `tokio` features: `rt-multi-thread`, `net`, `time` only (`Cargo.toml:16`).
**Does `pause()` / `advance()` fit?** Not directly:
- `pause` "Panics if time is already frozen or if called from outside of a `current_thread` Tokio runtime" and is "Available on crate features `test-util` and `time` only" [CITED: docs.rs/tokio/latest/tokio/time/fn.pause.html]. The runtime here is multi-thread and `test-util` is not enabled.
- The backoff is `std::thread::sleep`, which tokio's paused clock cannot move.
- The tests call a sync API from plain `#[test]` functions (`stub.rs:47,63,...`), not from async code.
**How to make VT-02 true (prescriptive, spike first):**
1. Spike (first task of plan 45-02, time-boxed): add a test-only constructor path that builds the `S3Store` runtime as `current_thread` (e.g. a `#[cfg(test)]`-free `S3Config` field `runtime: Runtime::{MultiThread, CurrentThread}`, default multi-thread), enable `tokio/test-util` in `[dev-dependencies]`, and run one stub fault test with `tokio::time::pause()` called inside `rt.block_on`. Record whether (a) `pause()` works inside a `block_on` of an `S3Store`-owned runtime, (b) the stub's real TCP replies still arrive, (c) the 5 s and 120 s timeouts do not fire early. If (b) or (c) fails, fall back to option B.
2. Move the backoff to async: `tokio::time::sleep(WAIT * 4^tried).await` inside `rt.block_on` (so `again`/`settle`/`shared.rs:241` become async-aware helpers around the existing sync API). Then with `current_thread` + `pause()` the backoff costs no real time and `advance()` can drive "the body takes too long" tests (`lib.rs:431-437`).
3. Option B if the spike fails: an injectable sleeper in `S3Config` (`Arc<dyn Fn(Duration)>`, default `std::thread::sleep`), a no-op or recording sleeper in tests. This removes the real sleeps but does not use `pause()`; it would need the owner to accept a change of the VT-02 text.
4. Keep `storage-s3` out of the daemon tree: `scripts/storage-s3/check-daemon.sh` fails if `slicefs-cli` depends on `storage-s3|aws-|tokio|rustls|hyper|native-tls|openssl`. The optional tokio `Clock` adapter must live where it does not enter `slicefs-cli`'s default tree (a `storage-s3` module, or an off-by-default feature). The adapter's `sleep` blocks a non-tokio thread on a future that a tokio thread drives; whether `Handle::block_on` from another thread works on a paused `current_thread` runtime is `[ASSUMED]`: the plan must test it (the owner comment requires a test that "paused tokio time drives it").

## Section 4: The #390 table on `develop`

Issue body counts vs `develop` (`git grep` of `thread::sleep` in `crates/*/tests` at `ade20ff1`): every count matches, so none of the tests has been touched by Phases 43-44. Total `thread::sleep` in `crates/*/tests`: 78. Class: **V** = fixed-time wait, virtual clock fits; **E** = poll for an event, replace by an event wait (no fixed time); **P** = real process, signal or FUSE, keep real with a comment; **W** = wall-clock dependent.

| File (issue count) | On develop | Sleeps and class |
|---|---|---|
| `slicefs-cli/tests/stress_harness.rs` (10) | 10, unchanged | `:213` watchdog 1 s tick (P/E: watchdog thread, real by design); `:905`, `:1627`, `:1879`, `:1882`, `:1911`, `:1925`, `:1953`, `:1959`, `:2110` pacing in stress loops and `#[ignore]`d spikes (S5, S7): real-time load generators, **P** (list as exception). The default tests `short_one_file`, `short_many_files` run in process. Lowest value in the table; 1 hit at `:905` is in the non-ignored path (check in plan). |
| `slicefs-cli/tests/lease_tests.rs` (8) | 8, unchanged | `:149` (`wait_until` poll, E); `:180` (child poll, P); `:201` and `:224` `EXPIRE + 500 ms` "mount lives past expire" (V, 3.5 s each); `:288` `RENEW * 3` "the line did not repeat" (V); `:434` `:493` in `lease_child` and its parent (child is `current_exe`, P); `:700` `EXPIRE + 500 ms` in `a_stopped_writer_stays_busy` (`kill -STOP`, P, but the wait is a V). Mounts run in process via `mount::start` with an `App` of `renew 200 ms, poll 50 ms, expire 3 s` (`lease_tests.rs:30-60`). The three #332-named timing tests (`a_same_host_remount_after_a_kill_is_fast`, `a_remount_after_a_kill_needs_no_machine_id`, `gc_after_a_kill_keeps_what_only_the_write_log_names`) compare wall time to a limit; their fix belongs to Phase 46 (VT-06) but needs this phase's clock. |
| `slicefs-cli/tests/collector_tests.rs` (7) | 7, unchanged | `:72` (E); `:210` (pacing inside a 5 s loop, V); `:240` 1.5 s and `:247` 2.5 s "no collector runs" negative waits (V); `:269`, `:298`, `:325` 0.6-1.5 s "round has started / waits for grace" (V or E). All run in process with `short_app()`; `:243` and `:453,470` spawn the real `slicefs` for `root clone`/`gc` (P, but only to make data). |
| `slicefs-cli/tests/ctl_spool_tests.rs` (6) | 6, unchanged | `:119` child poll (P/E), `:178` flock poll (P/E), `:207` wait for a child's request file (P/E), `:248` 1 s "the planted request did not run" (V), `:301` poll (E), `:325` 300 ms "stop sets its signal before it joins" (E: wait for `stopper` state). Server loop is real time (Pitfall 5). Most of this file is real processes: expect to keep several as P. |
| `slicefs-cli/tests/lock_free_io.rs` (5) | 5, unchanged | `:264` 1 ms poll (E); `:435`, `:487`, `:578` a 2 ms sleep inside a rebase hook that makes steps slow (V: a hook that waits on the clock or a barrier); `:828` 20 ms poll (E); plus `:725` `recv_timeout(300 ms)` "B has not gone on yet" (not a `thread::sleep`, but a fixed real wait: V/E). Needs the in-fs clock (plan 45-04), not `StopSignal`. |
| `slicefs-cli/tests/follow_tests.rs` (5) | 5, unchanged | `:233` 25 ms `wait_for` poll (E); `:483` and `:544` `EXPIRE * 3` hold-renewal waits (V); `:593` `RENEW * 5` (V); `:624` 1.5 s (V). `collector_store` builds a store without the `App` (Pitfall 3). |
| "9 more files with 2 to 3 each" (names not in the issue) | 10 files with 2-3 | `slicefs-cli/tests/store_busy_tests.rs` (3: `:146`, `:163`, `:321`, pollers and a 2 ms disk-latency sleep, E/V; PR #411 adds `slow_disk` 2 ms sleeps, `44-04-SUMMARY.md:108`); `fuse_mount_tests.rs` (3, `:85` waits for system uptime, `:134`, `:170`, all P: real FUSE); `temp_branch_tests.rs` (2, `:509` `:541`, child process, P); `pool_tests.rs` (2, `:61` E, `:190` 50 ms before a drain, V/E); `gc_cli_tests.rs` (2, `:406` `:469`, child process, P); `coverage_boost_tests.rs` (2, `:995` `:1016`, 2 ms "ensure ctime changes", W); `storage-cli/tests/processes.rs` (3, real processes, P); `storage-engine/tests/seal.rs` (2: `:51` E poll, `:128` 300 ms V/E); `metadata/tests/branch_wal_tests.rs` (2: `:464` 300 ms, `:487` poll); `chunk-store/tests/front_parity.rs` (2, `:435` `:438` 250 ms "sync interval passes", V but in `chunk-store` with the WAL timer, out of VT-01 crates). |
| Not in the table but relevant | `storage-engine/tests/attacks.rs` (25), `review.rs` (12), `dead_leases.rs` (8), `tombstones.rs` (6): these are `clock.sleep(...)` on a `VirtualClock`, already virtual; they are not real sleeps (verified by the `thread::sleep` count above: 0 in these files). |

Phase 44 follow-ups on `develop`: `fuse_callbacks.rs:1266` (50 ms real pause) and `fuse_callbacks.rs:1332` (200 ms channel wait). On PR #411 (not merged): `store_busy_tests::slow_disk` 2 ms sleeps (`:152` on that branch) and `retry.rs` time reads (`:69-75,109-115,238,321,331,480`).

## Section 5: Risks

1. **Deadlock under a manual clock** (Pitfall 1). Mitigation: clock watchdog (real-time cap on any `sleep` that nobody advances), test watchdogs, event waits. A `ManualClock::sleep` must never hold the clock lock while it blocks on the condvar of another lock.
2. **Lost lease from a jumped clock** (Pitfall 2). Mitigation: `run_for` with `step <= renew_every`.
3. **Loom interplay** (Pitfall 4). `safety.yml` runs on tags, dispatch, release call and nightly (`safety.yml:22-28`), not on PRs, so a loom break is found late. Command that works by hand (from `44-04-SUMMARY.md`): `PATH=...:$PATH MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`; `MODEL_CRATES` default is `chunk-store slicefs` (`model.sh:12`), so a change to `chunk-store/src/sync.rs` needs both. Run it in every plan that touches `pool.rs`, `filesystem.rs`, `request.rs`, `flusher.rs` or `chunk-store/src/sync.rs`. The new wait must keep loom's "no time" behavior.
4. **Crash gate.** Plans that change lease, collector, shutdown or mount wiring (45-03, 45-04, parts of 45-05) trigger the owner rule: dispatch `crash.yml` (both, 50 rounds) on the branch and record run id and head SHA before merge.
5. **CI time.** Not measured here. Fixed waits that the manual clock removes are all in `slicefs-cli` and `storage-engine`: the lease-file waits alone add up to about 10 s from `EXPIRE + 500 ms` (3 sites) and the takeover waits of `Writer::open` (several `expire` = 3 s waits per test) [ASSUMED: the engine waits `expire` of virtual time only on a `VirtualClock`; on `SystemClock` each is a real 3 s]. Expected result is "minutes saved per full `slicefs-cli` run", not the 75-minute crash gate (#388 is Phase 46). Plan 45-05 must report before/after wall time of `cargo test -p slicefs-cli --test lease_tests --test collector_tests --test follow_tests` (measured, not estimated).
6. **Spurious expiry between clocks** (Pitfall 3): `build.rs:515` renews on a real `recv_timeout(every)` while expiry is judged on the `Clock`; a manual clock plus a real renewal timer gives either no renewal or too many. `keep_alive` must move to the clock (1.2). `metadata/src/scrub_walk.rs:309` has the same shape (`renewed: Instant`), out of the VT-01 crates: list in Open Question 4.
7. **A thread that sleeps on the manual clock at shutdown.** `Started::stop` joins the renew, collector and follower threads; each is in `StopSignal::wait`. A stop must wake them without an advance (it does: `stop()` notifies the condvar, `stop.rs:30-37`). The same must hold for any new clock wait.
8. **API change of `pub` items** (`keep_alive`, `App::clock`, `StopSignal`, `RequestScope`): an embedder may use them. No store-format effect (no format change; owner memory: no store backward compatibility needed, but API is a library surface, so list the changes in the plan summaries).
9. **Test-only hooks.** `FlushCtl::test_advance_clock` and `Pause` hooks stay until their tests move; the owner's rule "A test that needs a private hook to control time shows a gap" means these hooks are removed when the clock covers them, not kept.
10. **Docs.** ADR 0002 clock section and any `docs/` page that names the old limits must be rewritten through `af:plain`.

## Section 6: Suggested split (5 plans, 4 waves, each one PR into `develop`)

**Precondition (not a plan):** PR #411 (`feature/44-04-retry-park`) merges first, or plans rebase on it; it adds `retry.rs`, `MountedFs::with_park` and `slow_disk`.

| Plan | Wave | Title | Files (owner of) | Requirements |
|------|------|-------|------------------|--------------|
| 45-01 | 1 | Clock core: `slice`, public `ManualClock`, `StopSignal` with a clock, engine waits | `storage-engine/src/store.rs`, new `manual_clock.rs`, `lib.rs`, `writer.rs`, `build.rs`, `conformance/*` (contract), `slicefs/src/stop.rs`, `slicefs/src/app.rs` (`pub fn clock`), `slicefs/tests/clock_contract.rs`, ADR 0002 clock section | VT-01 |
| 45-02 | 1 | `storage-s3`: spike, `current_thread` + `test-util`, async backoff, tokio adapter test | `storage-s3/**` only | VT-02 |
| 45-03 | 2 | Periodic threads and mount wiring on the clock: lease renew, collector, follower, commit timer, FUSE-T watcher, ctl, `LeaseSetup` print throttle | `lease.rs`, `collector.rs`, `follow.rs`, `commit_timer.rs`, `fuset_watch.rs`, `ctl.rs`, `mount.rs` (StopSignal sites at `1085`, `1347`) | VT-01 |
| 45-04 | 2 | Request layer on the clock: `request.rs`, `pool.rs`, `filesystem.rs` (wait_step, throttle, gate, flusher clock), `flusher.rs`, `handlers.rs`, `fuse_callbacks.rs`, `retry.rs`, `chunk-store/src/sync.rs` (`SyncWait`) | the files named | VT-01 |
| 45-05 | 3 | Convert the #390 tests, in-`src` test waits, and add the gate script | `slicefs-cli/tests/*`, the in-`src` test modules, `scripts/time-inventory.sh`, `ci.yml` step, docs | VT-03 (+ gate of VT-01) |

**Wave rules.** Wave 1: 45-01 and 45-02 touch disjoint crates. Wave 2: 45-03 and 45-04 share only `mount.rs` (different hunks: 45-03 changes the two `StopSignal::new()` calls; 45-04 passes the clock to the filesystem constructor). If the planner wants no shared file, give both `mount.rs` edits to 45-03 and make 45-04 depend on it (wave 3). **No two plans in one wave edit `filesystem.rs`**: only 45-04 does. 45-05 is wave 3 and needs both (lease/collector/follow tests need 45-03; `lock_free_io`, `pool_tests`, `store_busy_tests`, the 50 ms/200 ms Phase 44 tests need 45-04). If 45-05 is too big, split it into two PRs by file group (A: lease, collector, follow, ctl_spool; B: the rest plus the gate script).

**First task of 45-01 (spike, red then green):** write the failing test first: a `ManualClock`-driven `StopSignal` loop that must tick 15 times across `run_for(3 s, 200 ms)` and a mount `a_live_mount_keeps_its_lease` variant that must not lose its lease across `run_for(EXPIRE + 500 ms)`; repeat it 200 times to find flakes before building on it.

**Which plans carry the crash gate:** 45-03 and 45-04 (lease, GC, shutdown, mount wiring). 45-05 changes tests only but converts lease/GC tests: run `crash.yml` anyway before the last merge.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | A short real "slice" re-check (about 5 ms) is accepted as meeting "a manual test clock wakes each sleeper when a test advances it" for condvar waits; `sleep()` callers are woken exactly | Pattern 1, 3 | If the owner wants exact wakes at every site, plans must use listener callbacks (more code, lost-wakeup care) |
| A2 | `tokio::time::pause()` auto-advance can fire real timeouts while a real-socket stub reply is pending | Pitfall 7, Section 3 | If wrong, plain `pause()` works with the stub and the spike is shorter; if right and unaddressed, S3 tests flake |
| A3 | `Handle::block_on` from a non-tokio thread on a paused `current_thread` runtime can drive a `Clock::sleep` adapter | Section 3 item 4 | The optional adapter may need another design (a dedicated driver thread) |
| A4 | Fixed waits in the #390 files (3-3.5 s `EXPIRE` sleeps, takeover waits) account for most of the test time | Risk 5 | Savings smaller than expected; measure before and after (plan 45-05) |
| A5 | The chunk-store `SyncWait::wait_timeout` change is needed for VT-01 because `wait_step` uses it | 1.4 | If the owner scopes VT-01 strictly to the two crates, `wait_step` keeps a real timeout and the 120 s step-wait tests stay real |
| A6 | `ManualClock` can ship ungated (std only) as `storage_engine::ManualClock`; `conformance` is a dev-feature (`storage-engine/Cargo.toml` `conformance = []`) used in dev-dependencies by `slicefs`, `metadata`, `slicefs-cli` | Standard Stack | If an embedder cannot enable `conformance`, an ungated type is needed; if the owner prefers the feature gate, move it |
| A7 | The 7 `thread::sleep` and 27 `Instant::now` counts are exact within a few lines: the script cuts at the first `#[cfg(test)]`/`#[cfg(all(test` module that follows an attribute; files with test items before the module, or `#[cfg(test)]` functions, are not cut separately | Section 1 | A few misclassified lines; the gate script (plan 45-05) computes the exact list with its own `--self-test` |

## Open Questions (RESOLVED)

1. **Does "in `src`" include `#[cfg(test)]` modules inside `src`?** What we know: criterion 1 and #390 say "in `slicefs` or `storage-engine` outside `SystemClock`"; 47 + 2 hits are in in-`src` unit tests. What's unclear: whether the gate covers them. Recommendation: the gate covers production code only (like `storage-inventory.sh`'s `prod` kind); in-`src` tests with real waits are converted in 45-05 where cheap (the 50 ms and 200 ms Phase 44 tests) and each remaining one gets a one-line reason. Ask the owner to confirm.
   RESOLVED: CONTEXT "[Scope of \"in src\"]": in-`src` `#[cfg(test)]` modules count as tests and move to the virtual clock in the last conversion wave (plan 45-08); the test rule of the gate covers them (plan 45-10).
2. **Add wall time to `Clock`?** What we know: 7 `SystemTime::now` sites; `coverage_boost_tests` sleep 2 ms for ctime ordering; `Clock::now` says processes never compare it. Recommendation: no, list wall time as one exception group "wall clock for file times and ref ids" (criterion 1 names only `thread::sleep` and `Instant::now`) and use `oplog::Clock::freeze_at` in tests.
   RESOLVED: CONTEXT "[Wall time]": `Clock` gets no wall-clock read; wall-clock reads are one listed exception group of the time inventory (plan 45-10); the ctime tests use `oplog::Clock::freeze_at` (plan 45-07).
3. **Contract of `ManualClock::sleep` versus `clock_contract.rs`.** The shared test requires `sleep(d)` to move `now` by at least `d` when called alone; a blocking manual clock fails that from one thread. Recommendation: split the contract (monotonic `now` for all; "sleep advances" for self-driving clocks) and add a manual-clock contract with a driver thread.
   RESOLVED: CONTEXT "Claude's Discretion" (the exact `Clock` API additions): plan 45-01 splits the contract into `contract_all` and `contract_self_driving` and adds the manual-clock tests with a driver thread.
4. **Scope of VT-01 for waits outside the two crates** (`metadata` WAL timer `periodic.rs:53`, `scrub_walk.rs:309`, `rehash/mod.rs:194`, `storage/journal.rs:130`, chunk-store lock timing). Recommendation: out of Phase 45; list them in the gate allow-list with the reason "outside VT-01 crates" and open one issue. `chunk-store/src/sync.rs` `SyncWait` is in because `wait_step` needs it.
   RESOLVED: CONTEXT "[Crate scope]": waits in `metadata` and `storage` (and the `chunk-store` lock timing) stay, as listed exceptions of the inventory (plan 45-10); `chunk-store` `SyncWait::wait_timeout` is in scope (plan 45-05).
5. **Tokio adapter and the VT-02 wording.** The roadmap does not name the adapter; the #390 comment does. Recommendation: include it as the last task of 45-02, with its own test; if the spike fails, ask the owner to accept Option B for the backoff.
   RESOLVED: CONTEXT "[Tokio adapter]" (the adapter is in scope, the last task of 45-02) and "[storage-s3 spike]" (if the spike fails, stop and report; no Option B and no change of the VT-02 wording without the owner).
6. **Where does `ManualClock` live and what is its public path?** Recommendation: `storage_engine::ManualClock`, re-exported from `slicefs` so an embedder needs one dependency; confirm with the owner.
   RESOLVED: CONTEXT "[ManualClock home]": `storage_engine::ManualClock`, re-exported from `slicefs`; `App::clock()` becomes public (plan 45-01).
7. **PR #411 timing.** If #411 is not merged when 45-04 starts, 45-04 must include `retry.rs`; otherwise a later rebase adds a second `now()` seam.
   RESOLVED: CONTEXT phase boundary ("Precondition: PR #411 (44-04, `retry.rs`) is merged before any 45 PR merges"): plan 45-04 starts after #411 merges and converts `retry.rs` itself.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust stable + pinned toolchains | build and tests | assumed, as in Phase 44 | not probed (read-only research) | none |
| `scripts/safety/model.sh` (loom, stable toolchain) | plans 45-01, 45-03, 45-04 | present at `scripts/safety/model.sh` | uses `loom` 0.7.3 | none; run by hand (not on PR CI) |
| `gh` CLI | crash gate dispatch, PR checks | used in this research | not probed | none |
| Docker (OrbStack) for Linux FUSE tests | `ci.yml` Linux job via `scripts/docker-linux-test/run.sh` | not probed | n/a | Linux CI job |
| `tokio` with `test-util` | plan 45-02 | feature of a locked crate | 1.54.1 | Option B (injectable sleeper) |

**Missing dependencies with no fallback:** none found.
**Missing dependencies with fallback:** none. Nothing was built or run in this research (read-only).

## Validation Architecture

`workflow.nyquist_validation` is `true` in `.planning/config.json`.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | `cargo test` (std harness), loom models under `--cfg loom`; `clock_contract.rs` as the shared `Clock` contract |
| Config file | none; `.cargo/config.toml` sets `rustc`/`PKG_CONFIG_PATH` only |
| Quick run command | `cargo test -p storage-engine --lib && cargo test -p slicefs --lib stop::` (45-01); `cargo test -p slicefs-cli --test lease_tests` (45-03/45-05) |
| Full suite command | `cargo test --workspace` (macOS CI job) and `scripts/docker-linux-test/run.sh all` (Linux CI job) |

### Phase Requirements to Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| VT-01 | `StopSignal::wait` ends at the clock deadline when the test advances, at a stop when stopped | unit | `cargo test -p slicefs --lib stop::` | exists, add cases (Wave 0) |
| VT-01 | `ManualClock`: `sleep` blocks until advanced; `advance` wakes each due sleeper in order; watchdog panics on an unadvanced sleep | unit | `cargo test -p storage-engine --test manual_clock` | no, Wave 0 |
| VT-01 | clock contract holds for every `Clock` | integration | `cargo test -p slicefs --test clock_contract` | exists; split (Wave 0) |
| VT-01 | no `thread::sleep` / `Instant::now` in prod code of the two crates outside the allow-list | script | `bash scripts/time-inventory.sh --self-test && bash scripts/time-inventory.sh --gate` | no, Wave 0 (plan 45-05) |
| VT-01 | pool, request, throttle and flusher models still pass | loom | `PATH=... MODEL_CRATES="chunk-store slicefs" RUST_STABLE=stable scripts/safety/model.sh` | exists |
| VT-02 | `storage-s3` fault tests pass with no real backoff | integration | `cargo test -p storage-s3 --test stub` | exists; rewrite |
| VT-02 | tokio adapter: paused tokio time drives `Clock::sleep` from a non-worker thread | integration | `cargo test -p storage-s3 --test clock_adapter` | no, Wave 0 (45-02) |
| VT-03 | `a_live_mount_keeps_its_lease`, `a_tag_mount_keeps_its_lease`, `a_lost_lease_makes_writes_eio_and_keeps_reads` on the manual clock | integration | `cargo test -p slicefs-cli --test lease_tests` | exists; convert |
| VT-03 | `collector_tests`, `follow_tests` negative-wait and renewal tests on the manual clock | integration | `cargo test -p slicefs-cli --test collector_tests --test follow_tests` | exists; convert |
| VT-03 | `lock_free_io`, `pool_tests`, `store_busy_tests` and the two Phase 44 unit tests with no fixed real wait | integration | `cargo test -p slicefs-cli --test lock_free_io --test pool_tests --test store_busy_tests` and `cargo test -p slicefs --lib fuse_callbacks::` | exists; convert |

### Sampling Rate
- **Per task commit:** the quick command of the plan.
- **Per wave merge:** `cargo test -p slicefs -p storage-engine -p slicefs-cli` and the loom model run when `pool.rs`, `filesystem.rs`, `request.rs`, `flusher.rs` or `chunk-store/src/sync.rs` changed.
- **Phase gate:** full suite green, `scripts/time-inventory.sh --gate` exit 0, 200 repeated runs of the converted lease tests with no failure (the stress check for flakes), `crash.yml` (both, 50 rounds) on the head of each plan that changes lease/GC/mount code, before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `crates/storage-engine/tests/manual_clock.rs` covers VT-01 (`ManualClock`)
- [ ] split `crates/slicefs/tests/clock_contract.rs` into all-clock and self-driving parts
- [ ] `crates/storage-s3/tests/clock_adapter.rs` covers the optional adapter (VT-02)
- [ ] `scripts/time-inventory.sh` with `--self-test` and `--gate` (VT-01 gate)
- [ ] `crates/slicefs-cli/tests/common/mod.rs`: helper that builds a collector/reader store from the `App` (Pitfall 3)

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json` (absent: enabled). This phase changes how code reads time and waits; it adds no input, no network surface and no crypto.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | n/a |
| V3 Session Management | no | n/a |
| V4 Access Control | no | n/a |
| V5 Input Validation | no (no new external input) | n/a |
| V6 Cryptography | no | n/a (`RefId::new_v7` keeps wall time and `random_bytes`) |
| V11 Business Logic / V12 Resource limits (availability) | yes | The request deadline, the pool no-progress watchdog and the lease `expire` are liveness controls: a clock swap must keep them. In production the clock is `SystemClock`, so behavior is unchanged; tests must prove the limits still fire on the manual clock. |

### Known Threat Patterns for this change

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| An embedder injects a clock that never advances: all waits hang, the pool watchdog never aborts | Denial of service (by the embedder, not remote) | Document that a custom clock must advance; `ManualClock` has a real-time cap; production default stays `SystemClock` |
| A clock that moves backwards makes a lease look unchanged or a deadline unreachable | Tampering/DoS (in-process) | The `Clock` contract (monotonic `now`) is tested for every clock; `saturating_*` arithmetic at each site (the existing sites use it) |
| A gate that only greps misses an aliased call (`use std::thread::sleep as nap`) | Repudiation (silent drift) | `--self-test` fixtures include aliases and `use` forms; review rule in the plan |

## Project Constraints (from CLAUDE.md)

There is no `CLAUDE.md` in the repo (`git show origin/develop:CLAUDE.md` fails). Directives that come from the owner's standing project rules (memory, applied as locked decisions):
- Tests use an injected `Clock` or paused tokio time, not real sleeps; new code that waits or reads time goes through `Clock` (rule "Virtual time in tests", #390).
- Docs written or rewritten go through the `af:plain` skill (STE).
- Every background `until`/`sleep` loop needs a timeout (this applies to test helpers and to `ManualClock`).
- A once-seen flake gets a fix the same day; a rerun that passes is not closure.
- Lease, hold, GC, shutdown and store-wiring PRs: dispatch `crash.yml` (both, 50 rounds) on the branch before merging; record the run id and head SHA.
- Merge only when `gh pr checks N` exits 0.
- Parallel or background agents use their own git worktree (`workflow.use_worktrees` is `false` in config, but the owner rule applies to background agents).
- Never name work-side projects in SliceFS text; say "a program that embeds SliceFS".
- Every commit ends with the trailer the owner rule requires.

## Sources

### Primary (HIGH confidence, read in this session at `origin/develop@ade20ff1`)
- `crates/storage-engine/src/store.rs:20-43,60-96,132-134,185-250` (Clock, SystemClock, Tuning, Store)
- `crates/storage-engine/src/conformance/log_home.rs:160-201` (VirtualClock), `sim.rs:1-8,300-320,446-458` (Host)
- `crates/storage-engine/src/writer.rs:880-985,1040-1052`, `build.rs:495-530`
- `crates/slicefs/src/{app.rs,opener.rs,stop.rs,lease.rs,collector.rs,follow.rs,commit_timer.rs,ctl.rs,request.rs,pool.rs,handlers.rs,flusher.rs,filesystem.rs,unmount.rs,header.rs}` at the lines quoted
- `crates/chunk-store/src/sync.rs:140-160,660-733` (condvar wrapper, loom path, `SyncWait`)
- `crates/storage-s3/src/{lib.rs,shared.rs}`, `Cargo.toml`, `tests/stub.rs`, `tests/emulator.rs`
- `crates/slicefs-cli/tests/{lease_tests,collector_tests,ctl_spool_tests,follow_tests,lock_free_io,stress_harness,store_busy_tests,...}.rs`
- `.planning/ROADMAP.md` (Phase 45), `.planning/REQUIREMENTS.md` (VT-01..VT-03), `.planning/PROJECT.md`, `.planning/config.json`, `.planning/phases/44-engine-correctness/44-0{3,4}-SUMMARY.md`
- GitHub issues #390 (body and the owner comment) and #332 (body and 6 comments)
- `docs/design/adr/0002-composition-root.md:245-255`, `scripts/storage-s3/check-daemon.sh`, `scripts/safety/model.sh`, `.github/workflows/{ci,safety}.yml`, `scripts/storage-inventory.sh`, `Cargo.lock`
- `feature/44-04-retry-park:crates/slicefs/src/retry.rs` (time reads only; branch is open PR #411)

### Secondary (MEDIUM confidence)
- docs.rs tokio `time::pause` page [CITED: https://docs.rs/tokio/latest/tokio/time/fn.pause.html]: `current_thread` requirement, `test-util` feature, panic conditions, auto-advance rule, `spawn_blocking` advice, std `Instant` unaffected.

### Tertiary (LOW confidence)
- Behavior of paused tokio time with real sockets and of a blocking adapter: reasoned, not run (A2, A3).

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new crate; versions read from `Cargo.lock`.
- Architecture (inventory, clock seams, #390 table): HIGH for what exists; MEDIUM for the recommended wait primitive (slice) until the 45-01 spike runs.
- `storage-s3` / tokio: MEDIUM for the facts (docs cited), LOW for the interaction with the real-socket stub.
- Pitfalls: MEDIUM, derived from the code and the #332 comments; not reproduced.

**Research date:** 2026-12-09
**Valid until:** 2026-12-23 (fast-moving: Phase 44 PR #411 and #409-style merges change `filesystem.rs`, `handlers.rs` and `mount.rs`; re-run the inventory greps in each plan's first task)
