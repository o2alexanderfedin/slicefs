---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 01
subsystem: tests (slicefs-cli)
tags: [crash-suite, virtual-time, manual-clock, fault-injection, VT-04]
requires:
  - 45-05 (flusher, throttle and step waits on the clock of the file system; PR #453)
provides:
  - "test target crates/slicefs-cli/tests/crash_inproc/ (main, fault, hosts, ops, oracle)"
  - "FaultBackend / HostFault: a test-side Backend decorator with an after-op stop and a halt in clock sleeps"
  - "HostA (mount-lite), HostB (mount::start on a copied journal folder), teardown on helpers"
  - "exec_fs (Mkdir, Create, Write, Fsync) and oracle::check_tree (Mode::Crashed)"
affects: [46-14, 46-02, 46-03]
key-files:
  created:
    - crates/slicefs-cli/tests/crash_inproc/main.rs
    - crates/slicefs-cli/tests/crash_inproc/fault.rs
    - crates/slicefs-cli/tests/crash_inproc/hosts.rs
    - crates/slicefs-cli/tests/crash_inproc/ops.rs
    - crates/slicefs-cli/tests/crash_inproc/oracle.rs
  modified: []
requirements: [VT-04]
status: complete
pr: 461
branch: feature/46-01-crash-suite-tracer
commits: 17
plan_head_before: b70500fb5de32d42eed38492e5b2359134f96361
plan_head_after: d91eff0bc4ec2e744b5167205e9e0bf810c8c28d
actuals:
  tokens: 8160
  tasks: 2
  commits: 17
---

# Phase 46 Plan 01: In-process crash suite, the tracer round Summary

One in-process crash round passes end to end through public library parts only: host A (an `App` with a test-side `FaultBackend`) writes, fsyncs, halts in clock sleeps and keeps its lease; host B takes the branch after `expire` of virtual time, replays the write log of A from a copied journal folder, runs `gc_report`, and its tree passes the unchanged `crash_load` check in crashed mode. No product or example change.

PR **#461** into `develop`, head `d91eff0bc4ec2e744b5167205e9e0bf810c8c28d` (contains `origin/develop` 5ad483ca, which brings 47-01 / PR #454 and 47-02 / PR #457). No crash run (test files only; optional per owner rule, not needed per D-12).
`commits` = `git rev-list --count b70500fb..HEAD` = 17 (the two merges of develop bring the commits of 47-01 and 47-02); first-parent: 5 (3 task commits + 2 merges). `actuals.tokens` = chars/4 of `git diff b70500fb HEAD -- crates/slicefs-cli/tests/crash_inproc` (32639 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| 517f2ea4 | test(46-01): one in-process crash round, end to end |
| 3454dd3e | test(46-01): the tracer round ends with no thread left |
| 854be140 | Merge develop into feature/46-01-crash-suite-tracer |
| bfd41e8b | test(46-01): the failure line of a round is one line |
| d91eff0b | Merge develop into feature/46-01-crash-suite-tracer (47-02) |

## Evidence of the round (`--nocapture`, first run; the writer id is random and the disk-usage bytes differ by a few bytes between runs)

- Open of B: `B open after 60s of virtual time` (`EXPIRE` 60 s).
- Lease sink of B: 60 lines `branch crash is held by writer f7aff10e...; waiting up to 60 s for it to renew (waited 1 s) ... (waited 60 s); if that process is dead, use --force-takeover`.
- Replay on B: `Replayed 9 request(s) from the write log of the branch crash (0 skipped).`
- GC: `gc: freed 2 packs, 520391 bytes; copied 402183 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0` (then a second round `gc: freed 0 packs, ...`). The test asserts only the prefix `gc: freed ` (47-01 note: byte counts differ by 1-2 bytes between stores).
- Check: `check p0: pass k=6 lo=5 hi=6 ops=6`.
- Fault: `visits 2` (mutating store calls of A before the stop: the open only; the fsync goes to the write log, not to packs); `stop after-op:6`; halted calls `["lease-renew:values.get:Gc"]` (the renew thread of A halted on its first store call after the stop).
- After teardown: both stop helpers ended, `fault.parked() == 0`, `clock.sleepers() == 0`, `clock.next_deadline() == None`.

## RESEARCH assumptions

| # | Outcome | Shown by |
|---|---|---|
| A1 a copied journal folder replays | holds | "Replayed 9 request(s) ... (0 skipped)", no set-aside line; A made no commit (commit interval 1 day, visits 2), so the fsynced bytes on B (assert `synced == want`) come only from the replay; check `lo=5` |
| A2 the halt settles the clock | holds | the `lease-renew` thread of A halted (`halted` label) in `clock.sleep(POLL)` loops; B's `clock.drive(POLL, LIMIT, start)` moved the clock 60 s, `gc_report` ran in `drive`, no settle or sleep panic |
| A3 mount-lite works | holds | host A from `load_store_on` + `SliceFsFilesystem::new` + `start_flusher` + `spawn_commit_timer` + `RenewThread::start` ran the load; B's `mount::start` was not refused by ctl and had to wait the full expire (assert `open_used >= EXPIRE`, waiting lines > 0) |
| A7 an fsync makes the data durable in the write log | holds | the model journal has `F 5` (`lo=5`, assert `journal.lo > 0`); the bytes of the second write (inside the fsync) read back on B equal `content::fill(tag, 200000, ..)`. Limit: the check passed at `k=6 = hi`, so the write with no fsync was replayed too (per-op write log). The round shows that the log holds at least what `F` claims; it does not show that the fsync was necessary (`lo` does not discriminate in this round) |

## Mutation red (Task 2, not committed)

Mutation: host A does not fire the stop; its file system is dropped (teardown) right after the load, before B starts, so `ChunkStore::drop` closes the writer and frees the lease (as `common::crash`).

```
round: visits 4; stop none; halted []; B open after 0ns of virtual time
round: check Ok(["check p0: pass k=6 lo=5 hi=6 ops=6"])
thread 'a_halted_host_a_is_taken_over_by_host_b' panicked at crates/slicefs-cli/tests/crash_inproc/main.rs:164:5:
B took the branch after 0ns of virtual time (expire 60s)
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 39 filtered out; finished in 13.69s
```

The data check passed under the mutation (RESEARCH fact 3): only the virtual-time assert sees it. Reverted (file restored from a copy; `git diff` clean before the Task 2 commit).

## Design values (set once, before the first run; not changed)

- Lease: `RENEW` 10 s, `POLL` 1 s, `EXPIRE` 60 s; `COMMIT_INTERVAL` of A 24 h (no timed commit in a round); branch `crash` for the seed App, A and B.
- Clock caps: `ManualClock::with_caps(SLEEP_CAP 240 s, SETTLE_CAP 240 s)`.
- Watchdog: 300 s of real time per test (`watchdog(name, limit)` form of `lease_tests.rs`).
- Virtual `LIMIT` 600 s for the open of B, the GC and each teardown.
- Hidden real-time bound of a teardown: `LIMIT / POLL x TEARDOWN_PACE` = 600 x 20 ms, about 12 s, before `advance_until` panics (note for 46-14 under load).
- Teardown pace: `run_helper` = `advance_until(POLL, LIMIT, cond)` where `cond` is a 20 ms `recv_timeout` on the done channel of the helper (a bounded event wait; it paces the advances so a helper in real I/O is not out-run by free virtual steps).
- Host ids: A boot `[0xa1; 16]`, B boot `[0xb2; 16]`, seed App `[0x5e; 16]`, no machine id (liveness `Unknown`, full expire wait).
- Halt: loop of `clock.sleep(POLL)` until release; then `StoreError` `ErrorKind::Io` "host crashed" (no retry path). Reads also halt after the stop; every call fails at once after the release.

## Public signatures (for 46-14, 46-02, 46-03)

```rust
// fault.rs
pub struct HostFault { .. }
impl HostFault {
    pub fn new(clock: Arc<ManualClock>, poll: Duration) -> Arc<HostFault>;
    pub fn fire(&self, label: &str);            // after-op stop: each later call halts
    pub fn label(&self) -> Option<&str>;
    pub fn visits(&self) -> u64;                // mutating calls before the stop
    pub fn parked(&self) -> usize;
    pub fn halted(&self) -> Vec<String>;        // "<thread>:<call>:<Space|Pack>"
    pub fn release(&self);
    pub fn is_released(&self) -> bool;
}
pub struct FaultBackend; impl FaultBackend { pub fn new(fault: Arc<HostFault>) -> FaultBackend; } // impl Backend
// hosts.rs
pub const RENEW, POLL, EXPIRE, COMMIT_INTERVAL, LIMIT, TEARDOWN_PACE: Duration; pub const BRANCH: &str;
pub fn tuning() -> Tuning;
pub fn app(clock: &Arc<ManualClock>, boot: u8, fault: Option<&Arc<HostFault>>) -> App;
pub fn seeded(clock: &Arc<ManualClock>, dir: &Path) -> PathBuf;
pub struct Lines; impl Lines { pub fn setup(&self) -> LeaseSetup; pub fn all(&self) -> Vec<String>; pub fn with(&self, part: &str) -> usize; }
pub fn copy_dir(from: &Path, to: &Path);
pub fn copy_journal(app_a: &App, app_b: &App, store: &Path, a_local: &Path, b_local: &Path);
pub struct HostA { pub app: App, pub fs: Arc<SliceFsFilesystem>, pub fault: Arc<HostFault>, .. }
impl HostA { pub fn start(clock, store, a_local, fault) -> HostA; pub fn teardown(self, clock: &ManualClock) -> bool; }
pub struct HostB { pub app: App, pub started: Started }
impl HostB { pub fn start(clock, store, b_local, lines) -> (HostB, Duration /* virtual time of the open */); pub fn teardown(self, clock: &ManualClock) -> bool; }
// ops.rs
pub fn exec_fs(fs: &SliceFsFilesystem, op: &Op) -> Result<(), i32>; // Mkdir, Create, Write, Fsync; other ops panic
// oracle.rs
pub struct Stop<'a> { pub seed: u64, pub kind: &'a str, pub visit: u64, pub label: &'a str }
pub fn check_tree(fs: &SliceFsFilesystem, journal: &Journal, stop: &Stop<'_>) -> Result<check::Outcome, String>;
```

The failure line of `check_tree`: `crash round FAIL seed=<16 hex> stop=<kind> visit=<n> label=<label>: <why>; run it again: SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture`.

## Real time of a round (for 46-14 / 46-02 seed count)

Debug build, one uncommitted instrumented run (reverted): seeded 3.6 s, A started +1.0 s, load +1.5 s, journal copy +0.2 s, B open +5.3 s (60 `POLL` steps, about 90 ms per step), GC +6.9 s, oracle +0.2 s, B teardown +0.3 s, A teardown +0.1 s; total about 19-20 s (5 repeats: 17.3-20.1 s). RESEARCH A5 guessed 2-5 s. No real wait of the suite is the cause: the cost is the seed, the per-step settle of `ManualClock::advance` and the GC rounds. 46-14 should measure before 46-02 picks the seed count.

## Verification

- Task 1 verify: `cargo test -p slicefs-cli --test crash_inproc -- --exact a_halted_host_a_is_taken_over_by_host_b --nocapture`: `test result: ok. 1 passed` (first run, no change after).
- Guard grep (`thread::sleep|static|thread_local!|lazy_static!` over the 5 files): 0.
- Task 2 verify: `cargo test -p slicefs-cli --test crash_inproc`: `running 40 tests ... ok. 40 passed` (tracer + 39 included `crash_load` unit tests), also on bfd41e8b and on the final head d91eff0b (after the merge of 47-02: 40 passed).
- Repeats: tracer 5/5 passed.
- `git diff --quiet origin/develop -- 'crates/*/src' 'crates/slicefs-cli/examples'`: exit 0.
- `cargo clippy -p slicefs-cli --all-targets`: no warning in `crash_inproc` or `crash_load` files.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=34 tokens=135 result=ok` (head bfd41e8b; the later merge of 47-02 changes no file of this plan, and was not run again).
- `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh` is not on the branch (45-10 not merged).
- `gh pr list --head feature/46-01-crash-suite-tracer --base develop`: 1 (PR #461).

## Deviations from Plan

1. **[Design detail] Halt labels.** `HostFault` records each halted call as `<thread>:<call>:<Space>` (`Pack` for pack calls), the plan's label form; the after-op stop itself is labelled `after-op:<k>`. Used as A2 evidence.
2. **[Design detail] Teardown pacing.** `advance_until(POLL, LIMIT, ..)` as planned, with the condition a 20 ms `recv_timeout` on the helper's done channel, so free virtual steps cannot use up `LIMIT` while a helper does real I/O. The helper returns `false` on a panic; the asserts name the helper.
3. **[Design detail] Facts before asserts.** All facts (open time, lines, GC report, read-back, oracle) are collected, then both teardowns run, then the asserts, so a red assert never leaves host A's threads parked. The virtual-time assert is first, so the mutation fails on it.
4. **[Design detail] `clock.advance(Duration::ZERO)`** after the load thread ended and before the journal copy (settles A's loops, the clock does not move).
5. **[Rule 1] Failure line is one line** (commit bfd41e8b): `check_tree` joined the `Outcome` lines with a newline, so the replay command came after the details. Now joined with `"; "`. Seen once with an uncommitted mutation (tag of journal op 4 changed): `crash round FAIL seed=4601000000000001 stop=after-op visit=6 label=after-op:6: check p0: FAIL the tree equals no model k in [5, 6]; nearest k=5 differs at 1 paths, first d1/f2; ...; run it again: SLICEFS_CRASH_SEED=4601000000000001 cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture`. Reverted.
6. **mount-lite parity:** `fs.set_dirty_config(&DirtyConfig::default())` as `start` does with `StartArgs::default()`; no zstd call (default level).
7. **Process (exec rules over plan):** no STATE/ROADMAP/REQUIREMENTS edits; this SUMMARY is written in the main checkout and not committed; develop (with 47-01) merged into the branch before the push; no crash run.

## Issues

None filed. No flake seen (tracer 7/7 runs green: 2 verify runs, 5 repeats, plus the full-target runs).

## Known Stubs

Note for 46-14: `HostB::start` unwraps the open; a failed open of B panics before the teardown, and the halted renew thread of A then holds the unwind until `SLEEP_CAP` (240 s).

`exec_fs` panics for `Append`, `Truncate`, `Rename`, `Unlink`, `Rmdir`, `Fsyncdir`: intentional, plan 46-02 adds them with the seeded generator.

## Threat Flags

None. T-46-01 mitigated (virtual-time and waiting-line asserts; mutation red above). T-46-02 mitigated (halt in clock sleeps, teardown helpers, watchdog, no-thread-left asserts). T-46-03 mitigated (no `src` or example diff). T-46-SC: no new dependency.

## Self-Check: PASSED

The 5 files exist on `origin/feature/46-01-crash-suite-tracer`; commits 517f2ea4, 3454dd3e, 854be140, bfd41e8b are ancestors of the pushed head d91eff0b; PR #461 open.
