# Phase 46: In-process crash suite and stable timing tests - Research

**Researched:** 2026-12-10
**Domain:** Rust test infrastructure: a crash and takeover suite on `App` with a `ManualClock`, and wall-clock-sample tests made load-proof
**Confidence:** MEDIUM (the seam, the two-host topology and the halt are reasoned from read code; none of the three is built yet, so plan 1 is a tracer that proves them)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions
#### Fault hook and the stop of host A
- **D-01:** The fault hook comes into host A through the composition root: an injected service of `AppBuilder` (or an extension of the existing `Pause`/`PauseHook` seam of `SliceFsFilesystem` that the `App` gives), with a no-op default. No global, no static failpoint crate, no private test-only back door. Reason: owner DI rule (no globals; `App`/`AppBuilder` give the services) and the #390 owner comment ("a test that needs a private hook ... shows a gap in the library API"). The researcher picks between a new `AppBuilder` service and the extended `Pause` seam. — **Reversibility:** costly — the hook points sit in many call sites of the engine and the file system.
- **D-02:** The stop point is a seeded count of hook visits (stop at visit N, with N drawn from the round seed), not a timer. Reason: a timer is not replayable; a visit count is, if the load of host A is single-threaded and its order is fixed by the seed. If a part of host A is not deterministic (more than one thread), the plan must say which part and how the replay is still checked (for example: the same seed gives the same model and the same stop point label).
- **D-03:** "Stop" means: every thread of host A that reaches a hook point after the fault fires halts there (it parks and never returns to host A's work); no clean shutdown, no drop that gives back the lease. The lease renew thread of host A must stop renewing. The researcher checks how the halted threads end at the end of a test (they must not keep a lock that host B needs other than what a real crash would keep, and they must not leak without bound across many seeds). The existing `common::crash` (a drop that gives the lease back) is not a valid stop for this suite, because it frees the lease, which a real crash does not.
- **D-04:** Host B takes over by the lease rules only: the test advances the shared `ManualClock` past the lease expiry in steps (`run_for`), the way Phase 45 tests do, not by a forced takeover. Reason: the takeover after expiry is the path that `crash.yml` stop mode tests, and the point of the suite is to test it fast.

#### Model and oracle
- **D-05:** The suite reuses the `crash_load` model (ops, `Model`, content fill, the crashed-mode rules of `check`) as shared source. The CLI of `crash_load` and its output do not change (the real `crash.yml` and `scripts/docker-linux-test/crash.sh` use them). The check reads through the library (the file system API of host B), not through a FUSE mount. The researcher picks the sharing mechanism (a module that both the example and the test include, or a move into a test-support location), the smallest that keeps the example build unchanged. — **Reversibility:** reversible.
- **D-06:** After takeover, host B runs: open of the branch (recovery: write-log replay), GC through the same entry that the product uses (`gc_report` or the collector of `App`, as on `develop` at plan time; Phase 47 changes this later, so do not add a new GC entry), then the check. A check failure prints the seed, the stop visit and the hook point label, so that a failed round can be run again by one command.

#### Seeds, CI and time budget
- **D-07:** The suite runs in `ci.yml` on each PR, with no path filter, so that `gh pr checks` exit 0 includes it. The number of seeds is fixed in the workflow (an env value), and a single seed can be given by env to replay one round. Reason: the merge gate is `gh pr checks` exit 0 (owner rule); a path filter could let a PR merge without the suite. — **Reversibility:** reversible.
- **D-08:** "A round takes seconds" and "under 10 minutes" (#388) are not asserts in the test. They are checked by a job-level or step-level `timeout-minutes` and the real-time watchdog of Phase 45 (a test on a `ManualClock` fails, not hangs). The seed count is chosen from a measured round time on CI so that the step fits in 10 minutes with margin. Reason: a wall-clock assert would be a new #332 flake.
- **D-09:** No round waits on the real clock. If a real wait shows up (a round is slow, or the watchdog fires), the cure is to move that wait to the `Clock` (per #388 "What it finds"), or to stop and report if it is outside the Phase 45 crate scope. Never raise a bound or a timeout to make a round pass.

#### Evidence
- **D-10:** Mutation evidence is required (from #388 "Done when"): a known lease bug put back on purpose (for example: the takeover does not wait for expiry, or the renew is skipped) makes the suite fail. The plan records the mutation, the red output (seed and message), and that the mutation is reverted. Each converted VT-06 test also has a mutation-red check, as in Phase 45 plans.
- **D-11:** "10 CI runs in a row on `develop` show none of them red" (VT-06) is collected from the normal `ci.yml` runs on `develop` after the merges (`gh run list`), by the last plan of the phase. No one re-runs CI to make up the count. If one of the tests is red in that window, that is a flake: fix it the same day or open an issue (owner rule "flake seen once: fix now"); the count starts again.

#### Gate rule (VT-05) and the owner decision of 2026-12-10
- **D-12:** Owner decision, 2026-12-10: long tests such as `crash.yml` are OPTIONAL before a merge. The merge gate is `gh pr checks` exit 0, and the PR head must contain the current `develop`. The nightly `crash.yml` run on `develop` (already in `crash.yml`: a schedule at 02:17 UTC that checks out `develop`, both modes, 50 rounds) is the safety net. Once the in-process suite is in `ci.yml`, it is part of `gh pr checks`, so a lease, GC, journal, commit, shutdown, store-wiring or mount PR gets the suite on its head with no extra step.
- **D-13:** The ROADMAP "Gates" paragraph says otherwise (a `crash.yml` run on the PR head before merge until Phase 46). This planning PR updates that paragraph in `.planning/ROADMAP.md` to the D-12 rule. VT-05 in REQUIREMENTS.md and success criterion 3 of Phase 46 are left as written: they say that `crash.yml` "runs on `develop` after such merges and before each release", which the nightly run and the release step meet. The mismatch (VT-05 says "need the in-process suite"; under D-12 the suite is simply part of the PR checks) is an owner call, listed in the report, not changed here.
- **D-14:** "Before each release": Phase 46 does not touch `release.yml` (Phase 50 owns it; plan 50-06 is in flight). Phase 46 writes the rule down (the gate text in the docs and the header comment of `crash.yml`); the release check itself (a green `crash.yml` run on the release commit) is a step for the release phases (50/51). Reason: no overlapping file ownership with Phase 50.
- **D-15:** The written gate rule goes in: the ROADMAP Gates paragraph (this PR), the header comment of `.github/workflows/crash.yml` (its "When it runs" list), and the "Crash tests" section of `docs/design/write-log.md` (where the crash tests are described). Each docs page change goes through the `af:plain` skill (owner rule). No new docs page.

#### Stable timing tests (VT-06)
- **D-16:** Scope: the whole class, not only a count of 6. VT-06 starts with "No test checks one wall-clock sample against a tight limit", so the plan makes an inventory of wall-clock-sample asserts in the tests in scope (an `elapsed()` or `Instant` difference compared with a fixed limit). The named tests are the minimum:
  - #332 body: `commit_timer::tests::a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` is already fixed (commit 77038a32, now `a_timed_commit_writes_its_nodes_with_the_gate_released`, checked by pause hooks); `commit_timer::tests::timer_commits_changes_and_waits_for_the_gate` (still there); `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` and chunk-store `a_spilled_idx_is_the_same_as_one_from_ram` are gone (deleted with the old chunk store, commit 2dfc763d, plan 41-13); the "two `slicefs-cli` timing tests in PR #329" are not named anywhere (PR #329 changes no `slicefs-cli` test), so they are covered only by the inventory.
  - #332 comments, #410, #426: `lease_tests::a_same_host_remount_after_a_kill_is_fast`, `lease_tests::a_remount_after_a_kill_needs_no_machine_id`, `lease_tests::a_restart_with_a_configured_machine_id_is_taken_after_one_renew`, `lease_tests::gc_after_a_kill_keeps_what_only_the_write_log_names`, `flusher_tests::shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends`, `flusher_tests::all_writers_throttled_while_a_commit_waits_flusher_paused`, the two time-bound tests of `gc_cli_tests`, `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app`.
  The researcher checks each against `develop` after the Phase 45 plans that own the file, because Phase 45 may already have converted some.
- **D-17:** Allowed fixes, in this order: (1) the virtual clock (`ManualClock`, `SliceScope`/`InScope` since #444); (2) a check of a condition or a count, not of time (for example: the lease sink shows that the open did not wait for expiry; `expired 0`; the order of events by pause hooks, as in commit 77038a32); (3) a strict real-time form kept only as an `#[ignore]` test for a quiet host. The "margin that a loaded runner meets" option of VT-06 is NOT used, because it raises a bound, which the owner forbids ("Do not raise the limit. Cure the cause"). If a test fits none of (1) to (3), the executor stops and reports; it does not raise the limit.
- **D-18:** The lease kill tests use real child processes and `kill -9` (their point is a real process death), so they stay real-process tests (VT-03), but their pass condition changes from "start took less than 2 s / `EXPIRE`" to an event or a count (the lease lines show no wait for expiry, or the takeover reason). Their real-time waits keep a `// real time:` reason in the Phase 45 form.
- **D-19:** After the fixes, #332, #410 and #426 are closed with evidence (the PRs and the 10-run window of D-11), each with a plain comment. #388 is closed when the suite is in CI and the mutation evidence exists. #390 is not closed by Phase 46 (Phase 45 closes it).

#### Plan shape
- **D-20:** Plans are small: 2 to 3 tasks each, with file ownership that does not overlap inside a wave, so that plans run in parallel worktrees (owner rule). A shared file (for example `crates/slicefs-cli/tests/common/mod.rs` or `ci.yml`) has one owner per wave.
- **D-21:** Every commit message ends with the owner trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`. Merge rule: `gh pr checks <N>` exits 0 and the head contains the current `develop`. A `crash.yml` run on a PR head is optional (D-12); a plan may dispatch one and not wait.

### Claude's Discretion
- The exact API of the fault hook (D-01), the hook point list, the sharing mechanism of the model (D-05), the seed count (D-08), the test file names.
- The order of the VT-06 conversions and how they are split across plans, inside D-20.

### Deferred Ideas (OUT OF SCOPE)
- The "crash.yml before each release" check in `release.yml`: Phase 50/51 (D-14).
- A rewrite of VT-05 wording in REQUIREMENTS.md and of success criterion 3: owner call (D-13).
- Waits in the `metadata` and `storage` crates (WAL timer, `scrub_walk`, `journal.rs`) stay listed exceptions from Phase 45. If the suite finds one of them slows a round, it is reported, not converted in this phase.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| VT-04 | In-process crash suite: two `App` hosts on one store, shared virtual clock, fault hook stops host A at a seeded point, host B takes over, recovers, runs GC, data checked against the `crash_load` model; seeds; CI runs many seeds per PR | "Fault seam", "Two hosts", "Model reuse", "GC after takeover", "Determinism", "CI" sections below; all with symbols |
| VT-05 | Gate rule of #388 in force once VT-04 is in CI | "Gate text" section: the three places, the exact current text, the change |
| VT-06 | No test checks one wall-clock sample against a tight limit; the named tests are stable; 10 CI runs in a row on `develop` are green | "VT-06 inventory" section: every upper-bound wall assert found, its Phase 45 owner, and the fix in D-17 order |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

No `CLAUDE.md` and no `.claude/` folder exist in the worktree (checked). The directives that bind this phase come from the owner rules in the task brief, CONTEXT.md and the memory notes the orchestrator passed. The planner must verify each plan against them:

- DI composition root: services come from `App`/`AppBuilder`; no global, no static failpoint crate, no private back door (D-01; ADR `docs/design/adr/0002-composition-root.md`).
- Tests use virtual time (`ManualClock`, `SliceScope`/`InScope`); no real sleep where a clock can drive; never raise a bound or timeout to make a test pass (D-09, D-17).
- Merge gate: `gh pr checks <N>` exits 0 and the PR head contains the current `develop`. `crash.yml` is optional before merge (D-12).
- A flake seen once gets a fix PR or an issue the same day (D-11).
- Plans are small (2-3 tasks), file ownership does not overlap inside a wave, parallel plans run in their own git worktrees (D-20).
- Every commit ends with the owner trailer from D-21. Every docs page change goes through the `af:plain` skill (D-15).
- Public text (PR, docs, this file): repo-relative paths only, and never name a work-side project (the owner public-text rules).
- Global instruction: avoid work with little or no value. This research therefore proposes no new gate script beyond what a requirement needs (see "Open Questions" Q4).

## Summary

Everything the suite needs already exists as a public service or a public function; **no product code has to change for the first working version.** The seam is `AppBuilder::backend(Arc<dyn Backend>)`: a test `Backend` that wraps `DirBackend` and wraps the `SharedPacks` and `Values` it gives. It counts the mutating calls of one host, and at a seeded visit it halts that host. The default backend stays `DirBackend`, so the "no-op default" of D-01 is the existing default. Every persistent effect of a host on the shared store (pack upload, commit, lease renew, takeover, collector delete) is one of these calls, so a stop at visit N is exactly "the process died after N-1 store writes". The local write log is the only persistent state outside the backend; the suite handles it by copying host A's journal folder after the halt (the disk moves to host B), which is also how the lease test `a_copied_store_does_not_take_over_at_once` and `storage-engine/tests/takeover.rs::a_copied_journal_folder_waits_for_expire` model "another machine".

Three facts decide the design and are easy to get wrong:

1. **Halt must be inside a clock wait.** `ManualClock::advance` refuses to settle while a tracked loop (the `lease-renew` thread, the flusher, the commit timer) is "running" and not in a clock wait. A halted renew thread that is parked on a plain condvar makes the next `advance` panic after the settle cap. So the halted thread parks with `clock.sleep(<huge virtual span>)` on the shared `ManualClock`, and the clock gets a large `sleep_cap` (`ManualClock::with_caps`). Release at the end of the round = answer every call with an error and `advance` the huge span.
2. **Host A cannot be a `mount::start` mount on the same store directory.** For a directory store, `ctl::prepare` takes `<store>/ctl/mounted.lock` and `refuse_live_mount` refuses a second mount of the store on this machine, also in one process; a real crash drops that `flock`, an in-process halt does not. Host A is therefore a "mount-lite" fixture built from public parts (open the branch, `SliceFsFilesystem`, `RenewThread`, flusher, commit timer; no ctl). Host B is the real `mount::start` path: open with takeover wait, `recover_pending` replay, renew thread, then `gc_report`.
3. **The mutation of D-10 is invisible to a data check.** With A truly halted, "takeover without waiting for expiry" gives the same data. The red must come from a named assert on virtual time or from a control round with a live host A that must end `BranchBusy`.

**Primary recommendation:** build the suite as one test target `crates/slicefs-cli/tests/crash_inproc/` (a folder, so plans own separate files), with a `FaultBackend` decorator, a mount-lite host A, a real-`start` host B on a copied journal folder, the `crash_load` modules included by `#[path]`, a materialize-then-`check::check` oracle, and `SLICEFS_CRASH_SEEDS` / `SLICEFS_CRASH_SEED` env values. Gate it with dedicated steps on both legs of `ci.yml`. Convert the VT-06 tests after the Phase 45 plan that owns each file has merged; the kill tests become "virtual time did not move" tests.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Fault injection at the shared-store boundary | Test harness (a `Backend` decorator given to `AppBuilder::backend`) | `storage` traits `SharedPacks` and `Values` | The backend is the one place where every persistent write of a host passes; it is an existing public DI service |
| Halt of host A (no lease give-back) | Test harness + `ManualClock` (parks inside `Clock::sleep`) | `slicefs` threads (renew, flusher, timer) that stay unchanged | The halt must be seen by the clock as a settled wait |
| Lease expiry and takeover | Engine (`storage-engine` `Writer::open_branch_with`, `take_branch`, `dead`) driven by `ManualClock` | `slicefs` `open::open_branch`, `mount::start` | Product code under test; the test only advances the clock |
| Write-log recovery | `slicefs` `mount::start` (`recover_pending`) on a copy of A's journal folder | `storage-engine` `BranchLog::open_with` (`fits`, set-aside) | Same code path as a remount after a crash |
| Oracle | Test code (model, `check::check` from the `crash_load` example) | `slicefs` library API (`test_lookup`, `test_read`, `test_readdir`) to materialize the tree | The check stays byte-identical to the real crash test |
| Gate and seed count | CI (`ci.yml`, `scripts/docker-linux-test/run.sh`) | Docs (`crash.yml` header, `docs/design/write-log.md`) | Merge gate is `gh pr checks`; the nightly `crash.yml` stays the safety net |

## Standard Stack

### Core (all in the repo; no new package)

| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `slicefs` (`App`, `AppBuilder`, `Backend`, `DirBackend`, `mount::start`, `open::open_branch`, `gc::gc_report`) | workspace | The product under test | The suite must use the public library API (#390 owner comment) |
| `storage-engine` (`ManualClock`, `HostIds`, `Tuning`, `SliceScope`) | workspace | Virtual time, host ids, lease times | `ManualClock` is public and ships for embedders |
| `storage` (`SharedPacks`, `Values`, `Space`, `Parts`) | workspace | The traits that the decorator wraps | The backend gives exactly these |
| `crates/slicefs-cli/examples/crash_load/{model,content,journal,check,load}.rs` | in repo | Op model, content fill, journal rules, crashed-mode check, op generator | D-05: reuse as shared source |
| `tempfile`, `blake3`, `serde`, `serde_json`, `libc` | already dev-deps or deps of `slicefs-cli` | Temp dirs and what `model.rs`/`check.rs` use | Already in `crates/slicefs-cli/Cargo.toml`; no change needed |

### Alternatives Considered

| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| `Backend` decorator (recommended) | Extend `Pause`/`PauseHook` of `SliceFsFilesystem` | `Pause` has 4 in-memory race points (`SizeClaimed`, `FieldsStriped`, `CommitGateWait`, `CommitGateReleased`), is set after the mount with `test_set_pause_hook` (a `test_` back door), is per file system, and cannot reach the renew thread or the engine. Rejected |
| `Backend` decorator | A new `Store`-carried fault service (`AppBuilder::faults`, field next to `Store::clock`, set in `App::open_store`) | Gives journal hook points, but edits `crates/slicefs/src/app.rs`, `opener.rs`, `crates/storage-engine/src/{writer,branch_log}.rs`; plan 50-06 is changing `app.rs`/`mount.rs` now; loom and lock-rank checks apply. Keep as fallback only if the owner wants journal-append stop points |
| Disk-moved journal copy for host B | Fresh local folder for B | A fresh folder gives B only A's last commit (no replay), which makes the `lo` bound of `check` the last commit, and loses the write-log recovery path that crash tests exist for. Keep as a second flavor only |

**Installation:** none. **Version verification:** no external package is installed or recommended, so the registry checks do not apply.

## Package Legitimacy Audit

No external package is installed or recommended by this phase. The table is empty.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| none | - | - | - | - | - | - |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
seed s  ──► round plan (pure function of s): ops stream, stop visit N, stop kind, step script
                │
 test thread (single-threaded load, ManualClock shared by A, B)
                │  Op → handlers::handle_* on fs of host A      journal (model) S/D/F records
                ▼
   HOST A  (mount-lite: open_branch + SliceFsFilesystem + RenewThread + flusher + commit timer)
        │  every store call goes through  FaultBackend(A) ──count──► [visit N reached?]
        │                                     │ no: forward to DirBackend (shared real store dir)
        │                                     └ yes: HALT: park this and every later A thread in clock.sleep(HUGE)
        ▼
   shared store dir (packs + values) ◄─────────────────────────────┐
        │                                                           │
   after the halt (all A threads parked, A's clock loops settled):  │
   1. copy A's journal folder  ──► B's journal folder  (disk moved)  │
   2. B: appB (own HostIds, same ManualClock) mount::start(.. local_dir = B folder)
        │     open takes the branch only after `expire` of virtual time: clock.drive(POLL, LIMIT, || start(..))
        │     recover_pending replays A's log, commits
   3. B: clock.drive(.., || gc_report(&appB, &store, &GcOptions::default()))     (B live, its renew thread runs)
   4. materialize B's tree through the library into a temp folder
   5. check::check(tmp, journal(A load), model_in, Mode::Crashed)   ──► pass | FAIL(seed, N, label)
   6. teardown: stop B; release A (calls return Err, advance HUGE); stop A; join threads
        ▼
   asserts on virtual time: B's open used ≥ expire of virtual time; lease sink shows "waiting"
   control round: A alive and renewing ⇒ B's open ends BranchBusy
```

### Recommended Project Structure

```
crates/slicefs-cli/tests/crash_inproc/
├── main.rs        # test fns, seed loop, env values, replay line, watchdog; #[path] includes of crash_load modules
├── fault.rs       # FaultBackend, HostFault (counter, label, halt, release)
├── hosts.rs       # HostA (mount-lite), HostB (start), journal copy, teardown
├── ops.rs         # exec_fs: Op -> handlers calls on a SliceFsFilesystem
├── oracle.rs      # materialize tree through the library, run check::check, format the failure
└── control.rs     # live-A control round, mutation-evidence helpers
```

A folder test target (`tests/crash_inproc/main.rs`) is picked up by Cargo with no `[[test]]` entry, so `crates/slicefs-cli/Cargo.toml` (which plan 50-06 also edits) needs no change [VERIFIED: crates/slicefs-cli/Cargo.toml has `[[example]]` entries only, no `[[test]]`].

### Pattern 1: the fault seam is the `Backend`

**What:** `AppBuilder::backend` replaces the backend of the same scheme. `Backend::connect(at, home)` returns `Parts { packs, values, scratch }`. The decorator calls `DirBackend.connect(..)` and returns `Parts` whose `packs` and `values` are wrappers.
**Evidence:** `[VERIFIED: crates/slicefs/src/backend.rs:31-40]`:
```
pub trait Backend: Send + Sync {
    fn scheme(&self) -> &str;   // "" for a directory
    fn home_key(&self, at: &Location) -> Vec<u8>;
    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts>;
}
```
`App::open_store` calls `backend.connect(at, &self.journal_dir(at, local))` for every store it opens (the mount, the collector store, the header read, `gc`), so one decorator sees all of host A's store traffic `[VERIFIED: crates/slicefs/src/opener.rs:57-60: "let parts = backend.connect(at, &self.journal_dir(at, local))?; let mut store = Store::new(parts.packs, parts.values, ..); store.clock = self.clock();"]`. Production code reaches a directory store only through this backend: `dir_store(` appears once in `crates/slicefs/src` outside tests, in `backend.rs` `[VERIFIED: grep this session]`.

**Which calls count (deterministic):** only mutating calls: `SharedPacks::write`, `write_shared`, `remove`; `Values::swap`, `remove`, `remove_if`. Reads and lists do not count (a background reader would make the count racy). After the fault fires, every call of that host, reads included, halts.

**Label of a stop** (for the failure line and the coverage assert): `<thread name>:<call>:<Space>`. Thread names that exist today: `lease-renew` `[VERIFIED: crates/slicefs/src/lease.rs:248 stop.spawn_loop("lease-renew", ..)]`, `slicefs-commit` `[VERIFIED: crates/slicefs/src/commit_timer.rs:139]`, `slicefs-flusher` `[VERIFIED: crates/slicefs/src/flusher.rs:73]`, `collector` `[VERIFIED: crates/slicefs/src/collector.rs:152]`; any other thread is the request thread (the test thread). `Space` is `Name | Lease | Gc | Branch | Moved` `[VERIFIED: crates/storage/src/shared.rs:112-123]`. Note: commit and renew both swap `Space::Branch` for a branch writer, so the thread name is what tells them apart.

**Hook points the stop reaches (D-01 list):**

| D-01 point | Reached by | Covered by the decorator |
|---|---|---|
| write path (data) | `packs.write`/`write_shared` from fsync, flusher, commit | yes |
| commit | `values.swap(Branch)` from `slicefs-commit` or an explicit `meta().commit()` | yes |
| lease renew | `values.swap(Branch)` from `lease-renew` | yes |
| takeover, collector delete | `values.swap`, `packs.remove`, `values.remove*` from host B and from `gc_report` (counted for B, never fires) | yes (B has a counter, no stop) |
| journal / write-log append | local file under A's journal folder | **no**; see Open Question Q1. A stop "between operations, after the journal synced and before the next store call" is covered by the stop kind `after-op` (the harness stops issuing ops after op k and halts A); a torn journal tail is covered by `crates/storage-engine/tests/branch_log_faults.rs`, and an in-process halt cannot lose OS-cached bytes anyway |

**Stop kinds (seeded):** `at-visit N` (N drawn from the seed, fires inside the N-th mutating call), `after-op k` (halt after op k returned, nothing in flight), and `end` (N is larger than the visits of the load: the load finishes, then A is halted; the label is `end`). A round where N exceeds the visits is therefore defined and valid.

### Pattern 2: halt that settles the clock, frees nothing and does not leak

`Writer` has no `Drop` that frees the lease; only `Writer::close(mut self)` does `[VERIFIED: crates/storage-engine/src/writer.rs: `pub fn close(mut self) -> Result<()>` at line 1506, and the only `impl Drop` in the file is `impl Drop for Stream<'_>` at 211]`. But `ChunkStore` closes its writer when it drops: `[VERIFIED: crates/chunk-store/src/engine.rs:704-713: "impl Drop for ChunkStore { .. if let Some(w) = unlock(slot.write()).take() { if !self.is_failed() { let _ = w.close(); } }"]`. So **never drop host A's file system before the oracle has run** (this is the whole reason `common::crash` is not a valid stop, D-03).

Halting rule for a call on host A after the fault fired:

```rust
// Sketch, not compiled. `clock` is the shared ManualClock of the round.
fn halt(&self) -> storage::Result<()> {
    while !self.released.load(Ordering::SeqCst) {
        self.clock.sleep(HUGE);          // e.g. Duration::from_secs(1 << 40)
    }
    Err(storage::Error::io("host crashed"))   // after release: every call fails at once
}
```

Why `clock.sleep` and not a condvar: `State::unsettled` calls a tracked loop unsettled while it is running outside a sleep or slice: `[VERIFIED: crates/storage-engine/src/manual_clock.rs:114-118: "Phase::Running => { let in_sleep = self.sleepers.get(id).is_some_and(|s| s.deadline > now); let in_slice = ..; if !in_sleep && !in_slice { out.push(format!("loop {} has not finished its pass", l.name));"]`. A parked renew thread in a plain condvar would make the next `advance`, `run_for` or `drive` panic at the settle cap. A sleeper whose deadline is far beyond any advance is "settled" and is never woken by `next_stop`.

Required settings: `ManualClock::with_caps(sleep_cap, settle_cap)` with a `sleep_cap` above the longest round (the default `SLEEP_CAP` is 60 s of real time and would make a parked thread panic and unwind) `[VERIFIED: crates/storage-engine/src/manual_clock.rs: `pub const SLEEP_CAP: Duration = Duration::from_secs(60);` and `pub fn with_caps(sleep_cap: Duration, settle_cap: Duration) -> Arc<Self>`]`. The per-test real-time watchdog (the `watchdog(name, limit)` helper of `lease_tests.rs`) stays the hang guard.

Release at the end of the round, after the check: set `released`, `clock.advance(HUGE)` (wakes the parked sleepers, which then return `Err`), then stop host A (its stop must run on a helper thread while the test calls `advance_until(.., || helper ended)`, the rule recorded in plan 45-06). With every backend call answering `Err`, the final `ChunkStore` drop cannot write; no thread, fd or pack buffer stays. This bounds threads and fds across seeds (macOS default `ulimit -n` is 256 and host A holds the journal lock and pack files until teardown `[ASSUMED]`: the planner should have the tracer print the fd count per round).

What the halt keeps and drops, against a real crash:

| State | Real crash | This halt |
|---|---|---|
| lease record, pack files, values in the store | kept, not freed | kept (the decorator forwards nothing after the fault; `close` is never reached before release) |
| host A's in-RAM state | gone | unreachable (parked or error-only) |
| in-process locks of A (`Writer.held` and so on) | gone | held by parked A threads, but they are A's own objects; B has its own `Store` and `Writer` |
| `SharedDir` locks (one `SharedDir` for each directory of a process, `[VERIFIED: crates/slicefs/src/backend.rs:43-44]`) | gone | **not held**: the decorator parks before it calls the inner object, so no `SharedDir` lock is held by a parked thread |
| journal `flock` of A | released by the kernel | **still held** (same process). B therefore must not use A's folder: copy it (below) |
| `<store>/ctl/*.lock` flocks of A | released | A is mount-lite and takes none (see Pattern 3) |

### Pattern 3: two hosts, one store, one clock

**Two `App` values**, built as `lease_tests.rs` does: `common::builder(config)` + `.tuning(t)` + `.clock(Arc<ManualClock> as Arc<dyn Clock>)` + `.host_ids(HostIds::new(None, Some([byte; 16])))`, with `Config::builder().branch("crash")` for both so they fight for one branch `[VERIFIED: crates/slicefs-cli/tests/lease_tests.rs:44-56 app_of(), and `manual_app` at 61-66]`. Host A adds `.backend(Arc::new(FaultBackend::new(..)))`; host B gets a decorator with a counter that never fires (or no decorator).

**Host ids:** use two different boot ids and no machine id, so `liveness::judge` gives `Verdict::Unknown` (a copied lock file has another `kernel_file`; `Restarted` needs the same machine id) and the wait is the full `expire`, not `renew + poll` `[VERIFIED: crates/storage-engine/src/liveness.rs: `judge()`: "if old.kernel_file == new.kernel_file { SameKernel }; match (&old.machine, &new.machine) { (Some(a), Some(b)) if a == b && old.kernel != new.kernel => Restarted, _ => Unknown }"]`. Do not give them the same machine id file.

**Why host A is not `mount::start`:** `mount::start` calls `crate::ctl::prepare(app, store_path)` for every writable, non-following mount `[VERIFIED: crates/slicefs/src/mount.rs:1022-1025: "header::Access::ReadWrite if follow_setup.is_none() => Some(crate::ctl::prepare(app, store_path)?)"]`; `prepare` first calls `refuse_live_mount`, which probes `ctl/mounted.lock` `[VERIFIED: crates/slicefs/src/ctl.rs:264-272]`; for a directory store `ctl_dir` is `<store>/ctl` whatever the journal folder is. So if A is a `start` mount that is only halted, host B's `start` on the same directory is refused with "another mount of this store runs on this machine". A real crash would have dropped that flock. **Host A = mount-lite**, built from public parts, in this order (the `start` body is the model): `check_writable` equivalent via `slicefs_cli::mount::load_store_on(app, store, WalConfig, None, NODE_CACHE_BYTES, Some(branch), Some(local))` (returns `(meta, io, log)`; `[VERIFIED: crates/slicefs/src/mount.rs: `pub fn load_store_on(app, store_path, wal_config, hash, meta_cache_size, branch: Option<&str>, local: Option<&Path>) -> Result<LoadedStore, ..>`]`), `SliceFsFilesystem::new(meta, io, Some(store))`, `fs.start_flusher()`, `spawn_commit_timer(Arc::downgrade(&fs), fs.commit_gate(), interval, stop)`, `RenewThread::start(Arc::clone(fs.content()), branch, sink)` (pub; `[VERIFIED: crates/slicefs/src/lease.rs:214]`). A fresh seeded store has no pending journal, so no replay is needed for A. The tracer must confirm that `load_store_on` leaves the lease sink path usable for the "waiting" lines; if not, pass the sink to `open_branch`.
Host B has no such limit: no other mount holds `ctl/` once A has no ctl, so B is the real `mount::start(&appB, &store, &StartArgs { local_dir: Some(b_local), lease: lines.setup(), commit_interval_secs: .., ..StartArgs::default() }, None)` (the same call as the lease tests use) and gets recovery (`recover_pending` replay and commit), the renew thread and the collector wiring from the product.

**Alternative (not recommended, unverified):** two virtual store paths that a decorator maps to one real directory would give each host its own `ctl/` and `local/` and let both be real `start` mounts. Production code reads store data only through the backend, but ctl and journal folders are `std::fs` paths below the store path and the planner would be betting on code not read here. Use only if mount-lite proves too far from `start`.

**B takes over by the lease rules (D-04):**
1. After the halt, and before the clock moves: copy A's journal folder into B's. `HostPlaces::journal_dir(&Location::Dir(store), Some(b_local))` gives B's exact folder; A's is `journal_dir(.., None)` (`<store>/local`). Use a `copy_dir` as in `lease_tests.rs` (`[VERIFIED: copy_dir exists in crates/slicefs-cli/tests/lease_tests.rs]`; move it to the new test folder, do not edit `lease_tests.rs`).
2. `clock.drive(POLL, LIMIT, || start(&appB, ..))`. `drive` pumps `advance(step)` while the closure blocks in clock waits, the pattern of `a_live_mount_keeps_its_lease` `[VERIFIED: crates/slicefs-cli/tests/lease_tests.rs:112-125 `clock.drive(POLL, EXPIRE * 4, || open_elsewhere_with(..))`]`. The open waits in `dead()`: `[VERIFIED: crates/storage-engine/src/writer.rs:1595-1612: `while store.clock.now() - start < most { store.clock.sleep(store.t.poll); match store.get(space, key)? { Some((_, v)) if v == *version => progress(..), _ => return Ok(false) } }`]`, once per `poll`, for `expire` of virtual time.
3. **Does B replay A's log from the copy?** By the code, yes: `BranchLog::open_with` accepts a journal whose note names the branch's last writer: `let fits = match last.0 { 0 => !f.records, last => f.writers.contains(&last) };` and sets the journal aside only when it does not fit `[VERIFIED: crates/storage-engine/src/branch_log.rs:244-262]`. A's journal note lists A's writer id, and the branch's `last` is A's id until B writes, so the copy fits and replays. No existing test replays a copied journal after takeover; this is `[ASSUMED]` until the tracer round passes with a non-empty `lo`.
4. A fresh local folder for B (no copy) is the second flavor: B recovers only A's last commit, so the crashed-mode check must use `lo` = the last op covered by a commit (journal records `F` of A do not count). Keep it as an extra round kind only if cheap.

**Advance in steps:** the lease times of the suite should be long relative to `renew`, because each renewal is a durable store write. Measured on develop: `advance(3.5 s)` with 200 ms renew took about 1.7 s of real time (about 35 renewals) `[CITED: .planning/phases/45-virtual-time-in-tests/45-03-SUMMARY.md, "Real time of the tracer test"]`. Suggested `Tuning`: `renew` 10 s (so `renew_every` = 5 s), `poll` 1 s, `expire` 60 s, plus a small `pack_bytes` so a 24 MiB load makes many `packs.write` visits (the tracer must check that `ChunkStore::prepare` keeps the value; `[ASSUMED]`). B's open then costs 60 polls (cheap reads) and no renewals.

### Pattern 4: model reuse with an unchanged example

`crates/slicefs-cli/examples/crash_load/` is built with `[[example]] name = "crash_load" path = "examples/crash_load/main.rs" test = true` `[VERIFIED: crates/slicefs-cli/Cargo.toml]`. Smallest sharing: in `tests/crash_inproc/main.rs` declare, at the crate root of the test target,
```rust
#[path = "../../examples/crash_load/content.rs"] mod content;
#[path = "../../examples/crash_load/model.rs"]   mod model;
#[path = "../../examples/crash_load/journal.rs"] mod journal;
#[path = "../../examples/crash_load/check.rs"]   mod check;
#[path = "../../examples/crash_load/load.rs"]    mod load;   // Gen, Op generator
```
These files refer to `crate::content`, `crate::journal`, `crate::model` `[VERIFIED: use lines in check.rs and load.rs]`, so they must be at the test crate root, which `#[path]` allows. `refs.rs` and `main.rs` are not included (the CLI and its output do not change). Costs: (a) `#![allow(dead_code)]` in `main.rs`; (b) the `#[cfg(test)]` modules of the included files compile into the new test binary and run a second time; (c) `load.rs` has `bucket_waits_when_empty`, a wall-sample test (`assert!(t.elapsed() < Duration::from_millis(50), ..)`) that also runs in `cargo test --workspace` today because the example has `test = true`; fix it where it is (see VT-06 inventory) so the duplicate is not a second flake. If the duplicate unit tests are unwanted, a later task can move `Bucket` and the tests out; not needed for the first version.

**Op to library mapping** (`Op` variants are `Create(String)`, `Write {path, off, len, tag}`, `Append {..}`, `Truncate {path, size}`, `Rename {from, to}`, `Unlink`, `Mkdir`, `Rmdir`, `Fsync`, `Fsyncdir` `[VERIFIED: crates/slicefs-cli/examples/crash_load/model.rs:27-38]`). The pure `exec(root, op)` of `load.rs` is path based, so the suite needs `ops.rs::exec_fs(fs, op)`:

| Op | Library call (`slicefs_cli::handlers`, as `lease_tests.rs::write_synced` uses) |
|---|---|
| Create(p) | `handle_create(fs, parent_ino, name, 0o100_644, 0o022, uid, gid, O_RDWR)` then `handle_release` |
| Write / Append | `handle_open(fs, ino, O_WRONLY)`, `handle_write(fs, fh, off, &buf)` with `content::fill(tag, off, &mut buf)`, `handle_release` |
| Truncate | `handle_setattr(fs, ino, None, None, None, Some(size), None, None, None)` |
| Rename | `handle_rename(fs, parent, name, newparent, newname, 0)` |
| Unlink / Rmdir / Mkdir | `handle_unlink`, `handle_rmdir`, `handle_mkdir` (parents found with `test_lookup`) |
| Fsync(p) | `handle_open(O_RDONLY)`, `handle_fsync(fs, ino, fh)`, `handle_release` |
| Fsyncdir | `handle_fsyncdir(fs)` |

`[VERIFIED: signatures in crates/slicefs/src/handlers.rs: handle_fsync(fs, ino, fh), handle_fsyncdir(fs), handle_rename(fs, parent, name, newparent, newname, flags), handle_setattr(fs, ino, mode, uid, gid, size, fh, atime, mtime)]`. `handle_fsync` flushes the manifest and then `fs.meta().flush_wal()` (the journal sync); it does not commit to the store. So an `F` record of the model journal means "durable in A's write log", which is why B needs A's journal copy for the `lo` rule. Open risk: what a `release` of a write handle makes durable; the tracer round with an fsync before the stop must show that the data is back after replay.

**Oracle without a mount (smallest change):** B's tree is read through the library (`test_readdir`, `test_lookup`, `test_read`, as `read_file` in `lease_tests.rs` does) and written into a temp folder; then the unchanged `check::check(&tmp, &journal, &model_in, check::Mode::Crashed)` runs. `check`, `walk`, `first_diff` and `in_flight_cut` read through `Path`, and the in-flight-write rule reads real bytes, so materializing keeps every rule of the real test. Cost: up to the caps of the load (24 MiB per process, `MAX_BYTES` of `load.rs`), a few tens of ms. The journal of the load is built with `journal::Writer::create/start/done/fsynced` into a temp file in the same shape as `crash_load run`, then `journal::parse` (S before the op, D after it returns, F after an fsync returns, E never). An op that is parked inside the fault has S and no D, so `hi` counts it, which is the same meaning as a `kill -9` in the middle of a syscall.

### Pattern 5: GC after takeover (D-06)

Entry on develop: `slicefs_cli::gc::gc_report(&appB, &store, &GcOptions::default()) -> Result<String, ..>` `[VERIFIED: crates/slicefs/src/gc.rs:130]`. It runs `require_store`, `header::check`, `refuse_beside_readers` (probes the host-local store lock that only a reader mount of a store this release can only read, or `rehash`, holds `[VERIFIED: crates/slicefs/src/header.rs:1107-1118]`, so it does not stop a writer mount), the expiry pass (reads wall time through `roots::Now::read()`; this is a pin/temp-ref end time, not a wait), then `collector_store(app, store)` and `collector::run_rounds`. The round waits on the store clock: step 1 waits for an old collector and step 7 waits until each live writer saw the round `[CITED: .planning/phases/45-virtual-time-in-tests/45-06-PLAN.md, "A collect on the test thread can wait on the clock"]`. So run it as `clock.drive(POLL, LIMIT, || gc_report(..))`, with host B live so its renew thread answers the round. The report line `gc: freed .. expired N;` is what the kill tests use today (`expired 0;`). Phase 47 changes this entry; the suite must call only `gc_report` so one line changes later. Add the check after GC (the data must still read) and optionally `slicefs_cli::scrub::scrub(&appB, &store, false)` (clean) as crash.sh step 8 does; scrub is optional.

### Pattern 6: determinism (D-02)

- The load of host A is **one thread** (the test thread calls the handlers directly; `mount::start`/mount-lite has no request pool without FUSE).
- Threads of host A other than the test thread: `lease-renew`, `slicefs-commit`, `slicefs-flusher` (and `collector` only when `gc_interval_secs > 0`; give 0). On the clock they are quiescent until the test advances it; `advance` waits until each woken loop is back in a wait, so loop passes and load ops never interleave `[VERIFIED: crates/storage-engine/src/manual_clock.rs module doc: "after each step it waits (in real time) until each thread that this step woke has come back to a wait"]`. The commit timer and the renew are therefore driven by `clock.advance` calls that the load makes at seeded op counts.
- **Not yet deterministic on develop:** the flusher waits in real time: `[VERIFIED: crates/slicefs/src/flusher.rs:100-102: "let pass = Duration::from_millis(ctl.pass_ms.load(Ordering::Relaxed)); ctl.wake.wait_for(&mut f, pass);"]`, and its dirty ages read the real `now_ms`. Plan 45-05 (unmerged) moves it to the clock of the file system, and 45-08 removes the offset hook. **The suite's tracer must wait for 45-05**, or the rounds contain a real-time flusher (D-09). The ctl thread of host B stays on real time (listed exception in Phase 45); it only blocks on a request file and does not wait on a clock for any step of a round.
- Replay guarantee: the same seed gives the same ops (the `Gen` of `load.rs` is a pure function of `(seed, proc)`), the same stop kind and N, and the same clock script. If a stop lands in a different thread on a re-run (a flusher wake on a dirty threshold), the contract of D-02 applies: same seed gives the same model and the same stop label kind; the round still replays the same bytes. A single round is replayed by `SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture`, and the failure line prints that command with the seed, the stop kind, N and the label.
- **The fixed CI seeds must provably hit each kind of stop.** Add a test `the_fixed_seeds_hit_every_kind_of_stop` that runs the CI seed list in a dry mode (plan only, no store) or reads the labels of the real run and asserts that the set contains: a `packs.write` stop, a `slicefs-commit:swap:Branch` stop, a `lease-renew:swap:Branch` stop, an `after-op` stop and an `end` stop. A seed list that misses one kind is a test failure, not a quiet gap. The tracer should print the counts per label for the first 50 seeds before the fixed count is set.

### Anti-Patterns to Avoid

- **`common::crash` as the stop.** `drop(fs)` runs `ChunkStore::drop` and frees the lease; the docs of `crash` say so. Not valid (D-03).
- **Parking host A on a plain condvar or `thread::park`.** `advance` then panics at the settle cap.
- **A real `thread::sleep` anywhere in the suite.** The time gate of plan 45-10 will scan new files of `slicefs-cli/tests`; a wait needs the `// real time:` form or, better, no wait.
- **Raising `expire`, a limit or a cap to get a round through** (D-09, D-17). A slow round is a wait on the real clock to find and move to `Clock`.
- **A stop point count over all calls.** Reads from a background thread make the count racy; count mutating calls only.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Fault hook in the product | A static failpoint crate, a `cfg(test)` global, a new `Store` field now | `AppBuilder::backend` decorator | Existing public DI service; no product edit; owner rule |
| Virtual time for B's wait | A sleep-skipping hack | `ManualClock::drive`, `advance_until`, `run_for` | Already settles loops and has hang caps |
| The op model, content, crashed-mode rules | A second model in the suite | The `crash_load` modules by `#[path]` | One oracle for the real and the in-process test |
| Tree read of host B | A FUSE mount, or a new oracle that reads `SliceFsFilesystem` | Materialize through `test_readdir/test_lookup/test_read`, then `check::check` | Keeps in-flight-write rules and messages |
| Journal of the model | A new format | `journal::Writer` and `journal::parse` | The check takes a `Journal` |
| Real-time hang guard | A per-call timeout | `watchdog(name, limit)` as in `lease_tests.rs` plus the clock caps | Phase 45 rule |

**Key insight:** the engine already separates "what is persistent" (the backend) from "what is time" (the `Clock`). The suite needs no new hook because it controls exactly those two services.

## Common Pitfalls

### Pitfall 1: the settle deadlock
**What goes wrong:** a test advances the clock after the halt and panics with `ManualClock::advance: after 60s of real time, at ..: loop lease-renew (thread lease-renew) has not finished its pass`.
**Why:** the renew thread woke, entered the backend and parked outside a clock wait.
**How to avoid:** park inside `clock.sleep(HUGE)`; set `with_caps` so the park does not panic.
**Warning signs:** a 60 s real-time hang in the tracer; the panic text names a loop.

### Pitfall 2: host A gives the lease back by accident
**What goes wrong:** B takes the branch at once (no wait), the check passes, and the mutation looks harmless.
**Why:** `ChunkStore::drop` closes the writer when A's `fs` is dropped before the oracle ran, or a test helper calls `Started::stop`.
**How to avoid:** hold A until teardown; assert the virtual time of B's open (`>= expire`) and the lease sink "waiting" lines.

### Pitfall 3: B blocked by A's journal flock
**What goes wrong:** `BranchBusy` after expiry; `a_stopped_writer_stays_busy` shows this is intended for a hung writer `[VERIFIED: crates/slicefs-cli/tests/lease_tests.rs: test `a_stopped_writer_stays_busy`, "The hung writer holds its flock: the open is busy at once, also after `expire`"]`.
**How to avoid:** B opens a copy of A's journal folder, never the same folder.

### Pitfall 4: second mount refused by ctl
See Pattern 3. A is mount-lite; B is `start`.

### Pitfall 5: durable renewals make big advances slow
Short `renew` plus a long advance is many durable writes (measured above). Choose `renew` 10 s and `expire` 60 s, and drive the commit interval in steps.

### Pitfall 6: the duplicate unit tests of the included modules
`#[path]` includes compile the `#[cfg(test)]` modules of `check.rs`, `load.rs`, `model.rs` again. Fix `bucket_waits_when_empty` first, or the duplicate is a new wall-sample test.

### Pitfall 7: threads and fds across many seeds
A leaked host A per round is about 5 threads and several fds. A test process with 40 to 200 rounds hits the macOS fd limit or the thread limit. Release and stop A every round; run rounds on a bounded number of threads (4); one `ManualClock` per round.

### Pitfall 8: parallel rounds share a process-wide registry
`SharedDir` is one per directory per process; separate temp dirs per round make it independent. The lock recorder of the `lock-stats` feature is process-global; the suite must not run with that feature.

## Code Examples

The test-side skeleton (sketch for the planner; not compiled):

```rust
// fault.rs
pub struct HostFault { visits: AtomicU64, stop_at: Option<u64>, fired: OnceLock<String>, released: AtomicBool, clock: Arc<ManualClock> }
impl HostFault {
    fn before(&self, call: &'static str, space: Option<Space>) -> storage::Result<()> {
        if self.fired.get().is_none() {
            let n = self.visits.fetch_add(1, SeqCst) + 1;
            if Some(n) == self.stop_at { let _ = self.fired.set(label(call, space)); }
        }
        if self.fired.get().is_some() { return self.halt(); }   // parks, then Err after release
        Ok(())
    }
}
// FaultValues::swap(..) { self.fault.before("swap", Some(space))?; self.inner.swap(..) }
```

B's takeover and the virtual-time assert:

```rust
let t0 = clock.now();
let started = clock.drive(POLL, LIMIT, || start(&app_b, &store, &args_b, None)).expect("B takes the branch");
assert!(clock.now() - t0 >= EXPIRE, "B took the branch after {:?} of virtual time (expire {EXPIRE:?})", clock.now() - t0);
assert!(lines.with("waiting") > 0, "{:?}", lines.all());
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Kill -9 and a real lease wait in Docker (`crash.yml`, about 75 min, 50 rounds) | In-process halt, virtual lease wait, seeds in seconds | this phase | `crash.yml` stays for what a real kill also closes (files, FUSE connection) |
| Wall-clock bound on a real child-process open | Virtual time did not move, plus the lease sink lines | this phase | The kill tests stay real-process tests (D-18), the pass condition is an event or a count |

**Deprecated/outdated:** `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` and the chunk-store `a_spilled_idx_is_the_same_as_one_from_ram` are gone (CONTEXT D-16, commit 2dfc763d); `commit_timer::tests::a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` was replaced by pause-hook order checks (commit 77038a32).

## VT-06 inventory (D-16 to D-18)

Method: a pass over every `assert!` that compares an `elapsed()`/`took`/`wall` value with a limit in `crates/*/tests`, `crates/slicefs-cli/examples` and the in-src test modules, plus the `let took = ...elapsed()` bindings `[VERIFIED: grep and awk this session on the worktree]`. The class that flakes under load is the **upper bound** (`< limit`); a lower bound (`>= EXPIRE`) cannot fail because a host is busy and is listed only when it costs real time. Owner = the Phase 45 plan that lists the file in `files_modified` `[VERIFIED: awk over 45-0x/45-1x PLAN.md files_modified]`. "After 45-xx" means the Phase 46 plan starts only when that plan is merged (CONTEXT precondition).

### A. Tests named in D-16

| Test | File | Assert today | Owner | Fix (D-17 order) |
|---|---|---|---|---|
| `a_timed_commit_holds_the_gate_for_a_small_part_of_the_commit` | `crates/slicefs/src/commit_timer.rs` | already replaced by `a_timed_commit_writes_its_nodes_with_the_gate_released` using `Pause::CommitGateWait/CommitGateReleased` (calls at `commit_timer.rs:104,125`; hook use at 334-360) | 45-08 (in-src) | none; evidence = run counts |
| `timer_commits_changes_and_waits_for_the_gate` | same file | `wait_until(Duration::from_secs(5), || !fs.meta().has_uncommitted_changes())`, 200 ms real interval, `std::thread::sleep(Duration::from_millis(500))` for "no new commit"; its comment says a late test thread let the timer commit first | 45-08 | after 45-08: if still real time, use `ManualClock` and `advance`; assert order by `test_gate_exclusive_waiters()` |
| `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends` | `crates/slicefs-cli/tests/flusher_tests.rs` | no wall-sample assert: event waits with `recv_timeout(10 s)`/`wait_until(10 s)` and a hook that waits at most 30 s; the race was fixed by `timed_commit` shutdown check and `a_commit_that_gets_the_gate_after_shutdown_does_no_commit` | 45-08 | after 45-08: keep as events. If a load run still fails, replace the 10 s `recv_timeout` by a blocking `recv()` under the 60 s `watchdog` (an event wait with no per-step wall sample). Evidence: 200 runs under load |
| `all_writers_throttled_while_a_commit_waits_flusher_paused` | same | `commit_rx.recv_timeout(Duration::from_secs(10))`, `all_writers_ok(.., Duration::from_secs(10))`, `WAIT` polls | 45-05 then 45-08 | after 45-08: waits become `advance_until` on the file-system clock where the throttle is on the clock (plan 45-05 puts `throttle_wait` on it); else blocking `recv()` under the watchdog |
| `a_throttled_writer_does_not_wait_when_the_flusher_cannot_free` (not named; found) | same, line `assert!(took < Duration::from_secs(2), ..)` | wall sample (2 s) | 45-08 | drop the line: `st.timeouts == 0` and `st.no_room_exits == 1` already prove "no wait for the limit" (D-17 step 2) |
| `a_same_host_remount_after_a_kill_is_fast` | `crates/slicefs-cli/tests/lease_tests.rs` | `assert!(t.elapsed() < Duration::from_secs(2), ..)` with `expire` 60 s; also asserts `lines.with("waiting") == 0` and `"taking it at once" == 1` | 45-06 (file) | after 45-06: build the parent `App` with `manual_app`-style clock and expire 60 s; drop the wall assert; assert `clock.now() == Duration::ZERO` after `start` (a wait for expire would block in `clock.sleep` and hit the cap, never silently pass); keep the two line asserts. Child stays a real process |
| `a_remount_after_a_kill_needs_no_machine_id` | same | `assert!(t.elapsed() < Duration::from_secs(2), ..)`, `expire` 60 s | 45-06 | same as above |
| `a_restart_with_a_configured_machine_id_is_taken_after_one_renew` | same | `took >= RENEW + POLL && took < EXPIRE` | 45-06 | `clock.drive(POLL, LIMIT, || start(..))` and assert the virtual delta `RENEW + POLL <= now < EXPIRE`; keep the "waiting up to 250 ms" line assert |
| `gc_after_a_kill_keeps_what_only_the_write_log_names` | same | `begin.elapsed() < EXPIRE`; the report already must show `expired 0;` | 45-06 | App on a `ManualClock`; `drive` around `gc_report`; assert `clock.now() == ZERO` (no wait) and the `expired 0;` report line |
| `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app` | `crates/slicefs-cli/tests/gc_clock_tests.rs` | `assert!(took < FAST, "gc took {took:?} of wall time")`, `FAST` = 20 s; it uses `conformance::VirtualClock`, which jumps when a sleep runs | none | `ManualClock` + `clock.drive(..)` around the `--for` gc; keep `clock.now() - start >= expire`; the real-time hang guard is the clock cap and a `watchdog` (no wall sample) |
| the two time-bound tests of `gc_cli_tests` | `crates/slicefs-cli/tests/gc_cli_tests.rs`, `gc_after_a_killed_hold(via)` called by two `#[test]` fns | `assert!(t.elapsed() < std::time::Duration::from_secs(20), "gc waited .. for a dead hold")`, `expire` 60 s | 45-09 (comments only) | after 45-09: `slow` `App` on a `ManualClock`; assert `clock.now() == ZERO` after `gc_report`, keep `expired 1;` and the lease/lock-file counts |
| "two `slicefs-cli` timing tests in PR #329" | not named anywhere (CONTEXT D-16) | n/a | n/a | covered by B below |

The two `lease_tests` kill tests stay real-process tests (`spawn_writer`, `kill`, SIGKILL; D-18); only their pass condition changes. Their real waits (child poll, `READY` poll) keep the Phase 45 `// real time: event poll:` form.

### B. Other upper-bound wall asserts found (same class, D-16 "whole class")

| Test (file) | Assert | Owner | Fix |
|---|---|---|---|
| `a_busy_branch_gives_the_busy_message_at_once` (`lease_tests.rs`) | `t.elapsed() < Duration::from_secs(10)` | 45-06 | the line `lines.with("waiting") == 0` is the condition; drop the wall assert |
| `a_stopped_writer_stays_busy` (`lease_tests.rs`) | `t.elapsed() < Duration::from_secs(10)` per round | 45-06 | same (`BranchBusy` text and zero "waiting" lines are the condition) |
| `root_keep_takes_a_killed_temp_mount` (`temp_branch_tests.rs`) | `started.elapsed() < Duration::from_secs(20)`, "no wait for expire" | 45-09 (comments) | `ManualClock` App, `clock.now() == ZERO` |
| `gc_of_a_copy_does_not_wait_for_the_hold_of_a_killed_rehash` (`rehash_tests.rs`) | `t.elapsed() < Duration::from_secs(20)` | none | same as the gc_cli pattern |
| `same_host_remount_after_a_crash_is_fast` (`crates/storage-engine/tests/takeover.rs`) | `start.elapsed() < Duration::from_secs(2)` | 45-09 | virtual clock delta zero |
| `a_restart_is_taken_over_on_a_dir_home` (same) | `>= 1100 ms` and `< 5 s` | 45-09 | virtual clock delta in `[renew+poll, expire)` |
| `a_stop_ends_a_round_that_waits_for_its_grace` (`storage-engine/tests/stop.rs`) | `begin.elapsed() < Duration::from_secs(30)` (grace 120 s) | 45-09 | virtual delta far below the grace |
| `put_passes_a_held_seal` (`storage-engine/tests/seal.rs`) | `start.elapsed() < Duration::from_secs(2)` | 45-11 (merged) | condition: the put returned while the seal was held (an event), no wall sample |
| `a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` (`seal.rs`) | `took >= wait && took < Duration::from_secs(5)` | 45-11 | virtual delta of the `ManualClock` |
| four tests of `storage-engine/tests/dead_leases.rs` | `t.elapsed() < FAST` (10 s) on a `VirtualClock` | none | `VirtualClock::now()` delta (it only moves on `sleep`), no wall sample |
| `put_and_read_pass_a_held_seal`, `reads_pass_a_held_swap`, `a_cold_read_does_not_block_puts` (`chunk-store/tests/front_faults.rs`) | `start.elapsed() < Duration::from_secs(2)` | none | event: the call returned while the hold was parked (the hold is a hook the test controls) |
| `an_oversize_job_passes_when_the_queue_is_empty`, `drain_limit_reports_a_stuck_worker` (`pool_tests.rs`) | `< 1 s`, `took < 2 s` for a 200 ms drain limit | 45-07 | `ManualClock` pool (the pool reads the mount clock after 45-04) or check the returned `Err(1)` only |
| `store_busy_tests` (`slow_disk`, `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit`, `a_flusher_step_that_meets_a_busy_store..`) | `< 8 s`, `took < limit + 10 s`, `< 20 s` | 45-07 | `advance_until` on the mount clock (45-07 converts these) |
| `a_stop_does_not_wait_for_a_round_that_runs` (`collector_tests.rs`) | `begin.elapsed() < Duration::from_secs(20)` | 45-06 | 45-06 text converts it to a virtual-time check; verify only |
| `a_wait_ends_at_the_stop_or_at_its_time` (`stop.rs`), `a_stop_does_not_wait_for_a_thread_tick` (`mount.rs`), `the_watcher_ends_at_once_on_stop` (`fuset_watch.rs`), `the_wait_ends_when_the_process_exits` (`unmount.rs`), `send_stops_when_its_request_is_gone` (`ctl.rs`) | `< 5 s`, `< 200 ms`, `< 200 ms`, `< 5 s`, `< 10 s` | 45-08 | verify after 45-08; the ctl and unmount ones are real-process listed exceptions (event, not sample) |
| `a_copy_of_the_handle_does_not_keep_the_server_lock` (`ctl.rs`), `a_copy_of_the_handle_does_not_keep_the_store_lock` (`header.rs`) | `t.elapsed() < Duration::from_millis(100)`, "no retry" | 45-08 / none | count the retries (the lock helper has a retry loop; expose or observe the count) or move the retry sleep to a step the test can see |
| `bucket_waits_when_empty` (`crates/slicefs-cli/examples/crash_load/load.rs`) | `t.elapsed() < Duration::from_millis(50)` and `>= 40 ms` | none | make the wait a pure function (`wait_for(n, now) -> Duration`) and test the number |

### C. Left as they are (with the reason)

`lock_wait_rows.rs` (`BOUND` 100 ms) is behind `#![cfg(feature = "lock-stats")]`, not in the default CI `[VERIFIED: crates/slicefs-cli/tests/lock_wait_rows.rs, line `#![cfg(feature = "lock-stats")]`]`. `stress_harness.rs` `s7_budget_baseline` is an `#[ignore]` harness run by hand. Lower bounds (`>= EXPIRE`, `>= RENEW + POLL`) cannot fail from load. Hang guards of 30 s or more on an event wait (`LIMIT`, `DEADLINE`, `CHILD_LIMIT`) are the Phase 45 "hang guard" form and stay. The planner should confirm this scope rule with the owner in plan 1 (Open Question Q4).

### The fix pattern in one place

For a test that proves "the operation did not wait for `expire`": build the `App` on a `ManualClock` that nobody advances, run the operation (inside `clock.drive(..)` if it is allowed to wait on the clock), then assert `clock.now() == Duration::ZERO` and the existing line/count conditions. If the code waited for `expire`, it blocks in `clock.sleep`, and the clock cap or the watchdog fails the test; there is no wall sample. Mutation-red for each converted test: put the product bug back (for the kill tests: make `judge` return `Verdict::Unknown` for the same kernel and lock file, `crates/storage-engine/src/liveness.rs`), see the test fail by the virtual-time assert or the cap, then revert.

## Gate text (D-12 to D-15)

Current text of `.github/workflows/crash.yml` header, the list "When it runs" (lines 8-24 on this base) `[VERIFIED: file read this session]`:

```
# When it runs:
# - on a push to main or to a branch named ci/<anything> (a ci/ branch also
#   starts macos-mounts.yml): the kill and the stop job, 50 rounds each. ...
# - on a push to a branch named ci/soak/<anything>: only the soak, 2 hours, ...
# - each night: GitHub runs a schedule only from the copy of this file on the
#   default branch (main). That run checks out develop and runs the kill and
#   the stop job, 50 rounds each;
# - by hand: Actions, "Crash tests", "Run workflow". ...
# The soak runs only by hand or from a ci/soak/ branch. Not on PRs: each
# mode takes one to two hours.
```
There is no gate sentence. Change: add one item before "by hand" that says, in plain words: the in-process suite of `ci.yml` is part of `gh pr checks` on each PR; a run of this workflow on a PR head is optional and does not gate the merge (owner decision 2026-12-10); the nightly run on `develop` is the safety net; a green run is needed before each release.

Current text of `docs/design/write-log.md`, `### When it runs` (under `## Crash tests`) `[VERIFIED: file read this session]`: bullets "By hand", "`.github/workflows/crash.yml` runs the kill and the stop mode (50 rounds each) on a push to `main` or to a branch named `ci/<anything>`", "A push to a branch named `ci/soak/<anything>` runs only the soak", "Each night (02:17 UTC) it runs both modes on `develop`", "By hand in Actions", **"Not on PRs. The soak runs only by hand or from a `ci/soak/` branch."**, "The CI jobs build the daemon and `crash_load` in a step before the test ...". Changes: (1) the "Parts" list at the top of `## Crash tests` gets one line for `crates/slicefs-cli/tests/crash_inproc/` (the in-process suite) and a short subsection `### The in-process suite` (what it stops, what it does not cover: the files and the FUSE connection of a real kill, journal torn tails, and that the seed replays a round); (2) in `### When it runs`, replace "Not on PRs." by the gate rule: the suite runs on each PR in `ci.yml`; `crash.yml` is optional before a merge; nightly on `develop`; before each release. The section "A round" and "The modes" stay.

Already done: the ROADMAP "Gates" paragraph carries the owner rule `[VERIFIED: .planning/ROADMAP.md line 247 "(owner decision 2026-12-10) a PR merges when `gh pr checks <N>` exits 0 and its head contains the current `develop`. Long tests such as `crash.yml` are optional before a merge ..."]`. VT-05 and criterion 3 stay as written (D-13). `release.yml` is not touched (D-14, Phase 50 owns it). Both text changes go through `af:plain` (D-15). Verification for VT-05 is a text check plus the suite being a step of `gh pr checks` (see Validation Architecture).

## CI placement (D-07, D-08)

Facts: `ci.yml` has three jobs `linux`, `macos`, `release-scripts`. `linux` runs in Docker, `timeout-minutes: 30`, and its comment says the slowest successful run in 691 took 21.5 min, "Do not raise it without a run that failed on it" `[VERIFIED: .github/workflows/ci.yml lines 16-23]`. So the suite has about 8 min of headroom on Linux, less after margin; plan on 3 to 4 min of rounds. `macos` runs `cargo test --workspace` natively with `timeout-minutes: 30` and a typical 5.5 min `[VERIFIED: ci.yml lines 89-108]`. There is no path filter on `pull_request` `[VERIFIED: ci.yml lines 8-12]`. A new test file is already compiled and run by `cargo test --workspace` on both legs: macOS directly, Linux through `scripts/docker-linux-test/run.sh all`, whose body is `cargo test -q --workspace && ...` `[VERIFIED: scripts/docker-linux-test/run.sh line 41 `all)` case]`. `run.sh` forwards only listed env names (`-e CARGO_TARGET_DIR -e CARGO_INCREMENTAL -e BW_KEEP ... -e SLICEFS_WORKERS ...`), so a seed variable needs `-e SLICEFS_CRASH_SEEDS` added `[VERIFIED: run.sh RUN array]`.

Recommendation:
1. Default seed count in code: small (5), so `cargo test --workspace` on a laptop stays fast. Env `SLICEFS_CRASH_SEEDS=<n>` sets the count; `SLICEFS_CRASH_SEED=<16 hex>` runs one round (replay).
2. **macOS leg:** a step after `cargo test --workspace`: `cargo test -p slicefs-cli --test crash_inproc` with step `env: SLICEFS_CRASH_SEEDS: "<n>"` and its own `timeout-minutes: 10` (the artifact is built, so the step costs the rounds only).
3. **Linux leg:** add `-e SLICEFS_CRASH_SEEDS` to the `RUN` array and a case `crash-inproc` in `run.sh` (`cargo test -q -p slicefs-cli --test crash_inproc`, no FUSE needed, but the container is the Linux environment), then a step `scripts/docker-linux-test/run.sh crash-inproc` with the same env and `timeout-minutes: 10`, placed before the long live checks. This edits `ci.yml` and `run.sh`.
4. Seed count `<n>`: choose from the measured round time of the tracer. Estimate (no round exists yet, `[ASSUMED]`): seed of a small store about 0.85 s, mount start 0.13 s `[CITED: 45-03-SUMMARY.md]`, the load a few hundred ops, B's wait 60 polls, GC a few polls: 2 to 5 s per round, 4 rounds in parallel, so 30 rounds in about 1 to 2 min on a 4-core runner. Start at 30 and record the measured time in the plan SUMMARY (D-08: no wall assert in the test, only `timeout-minutes` and the watchdog).
5. Shared files: `ci.yml` is also edited by plan 45-10 (the time-inventory step); `run.sh` has no open Phase 45 or 50 plan in its `files_modified` (50-02 and 50-06 edit `scripts/docker-linux-test/mt-linux.sh`, not `run.sh`). One owner for `ci.yml` per wave; start after 45-10.

## Mutation evidence (D-10)

Mutation sites (both `crates/storage-engine/src/writer.rs`):

| Mutation | Where | What goes red |
|---|---|---|
| M1: takeover without waiting | `take_branch`, arm `Proven::Unknown => { let most = store.t.expire; if !dead(store, Space::Branch, &key, v, most, ..)? { return Err(Error::BranchBusy); } }` `[VERIFIED: writer.rs:557-563]`: replace the call of `dead(..)` by `true` | (a) the crash round's virtual-time assert (`clock.now() - t0 >= EXPIRE`) and the "waiting" lines assert; (b) the **control round**: host A alive, renewing, B opens: must be `BranchBusy`; with M1 B takes a live branch and A gets `LeaseLost` |
| M2: renew skipped | `Writer::renew` `[VERIFIED: writer.rs:1117 "pub fn renew(&self) -> Result<()> {"]`: return `Ok(())` first | the control round: A's record never changes, B's `dead()` loop sees it unchanged for `expire` and takes the live branch (`Ok` where `BranchBusy` is expected) |

Both are put back temporarily, never committed, and the red output (seed and message) goes in the plan SUMMARY with the line "reverted" and an empty `git diff` for `writer.rs`. The control round `a_live_host_a_keeps_the_branch_busy_for_host_b` is therefore part of the suite, not only of the evidence.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | build and tests | yes | 1.95.0-nightly | - |
| gh | the 10-run evidence, issue comments | yes | 2.102.0 | - |
| docker | the Linux CI leg and `run.sh` by hand | yes | 29.8.2 | not needed for the suite itself (no FUSE) |
| python3 | `scripts/docs-check.py` | yes | 3.9.6 | - |
| `scripts/time-inventory.sh` | the gate of 45-10 | no (45-10 unmerged) | - | the new test files must follow its `// real time:` rule once it lands |
| `/dev/fuse`, FUSE-T | not needed | n/a | - | The suite uses no mount |

No dependency blocks planning. A cold build in a fresh worktree is long; the research ran no build.

## Validation Architecture

### Test Framework

| Property | Value |
|----------|-------|
| Framework | Rust built-in test harness (`cargo test`), no extra runner |
| Config file | none (`crates/slicefs-cli/Cargo.toml` unchanged) |
| Quick run command | `cargo test -p slicefs-cli --test crash_inproc` (default 5 seeds) |
| Full suite command | `cargo test --workspace` (macOS leg) / `scripts/docker-linux-test/run.sh all` (Linux leg) |

### Phase Requirements to Test Map

| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| VT-04 | A halted at a seeded point, B takes over after `expire` of virtual time, recovers, GC, data matches the model | integration | `SLICEFS_CRASH_SEEDS=30 cargo test -p slicefs-cli --test crash_inproc -- crash_rounds` | no, Wave 1 |
| VT-04 | one seed replays one round | integration | `SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture` | no, Wave 1 |
| VT-04 | the fixed CI seeds hit every kind of stop | unit | `cargo test -p slicefs-cli --test crash_inproc -- the_fixed_seeds_hit_every_kind_of_stop` | no, Wave 2 |
| VT-04 | a live A keeps B out (control for D-10) | integration | `cargo test -p slicefs-cli --test crash_inproc -- a_live_host_a_keeps_the_branch_busy_for_host_b` | no, Wave 2 |
| VT-04 | the halt settles the clock and ends cleanly (no leaked thread after N rounds) | integration | `cargo test -p slicefs-cli --test crash_inproc -- a_halted_host_settles_the_clock_and_ends` | no, Wave 1 |
| VT-04 | suite is in CI, bounded | CI | `gh pr checks <N>` exit 0; the step has `timeout-minutes: 10` | Wave 3 |
| VT-04 (D-10) | known lease bug makes the suite red | mutation | put M1 or M2 back, run the two tests above, paste the red lines, revert | evidence in SUMMARY |
| VT-05 | gate rule written in the 3 places | text check | `grep -n "optional" .github/workflows/crash.yml docs/design/write-log.md` and `grep -n "Not on PRs" docs/design/write-log.md` prints nothing for the old gate sentence; `python3 scripts/docs-check.py` exit 0 | Wave 1 (docs plan) |
| VT-05 | rule in force | CI | the in-process suite is a step of `ci.yml` on `pull_request` with no path filter: `grep -n "crash_inproc\|crash-inproc" .github/workflows/ci.yml` | Wave 3 |
| VT-06 | each converted test passes 200 runs in a row and fails under its mutation | stress + mutation | `for i in $(seq 200); do cargo test -p slicefs-cli --test lease_tests -- --exact <name> || break; done` in the background with `timeout 3600` | per plan |
| VT-06 | no new wall-sample assert | text check | the class grep of the inventory: `grep -rnE "assert!\(.*(elapsed\(\)|took|wall).* < " crates --include='*.rs'` shows only the listed leftovers | final plan |
| VT-06 | 10 CI runs in a row on `develop` green | CI evidence | `gh run list --workflow ci.yml --branch develop --event push --limit 10 --json conclusion,headSha,createdAt` after the last merge; all `success` | last plan (D-11) |

### Sampling Rate

- **Per task commit:** the single test of the task (`--exact`), and for a harness change `cargo test -p slicefs-cli --test crash_inproc`.
- **Per wave merge:** `cargo test -p slicefs-cli --test crash_inproc --test lease_tests --test gc_clock_tests --test gc_cli_tests`.
- **Phase gate:** `gh pr checks` exit 0 on each PR; the 10-run window; `crash.yml` optional.

### Wave 0 Gaps

- [ ] `crates/slicefs-cli/tests/crash_inproc/` (new folder: `main.rs`, `fault.rs`, `hosts.rs`) covers VT-04; no framework install.
- [ ] A way to make the lease sink and the mount-lite host share `LeaseSetup` (a helper in `crash_inproc/hosts.rs`, not in `tests/common/mod.rs`, which 45-06 and 45-08 edit).
- [ ] The tracer must print: visits per label for 50 seeds, fds and threads per round, the real time of a round.

## Security Domain

`security_enforcement` is not set in `.planning/config.json` (absent = enabled); the phase adds test code, a CI step and docs text, with no new network, parsing of untrusted input, or secret.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | - |
| V3 Session Management | no | - |
| V4 Access Control | no | - |
| V5 Input Validation | yes (small) | `SLICEFS_CRASH_SEED` is parsed as 16 hex digits and `SLICEFS_CRASH_SEEDS` as a number with an upper bound, as `crash.yml` checks its inputs |
| V6 Cryptography | no | the suite uses `blake3` only for the oracle |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Workflow input into a shell | Tampering | the new steps take no `workflow_dispatch` input; the env values are literals in `ci.yml` |
| Test temp dirs left behind | Information disclosure | `tempfile::TempDir` per round, removed at the end |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | A copy of A's journal folder replays on B and is not set aside (code read, no test replays it) | Pattern 3 | `lo` rule needs the "last commit" flavor; the suite loses write-log recovery coverage |
| A2 | The virtual-time halt (`clock.sleep(HUGE)` with large `sleep_cap`) settles `advance` for tracked loops | Pattern 2 | A small `ManualClock` API (a "halted" state) is needed in `crates/storage-engine/src/manual_clock.rs` |
| A3 | Mount-lite built from `load_store_on`, `SliceFsFilesystem::new`, `RenewThread::start`, flusher and timer behaves like `start` for the data path | Pattern 3 | Host A diverges from the product mount; then a one-line product change (a flag to skip ctl) is the fallback |
| A4 | `ChunkStore::prepare` keeps a small `pack_bytes`/`max_object` from `Tuning`, so a load makes many pack writes | Pattern 3 | Few `packs.write` visits; the stop-kind coverage test shows it |
| A5 | Round time 2 to 5 s; 30 rounds in 1 to 2 min | CI placement | Seed count or thread count changes; the tracer measures it |
| A6 | One host A per round leaks about 5 threads and several fds until teardown; macOS fd limit 256 | Pattern 2, Pitfall 7 | Rounds must run in smaller batches |
| A7 | A `release` of a write handle plus `handle_fsync` on another handle makes the data durable in the write log as the real `fsync` does | Pattern 4 | The model journal `F` record would claim more than the log holds; the tracer round with fsync then stop shows it |
| A8 | The macOS-leg step shares the build of `cargo test --workspace` (Swatinem cache) | CI placement | Extra compile time; the step limit of 10 min may need a measured value |

## Open Questions

1. **Journal-append stop points (Q1 of the brief).**
   - What we know: the local journal is outside the backend; a real kill cannot lose OS-cached bytes either; torn tails are tested in `branch_log_faults.rs`.
   - What's unclear: whether the owner wants a stop "between a journal append and its sync" in this suite.
   - Recommendation: no for the first version (state it in the docs: what the in-process suite does not cover); the fallback is a `Store`-carried fault service (cost in the alternatives table).
2. **Can B be a real `start` mount while A is mount-lite on the same store directory?**
   - What we know: ctl locks are the only conflict found; A has none.
   - What's unclear: whether `start` has other host-local state (a store lock, `ctl/` cleanup) that A's mount-lite leaves in a state that surprises B.
   - Recommendation: the tracer is Task 1 of plan 1; its exit criterion is one full round (seed, load, halt, copy, B takeover, replay, GC, check).
3. **Where do the Phase 45 plans that are not merged leave the suite?**
   - What we know: 45-05 (flusher on the clock) and 45-06 (lease tests) and 45-08 (flusher tests, in-src tests) are unmerged. The suite needs 45-05; the VT-06 conversions need the plan that owns each file.
   - Recommendation: the planner sets `depends_on` accordingly (see the ownership map).
4. **Scope of the VT-06 class.** The inventory lists 40 or so upper-bound wall asserts in six crates; CONTEXT D-16 says "the whole class". Some are in crates that Phase 45 did not convert (`chunk-store`, `metadata`, `storage`). Recommendation: confirm in plan 1 with the owner that the scope is "tests of `slicefs`, `slicefs-cli`, `storage-engine`, `chunk-store`, plus the `crash_load` example"; a closing guard (a grep rule in `scripts/time-inventory.sh` after 45-10 merges, one owner) is optional and only worth it if the owner wants the class kept closed.
5. **The `crash_load` unit tests run twice** (Pitfall 6). Accept, or move `Bucket` and its tests; not blocking.

## File ownership map (D-20)

Shared files (one owner per wave): `crates/slicefs-cli/tests/common/mod.rs` (45-06 and 45-08 edit it: the Phase 46 suite does not touch it), `.github/workflows/ci.yml` (45-10, then the Phase 46 CI plan), `scripts/docker-linux-test/run.sh`, `crates/slicefs-cli/Cargo.toml` (50-06, not needed by this phase), `crates/slicefs/src/app.rs` and `mount.rs` (50-06; this phase needs no edit), `crates/storage-engine/src/writer.rs` (touched only temporarily for the mutation, never committed).

| Likely plan | Files it writes | Must wait for | Wave |
|---|---|---|---|
| 46-01 tracer: `FaultBackend`, halt, mount-lite A, B `start` on a copied journal, one fixed round, settle test | `crates/slicefs-cli/tests/crash_inproc/{main,fault,hosts}.rs` | 45-05 merged | 1 |
| 46-02 docs gate text | `.github/workflows/crash.yml` (comment only), `docs/design/write-log.md` | nothing (through `af:plain`) | 1 (parallel) |
| 46-03 VT-06 group 1, no Phase 45 owner: `gc_clock_tests.rs`, `rehash_tests.rs`, `storage-engine/tests/dead_leases.rs`, `chunk-store/tests/front_faults.rs`, `crash_load/load.rs` (`bucket_waits_when_empty`) | those files | nothing | 1 (parallel) |
| 46-04 oracle and load: `ops.rs`, `oracle.rs`, `#[path]` includes, seeds, labels, replay line, coverage-of-stops test | `crash_inproc/{ops,oracle,main}.rs` | 46-01 | 2 |
| 46-05 VT-06 lease kill tests and lease line tests | `crates/slicefs-cli/tests/lease_tests.rs` | 45-06 merged | 2 (parallel to 46-04) |
| 46-06 control round, mutation evidence, CI wiring | `crash_inproc/control.rs`, `.github/workflows/ci.yml`, `scripts/docker-linux-test/run.sh` | 46-04, 45-10 merged | 3 |
| 46-07 VT-06 group 2: `flusher_tests.rs`, `commit_timer.rs`, `gc_cli_tests.rs`, `temp_branch_tests.rs`, `pool_tests.rs`, `store_busy_tests.rs`, `takeover.rs`, `stop.rs`, `seal.rs`, in-src stop/mount/ctl/header tests | the files named | 45-07, 45-08, 45-09 merged (one plan per owner file set so they can run in parallel) | 3 |
| 46-08 close: the 10-run window, issue comments (#332, #410, #426, #388), SUMMARY | `.planning/phases/46-*/46-0x-SUMMARY.md` only | all merged, then 10 `develop` runs | 4 |

Each plan stays at 2 or 3 tasks; 46-07 is split by owner (flusher/commit timer; gc and temp-branch; pool and store-busy; storage-engine and in-src) so that each part is a parallel plan.

## Sources

### Primary (HIGH confidence, read in this session)
- `crates/slicefs/src/{app.rs,backend.rs,opener.rs,mount.rs,ctl.rs,lease.rs,stop.rs,gc.rs,header.rs,handlers.rs,flusher.rs,commit_timer.rs,filesystem.rs}`
- `crates/storage-engine/src/{manual_clock.rs,store.rs,writer.rs,branch_log.rs,liveness.rs}`; `crates/storage/src/shared.rs`; `crates/chunk-store/src/engine.rs`
- `crates/slicefs-cli/examples/crash_load/{main,model,content,journal,check,load}.rs`; `crates/slicefs-cli/tests/{lease_tests,gc_clock_tests,gc_cli_tests,flusher_tests,common/mod}.rs`; `crates/storage-engine/tests/takeover.rs`
- `.github/workflows/{ci.yml,crash.yml}`, `scripts/docker-linux-test/run.sh`, `docs/design/write-log.md`
- `.planning/phases/46-*/46-CONTEXT.md`, `.planning/phases/45-*/{45-CONTEXT.md,45-01..45-11 plans and summaries,fix-431-SUMMARY.md}`, `.planning/{ROADMAP,REQUIREMENTS,STATE}.md`; issues #388, #332, #390, #410, #426 (texts in the task brief)

### Secondary / Tertiary
- None. No web source was used; the work is in-repo and the issue texts are the specification.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no new package; every piece read)
- Architecture (seam, halt, topology): MEDIUM (read code, not run; A1 to A3 need the tracer)
- VT-06 inventory: MEDIUM-HIGH (greps over the whole tree; each fix direction depends on how the owning Phase 45 plan leaves the file)
- Pitfalls: HIGH for 1 to 4 (code read), MEDIUM for 5 to 8

**Research date:** 2026-12-10
**Valid until:** 2026-12-24 (Phase 45 plans 45-05 to 45-10 will change `filesystem.rs`, `flusher.rs`, `lease_tests.rs`, `common/mod.rs`, `ci.yml` first; re-check symbols, not line numbers)
