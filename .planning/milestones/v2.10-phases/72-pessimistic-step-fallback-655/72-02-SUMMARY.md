---
phase: 72-pessimistic-step-fallback-655
plan: 02
subsystem: composition-root
tags: [step-fallback, config, app, di, mount, recovery, spike, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "StepPolicy (Off, After), set_step_policy, counters, Tries, AlwaysLocked fake (Plan 72-01)"
provides:
  - "write.step_fallback key: Config::write (WriteConfig, StepFallback::Off | After(u32)), default After(3), After(0) refused by key name"
  - "policy_of(StepFallback) in step_policy"
  - "HostPlaces::step_policy, AppBuilder::step_policy (an injected policy wins over the key); one policy object built once per App"
  - "the mount (start_in) and recovery_fs give their file system the policy of the App (RecoverOpts::step_policy)"
  - "the D-02 part (a) verdict: a locked step with no store progress ends at the stall limit; option A stands"
affects: [72-03, 72-04, 72-05, 72-06, 72-07, 72-08]

actuals:
  tokens: 8500    # chars/4 over the diff of the plan (33939 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 2
  commits: 2
plan_head_before: 2f087f7f1126cca534935f9868000d0ce86bca77
plan_head_after: eaa4d374ce599229e3fe88bda0625f9564eb4369

tech-stack:
  added: []
  patterns:
    - "the policy is chosen once in the composition root (Config -> App) and injected; an injected object wins over the key, like AppBuilder::collector"
    - "one check for a key (check_step_fallback) for flag, variable, file and builder; build() names the key"
    - "a test thread that must not race the manual clock is tracked (clock.track), so a clock step returns only after the thread has sent its result"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-02-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-02-mutations.log
  modified:
    - crates/slicefs/src/config.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/step_policy.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/mount_target.rs
    - crates/slicefs/src/patient_wait_tests.rs

key-decisions:
  - "StepFallback keeps the plan data form: Off | After(u32), no upper bound; After(0) is the one refused value (text names off and 1 or more)."
  - "HostPlaces::step_policy is a default method (the default policy) and App overrides it with the one Arc built in AppBuilder::build; RecoverOpts::of_app takes it from there, so no caller can forget it (same shape as stall_limit)."
  - "A follow view (follow.rs) is read-only and has no write path: it stays on the default policy, no edit."
  - "The spike test warms file A with one read before the store is held (see Deviations 1)."

patterns-established:
  - "Mutation harness as in 72-01 (script in the session scratchpad): tests staged, one break applied to a committed file, one test run with --exact, file restored with git checkout; RESULT line only when the build worked, one test ran, it panicked and the exit is not 0."

requirements-completed: []  # STEP-01 and STEP-03 are NOT complete: the CLI flag, env and file key (72-03), the other step kinds and sites (72-04, 72-05) follow.

duration: 43min
completed: 2026-12-29
status: complete
---

# Phase 72 Plan 02: The composition root of the step policy Summary

**`write.step_fallback` (`off` or a whole number, default 3, 0 refused) goes from `Config` through the `App` (or an injected policy) to the file system of every mount and every write-log recovery, and D-02 part (a) shows that a locked step with no store progress ends at the stall limit and gives the cell back.**

## Performance

- **Duration:** about 43 min (builds of the worktree included)
- **Completed:** 2026-12-29
- **Tasks:** 2 (1 tracer, 1 auto)
- **Files modified:** 7 under `crates/`, 2 logs

## Accomplishments

- `Config::write.step_fallback` exists with `check_step_fallback` (the one check), `STEP_FALLBACK_DEFAULT = After(3)`, `Display` (`off` or the number) and the setter `write_step_fallback`. `build()` refuses `After(0)` with key `write.step_fallback`; `After(u32::MAX)` builds.
- `policy_of`, `HostPlaces::step_policy` and `AppBuilder::step_policy`: the `App` builds one `Arc<dyn StepPolicy>` once. `mount::start_in` and `recovery_fs` call `set_step_policy` with it (`RecoverOpts::step_policy`, set by `of_app`).
- End to end on a mount (no FUSE, `ManualClock`), one in-order write with drops armed: `off` + 16 drops gives `Err(5)`, `steps_dropped` +16, `step_tries` +1; no key + 16 drops gives `Ok`, `steps_dropped` +3, `step_fallbacks` +1; no key + 1 drop gives no fallback; `After(1)` + 1 drop gives one fallback; an injected `After(1)` fake over the config `off` wins and is asked at least once.
- Recovery: `of_app(...).step_policy` is the policy of the app (`Arc::ptr_eq` for an injected one, `After(7)` decisions for the key); a `recovery_fs` with `Off` gives EIO at 16 drops, with `After(1)` a fallback at 1 drop.
- D-02 part (a) passed (see below).

D-02 part (a): PASSED. Mount with `mount.stall_limit` 7 s, `Tuning::pack_objects` 4, both upload slots held in the backend, the open pack full, policy `AlwaysLocked`. The writer of file A (holding the gate shared) took its locked step and waited for a slot on the clock with the cell lock held. Before the clock moved, the reader of file A was seen as a cell waiter (`test_cell_waiters() >= 1`) and a queued commit as a gate waiter (`test_gate_exclusive_waiters() == 1`), and none of the three had ended. Observed clock times after the start (`t0`), identical in 5 runs after the writer was tracked: the writer gave `Err(5)` at 7 s (the stall limit; bound `[7 s, 8 s]`), the reader of A ended with the first chunk at 7 s (bound 9 s) and `test_cell_waiters()` went back to 0, the commit got the gate at 7 s (bound 9 s). `slot_wait` +1, `step_fallbacks` +1. So the cell was released at the stall limit, with no retry. With part (b) of Plan 72-01, option A stands (the locked step under the cell lock; no PITFALLS P7 option needed). M25 (a retry of the busy put inside the locked step) makes the writer never end, and the test fails at the clock limit.

## Task Commits

1. **Task 1 (tracer): the key, the policy factory, the App and mount wiring, tests, mutation log** - `a0730656` (feat)
2. **Task 2: D-02 spike part (a) and M25** - `eaa4d374` (test)

**Plan metadata:** the commit of this SUMMARY and the state files (docs).

## Red evidence

| Item | Log | Result |
|------|-----|--------|
| `the_step_fallback_of_zero_is_refused_and_the_rest_is_kept`, `recovery_settings_take_the_step_policy_of_the_app`, `the_recovery_file_system_gets_the_step_policy_of_its_settings`, `the_step_fallback_of_the_config_reaches_the_file_system` | `72-02-tdd-red.log` | FAILED against the stub (the App ignores key and builder, `recovery_fs` does not set the policy, the check accepts 0); 4 of 6 failed, the other 2 are the next row |
| `policy_of_maps_the_data_of_the_key_to_the_policy`, `the_step_fallback_shows_as_off_or_the_number` | `72-02-tdd-red.log` | one-break FAILED runs (the stub did not touch `policy_of` and `Display`) |
| mutations | `72-02-mutations.log` | M13, M21, M22, M23, M24, M25 all `RESULT Mn: red`; extra M13b (the mount does not set the policy of the App) red; tree under `crates/` clean before and after each |
| D-02 part (a) test | `72-02-mutations.log` (M25) | a design check: no locked step on the base, so it has no base-red run; M25 is its red evidence |

## Files Created/Modified

- `crates/slicefs/src/config.rs` - `WriteConfig`, `StepFallback` (+ `Display`), `STEP_FALLBACK_DEFAULT`, `check_step_fallback`, setter line, check in `build()`, two unit tests.
- `crates/slicefs/src/lib.rs` - re-exports `StepFallback`, `WriteConfig`.
- `crates/slicefs/src/step_policy.rs` - `policy_of` and its unit test.
- `crates/slicefs/src/app.rs` - `HostPlaces::step_policy` (default), `AppBuilder::step_policy`, `Inner::step_policy` built once, `App` impl.
- `crates/slicefs/src/mount_target.rs` - `RecoverOpts::step_policy`, set in `of_app`.
- `crates/slicefs/src/mount.rs` - `set_step_policy` in `start_in` and `recovery_fs`; the four `RecoverOpts` literals of tests got the field; three new tests and a `CountingPolicy` fake and an `end_mount` test helper.
- `crates/slicefs/src/patient_wait_tests.rs` - `slow_mount_built` (policy injected through the `App` builder; `slow_mount_full` calls it with `None`), the spike test (part a).

## Decisions Made

See `key-decisions`. The key, its values (`off`, a whole number, default 3) and the public `AppBuilder::step_policy` / `HostPlaces::step_policy` are the planning-decision-4 names; they are owner questions below.

## Deviations from Plan

### Auto-fixed Issues

None needed (Rules 1-3 did not trigger).

### Differences from the plan text (no behavior risk)

1. **The control of the spike failed on the plan text, and the rig was fixed.** The plan says a read of A needs no upload slot. It does: a read of a streaming file finishes a clone of its writer and puts the tail chunk (`read_reply`, "Uncommitted content: finish a clone of the writer"). With both slots held and the open pack full, the control read waited at the slot stall (the failure text showed a clock wait until 8 s). The rig now reads A once while the store is still free, so the tail is stored and the later read finds it there (dedup) and needs no slot; the control then passes. This is a fact about reads of streams, not a D-02 failure. It also means that, without this warm read, a reader of a stream would add its own slot wait after the writer's.
2. **The counters baseline** of the spike is taken before the writer starts (the fallback is counted when the locked step starts, so a baseline after the writer waits already includes it).
3. **The writer thread of the spike is tracked on the clock** (`clock.track`). Untracked, the clock could step once more between the stall and the result being seen (reader at 7.9 s in one run, still inside the bound). Tracked, a clock step returns only after the writer has sent, and all 5 runs gave 7 s, 7 s, 7 s. No flake was seen; this removes the race.
4. **Extra mutation M13b** (the mount does not set the policy of the App): added because the plan's M13 breaks the App, not the mount line. It is red and does not match the plan's count pattern.
5. **tdd-red log form:** one run against a stub with several breaks at once (the plan says "run them against a stub"), plus one-break entries for the two tests that the stub did not break.
6. **`mount::` lib tests** take 94 s in total on this machine (113 tests); the new mount test starts five mounts and takes about 15 s of it in a debug build. No real sleep is used.

## Known Stubs

None. The interim `in_a_row >= STEP_TRIES` exit of Plan 72-01 stays for the step kinds with no locked twin (Plan 72-04 removes it).

## Threat Flags

None new. T-72-04 (`After(0)`) is mitigated by `check_step_fallback` and M23. T-72-05 (a locked step on a stalled store holds one cell) is bounded and shown by the spike, and M25 shows a retry would break it. T-72-06 (an injected policy) is accepted as planned. No package was added: `git diff 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is empty.

## Verification

- `-p slicefs --lib` 874 passed (867 before this plan plus 7 new); `config::` and `mount::` (113) pass; `patient_wait_tests` 53 passed; `step_fallback_spike_` 2 passed.
- `-p slicefs-cli --test step_fallback` 8 passed; `--test lock_free_io` 33 passed.
- `cargo check --workspace --all-targets` passes (the new `Config` field and `RecoverOpts` field break no other crate).
- Gates: `time-inventory.sh --gate`, `storage-inventory.sh --gate`, `fault-ledger.sh --strict` and the clippy gate (`RUST_STABLE=stable`) exit 0.

## Owner questions (one-way doors)

- New public Rust items: `slicefs::config::{WriteConfig, StepFallback, STEP_FALLBACK_DEFAULT, check_step_fallback}`, `Config::write`, `ConfigBuilder::write_step_fallback`, `slicefs::step_policy::policy_of`, `AppBuilder::step_policy`, `HostPlaces::step_policy`. A program that builds `Config { .. }` with every field named breaks at compile time (use `..Default::default()`); a program that implements `HostPlaces` itself gets the default method, so it does not break. The key name `write.step_fallback` and its values become a contract at release (the CLI form is in Plan 72-03).

## Issues

None opened. No flake was seen in this plan: the early red runs of the spike had rig causes (Deviations 1 and 2) and were fixed; the last 8 runs of the spike (5 after the track, 3 before it) all passed.

## Next Phase Readiness

Plan 72-03 can add the flag, the variable and the file key on `check_step_fallback` and `StepFallback::Display`, and put the value into `store_options`. Plan 72-04 adds the locked twins of the other step kinds and removes the interim exit; Plan 72-05 moves `drain_lined_up` and `setattr_size_open` onto `Tries`.

## Self-Check

PASSED: the two created logs exist, the two task commits (`a0730656`, `eaa4d374`) are ancestors of HEAD, and `grep -cE "^RESULT M(13|21|22|23|24): red"` on the mutation log gives 5 (M25 and M13b make 7 red lines in all).
