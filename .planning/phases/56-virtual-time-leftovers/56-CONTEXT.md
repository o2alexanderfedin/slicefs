# Phase 56: Virtual time leftovers - Context

**Gathered:** 2026-12-15
**Status:** Ready for planning

<domain>
## Phase Boundary

No test waits a fixed real time. Phase 56 closes VT-02 (#632) and VT-03 (#451, #466, the #390 table). The `storage-s3` tests run on paused tokio time. Each test of the #390 table runs on the manual clock in process through `App`. A test that must stay on real time (real processes, signals or a FUSE mount) waits for an event in a bounded loop. The CI gate `scripts/time-inventory.sh` stops allowing fixed waits. The deferred crates (`metadata`, `storage`, `chunk-store` except `SyncWait`, and the tests of `storage-cli`, `storage`, `metadata`, `chunk-store`) stay out of scope.

</domain>

<decisions>
## Implementation Decisions

### CI gate on fixed waits
- The gate removes the 'fixed wait' class entirely. `scripts/time-inventory.sh` no longer accepts `// real time: fixed wait (<tag>): ...` for any tag (`#N`, `other-process`, `real-latency`, `watchdog`). Self-test cases F2/F3 change to expect failure. A real-time test may only wait for an event inside a bounded loop (`// real time: event poll: ...`). `watchdog` stays only as the bound of an event poll. — **Reversibility:** costly — owner policy; later tests and reviews depend on the stricter gate, and the owner declined the `real-latency` exception in Phase 45.
- Stress and latency tests that are not `#[ignore]` (`stress_harness.rs` helpers used by `short_*` tests, `lock_wait_rows.rs:120`, `vmhwm_mib` sampling) move to the manual clock. `#[ignore]` by-hand spikes (the `s5_gate_fairness` area) are exempt by an explicit, documented rule in the gate, not by a fixed-wait tag.
- The 45 s container-age wait (`fuse_mount_tests.rs:86`) becomes a polled condition in a bounded loop (an event wait).
- `unmount.rs:655/658` (200 ms lock-release ordering) get an event, for example a signal that `wait_store_free` has started, in place of the fixed sleep.

### #451 test hook (control thread stop)
- No `test_*` method on `SliceFsFilesystem`. Owner direction: SOLID (single responsibility, interface segregation) and least possible surprise for embedders. The test observes either a real, documented status that an embedder can also use (for example `control_state()` that returns Running / Stopping / Stopped), or the stop signal injected through `App` (DI). The planner picks the smaller change that keeps SRP and ISP. The fixed 300 ms sleep at `ctl_spool_tests.rs:339-340` goes. — **Reversibility:** costly — a public accessor on a `pub` type is a published API; removing it later breaks embedders.

### Decided autonomously
- [storage-s3 #632] Q: "How do the TLS tests avoid the ~420 ms real retry back-off?" → Selected: "Use `S3Store::connect_with_timer(c, common::paused())` at `tests/tls.rs:83` and `:92`" — test-only change through a constructor that is already `pub`.
- [pool drain #466] Q: "How does the drain test stop sleeping a fixed 100 ms?" → Selected: "A `#[cfg(test)]` hook on `Pool`, or build the pool with `Pool::with_clock(n, manual)` and wait on `ManualClock::next_deadline()`; planner picks" — in-crate test code only, no public API.
- [gate tags] Q: "What happens to `other-process` tags on bounded poll-loop pauses?" → Selected: "Re-tag them as `event poll`" — comment-only change in tests.
- [scope] Q: "Do the deferred crates join this phase?" → Selected: "No; out of scope (requirement names storage-s3 and the #390 table only)" — scope can be widened by a later phase.

### Claude's Discretion
- The exact form of the #451 observation point (status enum vs injected stop signal), within the SRP/ISP and least-surprise rule above.
- The order of PR slices.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `storage_engine::Clock` trait (`crates/storage-engine/src/store.rs:46`), `SystemClock` (`store.rs:165`).
- `ManualClock` (`crates/storage-engine/src/manual_clock.rs:182`) with `advance`, `advance_until`, `drive`, `run_for`, `sleepers`, `next_deadline`, `with_caps`; re-exported at `crates/slicefs/src/lib.rs:104`.
- `AppBuilder::clock` (`crates/slicefs/src/app.rs:243`), `App::clock()` (`app.rs:123`), `SliceFsFilesystem::clock()` (`filesystem.rs:2311`); tests use `common::manual_app`.
- `S3Store::connect_with_timer` (`crates/storage-s3/src/lib.rs:310`, `pub`); `common::paused()` (`crates/storage-s3/tests/common/mod.rs:42-51`); tokio `test-util` dev-dependency already present (`crates/storage-s3/Cargo.toml:26`).
- `Pool::with_clock` (`crates/slicefs/src/pool.rs:381`); `StopSignal::is_stopped()` (`crates/slicefs/src/stop.rs:128`).

### Established Patterns
- Real-time reasons are comments read by `scripts/time-inventory.sh` (parser `:466-477`, class logic `:537-540`, exceptions `TEST_EXCEPTIONS` `:124-130`, `DEFERRED` `:111-121`, self-test F2/F3 `:310-331`). CI runs `--self-test` then `--gate` (`.github/workflows/ci.yml:73-79`).
- storage-s3 waits run on `timer.unwrap_or(rt)` (`lib.rs:104`, `:234`); retry back-off at `lib.rs:232-250`; `TokioClock` adapter at `crates/storage-s3/src/clock.rs:25`.
- Phase 45 history: `.planning/milestones/v2.6-phases/45-virtual-time-in-tests/45-VERIFICATION.md:118-150`, `:179`, `:284-308`.

### Integration Points
- #451: `crates/slicefs-cli/tests/ctl_spool_tests.rs:339-340`; `stop_ctl` at `crates/slicefs/src/filesystem.rs:3875-3890` (signal held privately in `ctl_thread`); the whole file runs on `SystemClock` via `common::app(None)`.
- #466: `crates/slicefs/src/fuse_callbacks.rs:1389-1390`; drain path `destroy` (`fuse_callbacks.rs:337`) → `Pool::drain_and_join` → `close_and_wait` (`pool.rs:497-515`).
- Fixed waits to remove: `lock_wait_rows.rs:120`; `stress_harness.rs:261, 957, 1710` (non-ignored paths) and `:1963, 1967, 1997, 2012, 2041, 2048` (`#[ignore]` spikes); `unmount.rs:655, 658`; `fuse_mount_tests.rs:86`.
- Re-tag as event polls: `temp_branch_tests.rs:543`, `fuse_mount_tests.rs:179`, `store_spec_tests.rs:43`, `root_commit_tests.rs:582`, `sigterm_mount_tests.rs:104`, `gc_cli_tests.rs:471` (all in `crates/slicefs-cli/tests`).

</code_context>

<specifics>
## Specific Ideas

Standing owner rules for every agent in this phase:
- No `cargo fmt`. No bare `git stash`. No `pkill -f`, `pgrep -f` or `killall`.
- Linux FUSE tests run only in Docker. FSKit/FUSE-T host tests use fresh mount names and short timeouts.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Coverage floor is 95.00. Store format 11 is frozen. Tests use virtual time.
- Docs go through af:plain (STE) and docs-check.
- Never name the first user of SliceFS or work-side projects ("a program that embeds SliceFS"). No license talk, home paths or e-mail addresses in public text.
- Foreground commands stay under 600 s; background waits are bounded.
- Cure causes; do not raise timeouts or add retries.
- Never name a branch `ci/...`. No tags and no releases.

</specifics>

<deferred>
## Deferred Ideas

- Fixed sleeps in deferred crates: `chunk-store/tests/front_parity.rs:435, 438`; `metadata/tests/branch_wal_tests.rs:464, 487`; `metadata/tests/names_tests.rs:395`; `storage/tests/mem_shared.rs:49`; `storage-cli/tests/processes.rs:70, 219, 244`. A later phase can extend the gate to these crates.

</deferred>
