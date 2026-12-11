---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 04
subsystem: gc
tags: [collector, gc, mount, di, arch-01]
status: complete
requires: [47-01]
provides:
  - "slicefs gc and the mount collector thread run each round through the collector of App"
  - "MountServices includes CollectorService"
  - "CollectorThread::start_with"
affects: [47-06]
tech-stack:
  added: []
  patterns: ["GC policy injected at the composition root (App), reached only through collect_with"]
key-files:
  created:
    - crates/slicefs-cli/tests/collector_wiring_tests.rs
  modified:
    - crates/slicefs/src/collector.rs
    - crates/slicefs/src/gc.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
decisions:
  - "run_rounds/round take &dyn Collector first; start/start_beside keep signatures and give EngineCollector"
  - "Mount wiring test waits for the freed line of the round before unmount, so no round is in flight at stop"
metrics:
  duration: "24 min"
  completed: 2026-12-11
actuals:
  tokens: 5683
  tasks: 2
  commits: 4
plan_head_before: bfae43517deda18132ad2db303a9b69c9ec601b4
plan_head_after: e4ea35a1c0d7982bb32094b227b513f260a2cb88
---

# Phase 47 Plan 04: GC wiring Summary

`slicefs gc` (`run_rounds`) and the collector thread of a mount (`CollectorThread::start_with`) now run every round through `app.collector()` via `collect_with`; `MountServices` gained `CollectorService`; the D-09 grep is 0.

PR: #495 (feature/47-04-collector-wiring into develop), head e4ea35a1. Not merged.
Optional crash run (not awaited): https://github.com/o2alexanderfedin/slicefs/actions/runs/48821974331

## Phase 46 gate (D-01) record

Checked after `git fetch origin develop` at bfae4351:
- Suite PRs (VT-04, #388): #461 (tracer round), #474 (halts), #479 (seeded rounds), #485 (control round). CI job and gate rule (VT-05): #487.
- Suite file: `crates/slicefs-cli/tests/crash_inproc/` (main.rs, hosts.rs, ...); `git grep -c ManualClock` >= 1 in 4 files.
- Test target: `crash_inproc`.
- CI job step: "In-process crash suite (VT-04)" in `.github/workflows/ci.yml` (linux job via `scripts/docker-linux-test/run.sh crash-inproc`, macos job via `cargo test -p slicefs-cli --test crash_inproc -- --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop --nocapture`, `SLICEFS_CRASH_SEEDS=18`).
- Local run with the macos CI command: `test result: ok. 2 passed` (71 s). Whole target: `ok. 52 passed`.

## D-03

D-03: no call to move. The suite calls `gc_report(&b.app, ..)` with a plain `App` (main.rs:329); it never calls `run_rounds`, `round` or `run_collect`. No line of the suite changed.

## Red outputs

Task 1 (`gc_uses_the_collector_of_the_app`, on bfae4351 + test only):
```
thread 'gc_uses_the_collector_of_the_app' panicked at crates/slicefs-cli/tests/collector_wiring_tests.rs:147:5:
each round of gc goes through the collector of the App: 0 calls
expiry: no ended ref
gc: freed 2 packs, 4227292 bytes; copied 2103963 bytes; ...
gc: freed 0 packs, 0 bytes; ...
test result: FAILED. 0 passed; 1 failed
```

Task 2 (`the_mount_thread_uses_the_collector_of_the_app`, on the Task 1 code):
```
thread 'the_mount_thread_uses_the_collector_of_the_app' panicked at crates/storage-engine/src/manual_clock.rs:352:17:
ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)
test result: FAILED. 0 passed; 1 failed; 1 filtered out
```

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 red | 261931dd | test(47-04): slicefs gc uses the collector of App |
| 1 | 35967d24 | feat(47-04): slicefs gc runs the rounds of the collector of App |
| 2 red | 7761c7cf | test(47-04): the collector thread of a mount uses the collector of App |
| 2 | e4ea35a1 | feat(47-04): the collector thread of a mount uses the collector of App |

## D-09 grep

```
find crates/slicefs/src crates/slicefs-cli/src -name '*.rs' ! -path 'crates/slicefs/src/collector.rs' -exec awk ... | grep -cE 'run_collect\(|collector::round\(|storage_engine::collect(_until)?\(|collect_until\(|CollectorThread::start(_beside)?\('
0
```
(Baseline at bfae4351: 1 line, `mount.rs:1123` `CollectorThread::start_beside(..)`.)

## Helpers in collector_wiring_tests.rs (for plan 47-06)

Constants `RENEW`, `POLL`, `EXPIRE`, `STEP` (100 ms), `LIMIT` (60 s), `MIB`; `short()`, `manual_builder(&clock)`, `Counting { inner, calls }`, `counting_app(&clock) -> (App, Arc<AtomicUsize>)`, `Lines` (`setup()`, `all()`), `data`, `write_big`, `unlink`, `unmount`, `mounted_on`, `seeded_on`, `with_garbage_on`. Watchdog is `common::watchdog`.

## Tests run (all green)

- `collector_wiring_tests`: 2 passed.
- `gc_cli_tests` 9 (1 ignored, pre-existing), `gc_clock_tests` 1, `pin_expiry_tests` 14, `collector_service_tests` 3.
- `collector_tests` 11, `lease_tests` 17 (1 ignored, pre-existing).
- `cargo test -p slicefs`: lib 526 passed (includes `mount::tests::the_mount_runs_on_a_double_of_the_services`), all other targets and doctests ok.
- `crash_inproc`: CI command 2 passed; whole target 52 passed.
- Other `gc_report` callers: `store_header_tests` 22, `engine_layout_tests` 16, `mount_roots_tests` 11, `rehash_tests` 46.
- `mount_options_tests` 5, `follow_tests` 17, `ctl_spool_tests` 11 (other `MountServices` users and `--gc-interval` targets).
- `collector_wiring_tests` run 10 times in a bounded loop: 10/10 passed (5.2-5.4 s each).
- `slicefs-cli` was tested by target (the targets above), not as a whole crate; CI runs the rest.
- `cargo check --workspace --all-targets` ok; `scripts/safety/clippy.sh` ok (CLIPPY result=ok, UNSAFE result=ok); `storage-inventory.sh --self-test` and `--gate` exit 0; `time-inventory.sh --self-test` and `--gate` exit 0; `fault-ledger.sh --strict` ok (rows=22).

## Deviations from Plan

1. **[Rule 3 - Blocking] Recorder impl import.** `impl CollectorService for Recorder` needed `use crate::CollectorService;` in `mount::tests` (the module imported only via `super::*`, which does not include it). One import line added.
2. **Mount test strengthened.** After `calls >= 1` the test also waits (`advance_until`, same 10 s) for the non-zero `gc: freed` line before the unmount, so no round is in flight when the mount stops. No bound or timeout raised.
3. Process: STATE.md / ROADMAP.md / REQUIREMENTS.md not updated and this SUMMARY not committed, per the owner execution rules for this run.

## Known Stubs

None.

## Issues filed

None (no flake seen).

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/collector_wiring_tests.rs
- FOUND: 261931dd, 35967d24, 7761c7cf, e4ea35a1 (ancestors of the branch head)
- PR #495 open into develop; head contains current origin/develop.
