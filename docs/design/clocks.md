# Clocks

The lease times, the waits of the collector and the time limits of a mount
read one clock: a value of the trait `Clock`. (A lease is the record that
tells the store that a writer or a reader is alive.) A program or a test can give
its own clock, so that one clock moves all these waits. This page tells what
the trait is, which clocks exist, and which waits read the clock.

## The trait

`Clock` is in `crates/storage-engine/src/store.rs`. The crate `slicefs`
exports it again.

| Method | What it does |
|---|---|
| `now()` | The time of the clock, as a `Duration` from the start of the clock. |
| `sleep(d)` | Stops the thread that calls it until the clock moves by `d`. |
| `slice(left)` | The real time that one condvar wait may block while `left` of the clock time is left. The default is `left` or 5 ms (`TICK`), whichever is less. A clock on real time returns `left`. |
| `wait_starts()`, `wait_ends()` | The thread that calls it starts or ends a condvar wait in slices (a wait on a condition variable, in short real-time parts). Code calls them through a `SliceScope`, not directly. The default does nothing. |
| `track(name)` | Starts to track the thread that calls it as a periodic loop (`LoopTrack`). The default tracks nothing. |

A condvar wait cannot wake when a test moves a clock. So a wait on a condvar
blocks for one slice, reads `now()` again, and waits again. A wait in slices
is inside a `SliceScope`: then a clock that a test moves knows when the wait
ends. A periodic loop tells its clock with its `LoopTrack` when it waits
and until when.

## The clocks

| Clock | Crate | Use |
|---|---|---|
| `SystemClock` | `storage-engine` | The default. It reads `Instant` and sleeps with `std::thread::sleep`. |
| `ManualClock` | `storage-engine` (`crates/storage-engine/src/manual_clock.rs`) | A clock that only a test moves. The crate `slicefs` exports it again. It uses std locks and needs no feature, so a program that embeds SliceFS can use it in its own tests. |
| `TokioClock` | `storage-s3` (`crates/storage-s3/src/clock.rs`) | A clock on a tokio runtime, for a program that has one. A test with paused tokio time moves it with `tokio::time::advance`. |

### ManualClock

- `now()` starts at zero and goes up only when a test calls `advance`.
  No call moves the clock by itself.
- `advance(d)` moves the clock in steps, one step to each deadline on its
  way. After each step it waits, in real time, until each thread that the
  step woke is in a wait again: a sleeper is out of `sleep`, a tracked
  loop waits again or runs its pass inside a clock wait, and a wait in
  slices read a time at or after its deadline or is out of its
  `SliceScope`. Thus a test that reads the result of a loop after `advance`
  needs no other wait.
- `run_for(total, step)` calls `advance(step)` until `total` passed.
- `drive(step, limit, f)` runs `f` on the thread that calls it while a pump thread
  advances the clock. It is for a test whose own thread blocks in a clock
  wait.
- `advance_until(step, limit, cond)` advances until `cond()` is true.
- Hang guard: a `sleep` that no test advances panics after 60 s of real time
  (`SLEEP_CAP`). An `advance` whose woken threads do not come back panics
  after 60 s of real time (`SETTLE_CAP`). Both messages name the thread.
  `ManualClock::with_caps` sets other caps.
- A wait in slices with no `SliceScope` counts only while its thread calls
  `slice` again within two ticks of real time. When the OS runs that thread
  late, `advance` can go past its deadline. So each wait in slices must be
  in a scope.

### TokioClock

- `now()` is the tokio time since `TokioClock::new`.
- `sleep` stops the thread that calls it until a tokio timer ends. Call it from a
  thread that is not a tokio worker: on a worker it panics, because it could
  stop the runtime.
- The runtime must run and must have its time driver. A `current_thread`
  runtime runs only inside `Runtime::block_on`.

## Where the clock comes from

- `AppBuilder::clock` sets the clock of an `App` (default `SystemClock`).
  `App::clock` gives it back. Each store that the `App` opens gets it as
  `Store::clock`, so all stores of one `App` share one clock. See
  [composition-root.md](composition-root.md).
- `ChunkStore::clock` gives the clock of the engine store of a front.
- `SliceFsFilesystem::clock` is the clock of a mount: the clock of its
  content store. The request deadline, the pool, the retry park, the commit
  timer and the unmount watcher of the mount get this clock.
- A `StopSignal` is the stop flag of a thread that waits between its
  passes. It waits on its clock, so a stop wakes the thread at once.
  `StopSignal::with_clock` gives it a clock; `StopSignal::new` gives it the
  system clock.

## What reads the clock

- The engine: the expiry of a lease; the wait of a takeover (`renew`,
  `poll`, `expire`); the steps 1, 2 and 7 of the collector, its grace and
  its tombstone grace; the holds that one collector process saw
  (`HoldWatch`); the wait for a free upload slot (`Tuning::slot_wait`); the
  retries of a call that changed nothing; the renewals of `keep_alive`.
- A mount: the deadline of a request, the retry park, the no-progress watch
  of the pool and of the drain, the commit timer, and the unmount watcher of
  FUSE-T. See [request-handling.md](request-handling.md).
- The threads of a mount: the period of the `lease-renew` threads, of the
  `collector` thread and of the `follow` thread. Each thread waits on a
  `StopSignal` of the clock of its store.
- The file system: the passes of the flusher, the throttle wait of a writer
  that is over the dirty budget, and the slices of the wait for a step of a
  file (`CellGuard::wait_step`).
- The S3 store waits between two tries of a call on a tokio timer, not on
  the `Clock`. `S3Store::connect_with_timer` gives the store a runtime of
  its own, for a test with paused tokio time.

## What does not read the clock

- The wall time: file times, the time in a commit object, the end time of a
  ref and of a temporary branch, the UUIDv7 IDs of refs and of `ctl/`
  requests.
- The timer of the `periodic` write log (5 s).
- The `ctl/` server, the polls of the `ctl/` spool (200 ms), and the short
  retry of a lock file (250 ms).
- The command `slicefs unmount`, which runs in its own process.

In CI, `scripts/time-inventory.sh` checks the waits and time reads of
`slicefs` and `storage-engine` against these lists.

The script also checks the real sleeps in tests. Some tests must stay on
real time, because they use real processes, signals or a FUSE mount. Such a
test must wait for an event, not for a fixed time.

In a test, the script reads only the real sleep calls: `thread::sleep`,
`time::sleep` and a bare `sleep` call. CI fails on such a sleep, with two
exceptions:

- An event poll. The comment above the sleep is
  `// real time: event poll: <what>`. The sleep is in a loop that has two
  parts:
  - An exit on the state that the test waits for. This is a part of the
    `while` condition that does not read the time, or a `break` or `return`
    of the loop under an `if` that does not read the time. A `break` of an
    inner loop, a `return` in a closure and a `?` do not count.
  - A time limit. This is a `for` loop, or `.elapsed()` or `Instant::now()`
    in the loop.

  A poll with no time limit passes only in a function that has a row in
  the `UNBOUNDED` table of the script.
- A sleep of a by-hand spike. A by-hand spike is a test with `#[ignore]`
  that only a person runs and that measures real time. The test must have a
  row in the `SPIKES` table of the script.

The script does not find other fixed waits in a test. Examples are
`recv_timeout`, `park_timeout`, a timed condvar wait, a loop that only
reads `Instant`, a sleep through a `Clock` value, and a fixed wait in a
production function that a test calls. The code review must find these.
The comment `// real time: watchdog: <reason>` marks the real-time limit of
an event wait. It is not a reason for a sleep.
